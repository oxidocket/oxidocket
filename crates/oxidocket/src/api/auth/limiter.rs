// SPDX-License-Identifier: MPL-2.0

//! Cluster-safe brute-force limiter backed by the `login_attempts` table.
//!
//! **Keys.** Attempts are keyed by account (`user:<uuid>`) whenever the
//! identifier resolves to one, so a username and an email share one bucket.
//! Unknown identifiers get `name:h1:<keyed digest of the identifier>` (never what was typed:
//! a username or an address is personal data) and the same treatment, so the
//! limiter's behaviour does not reveal whether an account exists. The `ip` column
//! holds a keyed digest of the address bucket too (`h1:<hex>`), never the address.
//!
//! **Address buckets.** IPv4 clients are counted per address (/32). IPv6
//! clients are counted per /64, the smallest block a single subscriber is
//! normally given; counting per address would let one host rotate through
//! 2^64 addresses. See [`ip_bucket`].
//!
//! **Logins** are limited three ways within the window:
//! * Per (account, address bucket): `per_user` failures, then 429. An
//!   anonymous attacker can only lock an account out *for their own address*.
//! * Per address bucket: `per_ip` failures across all accounts, then 429.
//! * Per account from all addresses:
//!   * Past `per_user` failures, every attempt is first delayed. The delay
//!     doubles from [`BASE_DELAY`] up to [`MAX_DELAY`].
//!   * At `per_account` failures the account is **locked**: every login,
//!     even with the right password from a fresh address, gets 429 until the
//!     oldest failures leave the window. Each counted failure is audited as
//!     `auth.login_failed`.
//!   * Recovery: an admin calls `POST /users/{id}/unlock`, or resets the
//!     password with `POST /users/{id}/reset-password`. Reactivating a
//!     deactivated account also clears its failures.
//!
//!   The lock is a deliberate trade-off. A delay alone does not bound a
//!   parallel attacker's throughput, so without the ceiling online guessing
//!   would be unlimited. Reaching the lock needs failures from at least
//!   `per_account / per_user` distinct address buckets (10 with the
//!   defaults). Up to the ceiling, the account gets at most `per_account`
//!   guesses per window, about 9,600 a day with the defaults, against
//!   Argon2id and a 10-character minimum.
//!
//! **Signups** count every attempt per address bucket against `per_user`.
//! **Password changes** (authenticated) have their own per-account `per_user`
//! bucket, so anonymous login failures never block a signed-in user.
//! **Invitations** count failures only, so a whole office can accept from one
//! address: `per_user` per token (trying usernames against one invitation) and
//! `per_ip` per address bucket (trying tokens).
//!
//! **Known, low-severity oracle.** Because a username and its email share a
//! bucket, an anonymous caller can test whether an email belongs to a given
//! username:
//! 1. Fail `per_user` times with the username.
//! 2. Try the email from the same address. A 429 means it is the same
//!    account; a 401 means it is not.
//!
//! We accept this. It costs `per_user` failed attempts per probe and locks
//! the prober's own address. It confirms only a pairing the prober already
//! guessed, and exposes no password. The alternative, separate buckets,
//! doubles the guesses an attacker gets.
//!
//! **Concurrency.** Admission runs in a transaction holding advisory locks on
//! the key and the address bucket, so concurrent attempts on any pod are
//! serialised per key and a parallel burst cannot slip past a limit. Admitted
//! attempts count as failures until [`Attempt::succeeded`]. Rejected ones
//! leave no row, so a flood cannot grow the table without bound.

use std::{collections::HashMap, net::IpAddr, time::Duration};

use axum::{
    Json,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::password::By,
    config::LoginLimits,
    crypto::SecretKey,
    error::{ApiError, ApiResult, Problem},
    users::email,
};

/// Delay added to the first attempt past the slow-down threshold; doubles
/// with each further failure.
pub const BASE_DELAY: Duration = Duration::from_millis(250);
pub const MAX_DELAY: Duration = Duration::from_secs(4);

