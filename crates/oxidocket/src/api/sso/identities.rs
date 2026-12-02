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
    sso::{self, ProviderKind, guards, provision::external_id},
    state::AppState,
    users::external,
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
    external_id_ct: Option<Vec<u8>>,
    #[sqlx(skip)]
    external_id: Option<String>,
    is_admin: bool,
    is_active: bool,
}

async fn user_row(state: &AppState, user_id: Uuid) -> ApiResult<Row> {
    let mut row: Row = sqlx::query_as(
        "SELECT auth_source, external_id_ct, is_admin, is_active FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| ApiError::not_found("user"))?;
    if let Some(ct) = row.external_id_ct.take() {
        row.external_id = Some(open_external(&state.config.secret_key, user_id, &ct)?);
    }
    Ok(row)
}

fn open_external(key: &crate::crypto::SecretKey, user_id: Uuid, ct: &[u8]) -> ApiResult<String> {
    external::open(key, user_id, ct)
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("user {user_id}: stored external id: {e}")))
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
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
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
/// user's sessions and API tokens are revoked. You cannot link your own
/// account (422), nor the last administrator who can sign in (409).
#[utoipa::path(
    post, path = "/admin/users/{id}/identities", tag = TAG, operation_id = "linkUserIdentity",
    params(("id" = Uuid, Path, description = "User id")),
    request_body = LinkIdentity,
    responses(
        (status = 201, body = LinkedIdentity), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem), (status = 422, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn link_identity(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(user_id): Path<Uuid>,
    Json(body): Json<LinkIdentity>,
) -> ApiResult<(StatusCode, Json<LinkedIdentity>)> {
    if user_id == admin.id {
        // A typo here would clear the caller's own password and sessions.
        return Err(ApiError::invalid(
            "id",
            "you cannot link your own account; ask another administrator to link your account",
        ));
    }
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
    let sealed = external::seal(&state.config.secret_key, user_id, &ext);
    let mut tx = state.db.begin().await?;
    // Linking clears the password, and the new identity is unproven: the
    // target no longer counts as an administrator who can sign in.
    let remaining = guards::admins_who_can_sign_in(
        &mut tx,
        guards::Assume {
            without_user: Some(user_id),
            ..guards::Assume::default()
        },
    )
    .await?;
    if row.is_admin && row.is_active && remaining.is_empty() {
        return Err(ApiError::conflict(
            "linking would leave no administrator who can sign in (this clears the account's \
             password); make sure another administrator can sign in first",
        ));
    }
    let updated = sqlx::query(
        "UPDATE users SET auth_source = $2, external_id = NULL, external_id_ct = $3,
                external_id_bidx = $4, external_provider_id = $5,
                password_hash = NULL, sso_proven_at = NULL, updated_at = now()
          WHERE id = $1 AND auth_source = 'local'",
    )
    .bind(user_id)
    .bind(provider.kind.as_str())
    .bind(&sealed.stored.ct)
    .bind(&sealed.stored.bidx)
    .bind(provider.id)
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
    // Same helpers as deactivation, so open event streams are told too.
    let sessions_revoked = crate::auth::session::destroy_all_for_user(&mut *tx, user_id).await?;
    let tokens_revoked = crate::users::revoke_all_tokens(&mut *tx, user_id).await?;
    crate::users::announce_revocation(&mut tx, &state.events, user_id, "token.revoked").await?;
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
                "subject": sso::audit_subject(&state.config.secret_key, subject),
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

/// Unlink a user's external identity from a provider. The account remains;
/// `sign_in_method` says whether it can still sign in (`none`: reset its
/// password with `POST /users/{id}/reset-password`). Refused (409) when it
/// would leave no administrator who can sign in.
#[utoipa::path(
    delete, path = "/admin/users/{id}/identities/{provider_id}", tag = TAG, operation_id = "unlinkUserIdentity",
    params(("id" = Uuid, Path, description = "User id"), ("provider_id" = Uuid, Path, description = "Provider id")),
    responses(
        (status = 200, body = Unlinked), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn unlink_identity(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((user_id, provider_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Unlinked>> {
    let row = user_row(&state, user_id).await?;
    let mut tx = state.db.begin().await?;
    let remaining = guards::admins_who_can_sign_in(
        &mut tx,
        guards::Assume {
            without_user: Some(user_id),
            ..guards::Assume::default()
        },
    )
    .await?;
    // Lock the row, check it is linked to this provider, and read the subject
    // (sealed in the database) before clearing the link.
    let current: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT external_id_ct FROM users
      WHERE id = $1 AND auth_source <> 'local' AND external_provider_id = $2 FOR UPDATE",
    )
    .bind(user_id)
    .bind(provider_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    let subject: Option<String> = match current {
        Some(ct) => {
            let full = open_external(&state.config.secret_key, user_id, &ct)?;
            sqlx::query(
                "UPDATE users SET auth_source = 'local', external_id = NULL, external_id_ct = NULL,
                    external_id_bidx = NULL, external_provider_id = NULL,
                    sso_proven_at = NULL, updated_at = now()
              WHERE id = $1",
            )
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
            external::subject_of(&full).map(str::to_owned)
        }
        None => None,
    };
    let Some(subject) = subject else {
        return Err(ApiError::not_found("linked identity"));
    };
    let method = guards::sign_in_method(&mut tx, user_id).await?;
    if method == "none" && row.is_admin && row.is_active && remaining.is_empty() {
        return Err(ApiError::conflict(
            "unlinking would leave no administrator who can sign in; reset this account's \
             password or make sure another administrator can sign in first",
        ));
    }
    audit::record(
        &mut *tx,
        Entry {
            actor_id: Some(admin.id),
            action: "user.sso_unlinked",
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: json!({
                "provider_id": provider_id,
                "subject": sso::audit_subject(&state.config.secret_key, &subject),
                "sign_in_method": method,
            }),
        },
    )
    .await?;
    tx.commit().await?;
    let message = if method == "none" {
        "The account is unlinked and has no way to sign in. Reset its password \
         (POST /users/{id}/reset-password) or link another identity."
    } else {
        "The account is unlinked and can sign in with its password."
    };
    Ok(Json(Unlinked {
        sign_in_method: method.to_owned(),
        message: message.to_owned(),
    }))
}

/// Result of unlinking an identity.
#[derive(Debug, Serialize, ToSchema)]
pub struct Unlinked {
    /// How the account can sign in now: `password` or `none`.
    pub sign_in_method: String,
    pub message: String,
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_identities, link_identity))
        .routes(routes!(unlink_identity))
}
