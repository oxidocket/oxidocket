//! Moving plaintext email addresses (and SSO identities, `users.external_id`)
//! into their encrypted columns: the data half of the expand/contract
//! migrations that start with `0105_encrypt_email.sql` and
//! `0106_encrypt_external_id.sql`. External ids follow the same steps as
//! emails (with no collision case: the old unique index already made them
//! unique).
//!
//! SQL cannot encrypt (the key lives in the application), so this runs in
//! Rust right after the SQL migrations ([`crate::db::prepare`]), on every pod
//! start and in `oxidocket migrate`:
//!
//! 1. Under a Postgres advisory lock (concurrent pods queue behind it), encrypt
//!    rows in batches: `email_ct` and `email_bidx` are set and the plaintext
//!    `email` is cleared, in one transaction per batch. It is idempotent and
//!    resumable: an interrupted run leaves finished batches in place and the
//!    next run continues with the rest.
//! 2. Contract: add `CHECK (email IS NULL)` as `NOT VALID` (enforced for new
//!    writes at once, so an older pod still running during a rolling deploy
//!    fails loudly instead of writing a plaintext address), encrypt any
//!    straggler written before it took effect, then `VALIDATE` and drop the
//!    old `users_email_key` index.
//!
//! Two plaintext spellings that normalise to one address (`Ada@X.com` and
//! `ada@x.com`) cannot both be indexed. That stops the run with an error
//! naming the user ids (never the address); fix one account and restart.

use std::{collections::HashMap, time::Duration};

use anyhow::{Context, bail};
use sqlx::{Connection, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::{email, external};
use crate::crypto::SecretKey;

/// Rows encrypted per transaction.
pub const BATCH: i64 = 500;

const CHECK: &str = "users_email_plaintext_cleared";
const EXTERNAL_CHECK: &str = "users_external_id_plaintext_cleared";
const LOCK_NAME: &str = "oxidocket:users.email.backfill";

/// Adding the guard needs a brief exclusive lock on `users`, and while it waits
/// every other query on the table queues behind it. So it waits only this long
/// per attempt and tries again (after a random pause) many times: the total
/// budget is about half a minute, but nobody is held up for more than a
/// fraction of a second at a time.
const GUARD_LOCK_TIMEOUT: Duration = Duration::from_millis(300);
const GUARD_ATTEMPTS: u32 = 60;

/// The two columns this module moves.
#[derive(Clone, Copy)]
enum Column {
    Email,
    ExternalId,
}

impl Column {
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

/// Encrypt every plaintext address and apply the contract step. Returns how
/// many addresses were encrypted. Safe to run concurrently from several pods.
///
/// Everything runs on one dedicated connection (so a pool of one is enough),
/// under a session-level advisory lock that other pods wait for. The
/// connection is detached from the pool: if this future is dropped the
/// connection closes, which releases the lock, and a connection holding the
/// lock is never handed to anyone else.
pub async fn run(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    let mut conn = db
        .acquire()
        .await
        .context("acquiring a connection")?
        .detach();
    sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, 0))")
        .bind(LOCK_NAME)
        .execute(&mut conn)
        .await
        .context("taking the email backfill lock")?;
    let result = run_locked(&mut conn, key).await;
    // Closing releases the lock whether or not the explicit unlock worked.
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(LOCK_NAME)
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;
    result
}

async fn run_locked(conn: &mut PgConnection, key: &SecretKey) -> anyhow::Result<u64> {
    purge_rollout_leftovers(&mut *conn).await?;
    let emails = contract(conn, key, Column::Email).await?;
    let externals = contract(conn, key, Column::ExternalId).await?;
    if emails + externals > 0 {
        tracing::info!(emails, externals, "encrypted stored personal data");
    }
    Ok(emails)
}

