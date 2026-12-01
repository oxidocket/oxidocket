//! Compact user references embedded in other resources (assignee, lead, ...).
//!
//! Minimal definition owned by the work team until the identity team's
//! `UserRef` lands; the shapes are identical (see CONTRACTS: `UserRef`).

use serde::{Deserialize, Serialize};
use sqlx::PgExecutor;
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct UserRef {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
}

impl UserRef {
    /// Assemble from the nullable columns of a `LEFT JOIN users`.
    pub fn from_columns(
        id: Option<Uuid>,
        username: Option<String>,
        display_name: Option<String>,
        avatar_url: Option<String>,
    ) -> Option<Self> {
        Some(Self {
            id: id?,
            username: username?,
            display_name: display_name?,
            avatar_url,
        })
    }

    /// An active user by id.
    pub async fn find_active<'e>(db: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<Option<Self>> {
        sqlx::query_as(
            "SELECT id, username, display_name, avatar_url FROM users WHERE id = $1 AND is_active",
        )
        .bind(id)
        .fetch_optional(db)
        .await
    }
}
