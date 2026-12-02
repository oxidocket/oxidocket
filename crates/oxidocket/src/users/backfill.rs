//! Moving personal data into its encrypted form, and keeping it there: the data
//! half of the expand/contract migrations `0105_encrypt_email.sql`,
//! `0106_encrypt_external_id.sql`, `0109_encrypt_names.sql` and
//! `0002_encrypt_session_pii.sql`.
//!
//! SQL cannot encrypt (the key lives in the application), so this runs in
//! Rust right after the SQL migrations ([`crate::db::prepare`]), on every pod
//! start and in `oxidocket migrate`, under a Postgres advisory lock that
//! concurrent pods queue behind. Every step is batched (one transaction per
//! batch), idempotent and resumable: an interrupted run leaves finished
//! batches in place and the next run continues with the rest.
//!
//! Two shapes of step, because a rolling deploy keeps older pods serving
//! while the new ones start:
//!
//! 1. **Guarded** (email addresses, SSO identities: the older pods lose
//!    nothing they depend on): encrypt every plaintext value and clear it, add
//!    `CHECK (<column> IS NULL)` as `NOT VALID` (enforced for new writes at
//!    once, so an older pod fails loudly instead of writing plaintext),
//!    encrypt stragglers written before it took effect, then `VALIDATE` and
//!    drop the old unique index.
//! 2. **Leftover-driven** (names, session addresses and user agents, the
//!    login limiter, audit entries, issue history: older pods *need* to keep
//!    writing them to sign people in): no guard, because it would make older
//!    pods' sign-ups and logins fail. The same pass runs at every start and
//!    every minute from the housekeeping ([`purge_rollout_leftovers`]): it
//!    seals, redacts or purges whatever the predicate still finds, which is
//!    nothing once the rollout is over (and cheap: each predicate has a
//!    partial index, see [`ensure_rollout_indexes`]). Sealing replaces the
//!    plaintext with a placeholder where the column is `NOT NULL` (see
//!    [`users::name`](super::name)).
//!
//! Two plaintext spellings that normalise to one address or username
//! (`Ada@X.com` and `ada@x.com`) cannot both be indexed. At start that stops
//! the run with an error naming the user ids (never the value); fix one
//! account and restart. In the housekeeping the colliding row is skipped (and
//! logged) so it cannot block the others.

use std::{collections::HashMap, time::Duration};

use anyhow::{Context, bail};
use futures_util::future::BoxFuture;
use serde_json::Value;
use sqlx::{Connection, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::{email, external, name};
use crate::{api::auth::limiter, audit, auth::session, crypto::SecretKey};

/// Rows handled per transaction.
pub const BATCH: i64 = 500;

const CHECK: &str = "users_email_plaintext_cleared";
const EXTERNAL_CHECK: &str = "users_external_id_plaintext_cleared";
const LOCK_NAME: &str = "oxidocket:users.email.backfill";
const INDEX_LOCK_NAME: &str = "oxidocket:audit.redaction-indexes";

/// Adding the guard needs a brief exclusive lock on `users`, and while it waits
/// every other query on the table queues behind it. So it waits only this long
/// per attempt and tries again (after a random pause) many times: the total
/// budget is about half a minute, but nobody is held up for more than a
/// fraction of a second at a time.
const GUARD_LOCK_TIMEOUT: Duration = Duration::from_millis(300);
const GUARD_ATTEMPTS: u32 = 60;

/// The columns with a guard.
#[derive(Clone, Copy)]
enum Guarded {
    Email,
    ExternalId,
}

impl Guarded {
    fn name(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::ExternalId => "external_id",
        }
    }

    fn guard(self) -> &'static str {
        match self {
            Self::Email => CHECK,
            Self::ExternalId => EXTERNAL_CHECK,
        }
    }

    fn old_index(self) -> &'static str {
        match self {
            Self::Email => "users_email_key",
            Self::ExternalId => "users_external_key",
        }
    }
}

/// Run `f` on a dedicated connection that holds the session-level advisory
/// lock `lock_name` (other pods wait for it). The connection is detached from
/// the pool: if this future is dropped the connection closes, which releases
/// the lock, and a connection holding the lock is never handed to anyone else.
/// A pool of one is enough.
async fn locked<T>(
    db: &PgPool,
    lock_name: &str,
    key: &SecretKey,
    f: impl for<'c> FnOnce(&'c mut PgConnection, &'c SecretKey) -> BoxFuture<'c, anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let mut conn = db
        .acquire()
        .await
        .context("acquiring a connection")?
        .detach();
    sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, 0))")
        .bind(lock_name)
        .execute(&mut conn)
        .await
        .context("taking the personal-data backfill lock")?;
    let result = f(&mut conn, key).await;
    // Closing releases the lock whether or not the explicit unlock worked.
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(lock_name)
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;
    result
}

/// Encrypt every plaintext personal value and apply the contract steps.
/// Returns how many email addresses were encrypted. Safe to run concurrently
/// from several pods.
pub async fn run(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    run_with(db, key, true).await
}

/// [`run`] without the work that waits for nobody: what a pod needs before it
/// can serve (names and sessions sealed, the guards) is done, the redaction of
/// the audit log, history, jobs and staged data is left to the housekeeping
/// (its first pass is at start), so a long history never delays readiness.
pub async fn run_essential(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    run_with(db, key, false).await
}

async fn run_with(db: &PgPool, key: &SecretKey, everything: bool) -> anyhow::Result<u64> {
    // Before the main lock (see `ensure_rollout_indexes`). Not fatal: without
    // the indexes the passes below only read more.
    {
        let mut conn = db
            .acquire()
            .await
            .context("acquiring a connection")?
            .detach();
        if let Err(e) = ensure_rollout_indexes(&mut conn).await {
            tracing::warn!(error = %e, "could not build the rollout cleanup indexes");
        }
        let _ = conn.close().await;
    }
    locked(db, LOCK_NAME, key, |conn, key| {
        Box::pin(run_locked(conn, key, everything))
    })
    .await
}