/// One column's expand/contract data step. When its guard is already
/// validated there is nothing to do (and no DDL is issued on a normal start).
/// Otherwise: encrypt every plaintext value, add `CHECK (<column> IS NULL)` as
/// NOT VALID (older pods fail loudly instead of writing plaintext), encrypt
/// stragglers written before it took effect, validate, and drop the old
/// unique index. Returns rows encrypted.
async fn contract(conn: &mut PgConnection, key: &SecretKey, column: Column) -> anyhow::Result<u64> {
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
    for attempt in 1..=attempts {
        let mut tx = conn.begin().await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SET LOCAL lock_timeout = '{}ms'",
            lock_timeout.as_millis()
        )))
        .execute(&mut *tx)
        .await?;
        let added = sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE users ADD CONSTRAINT {constraint} CHECK ({column} IS NULL) NOT VALID"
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
    column: Column,
) -> anyhow::Result<u64> {
    let mut total = 0;
    loop {
        let n = match column {
            Column::Email => encrypt_batch(&mut *conn, key, BATCH).await?,
            Column::ExternalId => encrypt_external_batch(&mut *conn, key, BATCH).await?,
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
            bail!(collision(other, *id));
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
        Some(other) => anyhow::anyhow!(collision(other, id)),
        None => err.into(),
    }
}

fn collision(a: Uuid, b: Uuid) -> String {
    format!(
        "cannot encrypt email addresses: users {a} and {b} have the same address once letter \
         case and internationalised domain spelling are ignored, and the address must be unique. \
         Change or clear one of them (for example `UPDATE users SET email = NULL WHERE id = '{b}'`), \
         then start OxiDocket again; the encryption resumes where it stopped"
    )
}

/// Users whose address is still stored as plaintext.
pub async fn pending<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM users WHERE email IS NOT NULL")
        .fetch_one(db)
        .await
}

/// Everything an older pod can write during a rolling deploy that the current
/// code would not: unsealed archives, plaintext limiter keys, and raw
/// subjects or addresses in audit entries. Idempotent and cheap, so it
/// runs at every start (also the ones that skip migrations, like the Helm app
/// pods) and from the hourly housekeeping.
pub async fn purge_rollout_leftovers(conn: &mut PgConnection) -> sqlx::Result<()> {
    purge_unsealed_archives(&mut *conn).await?;
    purge_plaintext_limiter_keys(&mut *conn).await?;
    redact_new_audit_entries(&mut *conn).await?;
    Ok(())
}

/// The audit log is permanent, so what old pods put in it (an address as
/// typed, an email- or DN-shaped SSO subject) is redacted the way migrations
/// 0105 and 0106 redacted older entries. A stored high-water mark
/// (`rollout_cleanup.audit_log_id`) means each run reads only entries newer
/// than the last one, and the first run reads all of them: a rollback of any
/// length misses nothing. Entries younger than five minutes wait for the next
/// run, so one written by a transaction that has not committed yet is not
/// skipped over. Returns how many entries were redacted.
pub async fn redact_new_audit_entries(conn: &mut PgConnection) -> sqlx::Result<u64> {
    let mut tx = conn.begin().await?;
    let mark: i64 = sqlx::query_scalar("SELECT audit_log_id FROM rollout_cleanup FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    let upto: Option<i64> =
        sqlx::query_scalar("SELECT max(id) FROM audit_log WHERE at < now() - interval '5 minutes'")
            .fetch_one(&mut *tx)
            .await?;
    let Some(upto) = upto.filter(|upto| *upto > mark) else {
        return Ok(0);
    };
    let subjects = sqlx::query(
        r#"UPDATE audit_log SET data = jsonb_set(data, '{subject}', '"identifying"')
            WHERE id > $1 AND id <= $2
              AND action IN ('auth.sso_refused', 'user.sso_linked', 'user.sso_unlinked')
              AND jsonb_typeof(data -> 'subject') = 'string'
              AND (data ->> 'subject' LIKE '%@%' OR data ->> 'subject' LIKE '%=%')"#,
    )
    .bind(mark)
    .bind(upto)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let edits = sqlx::query(
        r#"UPDATE audit_log SET data = jsonb_set(data, '{changes,email}', '"changed"')
            WHERE id > $1 AND id <= $2
              AND action = 'user.update'
              AND jsonb_typeof(data -> 'changes') = 'object'
              AND data -> 'changes' ? 'email'
              AND data #>> '{changes,email}' NOT IN ('changed', 'cleared')"#,
    )
    .bind(mark)
    .bind(upto)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query("UPDATE rollout_cleanup SET audit_log_id = $1")
        .bind(upto)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(subjects + edits)
}

/// Failed-login counters keyed by an address as typed (`name:<address>`). The
/// current code keys them by a digest; an older pod still running during a
/// rolling deploy writes the old form, so this runs at every start.
pub async fn purge_plaintext_limiter_keys<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<u64> {
    Ok(
        sqlx::query("DELETE FROM login_attempts WHERE key LIKE 'name:%@%'")
            .execute(db)
            .await?
            .rows_affected(),
    )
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
