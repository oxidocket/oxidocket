// SPDX-License-Identifier: MPL-2.0

//! First-run setup and periodic housekeeping.

use std::time::Duration;

use sqlx::{Connection, PgPool};
use uuid::Uuid;

use crate::{
    audit,
    auth::password::{self, By},
    coord::lock,
    crypto::SecretKey,
    error::ApiError,
    state::AppState,
    users::NewUser,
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
    let hash = password::hash(By::SERVER, password_plain.to_owned()).await?;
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
/// With a master admin API key (`master_key`) there are two more ways.
pub async fn warn_if_setup_required(db: &PgPool, master_key: bool) -> Result<(), ApiError> {
    if setup_required(db).await? {
        let or_api = if master_key {
            ", or use the master admin API key: create it with POST /api/v1/users, or invite \
             someone by email and promote them"
        } else {
            ""
        };
        tracing::warn!(
            "no user accounts exist yet, so nobody can sign on. Create the first \
             administrator with `oxidocket create-admin <username>` (the password is \
             read from OXIDOCKET_ADMIN_PASSWORD or standard input), or set \
             OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD and restart{or_api}"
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
    let password_hash = password::hash(By::SERVER, password_plain.to_owned()).await?;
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

/// How often the cluster-wide cleanup runs (one pod wins the lock).
pub const HOUSEKEEPING_PERIOD: Duration = Duration::from_secs(60);

/// Periodic cluster-wide cleanup (one pod wins the lock).
pub fn spawn_housekeeping(state: AppState) {
    spawn_housekeeping_every(state, HOUSEKEEPING_PERIOD);
}

/// [`spawn_housekeeping`] with its own period (tests use a short one).
pub fn spawn_housekeeping_every(state: AppState, period: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(period);
        loop {
            tick.tick().await;
            match lock::try_singleton(&state.db, "housekeeping").await {
                Ok(Some(mut tx)) => {
                    let res = sqlx::query(
                        "DELETE FROM sessions WHERE id IN
                            (SELECT id FROM sessions WHERE expires_at < now() ORDER BY id FOR UPDATE)",
                    )
                        .execute(&mut *tx)
                        .await;
                    if let Err(e) = res {
                        tracing::warn!(error = %e, "session cleanup failed");
                    }
                    // In its own savepoint, so a failure keeps the session cleanup.
                    let pruned = async {
                        let mut savepoint = tx.begin().await?;
                        crate::invitations::prune(&mut *savepoint).await?;
                        crate::token_warnings::prune(&mut *savepoint).await?;
                        crate::pages::trash::prune(&mut *savepoint).await?;
                        crate::spaces::prune(&mut *savepoint).await?;
                        savepoint.commit().await
                    };
                    if let Err(e) = pruned.await {
                        tracing::warn!(error = %e, "invitation and job cleanup failed");
                    }
                    if let Err(e) = crate::attachments::housekeeping(&mut tx).await {
                        tracing::warn!(error = %e, "attachment cleanup failed");
                    }
                    let warned = async {
                        let mut savepoint = tx.begin().await?;
                        crate::token_warnings::queue_due(&state, &mut savepoint).await?;
                        savepoint.commit().await?;
                        anyhow::Ok(())
                    };
                    if let Err(e) = warned.await {
                        tracing::warn!(error = %e, "queueing token expiry emails failed");
                    }
                    let purging = async {
                        let mut savepoint = tx.begin().await?;
                        crate::pages::trash::queue_due(&mut savepoint).await?;
                        savepoint.commit().await?;
                        anyhow::Ok(())
                    };
                    if let Err(e) = purging.await {
                        tracing::warn!(error = %e, "queueing the purge of deleted pages failed");
                    }
                    let _ = tx.commit().await;
                    // Not in that transaction, which would keep the space
                    // counters of the projects locked until its end.
                    if let Err(e) = crate::attachments::store::remove_abandoned(&state.db).await {
                        tracing::warn!(error = %e, "removing unfinished uploads failed");
                    }
                    if let Err(e) = crate::attachments::previews::housekeeping(&state).await {
                        tracing::warn!(error = %e, "the queue of previews could not be checked");
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "housekeeping lock failed"),
            }
        }
    })
}