async fn run_locked(
    conn: &mut PgConnection,
    key: &SecretKey,
    everything: bool,
) -> anyhow::Result<u64> {
    // A username two accounts claim never stops a start for good: it is
    // logged (ids only) and skipped, and the doctor reports it.
    purge_leftovers(conn, key, Collisions::Skip).await?;
    if everything {
        purge_deferred(conn, key).await?;
    }
    ensure_username_guard(conn).await?;
    let emails = contract(conn, key, Guarded::Email).await?;
    let externals = contract(conn, key, Guarded::ExternalId).await?;
    if emails + externals > 0 {
        tracing::info!(emails, externals, "encrypted stored personal data");
    }
    Ok(emails)
}

/// One guarded column's expand/contract data step. When its guard is already
/// validated there is nothing to do (and no DDL is issued on a normal start).
/// Otherwise: encrypt every plaintext value, add `CHECK (<column> IS NULL)` as
/// NOT VALID (older pods fail loudly instead of writing plaintext), encrypt
/// stragglers written before it took effect, validate, and drop the old
/// unique index. Returns rows encrypted.
async fn contract(
    conn: &mut PgConnection,
    key: &SecretKey,
    column: Guarded,
) -> anyhow::Result<u64> {
    let guard = column.guard();
    let state: Option<bool> = sqlx::query_scalar(
        "SELECT convalidated FROM pg_constraint WHERE conname = $1 AND conrelid = 'users'::regclass",
    )
    .bind(guard)
    .fetch_optional(&mut *conn)
    .await?;
    if state == Some(true) {
        return Ok(0);
    }
    let mut total = encrypt_all(conn, key, column).await?;
    if state.is_none() {
        add_guard(
            conn,
            guard,
            column.name(),
            GUARD_LOCK_TIMEOUT,
            GUARD_ATTEMPTS,
        )
        .await?;
        total += encrypt_all(conn, key, column).await?;
    }
    // Identifiers are constants of this module, never input.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE users VALIDATE CONSTRAINT {guard}"
    )))
    .execute(&mut *conn)
    .await
    .with_context(|| format!("validating the plaintext {} guard", column.name()))?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP INDEX IF EXISTS {}",
        column.old_index()
    )))
    .execute(&mut *conn)
    .await?;
    Ok(total)
}

/// Older pods insert a user with a plaintext username and no sealed one. Two
/// accounts could then claim one name (the old unique index only sees the
/// placeholders), so from the moment the names are sealed an insert without
/// `username_ct` is refused (`NOT VALID`: rows already there are left alone).
/// Older pods then fail to create accounts, loudly; their logins and sessions
/// keep working.
const USERNAME_GUARD: &str = "users_username_sealed";

async fn ensure_username_guard(conn: &mut PgConnection) -> anyhow::Result<()> {
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = $1 AND conrelid = 'users'::regclass)",
    )
    .bind(USERNAME_GUARD)
    .fetch_one(&mut *conn)
    .await?;
    if present {
        return Ok(());
    }
    add_check(
        conn,
        USERNAME_GUARD,
        "username_ct IS NOT NULL",
        GUARD_LOCK_TIMEOUT,
        GUARD_ATTEMPTS,
    )
    .await
}

/// `ALTER TABLE users ADD CONSTRAINT <constraint> CHECK (<column> IS NULL)
/// NOT VALID`, which needs a brief exclusive lock on `users`. It waits at most
/// `lock_timeout` for it (so it cannot queue behind a long transaction and,
/// behind it, every other query on the table) and retries with a growing
/// pause, up to `attempts` times. Public for tests.
pub async fn add_guard(
    conn: &mut PgConnection,
    constraint: &str,
    column: &str,
    lock_timeout: Duration,
    attempts: u32,
) -> anyhow::Result<()> {
    add_check(
        conn,
        constraint,
        &format!("{column} IS NULL"),
        lock_timeout,
        attempts,
    )
    .await
}

/// [`add_guard`] for any condition (`CHECK (<condition>) NOT VALID`).
pub async fn add_check(
    conn: &mut PgConnection,
    constraint: &str,
    condition: &str,
    lock_timeout: Duration,
    attempts: u32,
) -> anyhow::Result<()> {
    let column = condition;
    for attempt in 1..=attempts {
        let mut tx = conn.begin().await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SET LOCAL lock_timeout = '{}ms'",
            lock_timeout.as_millis()
        )))
        .execute(&mut *tx)
        .await?;
        let added = sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE users ADD CONSTRAINT {constraint} CHECK ({condition}) NOT VALID"
        )))
        .execute(&mut *tx)
        .await;
        match added {
            Ok(_) => {
                tx.commit().await?;
                return Ok(());
            }
            Err(e) if is_lock_timeout(&e) && attempt < attempts => {
                tx.rollback().await?;
                tracing::warn!(
                    attempt,
                    "waiting for a lock on users to add the {column} guard"
                );
                // 100 to 500 ms: pods starting together do not retry in step.
                tokio::time::sleep(Duration::from_millis(100 + rand::random::<u64>() % 400)).await;
            }
            Err(e) => {
                let _ = tx.rollback().await;
                let timed_out = is_lock_timeout(&e);
                return Err(anyhow::Error::new(e).context(if timed_out {
                    format!(
                        "could not get a lock on users to add the plaintext {column} guard after \
                         {attempts} attempts: a long transaction holds the table; end it and start again"
                    )
                } else {
                    format!("adding the plaintext {column} guard")
                }));
            }
        }
    }
    unreachable!("the last attempt returns")
}

/// PostgreSQL `lock_not_available` (SQLSTATE 55P03).
fn is_lock_timeout(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("55P03"))
}

async fn encrypt_all(
    conn: &mut PgConnection,
    key: &SecretKey,
    column: Guarded,
) -> anyhow::Result<u64> {
    let mut total = 0;
    loop {
        let n = match column {
            Guarded::Email => encrypt_batch(&mut *conn, key, BATCH).await?,
            Guarded::ExternalId => encrypt_external_batch(&mut *conn, key, BATCH).await?,
        };
        if n == 0 {
            return Ok(total);
        }
        total += n;
    }
}

