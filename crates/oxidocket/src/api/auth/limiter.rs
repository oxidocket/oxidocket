//! Cluster-safe brute-force limiter backed by the `login_attempts` table.
//!
//! **Keys.** Attempts are keyed by account (`user:<uuid>`) whenever the
//! identifier resolves to one, so a username and an email share one bucket.
//! Unknown identifiers get `name:<identifier>` and the same treatment, so the
//! limiter's behaviour does not reveal whether an account exists.
//!
//! **Logins** are limited three ways within the window:
//! * per (account, client IP): `per_user` failures, then 429. An anonymous
//!   attacker can only lock an account out *for their own address*.
//! * per client IP: `per_ip` failures across all accounts, then 429.
//! * per account from all IPs: past `per_user` failures every attempt is
//!   delayed (exponentially, capped at [`MAX_DELAY`]), and at `per_account`
//!   failures the account is locked until the window passes or an admin
//!   unlocks it. Locking out a user from everywhere therefore needs a
//!   distributed attacker (at least `per_account / per_user` addresses), and
//!   is undone with `POST /users/{id}/unlock`.
//!
//! **Signups** count every attempt per IP against `per_user`. **Password
//! changes** (authenticated) have their own `per_user` bucket per account, so
//! anonymous login failures never block a signed-in user.
//!
//! **Concurrency.** Admission runs in a transaction holding advisory locks on
//! the key and the IP, so concurrent attempts on any pod are serialised per
//! key and a parallel burst cannot slip past a limit. Admitted attempts count
//! as failures until [`Attempt::succeeded`]; rejected ones leave no row, so a
//! flood cannot grow the table without bound.

use std::time::Duration;

use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use crate::{config::LoginLimits, error::ApiResult};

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
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Signup => "signup",
            Self::Password => "password",
        }
    }
}

/// Limiter key for a known account.
pub fn account_key(user_id: Uuid) -> String {
    format!("user:{user_id}")
}

/// Limiter key for an identifier that matches no account.
pub fn name_key(identifier: &str) -> String {
    format!("name:{}", identifier.to_lowercase())
}

/// An attempt that was admitted; resolve it with [`Attempt::succeeded`] or
/// leave it in place as a counted failure.
#[derive(Debug)]
pub struct Attempt {
    pub id: i64,
    kind: Kind,
    key: String,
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
    limits: &LoginLimits,
    kind: Kind,
    key: &str,
    ip: Option<&str>,
) -> ApiResult<Option<Attempt>> {
    let window = i64::try_from(limits.window.as_secs()).unwrap_or(i64::MAX);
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
    }))
}

impl Attempt {
    /// Success clears the key's failure history for this kind (all IPs).
    /// Signups stay counted: the per-IP signup limit counts successes too.
    pub async fn succeeded(self, db: &PgPool) -> ApiResult<()> {
        if self.kind != Kind::Signup {
            sqlx::query("DELETE FROM login_attempts WHERE kind = $1 AND key = $2")
                .bind(self.kind.as_str())
                .bind(&self.key)
                .execute(db)
                .await?;
        }
        Ok(())
    }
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
        assert_eq!(name_key("Alice"), "name:alice");
        assert_eq!(account_key(Uuid::nil()), format!("user:{}", Uuid::nil()));
    }
}