/// Advisory-lock classes (first key of the two-int form), so key and IP locks
/// never collide with each other or with other features.
const LOCK_CLASS_KEY: i32 = 0x0D0C_0001;
const LOCK_CLASS_IP: i32 = 0x0D0C_0002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Login,
    Signup,
    Password,
    Invitation,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Signup => "signup",
            Self::Password => "password",
            Self::Invitation => "invitation",
        }
    }
}

/// Limiter key for a known account.
pub fn account_key(user_id: Uuid) -> String {
    format!("user:{user_id}")
}

/// Prefix of every digest stored in `login_attempts` (the hex MAC follows).
pub const HASHED: &str = "h1:";

/// MAC contexts: each kind of value has its own, so a digest of an address is
/// never a digest of a typed name.
const NAME_CONTEXT: &str = "login_attempts.name.v1";
const IP_CONTEXT: &str = "login_attempts.ip.v1";

fn digest(key: &SecretKey, context: &str, value: &str) -> String {
    format!(
        "{HASHED}{}",
        hex::encode(key.mac(context, value.as_bytes()))
    )
}

/// Limiter key for an identifier that matches no account. What was typed (a
/// username, an email address, anything) is personal data and must not land
/// in `login_attempts`, so it is keyed by a keyed digest of its lower-cased
/// form. Equal spellings share a bucket and nobody can read the name back.
pub fn name_key(key: &SecretKey, identifier: &str) -> String {
    // An address is folded the way the account lookup folds it (IDNA included).
    let normalized = if identifier.contains('@') {
        email::normalize(identifier)
    } else {
        identifier.trim().to_lowercase()
    };
    format!("name:{}", digest(key, NAME_CONTEXT, &normalized))
}

/// What the `ip` column holds for an address bucket (see [`ip_bucket`]): a
/// keyed digest, never the address.
pub fn ip_digest(key: &SecretKey, bucket: &str) -> String {
    digest(key, IP_CONTEXT, bucket)
}

/// The address bucket an attempt is counted under: the IPv4 address itself,
/// or the /64 network of an IPv6 address (IPv4-mapped IPv6 counts as IPv4).
/// Unparseable values are used as given.
pub fn ip_bucket(ip: &str) -> String {
    match ip.parse::<IpAddr>().map(|a| a.to_canonical()) {
        Ok(IpAddr::V4(v4)) => v4.to_string(),
        Ok(IpAddr::V6(v6)) => {
            let net = std::net::Ipv6Addr::from(v6.to_bits() & (u128::MAX << 64));
            format!("{net}/64")
        }
        Err(_) => ip.to_owned(),
    }
}

