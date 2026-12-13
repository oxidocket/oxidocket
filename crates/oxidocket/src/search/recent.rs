// SPDX-License-Identifier: MPL-2.0

//! Recently viewed issues, per user, kept on the server so they follow you
//! between devices. Recording needs view access (else 404, like every issue
//! endpoint); reading filters by current access, so an issue in a project
//! you lost access to disappears from the list at once.

use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    crypto::SecretKey,
    error::ApiResult,
    work::issues::{self as work_issues, Issue},
};

/// How many recent issues are kept per user.
pub const KEEP: i64 = 20;

/// Record that `user` viewed `issue` (already authorized), keeping the latest [`KEEP`].
pub async fn record(db: &PgPool, user: Uuid, issue: Uuid) -> ApiResult<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO recent_issues (user_id, issue_id) VALUES ($1, $2)
         ON CONFLICT (user_id, issue_id) DO UPDATE SET viewed_at = now()",
    )
    .bind(user)
    .bind(issue)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM recent_issues WHERE user_id = $1 AND issue_id NOT IN (
           SELECT issue_id FROM recent_issues WHERE user_id = $1
            ORDER BY viewed_at DESC, issue_id LIMIT $2)",
    )
    .bind(user)
    .bind(KEEP)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The issues `user` viewed recently and can still see, most recent first.
pub async fn list(db: &PgPool, key: &SecretKey, user: Uuid, limit: i64) -> ApiResult<Vec<Issue>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.issue_id FROM recent_issues r JOIN issues i ON i.id = r.issue_id
          WHERE r.user_id = $1 AND project_role_of($1, i.project_id) IS NOT NULL
          ORDER BY r.viewed_at DESC, r.issue_id LIMIT $2",
    )
    .bind(user)
    .bind(limit)
    .fetch_all(db)
    .await?;
    work_issues::get_many(&mut *db.acquire().await?, key, &ids).await
}