/// Encrypt up to `limit` `users.external_id` rows (`<provider id>:<subject>`)
/// in one transaction.
async fn encrypt_external_batch(
    conn: &mut PgConnection,
    key: &SecretKey,
    limit: i64,
) -> anyhow::Result<u64> {
    let mut tx = conn.begin().await?;
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, external_id FROM users WHERE external_id IS NOT NULL ORDER BY id LIMIT $1 FOR UPDATE",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    for (id, value) in &rows {
        let sealed = external::seal(key, *id, value);
        sqlx::query(
            "UPDATE users SET external_id_ct = $2, external_id_bidx = $3,
                    external_provider_id = $4, external_id = NULL WHERE id = $1",
        )
        .bind(id)
        .bind(&sealed.stored.ct)
        .bind(&sealed.stored.bidx)
        .bind(sealed.provider)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("encrypting the identity of user {id}"))?;
    }
    tx.commit().await?;
    Ok(u64::try_from(rows.len()).unwrap_or(u64::MAX))
}

/// Encrypt up to `limit` plaintext rows in one transaction; returns how many
/// it handled (0 when none are left). Public so tests can interrupt a run.
pub async fn encrypt_batch(
    conn: &mut PgConnection,
    key: &SecretKey,
    limit: i64,
) -> anyhow::Result<u64> {
    let mut tx = conn.begin().await?;
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, email FROM users WHERE email IS NOT NULL ORDER BY id LIMIT $1 FOR UPDATE",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    // Two spellings of one address inside this batch.
    let mut seen: HashMap<Vec<u8>, Uuid> = HashMap::new();
    for (id, address) in &rows {
        if address.trim().is_empty() {
            continue;
        }
        let bidx = email::blind_index(key, address).to_vec();
        if let Some(other) = seen.insert(bidx, *id) {
            bail!(collision("email addresses", other, *id, "email"));
        }
    }
    for (id, address) in &rows {
        if address.trim().is_empty() {
            // A blank address means "none".
            sqlx::query("UPDATE users SET email = NULL WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            continue;
        }
        let stored = email::seal(key, *id, address);
        let updated = sqlx::query(
            "UPDATE users SET email_ct = $2, email_bidx = $3, email = NULL WHERE id = $1",
        )
        .bind(id)
        .bind(&stored.ct)
        .bind(&stored.bidx)
        .execute(&mut *tx)
        .await;
        if let Err(e) = updated {
            tx.rollback().await?; // this batch is undone
            return Err(explain_unique(conn, e, *id, &stored.bidx).await);
        }
    }
    tx.commit().await?;
    Ok(u64::try_from(rows.len()).unwrap_or(u64::MAX))
}

/// A unique violation on the blind index means another account already holds
/// the same address (in an earlier batch, or entered through the new code):
/// say which, without printing the address.
async fn explain_unique(
    conn: &mut PgConnection,
    err: sqlx::Error,
    id: Uuid,
    bidx: &[u8],
) -> anyhow::Error {
    let is_collision =
        matches!(&err, sqlx::Error::Database(d) if d.constraint() == Some("users_email_bidx_key"));
    if !is_collision {
        return err.into();
    }
    let other: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE email_bidx = $1 AND id <> $2")
            .bind(bidx)
            .bind(id)
            .fetch_optional(conn)
            .await
            .ok()
            .flatten();
    match other {
        Some(other) => anyhow::anyhow!(collision("email addresses", other, id, "email")),
        None => err.into(),
    }
}

/// The error for two users that cannot both be indexed. `column` is the
/// plaintext column an operator can clear (or change) to resolve it.
fn collision(what: &str, a: Uuid, b: Uuid, column: &str) -> String {
    let (same, fix) = if column == "email" {
        (
            "once letter case and internationalised domain spelling are ignored",
            format!("`UPDATE users SET email = NULL WHERE id = '{b}'`"),
        )
    } else {
        (
            "once letter case is ignored",
            format!("`UPDATE users SET {column} = '<another value>' WHERE id = '{b}'`"),
        )
    };
    format!(
        "cannot encrypt {what}: users {a} and {b} have the same value {same}, and it must be \
         unique. Change or clear one of them (for example {fix}), then start OxiDocket again; \
         the encryption resumes where it stopped"
    )
}

/// Users whose address is still stored as plaintext.
pub async fn pending<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM users WHERE email IS NOT NULL")
        .fetch_one(db)
        .await
}

/// Rows that hold a name, a session's address or a user agent in the clear
/// (what the leftover passes look for: zero once they have run).
pub async fn plaintext_personal<'e>(db: impl PgExecutor<'e> + Copy) -> sqlx::Result<i64> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT (SELECT count(*) FROM users WHERE {NAMES_PENDING})
              + (SELECT count(*) FROM sessions WHERE {SESSIONS_PENDING})"
    )))
    .fetch_one(db)
    .await
}

// ---------------------------------------------------------------------------
// Leftover-driven steps
// ---------------------------------------------------------------------------

/// What to do when two plaintext spellings cannot both be indexed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Collisions {
    /// Stop with an error that names the users (start-up).
    Fail,
    /// Log it and go on with the other rows (housekeeping).
    Skip,
}

/// One batch of a keyset-paged step: how many rows it handled, the last id it
/// looked at (`None` when there was nothing left), and rows it had to skip,
/// each with the user that already holds its username.
struct Batch {
    handled: u64,
    last: Option<Uuid>,
    skipped: Vec<(Uuid, Option<Uuid>)>,
}

/// Run `batch` repeatedly, each time after the last id the previous one saw,
/// until nothing is left. Rows a batch skips are not looked at again (the
/// keyset moves past them), so one stubborn row cannot stall the others.
/// Returns `(handled, skipped)`.
async fn drain(
    conn: &mut PgConnection,
    key: &SecretKey,
    batch: for<'c> fn(
        &'c mut PgConnection,
        &'c SecretKey,
        Uuid,
    ) -> BoxFuture<'c, anyhow::Result<Batch>>,
) -> anyhow::Result<(u64, Vec<(Uuid, Option<Uuid>)>)> {
    let (mut handled, mut skipped, mut after) = (0, Vec::new(), Uuid::nil());
    loop {
        let b = batch(&mut *conn, key, after).await?;
        handled += b.handled;
        skipped.extend(b.skipped);
        match b.last {
            Some(last) => after = last,
            None => return Ok((handled, skipped)),
        }
    }
}