/// An attempt that was admitted; resolve it with [`Attempt::succeeded`] or
/// leave it in place as a counted failure.
#[derive(Debug)]
pub struct Attempt {
    pub id: i64,
    kind: Kind,
    key: String,
    /// The address bucket the attempt was counted under.
    ip: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Counts {
    key_total: i64,
    key_and_ip: i64,
    ip_total: i64,
}

/// The progressive delay for an account with `failures` recent failures.
pub fn delay_for(limits: &LoginLimits, failures: i64) -> Duration {
    let over = failures - i64::from(limits.per_user);
    if over < 0 {
        return Duration::ZERO;
    }
    let factor = 1u32 << u32::try_from(over).unwrap_or(u32::MAX).min(16);
    BASE_DELAY.saturating_mul(factor).min(MAX_DELAY)
}

/// Record an attempt and check it against the limits. `Ok(None)` means the
/// caller is over a limit and must get a 429. Logins past the slow-down
/// threshold are delayed before this returns.
pub async fn admit(
    db: &PgPool,
    secret: &SecretKey,
    limits: &LoginLimits,
    kind: Kind,
    key: &str,
    ip: Option<&str>,
) -> ApiResult<Option<Attempt>> {
    let window = window_secs(limits);
    let bucket = ip.map(|ip| ip_digest(secret, &ip_bucket(ip)));
    let ip = bucket.as_deref();
    let mut tx = db.begin().await?;
    // Always key first, then IP: a fixed order cannot deadlock.
    for (class, value) in [(LOCK_CLASS_KEY, Some(key)), (LOCK_CLASS_IP, ip)] {
        if let Some(value) = value {
            sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2 || ':' || $3))")
                .bind(class)
                .bind(kind.as_str())
                .bind(value)
                .execute(&mut *tx)
                .await?;
        }
    }
    let counts: Counts = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE key = $2) AS key_total,
                count(*) FILTER (WHERE key = $2 AND ip IS NOT DISTINCT FROM $3) AS key_and_ip,
                count(*) FILTER (WHERE $3::text IS NOT NULL AND ip = $3) AS ip_total
           FROM login_attempts
          WHERE kind = $1 AND (key = $2 OR ip = $3)
            AND at >= now() - make_interval(secs => $4)",
    )
    .bind(kind.as_str())
    .bind(key)
    .bind(ip)
    .bind(window)
    .fetch_one(&mut *tx)
    .await?;
    // Counts exclude this attempt, hence `>=`.
    let per_user = i64::from(limits.per_user);
    let over = match kind {
        Kind::Login => {
            counts.key_and_ip >= per_user
                || counts.ip_total >= i64::from(limits.per_ip)
                || counts.key_total >= i64::from(limits.per_account)
        }
        Kind::Signup => counts.ip_total >= per_user,
        Kind::Password => counts.key_total >= per_user,
        Kind::Invitation => {
            counts.key_total >= per_user || counts.ip_total >= i64::from(limits.per_ip)
        }
    };
    if over {
        return Ok(None); // dropping the transaction releases the locks
    }
    sqlx::query("DELETE FROM login_attempts WHERE at < now() - make_interval(secs => $1)")
        .bind(window)
        .execute(&mut *tx)
        .await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO login_attempts (kind, key, ip) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(kind.as_str())
    .bind(key)
    .bind(ip)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if kind == Kind::Login {
        let delay = delay_for(limits, counts.key_total);
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
    }
    Ok(Some(Attempt {
        id,
        kind,
        key: key.to_owned(),
        ip: bucket,
    }))
}

impl Attempt {
    /// What came of it. An attempt that the server was too busy to try does not
    /// count: nothing was guessed, and nobody is locked out for that.
    pub async fn counted<T>(&self, db: &PgPool, tried: ApiResult<T>) -> ApiResult<T> {
        if matches!(tried, Err(ApiError::Overloaded)) {
            sqlx::query("DELETE FROM login_attempts WHERE id = $1")
                .bind(self.id)
                .execute(db)
                .await?;
        }
        tried
    }

    /// Whose turn it is to have a password hashed for this attempt.
    pub fn by(&self) -> By<'_> {
        By::Anyone {
            account: &self.key,
            address: self.ip.as_deref(),
        }
    }

    /// Success clears this key's earlier failures *from this address bucket* only.
    /// Later attempts may still be running, and count until they are done: whoever
    /// knows the password must not have any number of them at once.
    /// Failures from other addresses stay counted, so a real user signing on
    /// never resets an attacker's lockout or the account-wide count; those
    /// age out with the window. Signups stay counted: the per-address signup
    /// limit counts successes too.
    pub async fn succeeded(self, db: &PgPool) -> ApiResult<()> {
        if self.kind != Kind::Signup {
            sqlx::query(
                "DELETE FROM login_attempts
                  WHERE kind = $1 AND key = $2 AND ip IS NOT DISTINCT FROM $3 AND id <= $4",
            )
            .bind(self.kind.as_str())
            .bind(&self.key)
            .bind(&self.ip)
            .bind(self.id)
            .execute(db)
            .await?;
        }
        Ok(())
    }
}

