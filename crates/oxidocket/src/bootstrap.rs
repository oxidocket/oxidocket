//! First-run setup and periodic housekeeping.

use std::time::Duration;

use sqlx::PgPool;
use uuid::Uuid;

use crate::{auth::password, coord::lock, error::ApiError};

/// Create the initial `admin` user if the instance has no users yet.
pub async fn ensure_admin(db: &PgPool, password_plain: &str) -> Result<Option<Uuid>, ApiError> {
    let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(db)
        .await?;
    if any {
        return Ok(None);
    }
    let hash = password::hash(password_plain.to_owned()).await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, is_admin)
         VALUES ($1, 'admin', 'Administrator', $2, true) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(hash)
    .execute(db)
    .await?;
    tracing::info!("created bootstrap administrator 'admin'");
    Ok(Some(id))
}

/// Hourly cluster-wide cleanup (one pod wins the lock).
pub fn spawn_housekeeping(db: PgPool) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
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
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "housekeeping lock failed"),
            }
        }
    });
}