/// Everything an older pod can write during a rolling deploy that the current
/// code would not: unsealed archives, plaintext limiter keys, names, session
/// addresses, and audit entries and history rows that name people. Idempotent
/// and cheap, so it runs at every start (also the ones that skip migrations,
/// like the Helm app pods) and every minute from the housekeeping. A user
/// whose name is already taken by a sealed one is skipped and logged.
pub async fn purge_rollout_leftovers(
    conn: &mut PgConnection,
    key: &SecretKey,
) -> anyhow::Result<()> {
    purge_leftovers(conn, key, Collisions::Skip).await?;
    purge_deferred(conn, key).await
}

async fn purge_leftovers(
    conn: &mut PgConnection,
    key: &SecretKey,
    collisions: Collisions,
) -> anyhow::Result<()> {
    purge_unsealed_archives(&mut *conn).await?;
    convert_plaintext_limiter_rows(conn, key).await?;
    let sealed = seal_names(conn, key, collisions).await?;
    if sealed > 0 {
        // Search and sorting must see them at once.
        super::directory::announce_change(&mut *conn).await?;
    }
    seal_sessions(conn, key).await?;
    Ok(())
}

/// The rest of the leftover passes: audit entries, history, jobs, staged data.
async fn purge_deferred(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<()> {
    redact_audit_entries(&mut *conn).await?;
    seal_audit_entries(conn, key).await?;
    redact_history_entries(&mut *conn).await?;
    convert_job_mentions(conn, key).await?;
    seal_import_results(conn, key).await?;
    seal_staged_analyses(conn, key).await?;
    Ok(())
}

/// Users with a name that is not (all) sealed: never sealed (`*_ct IS NULL`),
/// or an older pod wrote a real value over the placeholder. The one
/// definition, used by the pass and by its partial index. Keep in step with
/// [`name::PLACEHOLDER_DISPLAY_NAME`] (a test checks it).
const NAMES_PENDING: &str = "(username_ct IS NULL OR display_name_ct IS NULL
    OR username <> id::text OR display_name <> '(encrypted)' OR avatar_url IS NOT NULL)";

#[derive(sqlx::FromRow)]
struct PendingNames {
    id: Uuid,
    username: String,
    display_name: String,
    avatar_url: Option<String>,
    username_sealed: bool,
    display_name_sealed: bool,
}

/// Seal the names of up to `limit` pending users after `after`.
async fn seal_names_batch(
    conn: &mut PgConnection,
    key: &SecretKey,
    after: Uuid,
    limit: i64,
) -> anyhow::Result<Batch> {
    let mut tx = conn.begin().await?;
    let rows: Vec<PendingNames> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, username, display_name, avatar_url,
                username_ct IS NOT NULL AS username_sealed,
                display_name_ct IS NOT NULL AS display_name_sealed
           FROM users WHERE id > $1 AND {NAMES_PENDING}
          ORDER BY id LIMIT $2 FOR UPDATE"
    )))
    .bind(after)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    let mut skipped = Vec::new();
    for row in &rows {
        // A value equal to the placeholder of a sealed column is the scrubbed
        // column, not a name; one that was never sealed is a name whatever it says.
        let username = (!row.username_sealed || row.username != name::placeholder_username(row.id))
            .then(|| {
                name::USERNAME.seal(
                    key,
                    row.id,
                    &row.username,
                    &name::normalize_username(&row.username),
                )
            });
        let display_name = (!row.display_name_sealed
            || row.display_name != name::PLACEHOLDER_DISPLAY_NAME)
            .then(|| name::DISPLAY_NAME.seal(key, row.id, &row.display_name));
        let avatar_url = row
            .avatar_url
            .as_deref()
            .map(|u| name::AVATAR_URL.seal(key, row.id, u));
        let mut savepoint = tx.begin().await?;
        let done = sqlx::query(
            "UPDATE users SET
                username_ct     = COALESCE($2, username_ct),
                username_bidx   = COALESCE($3, username_bidx),
                username        = $4,
                display_name_ct = COALESCE($5, display_name_ct),
                display_name    = $6,
                avatar_url_ct   = COALESCE($7, avatar_url_ct),
                avatar_url      = NULL
              WHERE id = $1",
        )
        .bind(row.id)
        .bind(username.as_ref().map(|s| &s.ct))
        .bind(username.as_ref().map(|s| &s.bidx))
        .bind(name::placeholder_username(row.id))
        .bind(&display_name)
        .bind(name::PLACEHOLDER_DISPLAY_NAME)
        .bind(&avatar_url)
        .execute(&mut *savepoint)
        .await;
        match done {
            Ok(_) => savepoint.commit().await?,
            Err(sqlx::Error::Database(d)) if d.constraint() == Some("users_username_bidx_key") => {
                savepoint.rollback().await?;
                let other = sqlx::query_scalar(
                    "SELECT id FROM users WHERE username_bidx = $1 AND id <> $2",
                )
                .bind(username.as_ref().map(|s| &s.bidx))
                .bind(row.id)
                .fetch_optional(&mut *tx)
                .await?;
                skipped.push((row.id, other));
            }
            Err(e) => {
                return Err(
                    anyhow::Error::new(e).context(format!("sealing the names of user {}", row.id))
                );
            }
        }
    }
    tx.commit().await?;
    Ok(Batch {
        handled: u64::try_from(rows.len() - skipped.len()).unwrap_or(u64::MAX),
        last: rows.last().map(|r| r.id),
        skipped,
    })
}