/// Why an account cannot sign on right now (administrators only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Lockout {
    /// When the last of the blocks lifts on its own (failures age out).
    pub until: DateTime<Utc>,
    /// `true`: the account-wide ceiling is reached, so no address can sign
    /// in. `false`: blocked only from the address(es) the failures came from.
    pub everywhere: bool,
    /// Failed sign-ons within the window, from all addresses.
    pub failed_attempts: i64,
}

#[derive(sqlx::FromRow)]
struct LockoutRow {
    key: String,
    by_address_until: Option<DateTime<Utc>>,
    everywhere_until: Option<DateTime<Utc>>,
    failed_attempts: i64,
}

/// The sliding window in whole seconds, for SQL `make_interval(secs => ...)`.
pub fn window_secs(limits: &LoginLimits) -> i64 {
    i64::try_from(limits.window.as_secs()).unwrap_or(i64::MAX)
}

/// Current lockouts of these accounts; accounts that can sign on are absent.
///
/// A block lifts when the failure that tipped it over leaves the window: for
/// one address that is its `per_user`-th most recent failure, for the whole
/// account its `per_account`-th most recent.
pub async fn lockouts(
    db: impl PgExecutor<'_>,
    limits: &LoginLimits,
    user_ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, Lockout>> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let keys: Vec<String> = user_ids.iter().map(|id| account_key(*id)).collect();
    let rows: Vec<LockoutRow> = sqlx::query_as(
        "WITH a AS (
             SELECT key, at,
                    row_number() OVER (PARTITION BY key, ip ORDER BY at DESC) AS rn_address,
                    row_number() OVER (PARTITION BY key ORDER BY at DESC) AS rn_account,
                    count(*) OVER (PARTITION BY key) AS total
               FROM login_attempts
              WHERE kind = 'login' AND key = ANY($1)
                AND at >= now() - make_interval(secs => $2))
         SELECT key,
                max(at) FILTER (WHERE rn_address = $3) + make_interval(secs => $2) AS by_address_until,
                max(at) FILTER (WHERE rn_account = $4) + make_interval(secs => $2) AS everywhere_until,
                max(total) AS failed_attempts
           FROM a GROUP BY key",
    )
    .bind(&keys)
    .bind(window_secs(limits))
    .bind(i64::from(limits.per_user))
    .bind(i64::from(limits.per_account))
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let id = r.key.strip_prefix("user:")?.parse().ok()?;
            let until = r.by_address_until.max(r.everywhere_until)?;
            Some((
                id,
                Lockout {
                    until,
                    everywhere: r.everywhere_until.is_some(),
                    failed_attempts: r.failed_attempts,
                },
            ))
        })
        .collect())
}

/// SQL condition "this user is locked out" for list filters, matching
/// [`lockouts`]. `id` is the qualified users-id column (`users.id`: a bare
/// `id` would bind to `login_attempts.id` inside the subqueries); the `$n` arguments name the
/// bind parameters holding the window (seconds), `per_user` and
/// `per_account`. The text is static: callers wrap it in `AssertSqlSafe`.
pub fn locked_condition(id: &str, window: &str, per_user: &str, per_account: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM login_attempts la
                   WHERE la.kind = 'login' AND la.key = 'user:' || {id}::text
                     AND la.at >= now() - make_interval(secs => {window})
                   GROUP BY la.ip HAVING count(*) >= {per_user})
          OR (SELECT count(*) FROM login_attempts la
               WHERE la.kind = 'login' AND la.key = 'user:' || {id}::text
                 AND la.at >= now() - make_interval(secs => {window})) >= {per_account})"
    )
}

