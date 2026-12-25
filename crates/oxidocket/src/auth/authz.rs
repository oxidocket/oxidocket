// SPDX-License-Identifier: MPL-2.0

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

impl ProjectRole {
    /// 403 unless this role is at least `min`.
    pub fn require(self, min: Self) -> ApiResult<()> {
        if self >= min {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!(
                "this action requires the {min:?} role in the project"
            )))
        }
    }
}

/// The caller's effective role in a project, or `None` if they cannot see it.
/// The rule lives in one place, the SQL function `project_role_of` (migration
/// 0301), which queries embedding visibility checks reuse too.
pub async fn project_role(
    db: &PgPool,
    user: &AuthUser,
    project_id: Uuid,
) -> ApiResult<Option<ProjectRole>> {
    Ok(sqlx::query_scalar("SELECT project_role_of($1, $2)")
        .bind(user.id)
        .bind(project_id)
        .fetch_one(db)
        .await?)
}

/// Require at least `min` in the project; returns the effective role.
pub async fn require_project_role(
    db: &PgPool,
    user: &AuthUser,
    project_id: Uuid,
    min: ProjectRole,
) -> ApiResult<ProjectRole> {
    let role = project_role(db, user, project_id)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    role.require(min)?;
    Ok(role)
}

/// IDs of every project the caller can see.
pub async fn visible_project_ids(db: &PgPool, user: &AuthUser) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT p.id FROM projects p WHERE project_role_of($1, p.id) IS NOT NULL",
    )
    .bind(user.id)
    .fetch_all(db)
    .await?)
}
