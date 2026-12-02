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

use std::collections::HashMap;

use anyhow::{Context, bail};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{email, external};
use crate::crypto::SecretKey;

/// Rows encrypted per transaction.
pub const BATCH: i64 = 500;

const CHECK: &str = "users_email_plaintext_cleared";
const EXTERNAL_CHECK: &str = "users_external_id_plaintext_cleared";
const LOCK_NAME: &str = "oxidocket:users.email.backfill";

/// Encrypt every plaintext address and apply the contract step. Returns how
/// many rows were encrypted. Safe to run concurrently from several pods.
pub async fn run(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    // A transaction-scoped advisory lock (as in `coord::lock`): other pods wait
    // here, then find nothing left to do, and the lock goes with the
    // transaction if this future is dropped or the process dies.
    let mut lock = db.begin().await.context("acquiring a connection")?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(LOCK_NAME)
        .execute(&mut *lock)
        .await
        .context("taking the email backfill lock")?;
    let result = run_locked(db, key).await;
    lock.commit().await?;
    result
}

async fn run_locked(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    purge_unsealed_archives(db).await?;
    let emails = contract(db, CHECK, "email", "users_email_key", || {
        encrypt_all(db, key)
    })
    .await?;
    let externals = contract(
        db,
        EXTERNAL_CHECK,
        "external_id",
        "users_external_key",
        || encrypt_all_external(db, key),
    )
    .await?;
    if emails + externals > 0 {
        tracing::info!(emails, externals, "encrypted stored personal data");
    }
    Ok(emails)
}

/// One column's expand/contract data step: encrypt every plaintext value,
/// add `CHECK (<column> IS NULL)` as NOT VALID (older pods fail loudly instead
/// of writing plaintext), encrypt stragglers written before it took effect,
/// validate, and drop the old unique index. Returns rows encrypted.
async fn contract<F, Fut>(
    db: &PgPool,
    constraint: &str,
    column: &str,
    old_index: &str,
    mut encrypt: F,
) -> anyhow::Result<u64>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<u64>>,
{
    let mut total = encrypt().await?;
    if !constraint_exists(db, constraint).await? {
        // Identifiers are constants of this module, never input.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE users ADD CONSTRAINT {constraint} CHECK ({column} IS NULL) NOT VALID"
        )))
        .execute(db)
        .await
        .with_context(|| format!("adding the plaintext {column} guard"))?;
        total += encrypt().await?;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE users VALIDATE CONSTRAINT {constraint}"
    )))
    .execute(db)
    .await
    .with_context(|| format!("validating the plaintext {column} guard"))?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP INDEX IF EXISTS {old_index}"
    )))
    .execute(db)
    .await?;
    Ok(total)
}

async fn constraint_exists(db: &PgPool, name: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = $1 AND conrelid = 'users'::regclass)")
        .bind(name)
        .fetch_one(db)
        .await
}

/// Encrypt `users.external_id` rows (`<provider id>:<subject>`).
async fn encrypt_all_external(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    let mut total = 0;
    loop {
        let mut tx = db.begin().await?;
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, external_id FROM users WHERE external_id IS NOT NULL ORDER BY id LIMIT $1 FOR UPDATE",
        )
        .bind(BATCH)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(total);
        }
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
        total += u64::try_from(rows.len()).unwrap_or(u64::MAX);
    }
}

async fn encrypt_all(db: &PgPool, key: &SecretKey) -> anyhow::Result<u64> {
    let mut total = 0;
    loop {
        let n = encrypt_batch(db, key, BATCH).await?;
        if n == 0 {
            return Ok(total);
        }
        total += n;
    }
}

/// Encrypt up to `limit` plaintext rows in one transaction; returns how many
/// it handled (0 when none are left). Public so tests can interrupt a run.
pub async fn encrypt_batch(db: &PgPool, key: &SecretKey, limit: i64) -> anyhow::Result<u64> {
    let mut tx = db.begin().await?;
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
            return Err(explain_unique(tx, e, *id, &stored.bidx, db).await);
        }
    }
    tx.commit().await?;
    Ok(u64::try_from(rows.len()).unwrap_or(u64::MAX))
}

/// A unique violation on the blind index means another account already holds
/// the same address (in an earlier batch, or entered through the new code):
/// say which, without printing the address.
async fn explain_unique(
    tx: Transaction<'_, Postgres>,
    err: sqlx::Error,
    id: Uuid,
    bidx: &[u8],
    db: &PgPool,
) -> anyhow::Error {
    let is_collision =
        matches!(&err, sqlx::Error::Database(d) if d.constraint() == Some("users_email_bidx_key"));
    drop(tx); // roll back this batch
    if !is_collision {
        return err.into();
    }
    let other: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE email_bidx = $1 AND id <> $2")
            .bind(bidx)
            .bind(id)
            .fetch_optional(db)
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
pub async fn pending(db: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM users WHERE email IS NOT NULL")
        .fetch_one(db)
        .await
}

/// Archives staged before chunks were sealed (or by an older pod still
/// running during a rolling deploy) hold their addresses in the clear. They
/// are temporary (exports and uploads live 24 hours), so they are treated as
/// expired and deleted rather than converted: a sealed chunk starts with the
/// version byte 1, anything else is a plain chunk. Users re-export or
/// re-upload. Returns how many archives were removed.
pub async fn purge_unsealed_archives(db: &PgPool) -> sqlx::Result<u64> {
    let removed = sqlx::query(
        "DELETE FROM portability_archives WHERE id IN (
             SELECT archive_id FROM portability_chunks
              WHERE substring(data FROM 1 FOR 1) <> '\\x01'::bytea)",
    )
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