/// The 429 for a blocked sign-on. It is identical for every account and for
/// names that match no account, so it reveals nothing about either.
pub fn too_many_attempts(limits: &LoginLimits) -> Response {
    let minutes = limits.window.as_secs().div_ceil(60);
    let body = Problem {
        kind: "rate_limited".into(),
        title: "Too Many Requests".into(),
        status: StatusCode::TOO_MANY_REQUESTS.as_u16(),
        detail: Some(format!(
            "Too many failed sign-on attempts. Wait {minutes} minutes and try again, \
             or ask an administrator to unlock your account."
        )),
        errors: None,
    };
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (header::CONTENT_TYPE, "application/problem+json".to_owned()),
            (header::RETRY_AFTER, limits.window.as_secs().to_string()),
        ],
        Json(body),
    )
        .into_response()
}

/// Forget every recorded failure for an account (admin unlock, password
/// reset, reactivation). Returns the number of attempts cleared.
pub async fn clear_account<'e>(db: impl PgExecutor<'e>, user_id: Uuid) -> ApiResult<u64> {
    Ok(sqlx::query("DELETE FROM login_attempts WHERE key = $1")
        .bind(account_key(user_id))
        .execute(db)
        .await?
        .rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_then_cap() {
        let limits = LoginLimits::default();
        assert_eq!(delay_for(&limits, 0), Duration::ZERO);
        assert_eq!(delay_for(&limits, 9), Duration::ZERO);
        assert_eq!(delay_for(&limits, 10), BASE_DELAY);
        assert_eq!(delay_for(&limits, 11), BASE_DELAY * 2);
        assert_eq!(delay_for(&limits, 99), MAX_DELAY);
        assert_eq!(delay_for(&limits, i64::MAX), MAX_DELAY);
    }

    #[test]
    fn keys() {
        let k = SecretKey::from_bytes([5; 32]);
        let alice = name_key(&k, "Alice");
        assert!(alice.starts_with("name:h1:"), "{alice}");
        assert!(!alice.contains("lice"), "{alice}");
        assert_eq!(alice, name_key(&k, "  alice "));
        assert_ne!(alice, name_key(&k, "alice2"));
        assert_ne!(alice, name_key(&SecretKey::from_bytes([6; 32]), "alice"));
        // An email address never appears in the key, whatever its spelling.
        let by_email = name_key(&k, "Ada@Example.COM");
        assert!(by_email.starts_with("name:h1:"), "{by_email}");
        assert!(!by_email.to_lowercase().contains("ada"));
        assert_eq!(by_email, name_key(&k, "ada@example.com"));
        assert_eq!(
            name_key(&k, "x@bücher.example"),
            name_key(&k, "X@xn--bcher-kva.example"),
            "the same folding as the account lookup"
        );
        assert_eq!(account_key(Uuid::nil()), format!("user:{}", Uuid::nil()));
        // The address column.
        let ip = ip_digest(&k, "203.0.113.9");
        assert!(ip.starts_with("h1:") && !ip.contains("203"), "{ip}");
        assert_ne!(ip, ip_digest(&k, "203.0.113.10"));
        // An address and a typed name that read the same never share a digest.
        assert_ne!(
            ip_digest(&k, "alice"),
            name_key(&k, "alice").trim_start_matches("name:")
        );
        assert_ne!(
            ip,
            ip_digest(&SecretKey::from_bytes([6; 32]), "203.0.113.9")
        );
    }

    #[test]
    fn ipv6_is_bucketed_by_64_and_ipv4_by_address() {
        assert_eq!(ip_bucket("203.0.113.9"), "203.0.113.9");
        assert_eq!(ip_bucket("::ffff:203.0.113.9"), "203.0.113.9");
        assert_eq!(ip_bucket("2001:db8::1"), "2001:db8::/64");
        assert_eq!(
            ip_bucket("2001:db8:0:0:ffff:ffff:ffff:ffff"),
            ip_bucket("2001:db8::2")
        );
        assert_ne!(ip_bucket("2001:db8:0:1::1"), ip_bucket("2001:db8::1"));
        assert_eq!(ip_bucket("not-an-ip"), "not-an-ip");
    }
}
