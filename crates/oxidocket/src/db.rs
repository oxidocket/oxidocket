// SPDX-License-Identifier: MPL-2.0

use std::time::Duration;

use anyhow::Context;
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::config::Config;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn connect(config: &Config) -> sqlx::Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(config.db_max_connections)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&config.database_url)
        .await
}

/// How long the transaction waits for each lock from now on (`lock_timeout`, such
/// as `500ms`; `0` is without a limit). After that a statement fails, which becomes
/// [`ApiError::Overloaded`](crate::error::ApiError::Overloaded).
pub async fn wait_for_locks(tx: &mut sqlx::PgConnection, limit: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(limit)
        .execute(tx)
        .await?;
    Ok(())
}

/// `work`, in which each wait for a lock ends after `wait`. Later ones may take as
/// long as before.
pub async fn waiting_at_most<T, E: From<sqlx::Error>>(
    tx: &mut sqlx::PgConnection,
    wait: Duration,
    work: impl AsyncFnOnce(&mut sqlx::PgConnection) -> Result<T, E>,
) -> Result<T, E> {
    let before: String = sqlx::query_scalar("SELECT current_setting('lock_timeout')")
        .fetch_one(&mut *tx)
        .await?;
    wait_for_locks(tx, &format!("{}ms", wait.as_millis())).await?;
    let done = work(&mut *tx).await?;
    wait_for_locks(tx, &before).await?;
    Ok(done)
}

/// Apply pending migrations. Safe to run concurrently from several pods:
/// sqlx serializes with an advisory lock.
///
/// Versions applied by a *newer* release are tolerated, so rolling back one
/// release does not crash-loop. That is safe because migrations follow
/// expand/contract (each release's schema works with the previous code).
/// `MIGRATOR` itself stays strict for tests.
pub async fn migrate(db: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    migrator.run(db).await
}

/// Everything a pod does to the schema before serving: apply the SQL
/// migrations and check the key. Safe to run concurrently from several pods.
pub async fn prepare(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<()> {
    migrate(db).await.context("running migrations")?;
    verify_key(db, key).await
}

/// Refuse to go on with a key that is not the one this database was first
/// used with. The first start records a check value (a MAC of nothing under a
/// key derived for the purpose, table `instance_key_check`); later starts
/// compare, so a wrong key is never used to store a second generation of data.
pub async fn verify_key(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<()> {
    const CONTEXT: &str = "oxidocket.key-check.v1";
    let expected = key.mac(CONTEXT, b"").to_vec();
    sqlx::query("INSERT INTO instance_key_check (value) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(&expected)
        .execute(db)
        .await
        .context("recording the key check (are the migrations applied?)")?;
    // Two pods starting together: whoever lost the race compares.
    let stored: Vec<u8> = sqlx::query_scalar("SELECT value FROM instance_key_check")
        .fetch_one(db)
        .await?;
    if stored == expected {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "OXIDOCKET_SECRET_KEY is not the key this database was first used with: it holds \
             data encrypted under a different key, which this key cannot read, and starting \
             would store new data under a second key. Set the original key (it must be backed \
             up with the database). Nothing was changed"
        ))
    }
}

/// Upper bound for health and metrics database probes, so a stuck pool
/// reports "down" promptly instead of hanging the probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
