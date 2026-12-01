//! Append-only audit trail. Record inside the same transaction as the change.

use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

pub struct Entry<'a> {
    pub actor_id: Option<Uuid>,
    /// Dotted verb, e.g. `project.create`, `user.deactivate`, `auth.login_failed`.
    pub action: &'a str,
    pub target_type: &'a str,
    pub target_id: String,
    pub project_id: Option<Uuid>,
    pub data: Value,
}

pub async fn record<'e>(db: impl PgExecutor<'e>, e: Entry<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO audit_log (actor_id, action, target_type, target_id, project_id, data)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(e.actor_id)
    .bind(e.action)
    .bind(e.target_type)
    .bind(e.target_id)
    .bind(e.project_id)
    .bind(e.data)
    .execute(db)
    .await?;
    Ok(())
}