/// Seal the plaintext names of every pending user. A username that is taken
/// by another account once case is ignored cannot be indexed: it is reported
/// (naming both users) and, per `collisions`, stops the run or is skipped.
/// Returns how many users were sealed.
pub async fn seal_names(
    conn: &mut PgConnection,
    key: &SecretKey,
    collisions: Collisions,
) -> anyhow::Result<u64> {
    let (sealed, skipped) = drain(conn, key, |conn, key, after| {
        Box::pin(seal_names_batch(conn, key, after, BATCH))
    })
    .await?;
    let Some(&(id, other)) = skipped.last() else {
        return Ok(sealed);
    };
    let message = match other {
        Some(other) => collision("usernames", other, id, "username"),
        None => format!("user {id}: username could not be sealed"),
    };
    if collisions == Collisions::Fail {
        bail!(message);
    }
    warn_at_most_once_a_minute(&format!(
        "{} user(s) have a username another account already holds (the previous release allowed \
         it during the rollout); their names stay unsealed until one is changed. Last: {message}",
        skipped.len()
    ));
    Ok(sealed)
}

/// Log `message` as a warning at most once a minute (housekeeping runs every
/// minute and would repeat it).
fn warn_at_most_once_a_minute(message: &str) {
    use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
    static LAST: AtomicI64 = AtomicI64::new(0);
    let now = chrono::Utc::now().timestamp();
    let last = LAST.load(Relaxed);
    if now - last >= 60 && LAST.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
        tracing::warn!("{message}");
    }
}

/// Sessions whose address or user agent is stored in the clear (an older pod
/// wrote it).
const SESSIONS_PENDING: &str = "(ip IS NOT NULL OR user_agent IS NOT NULL)";

#[derive(sqlx::FromRow)]
struct PendingSession {
    id: Uuid,
    ip: Option<String>,
    user_agent: Option<String>,
}

async fn seal_sessions_batch(
    conn: &mut PgConnection,
    key: &SecretKey,
    after: Uuid,
    limit: i64,
) -> anyhow::Result<Batch> {
    let mut tx = conn.begin().await?;
    let rows: Vec<PendingSession> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, ip, user_agent FROM sessions
          WHERE id > $1 AND {SESSIONS_PENDING} ORDER BY id LIMIT $2 FOR UPDATE"
    )))
    .bind(after)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    for row in &rows {
        sqlx::query(
            "UPDATE sessions SET ip_ct = COALESCE($2, ip_ct),
                    user_agent_ct = COALESCE($3, user_agent_ct), ip = NULL, user_agent = NULL
              WHERE id = $1",
        )
        .bind(row.id)
        .bind(row.ip.as_deref().map(|v| session::IP.seal(key, row.id, v)))
        .bind(
            row.user_agent
                .as_deref()
                .map(|v| session::USER_AGENT.seal(key, row.id, v)),
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Batch {
        handled: u64::try_from(rows.len()).unwrap_or(u64::MAX),
        last: rows.last().map(|r| r.id),
        skipped: Vec::new(),
    })
}

