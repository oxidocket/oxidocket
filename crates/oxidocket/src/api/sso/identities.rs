//! Administrators link and unlink a user's external (SSO) identity: the
//! manual path behind "ask an administrator to link it" when a first SSO
//! login collides with an existing account's e-mail address.
//!
//! The users table holds one external identity per account
//! (`auth_source`, `external_id = "<provider id>:<subject>"`).

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    audit::{self, Entry},
    auth::AdminUser,
    error::{ApiError, ApiResult, Problem},
    sso::{self, ProviderKind, provision::external_id},
    state::AppState,
};

const TAG: &str = "auth-providers";
const MAX_SUBJECT: usize = 512;

/// An external identity linked to a user.
#[derive(Debug, Serialize, ToSchema)]
pub struct LinkedIdentity {
    pub provider_id: Uuid,
    /// `null` if the provider has since been deleted.
    pub provider_name: Option<String>,
    pub kind: ProviderKind,
    /// The subject at the provider (LDAP entryUUID/objectGUID, OIDC `sub`,
    /// SAML `NameID`).
    pub subject: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkIdentity {
    pub provider_id: Uuid,
    pub subject: String,
}

#[derive(sqlx::FromRow)]
struct Row {
    auth_source: String,
    external_id: Option<String>,
}

async fn user_row(state: &AppState, user_id: Uuid) -> ApiResult<Row> {
    sqlx::query_as("SELECT auth_source, external_id FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))
}

async fn linked(state: &AppState, row: &Row) -> ApiResult<Vec<LinkedIdentity>> {
    let Some((provider, subject)) = row
        .external_id
        .as_deref()
        .filter(|_| row.auth_source != "local")
        .and_then(|e| e.split_once(':'))
    else {
        return Ok(Vec::new());
    };
    let Ok(provider_id) = provider.parse::<Uuid>() else {
        return Ok(Vec::new());
    };
    let p = sso::get_provider(&state.db, provider_id).await?;
    let kind = match row.auth_source.as_str() {
        "ldap" => ProviderKind::Ldap,
        "oidc" => ProviderKind::Oidc,
        _ => ProviderKind::Saml,
    };
    Ok(vec![LinkedIdentity {
        provider_id,
        provider_name: p.map(|p| p.name),
        kind,
        subject: subject.to_owned(),
    }])
}

/// List the external identities linked to a user.
#[utoipa::path(
    get, path = "/admin/users/{id}/identities", tag = TAG, operation_id = "listUserIdentities",
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, body = [LinkedIdentity]), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 404, body = Problem)
    )
)]
async fn list_identities(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(user_id): Path<Uuid>,
) -> ApiResult<Json<Vec<LinkedIdentity>>> {
    let row = user_row(&state, user_id).await?;
    Ok(Json(linked(&state, &row).await?))
}

/// Link an external identity to a user, so they can sign in with that
/// provider. A user has at most one external identity. Linking makes the
/// provider the only way in: the local password is removed and all of the
/// user's sessions and API tokens are revoked.
#[utoipa::path(
    post, path = "/admin/users/{id}/identities", tag = TAG, operation_id = "linkUserIdentity",
    params(("id" = Uuid, Path, description = "User id")),
    request_body = LinkIdentity,
    responses(
        (status = 201, body = LinkedIdentity), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem), (status = 422, body = Problem)
    )
)]
async fn link_identity(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(user_id): Path<Uuid>,
    Json(body): Json<LinkIdentity>,
) -> ApiResult<(StatusCode, Json<LinkedIdentity>)> {
    let subject = body.subject.trim();
    if subject.is_empty() || subject.len() > MAX_SUBJECT {
        return Err(ApiError::invalid("subject", "must be 1 to 512 characters"));
    }
    let provider = sso::get_provider(&state.db, body.provider_id)
        .await?
        .ok_or_else(|| ApiError::invalid("provider_id", "no such identity provider"))?;
    let row = user_row(&state, user_id).await?;
    if row.auth_source != "local" {
        return Err(ApiError::conflict(
            "this user is already linked to an external identity; unlink it first",
        ));
    }
    let ext = external_id(provider.id, subject);
    let mut tx = state.db.begin().await?;
    let updated = sqlx::query(
        "UPDATE users SET auth_source = $2, external_id = $3, password_hash = NULL,
                updated_at = now()
          WHERE id = $1 AND auth_source = 'local'",
    )
    .bind(user_id)
    .bind(provider.kind.as_str())
    .bind(&ext)
    .execute(&mut *tx)
    .await
    .map_err(|e| match ApiError::from(e) {
        ApiError::Conflict(_) => {
            ApiError::conflict("another user is already linked to this identity")
        }
        other => other,
    })?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::conflict(
            "the user changed concurrently; try again",
        ));
    }
    // From now on the identity provider is the only way in: revoke whatever
    // credentials the local account had (a squatter's password, sessions or
    // tokens must not survive the link).
    let sessions_revoked = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let tokens_revoked = sqlx::query(
        "UPDATE api_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    audit::record(
        &mut *tx,
        Entry {
            actor_id: Some(admin.id),
            action: "user.sso_linked",
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: json!({
                "provider_id": provider.id,
                "provider": provider.name,
                "subject": subject,
                "by": "admin",
                "password_cleared": true,
                "sessions_revoked": sessions_revoked,
                "tokens_revoked": tokens_revoked,
            }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(LinkedIdentity {
            provider_id: provider.id,
            provider_name: Some(provider.name),
            kind: provider.kind,
            subject: subject.to_owned(),
        }),
    ))
}

/// Unlink a user's external identity from a provider. The account remains
/// but has no password: reset it (`POST /users/{id}/reset-password`) to let
/// the user sign in locally.
#[utoipa::path(
    delete, path = "/admin/users/{id}/identities/{provider_id}", tag = TAG, operation_id = "unlinkUserIdentity",
    params(("id" = Uuid, Path, description = "User id"), ("provider_id" = Uuid, Path, description = "Provider id")),
    responses(
        (status = 204), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 404, body = Problem)
    )
)]
async fn unlink_identity(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((user_id, provider_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let subject: Option<String> = sqlx::query_scalar(
        "UPDATE users u SET auth_source = 'local', external_id = NULL, updated_at = now()
           FROM (SELECT id, external_id FROM users WHERE id = $1 FOR UPDATE) old
          WHERE u.id = old.id AND u.auth_source <> 'local'
            AND starts_with(old.external_id, $2 || ':')
      RETURNING substr(old.external_id, length($2) + 2)",
    )
    .bind(user_id)
    .bind(provider_id.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(subject) = subject else {
        return Err(ApiError::not_found("linked identity"));
    };
    audit::record(
        &mut *tx,
        Entry {
            actor_id: Some(admin.id),
            action: "user.sso_unlinked",
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: json!({ "provider_id": provider_id, "subject": subject }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_identities, link_identity))
        .routes(routes!(unlink_identity))
}
