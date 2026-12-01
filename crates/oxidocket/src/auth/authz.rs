//! Authorization: what the caller may do in a project.
//!
//! Roles are ordered `Viewer < Member < Admin`. System administrators act as
//! project admins everywhere. `internal` projects grant `Viewer` to every
//! signed-in user. Missing access to a private project is reported as 404 so
//! project existence is not leaked.

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::AuthUser;
use crate::error::{ApiError, ApiResult};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum ProjectRole {
    Viewer,
    Member,
    Admin,
}

/// The caller's effective role in a project, or `None` if they cannot see it.
pub async fn project_role(
    db: &PgPool,
    user: &AuthUser,
    project_id: Uuid,
) -> ApiResult<Option<ProjectRole>> {
    let row: Option<(String, Option<ProjectRole>)> = sqlx::query_as(
        "SELECT p.visibility, m.role
           FROM projects p
      LEFT JOIN project_members m ON m.project_id = p.id AND m.user_id = $2
          WHERE p.id = $1",
    )
    .bind(project_id)
    .bind(user.id)
    .fetch_optional(db)
    .await?;
    let Some((visibility, member_role)) = row else {
        return Ok(None);
    };
    if user.is_admin {
        return Ok(Some(ProjectRole::Admin));
    }
    Ok(member_role.or((visibility == "internal").then_some(ProjectRole::Viewer)))
}

/// Require at least `min` in the project; returns the effective role.
pub async fn require_project_role(
    db: &PgPool,
    user: &AuthUser,
    project_id: Uuid,
    min: ProjectRole,
) -> ApiResult<ProjectRole> {
    match project_role(db, user, project_id).await? {
        None => Err(ApiError::not_found("project")),
        Some(role) if role >= min => Ok(role),
        Some(_) => Err(ApiError::forbidden(format!(
            "this action requires the {min:?} role in the project"
        ))),
    }
}

/// IDs of every project the caller can see.
pub async fn visible_project_ids(db: &PgPool, user: &AuthUser) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT p.id FROM projects p
          WHERE $2 OR p.visibility = 'internal'
             OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id = p.id AND m.user_id = $1)",
    )
    .bind(user.id)
    .bind(user.is_admin)
    .fetch_all(db)
    .await?)
}