/// Seal the address and user agent of every session an older pod wrote in the
/// clear. Returns how many sessions were sealed.
pub async fn seal_sessions(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<u64> {
    Ok(drain(conn, key, |conn, key, after| {
        Box::pin(seal_sessions_batch(conn, key, after, BATCH))
    })
    .await?
    .0)
}

// ---------------------------------------------------------------------------
// Audit log and issue history
// ---------------------------------------------------------------------------

/// The audit entries that still hold a person: an SSO subject that is an email
/// address or a DN, and a profile edit that recorded the address itself. The
/// one definition, used by the redaction and by its partial indexes (which only
/// help the planner when the query repeats the predicate).
const SUBJECT_PII: &str = "action IN ('auth.sso_refused', 'user.sso_linked', 'user.sso_unlinked')
    AND jsonb_typeof(data -> 'subject') = 'string'
    AND (data ->> 'subject' LIKE '%@%' OR data ->> 'subject' LIKE '%=%')";
const EDIT_PII: &str = "action = 'user.update'
    AND jsonb_typeof(data -> 'changes') = 'object'
    AND data -> 'changes' ? 'email'
    AND data #>> '{changes,email}' NOT IN ('changed', 'cleared')";
/// An entry that names the person it is about (the target is their id).
const USERNAME_PII: &str = "jsonb_typeof(data -> 'username') = 'string'";
/// An import's audit entry that lists the accounts it created by username.
const IMPORT_AUDIT_PII: &str =
    "action = 'import.apply' AND jsonb_typeof(data -> 'users_created') = 'array'
    AND jsonb_typeof(data -> 'users_created' -> 0 -> 'username') = 'string'";
/// A failed directory login that recorded what was typed as its target.
const LOGIN_TARGET_PII: &str = "target_type = 'login' AND target_id <> 'unknown'";
/// A profile edit that recorded the avatar URL itself.
const AVATAR_PII: &str = "jsonb_typeof(data #> '{changes,avatar_url}') = 'string'
    AND data #>> '{changes,avatar_url}' NOT IN ('changed', 'cleared')";
/// Entries that hold an address, a user agent or a new display name in the
/// clear and keep it, sealed ([`audit::seal_fields`]).
const SEALABLE_PII: &str = "(jsonb_typeof(data -> 'ip') = 'string'
    OR jsonb_typeof(data -> 'user_agent') = 'string'
    OR (jsonb_typeof(data #> '{changes,display_name}') = 'string'
        AND data #>> '{changes,display_name}' <> 'changed'))";
/// Assignee changes that embed the person (name and all) instead of their id.
const HISTORY_PII: &str = "field = 'assignee'
    AND ((jsonb_typeof(old_value) = 'object' AND old_value ? 'username')
      OR (jsonb_typeof(new_value) = 'object' AND new_value ? 'username'))";

/// Entries redacted per statement (and transaction), so the first run over a
/// long history neither holds locks for long nor builds a huge transaction.
const REDACT_BATCH: i64 = 5000;

/// The audit log is permanent, so what old pods put in it (an address as
/// typed, an email- or DN-shaped SSO subject, a username, an avatar URL) is
/// redacted the way migrations 0105 and 0106 redacted older entries. It simply
/// updates every entry that still matches: idempotent, independent of age,
/// ids or commit order (a row written by a long transaction is caught once it
/// commits), and cheap on later runs because redacted entries leave the
/// partial indexes of [`ensure_rollout_indexes`]. Values that must be kept
/// (an address, a user agent, a rename) are sealed instead by
/// [`seal_audit_entries`]. Returns how many were redacted.
pub async fn redact_audit_entries(conn: &mut PgConnection) -> sqlx::Result<u64> {
    let mut total = 0;
    for (predicate, assignment) in [
        (
            SUBJECT_PII,
            r#"data = jsonb_set(data, '{subject}', '"identifying"')"#,
        ),
        (
            EDIT_PII,
            r#"data = jsonb_set(data, '{changes,email}', '"changed"')"#,
        ),
        (USERNAME_PII, "data = data - 'username'"),
        (
            IMPORT_AUDIT_PII,
            "data = jsonb_set(data, '{users_created}',
                (SELECT jsonb_agg(e - 'username') FROM jsonb_array_elements(data -> 'users_created') e))",
        ),
        (LOGIN_TARGET_PII, "target_id = 'unknown'"),
        (
            AVATAR_PII,
            r#"data = jsonb_set(data, '{changes,avatar_url}', '"changed"')"#,
        ),
    ] {
        total += update_in_batches(conn, "audit_log", predicate, assignment).await?;
    }
    Ok(total)
}

/// Assignee changes in the issue history keep the person's id only: the name
/// is looked up when the history is read. Returns how many rows changed.
pub async fn redact_history_entries(conn: &mut PgConnection) -> sqlx::Result<u64> {
    let only_id = |column: &str| {
        format!(
            "{column} = CASE WHEN jsonb_typeof({column}) = 'object' AND {column} ? 'username'
                             THEN jsonb_build_object('id', {column} -> 'id') ELSE {column} END"
        )
    };
    update_in_batches(
        conn,
        "issue_history",
        HISTORY_PII,
        &format!("{}, {}", only_id("old_value"), only_id("new_value")),
    )
    .await
}

/// `UPDATE <table> SET <assignment> WHERE id IN (the first REDACT_BATCH rows
/// matching <predicate>)`, repeated until none match. `table` and the SQL
/// fragments are constants of this module, never input.
async fn update_in_batches(
    conn: &mut PgConnection,
    table: &str,
    predicate: &str,
    assignment: &str,
) -> sqlx::Result<u64> {
    let sql = format!(
        "UPDATE {table} SET {assignment}
          WHERE id IN (SELECT id FROM {table} WHERE {predicate} ORDER BY id LIMIT {REDACT_BATCH})"
    );
    let mut total = 0;
    loop {
        let n = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .execute(&mut *conn)
            .await?
            .rows_affected();
        total += n;
        if n == 0 {
            return Ok(total);
        }
    }
}

/// An audit payload with its personal values sealed in place (see
/// [`audit::seal_fields`]): an address and user agent under their own names, a
/// display name that was recorded as the new value as `display_name_to`.
/// `None` when there is nothing to seal.
fn sealed_payload(key: &SecretKey, data: &Value) -> Option<Value> {
    let mut data = data.clone();
    let object = data.as_object_mut()?;
    let mut fields: Vec<(&str, Option<String>)> = Vec::new();
    for field in ["ip", "user_agent"] {
        if let Some(Value::String(plain)) = object.remove(field) {
            fields.push((field, Some(plain)));
        }
    }
    if let Some(Value::String(name)) = object
        .get_mut("changes")
        .and_then(Value::as_object_mut)
        .and_then(|c| c.get_mut("display_name"))
        .filter(|v| v.as_str().is_some_and(|s| s != "changed"))
        .map(Value::take)
    {
        object["changes"]["display_name"] = Value::String("changed".to_owned());
        fields.push(("display_name_to", Some(name)));
    }
    let borrowed: Vec<(&str, Option<&str>)> =
        fields.iter().map(|(f, v)| (*f, v.as_deref())).collect();
    Some(audit::seal_fields(key, data, &borrowed))
}

/// Seal the address, user agent and new display name that older pods recorded
/// in the clear (the entries are kept for security review, but not readable
/// from the database). Returns how many entries were rewritten.
pub async fn seal_audit_entries(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<u64> {
    let mut total = 0;
    let mut after = 0_i64;
    loop {
        let mut tx = conn.begin().await?;
        let rows: Vec<(i64, Value)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, data FROM audit_log WHERE id > $1 AND {SEALABLE_PII}
              ORDER BY id LIMIT {BATCH} FOR UPDATE"
        )))
        .bind(after)
        .fetch_all(&mut *tx)
        .await?;
        let Some(last) = rows.last().map(|r| r.0) else {
            return Ok(total);
        };
        for (id, data) in &rows {
            if let Some(sealed) = sealed_payload(key, data) {
                sqlx::query("UPDATE audit_log SET data = $2 WHERE id = $1")
                    .bind(id)
                    .bind(sealed)
                    .execute(&mut *tx)
                    .await?;
                total += 1;
            }
        }
        tx.commit().await?;
        after = last;
    }
}

/// The partial indexes that keep the leftover passes cheap, as
/// `(name, table, predicate)`: each covers exactly the rows its pass looks for,
/// so once the rollout is over they are empty. The predicate in the query must
/// repeat the one of the index for the planner to use it.
const ROLLOUT_INDEXES: [(&str, &str, &str); 14] = [
    ("audit_log_import_users_idx", "audit_log", IMPORT_AUDIT_PII),
    ("jobs_mentions_idx", "jobs", JOB_MENTIONS_PII),
    ("jobs_import_result_idx", "jobs", JOB_RESULT_PII),
    (
        "portability_archives_unsealed_idx",
        "portability_archives",
        STAGED_PII,
    ),
    ("audit_log_unredacted_subject_idx", "audit_log", SUBJECT_PII),
    ("audit_log_unredacted_edit_idx", "audit_log", EDIT_PII),
    (
        "audit_log_unredacted_username_idx",
        "audit_log",
        USERNAME_PII,
    ),
    ("audit_log_unredacted_avatar_idx", "audit_log", AVATAR_PII),
    ("audit_log_unsealed_idx", "audit_log", SEALABLE_PII),
    ("audit_log_login_target_idx", "audit_log", LOGIN_TARGET_PII),
    ("issue_history_unredacted_idx", "issue_history", HISTORY_PII),
    ("sessions_unsealed_idx", "sessions", SESSIONS_PENDING),
    (
        "login_attempts_plaintext_idx",
        "login_attempts",
        limiter::PLAINTEXT_ROWS,
    ),
    ("users_unsealed_names_idx", "users", NAMES_PENDING),
];

