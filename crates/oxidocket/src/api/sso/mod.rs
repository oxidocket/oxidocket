//! Single sign-on HTTP API.
//!
//! * `admin`: `/admin/auth-providers` CRUD + connectivity test, and
//!   `/admin/auth-settings` (local login switch). Administrators only.
//! * `login`: the public login flows (`/auth/providers`, LDAP, OIDC, SAML).
//!
//! The protocol work lives in [`crate::sso`].

mod admin;
mod identities;
mod login;
mod throttle;

use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(admin::router())
        .merge(identities::router())
        .merge(login::router())
}

/// A user, as returned by login endpoints (contract `User` shape).
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub email: Option<String>,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub is_admin: bool,
    pub is_active: bool,
    /// `local`, `ldap`, `oidc` or `saml`.
    pub auth_source: String,
    pub created_at: DateTime<Utc>,
    pub last_login_at: Option<DateTime<Utc>>,
}

/// Response of a successful login.
#[derive(Debug, Serialize, ToSchema)]
pub struct LoginResponse {
    pub user: User,
}

impl User {
    pub async fn load(db: &sqlx::PgPool, id: Uuid) -> sqlx::Result<Self> {
        sqlx::query_as(
            "SELECT id, username, email, display_name, avatar_url, is_admin, is_active,
                    auth_source, created_at, last_login_at
               FROM users WHERE id = $1",
        )
        .bind(id)
        .fetch_one(db)
        .await
    }
}
