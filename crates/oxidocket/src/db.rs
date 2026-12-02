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
/// migrations, then the Rust data steps that SQL cannot do (encrypting personal
/// data: the key lives in the application). Safe to run concurrently from
/// several pods; the data steps hold their own advisory lock.
pub async fn prepare(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<()> {
    migrate(db).await.context("running migrations")?;
    verify_key(db, key).await?;
    crate::users::backfill::run(db, key)
        .await
        .context("encrypting stored personal data")?;
    Ok(())
}

/// [`prepare`] for a pod that is about to serve: the same, but the passes over
/// long histories (audit log, issue history, jobs) are left to the
/// housekeeping, whose first pass runs at start, so readiness does not wait
/// for them.
pub async fn prepare_to_serve(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<()> {
    migrate(db).await.context("running migrations")?;
    verify_key(db, key).await?;
    crate::users::backfill::run_essential(db, key)
        .await
        .context("encrypting stored personal data")?;
    Ok(())
}

/// Refuse to go on with a key that is not the one this database was first
/// used with. The first start records a check value (a MAC of nothing under a
/// key derived for the purpose, table `instance_key_check`); later starts
/// compare. A database that already holds sealed data but no check value (it
/// predates the check) is probed by opening one of its values first, so a
/// wrong key is never recorded as the right one.
pub async fn verify_key(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<()> {
    const CONTEXT: &str = "oxidocket.key-check.v1";
    let mismatch = || {
        anyhow::anyhow!(
            "OXIDOCKET_SECRET_KEY is not the key this database was first used with: it holds \
             data encrypted under a different key, which this key cannot read, and starting \
             would store new data under a second key. Set the original key (it must be backed \
             up with the database). Nothing was changed"
        )
    };
    let expected = key.mac(CONTEXT, b"").to_vec();
    let recorded: Option<Vec<u8>> = sqlx::query_scalar("SELECT value FROM instance_key_check")
        .fetch_optional(db)
        .await
        .context("reading the key check (are the migrations applied?)")?;
    if let Some(recorded) = recorded {
        return if recorded == expected {
            Ok(())
        } else {
            Err(mismatch())
        };
    }
    // Not recorded yet: make sure existing sealed data opens before trusting
    // this key as the one (plain archives from before the encryption are not
    // sealed data and are never sampled).
    if !sealed_data_opens(db, key).await? {
        return Err(mismatch());
    }
    sqlx::query("INSERT INTO instance_key_check (value) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(&expected)
        .execute(db)
        .await?;
    // Two pods starting together: the one that lost the race compares.
    let stored: Vec<u8> = sqlx::query_scalar("SELECT value FROM instance_key_check")
        .fetch_one(db)
        .await?;
    if stored == expected {
        Ok(())
    } else {
        Err(mismatch())
    }
}

/// Whether one value from every store of sealed data (SSO provider secrets,
/// email addresses, SSO identities, names, session addresses and user agents,
/// staged archives and their analyses) opens with `key`. Stores that hold nothing sealed yet count as fine.
async fn sealed_data_opens(db: &PgPool, key: &crate::crypto::SecretKey) -> anyhow::Result<bool> {
    use crate::{
        auth::session,
        portability::{staged, store},
        sso::Provider,
        users::{email, external, name},
    };
    let provider: Option<(uuid::Uuid, Vec<u8>)> =
        sqlx::query_as("SELECT id, secrets FROM auth_providers WHERE secrets IS NOT NULL LIMIT 1")
            .fetch_optional(db)
            .await?;
    if let Some((id, ct)) = provider
        && key.open(&Provider::secrets_aad(id), &ct).is_err()
    {
        return Ok(false);
    }
    let address: Option<(uuid::Uuid, Vec<u8>)> =
        sqlx::query_as("SELECT id, email_ct FROM users WHERE email_ct IS NOT NULL LIMIT 1")
            .fetch_optional(db)
            .await?;
    if let Some((id, ct)) = address
        && email::open(key, id, &ct).is_err()
    {
        return Ok(false);
    }
    let identity: Option<(uuid::Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT id, external_id_ct FROM users WHERE external_id_ct IS NOT NULL LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    if let Some((id, ct)) = identity
        && external::open(key, id, &ct).is_err()
    {
        return Ok(false);
    }
    // Names, and a session's address and user agent: each sealed column is
    // probed on its own (a database may hold some of them only).
    for (sql, column) in [
        (
            "SELECT id, username_ct FROM users WHERE username_ct IS NOT NULL LIMIT 1",
            &name::USERNAME.column(),
        ),
        (
            "SELECT id, display_name_ct FROM users WHERE display_name_ct IS NOT NULL LIMIT 1",
            &name::DISPLAY_NAME,
        ),
        (
            "SELECT id, avatar_url_ct FROM users WHERE avatar_url_ct IS NOT NULL LIMIT 1",
            &name::AVATAR_URL,
        ),
        (
            "SELECT id, ip_ct FROM sessions WHERE ip_ct IS NOT NULL LIMIT 1",
            &session::IP,
        ),
        (
            "SELECT id, user_agent_ct FROM sessions WHERE user_agent_ct IS NOT NULL LIMIT 1",
            &session::USER_AGENT,
        ),
    ] {
        let row: Option<(uuid::Uuid, Vec<u8>)> = sqlx::query_as(sql).fetch_optional(db).await?;
        if let Some((id, ct)) = row
            && column.open(key, id, &ct).is_err()
        {
            return Ok(false);
        }
    }
    // The first chunk of an archive that is sealed all the way through (never
    // a plain one that happens to have a chunk starting with byte 1).
    let chunk: Option<(uuid::Uuid, i32, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT archive_id, seq, data FROM portability_chunks
          WHERE seq = 0 AND archive_id NOT IN ({}) LIMIT 1",
        store::UNSEALED_ARCHIVE_IDS
    )))
    .fetch_optional(db)
    .await?;
    if let Some((id, seq, ct)) = chunk
        && store::open_chunk(key, id, seq, &ct).is_err()
    {
        return Ok(false);
    }
    let analyses: Vec<(uuid::Uuid, serde_json::Value)> = sqlx::query_as(
        "SELECT id, analysis FROM portability_archives
          WHERE analysis IS NOT NULL ORDER BY created_at DESC LIMIT 5",
    )
    .fetch_all(db)
    .await?;
    for (id, mut analysis) in analyses {
        if staged::open_personal(&mut analysis, key, id).is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Upper bound for health and metrics database probes, so a stuck pool
/// reports "down" promptly instead of hanging the probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