/// Build the [`ROLLOUT_INDEXES`] `CONCURRENTLY` (writes are not blocked while
/// they build; a migration cannot do that, as it runs in a transaction). A
/// half-built one left by an interrupted start is dropped and built again.
pub async fn ensure_rollout_indexes(conn: &mut PgConnection) -> sqlx::Result<()> {
    // One builder at a time, and never waiting for the others: `CREATE INDEX
    // CONCURRENTLY` waits for every transaction that started before it, so
    // building while holding the lock other pods wait on (in a transaction of
    // their own) would deadlock with them. Whoever does not get this lock skips
    // the build; the pod that has it does it.
    let mine: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
        .bind(INDEX_LOCK_NAME)
        .fetch_one(&mut *conn)
        .await?;
    if !mine {
        return Ok(());
    }
    // `CREATE INDEX CONCURRENTLY` waits for every transaction that is writing to
    // the table, without bound. The index is only a convenience, so it waits a
    // few seconds at most and the start goes on without it; a cancelled build
    // leaves an invalid index that the next start drops and builds again.
    let _ = sqlx::query("SET lock_timeout = '5s'")
        .execute(&mut *conn)
        .await;
    let built = match build_indexes(&mut *conn).await {
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("55P03") => {
            tracing::warn!(
                "a table is busy: the rollout cleanup indexes were skipped and are built at a later start"
            );
            Ok(())
        }
        other => other,
    };
    let _ = sqlx::query("RESET lock_timeout").execute(&mut *conn).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(INDEX_LOCK_NAME)
        .execute(&mut *conn)
        .await;
    built
}

/// [`ensure_rollout_indexes`] under the name it had when only the audit log
/// had them.
pub use ensure_rollout_indexes as ensure_audit_indexes;

async fn build_indexes(conn: &mut PgConnection) -> sqlx::Result<()> {
    for (name, table, predicate) in ROLLOUT_INDEXES {
        let valid: Option<bool> = sqlx::query_scalar(
            "SELECT i.indisvalid FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid
              WHERE c.relname = $1",
        )
        .bind(name)
        .fetch_optional(&mut *conn)
        .await?;
        match valid {
            Some(true) => continue,
            Some(false) => {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "DROP INDEX CONCURRENTLY {name}"
                )))
                .execute(&mut *conn)
                .await?;
            }
            None => {}
        }
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE INDEX CONCURRENTLY {name} ON {table} (id) WHERE {predicate}"
        )))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Queued notification jobs of an older pod name the mentioned people.
const JOB_MENTIONS_PII: &str = "kind = 'notifications.fanout'
    AND jsonb_typeof(payload -> 'mentions') = 'array' AND jsonb_array_length(payload -> 'mentions') > 0";

/// Rewrite those names as ids (`mentioned`), the form this release queues.
/// A mention of a name nobody has (yet) is dropped.
pub async fn convert_job_mentions(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<u64> {
    let (mut total, mut after) = (0, Uuid::nil());
    loop {
        let rows: Vec<(Uuid, Value)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, payload FROM jobs WHERE id > $1 AND {JOB_MENTIONS_PII}
              ORDER BY id LIMIT {BATCH}"
        )))
        .bind(after)
        .fetch_all(&mut *conn)
        .await?;
        let Some(last) = rows.last().map(|r| r.0) else {
            return Ok(total);
        };
        for (id, mut payload) in rows {
            let names: Vec<Vec<u8>> = payload["mentions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|n| name::username_index(key, n).to_vec())
                .collect();
            let mut mentioned: Vec<Uuid> =
                sqlx::query_scalar("SELECT id FROM users WHERE username_bidx = ANY($1)")
                    .bind(&names)
                    .fetch_all(&mut *conn)
                    .await?;
            let known: Vec<Uuid> =
                serde_json::from_value(payload["mentioned"].clone()).unwrap_or_default();
            mentioned.extend(known);
            mentioned.sort_unstable();
            mentioned.dedup();
            if let Some(object) = payload.as_object_mut() {
                object.remove("mentions");
                object.insert("mentioned".to_owned(), serde_json::json!(mentioned));
            }
            sqlx::query("UPDATE jobs SET payload = $2 WHERE id = $1")
                .bind(id)
                .bind(payload)
                .execute(&mut *conn)
                .await?;
            total += 1;
        }
        after = last;
    }
}

/// An import's stored result that lists created accounts by username.
const JOB_RESULT_PII: &str =
    "kind = 'portability.import' AND jsonb_typeof(result -> 'users_created') = 'array'
    AND jsonb_typeof(result -> 'users_created' -> 0 -> 'username') = 'string'";

/// Seal the usernames in a result of the previous release (`import_id` binds them).
fn seal_result(key: &SecretKey, import_id: Uuid, result: &mut Value) {
    for (n, created) in result["users_created"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for field in ["archive_username", "username"] {
            if let Some(plain) = created[field].as_str().map(str::to_owned) {
                created[field] = crate::sealed_json::seal(
                    key,
                    crate::portability::apply::RESULT_DOMAIN,
                    import_id,
                    &format!("users_created.{n}.{field}"),
                    &plain,
                );
            }
        }
    }
}

