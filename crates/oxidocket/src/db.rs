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

/// Everything a pod does to the schema and data before serving: apply the SQL
/// migrations, then the Rust data steps that SQL cannot do (encrypting email
/// addresses: the key lives in the application). Safe to run concurrently from
/// several pods; the data steps hold their own advisory lock.
pub async fn prepare(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<()> {
    migrate(db).await.context("running migrations")?;
    crate::users::backfill::run(db, key)
        .await
        .context("encrypting stored email addresses")?;
    Ok(())
}

/// Upper bound for health and metrics database probes, so a stuck pool
/// reports "down" promptly instead of hanging the probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
