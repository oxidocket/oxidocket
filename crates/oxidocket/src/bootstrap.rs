//! First-run setup and periodic housekeeping.

use std::time::Duration;

use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    audit, auth::password, coord::lock, crypto::SecretKey, error::ApiError, users::NewUser,
};

/// Create the initial `admin` user if the instance has no users yet.
pub async fn ensure_admin(
    db: &PgPool,
    key: &SecretKey,
    password_plain: &str,
) -> Result<Option<Uuid>, ApiError> {
    let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(db)
        .await?;
    if any {
        return Ok(None);
    }
    let hash = password::hash(password_plain.to_owned()).await?;
    let created = NewUser {
        username: "admin".to_owned(),
        email: None,
        display_name: Some("Administrator".to_owned()),
        password_hash: hash,
        is_admin: true,
        must_change_password: false,
    }
    .insert(db, key)
    .await;
    match created {
        Ok(user) => {
            tracing::info!("created bootstrap administrator");
            Ok(Some(user.id))
        }
        // Another pod got there first (the username is taken).
        Err(ApiError::Validation(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// True until the instance has its first account.
pub async fn setup_required(db: &PgPool) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM users)")
            .fetch_one(db)
            .await?,
    )
}

/// Log how to create the first administrator when there is none, so a first
/// boot without `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` is not a silent dead end.
pub async fn warn_if_setup_required(db: &PgPool) -> Result<(), ApiError> {
    if setup_required(db).await? {
        tracing::warn!(
            "no user accounts exist yet, so nobody can sign in. Create the first \
             administrator with `oxidocket create-admin <username>` (the password is \
             read from OXIDOCKET_ADMIN_PASSWORD or standard input), or set \
             OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD and restart"
        );
    }
    Ok(())
}

/// Create a local administrator (the `oxidocket create-admin` command). Works
/// at any time, so it also recovers an instance whose administrators are all
/// locked out. The name and password must pass the usual validation.
pub async fn create_admin(
    db: &PgPool,
    key: &SecretKey,
    username: &str,
    password_plain: &str,
) -> Result<Uuid, ApiError> {
    let username = username.trim();
    NewUser::validate(username, None, None, Some(password_plain))?;
    let password_hash = password::hash(password_plain.to_owned()).await?;
    let mut tx = db.begin().await?;
    let user = NewUser {
        username: username.to_owned(),
        email: None,
        display_name: None,
        password_hash,
        is_admin: true,
        must_change_password: false,
    }
    .insert(&mut *tx, key)
    .await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: None,
            action: "user.create",
            target_type: "user",
            target_id: user.id.to_string(),
            project_id: None,
            data: serde_json::json!({ "is_admin": true, "via": "cli" }),
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user_id = %user.id, "created administrator");
    Ok(user.id)
}

/// What an older pod leaves behind during a rolling deploy: plaintext it wrote
/// is sealed or purged (see [`crate::users::backfill::purge_rollout_leftovers`]).
pub async fn housekeeping_once(db: &PgPool, key: &SecretKey) -> anyhow::Result<()> {
    // One pod at a time for the whole pass: a session-level advisory lock on a
    // connection of its own, which closing releases whatever happens. Another
    // pod already running it means there is nothing to do.
    let mut conn = db.acquire().await?.detach();
    let mine: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
        .bind(HOUSEKEEPING_LOCK)
        .fetch_one(&mut conn)
        .await?;
    if !mine {
        let _ = sqlx::Connection::close(conn).await;
        return Ok(());
    }
    // The indexes that keep the passes cheap: retried here (with their own
    // short lock timeout) when a start could not build them.
    if let Err(e) = crate::users::backfill::ensure_rollout_indexes(&mut conn).await {
        tracing::warn!(error = %e, "could not build the rollout cleanup indexes");
    }
    let result = crate::users::backfill::purge_rollout_leftovers(&mut conn, key).await;
    let _ = sqlx::Connection::close(conn).await;
    result
}

/// The advisory lock the cleanup pass holds.
const HOUSEKEEPING_LOCK: &str = "oxidocket:housekeeping.pass";

/// How often the cluster-wide cleanup runs (one pod wins the lock). Every
/// minute: a user an older pod created during a rolling deploy cannot sign in
/// on the new pods until their names are sealed, so this is also how long that
/// takes. Each run is a few indexed queries that find nothing once the
/// rollout is over.
pub const HOUSEKEEPING_PERIOD: Duration = Duration::from_secs(60);

/// Periodic cluster-wide cleanup (one pod wins the lock).
pub fn spawn_housekeeping(db: PgPool, key: SecretKey) {
    spawn_housekeeping_every(db, key, HOUSEKEEPING_PERIOD);
}

/// [`spawn_housekeeping`] with its own period (tests use a short one).
pub fn spawn_housekeeping_every(
    db: PgPool,
    key: SecretKey,
    period: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(period);
        loop {
            tick.tick().await;
            match lock::try_singleton(&db, "housekeeping").await {
                Ok(Some(mut tx)) => {
                    let res = sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
                        .execute(&mut *tx)
                        .await;
                    if let Err(e) = res {
                        tracing::warn!(error = %e, "session cleanup failed");
                    }
                    let _ = tx.commit().await;
                    if let Err(e) = housekeeping_once(&db, &key).await {
                        tracing::warn!(error = %e, "rollout cleanup failed");
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "housekeeping lock failed"),
            }
        }
    })
}