/// Seal the usernames in the stored results of imports (`jobs.result` and
/// `portability_archives.result`) the previous release wrote in the clear.
pub async fn seal_import_results(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<u64> {
    let mut total = 0;
    let from_jobs =
        format!("SELECT id, payload ->> 'import_id', result FROM jobs WHERE {JOB_RESULT_PII}");
    let rows: Vec<(Uuid, Option<String>, Value)> = sqlx::query_as(sqlx::AssertSqlSafe(from_jobs))
        .fetch_all(&mut *conn)
        .await?;
    for (id, import_id, mut result) in rows {
        let Some(import_id) = import_id.and_then(|s| s.parse().ok()) else {
            continue;
        };
        seal_result(key, import_id, &mut result);
        sqlx::query("UPDATE jobs SET result = $2 WHERE id = $1")
            .bind(id)
            .bind(result)
            .execute(&mut *conn)
            .await?;
        total += 1;
    }
    let archives: Vec<(Uuid, Value)> = sqlx::query_as(
        "SELECT id, result FROM portability_archives
          WHERE jsonb_typeof(result -> 'users_created') = 'array'
            AND EXISTS (SELECT 1 FROM jsonb_array_elements(result -> 'users_created') e
                         WHERE jsonb_typeof(e -> 'username') = 'string')",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (id, mut result) in archives {
        seal_result(key, id, &mut result);
        sqlx::query("UPDATE portability_archives SET result = $2 WHERE id = $1")
            .bind(id)
            .bind(result)
            .execute(&mut *conn)
            .await?;
        total += 1;
    }
    Ok(total)
}

/// A staged analysis whose first user's name is not sealed (written before
/// names were sealed there). Sealed values start with a control character.
const STAGED_PII: &str = "analysis IS NOT NULL
    AND analysis -> 'users' -> 0 -> 'record' ->> 'username' NOT LIKE E'\x01sealed:%'";

/// Seal the personal members of staged analyses written without them.
pub async fn seal_staged_analyses(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<u64> {
    let rows: Vec<(Uuid, Value)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, analysis FROM portability_archives WHERE {STAGED_PII}"
    )))
    .fetch_all(&mut *conn)
    .await?;
    let total = rows.len() as u64;
    for (id, mut analysis) in rows {
        crate::portability::staged::seal_personal(&mut analysis, key, id);
        sqlx::query("UPDATE portability_archives SET analysis = $2 WHERE id = $1")
            .bind(id)
            .bind(analysis)
            .execute(&mut *conn)
            .await?;
    }
    Ok(total)
}

/// Failed-login counters an older pod keyed by what was typed (`name:<text>`)
/// or by the client address as is. The current code stores keyed digests only
/// ([`limiter::HASHED`]). The rows are converted **in place** (the same
/// digests the current code would have written), so an attacker an older pod
/// was rate-limiting stays limited while the rollout lasts; only rows of the
/// legacy `name:email:` form, a digest this code cannot compute, are deleted.
/// An older pod still running writes the old form, so this runs at every
/// start and every minute. Returns how many rows were converted or deleted.
pub async fn convert_plaintext_limiter_rows(
    conn: &mut PgConnection,
    key: &SecretKey,
) -> sqlx::Result<u64> {
    let mut total = sqlx::query("DELETE FROM login_attempts WHERE key LIKE 'name:email:%'")
        .execute(&mut *conn)
        .await?
        .rows_affected();
    let mut after = 0_i64;
    loop {
        let rows: Vec<(i64, String, Option<String>)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT id, key, ip FROM login_attempts WHERE id > $1 AND ({})
                  ORDER BY id LIMIT {BATCH}",
                limiter::PLAINTEXT_ROWS
            )))
            .bind(after)
            .fetch_all(&mut *conn)
            .await?;
        let Some(last) = rows.last().map(|r| r.0) else {
            return Ok(total);
        };
        for (id, row_key, ip) in rows {
            let new_key = match row_key.strip_prefix("name:") {
                Some(typed) if !row_key.starts_with("name:h1:") => limiter::name_key(key, typed),
                _ => row_key,
            };
            let new_ip = ip.map(|ip| {
                if ip.starts_with(limiter::HASHED) {
                    ip
                } else {
                    limiter::ip_digest(key, &ip)
                }
            });
            sqlx::query("UPDATE login_attempts SET key = $2, ip = $3 WHERE id = $1")
                .bind(id)
                .bind(new_key)
                .bind(new_ip)
                .execute(&mut *conn)
                .await?;
            total += 1;
        }
        after = last;
    }
}

/// Archives staged before chunks were sealed (or by an older pod still
/// running during a rolling deploy) hold their addresses in the clear. They
/// are temporary (exports and uploads live 24 hours), so they are treated as
/// expired and deleted rather than converted: a sealed chunk starts with the
/// version byte 1, anything else is a plain chunk. Users re-export or
/// re-upload. Returns how many archives were removed.
pub async fn purge_unsealed_archives<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<u64> {
    let removed = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM portability_archives WHERE id IN ({})",
        crate::portability::store::UNSEALED_ARCHIVE_IDS
    )))
    .execute(db)
    .await?
    .rows_affected();
    if removed > 0 {
        tracing::warn!(
            archives = removed,
            "deleted staged import/export archives that were not encrypted; they must be exported or uploaded again"
        );
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pending_predicate_names_the_placeholder_it_means() {
        assert!(NAMES_PENDING.contains(&format!("'{}'", name::PLACEHOLDER_DISPLAY_NAME)));
    }

    #[test]
    fn audit_payloads_are_sealed_in_place_and_nothing_else_changes() {
        let key = SecretKey::from_bytes([1; 32]);
        let data = serde_json::json!({
            "ip": "203.0.113.7", "user_agent": "curl/8", "reason": "x",
            "changes": { "display_name": "Ada L.", "is_admin": true },
        });
        let sealed = sealed_payload(&key, &data).unwrap();
        let text = sealed.to_string();
        assert!(!text.contains("203.0.113.7") && !text.contains("curl") && !text.contains("Ada"));
        assert_eq!(sealed["reason"], "x");
        assert_eq!(sealed["changes"]["display_name"], "changed");
        assert_eq!(sealed["changes"]["is_admin"], true);
        let mut opened = sealed;
        audit::open_fields(&key, &mut opened);
        assert_eq!(opened["ip"], "203.0.113.7");
        assert_eq!(opened["user_agent"], "curl/8");
        assert_eq!(opened["display_name_to"], "Ada L.");
    }
}
