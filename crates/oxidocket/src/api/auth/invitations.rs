// SPDX-License-Identifier: MPL-2.0

//! Accepting an invitation (`crate::invitations`): look it up, then create the
//! account. Both take the token in the body, never in the URL, which servers
//! and proxies log.
//!
//! Every invitation that cannot be used (unknown, expired, revoked, accepted,
//! sent again since, or for an address that has an account by now) gets the
//! same 404.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use axum_extra::extract::CookieJar;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ClientInfo, LoginResponse, SelfMade, limiter, password_sign_on_disabled, register,
    require_csrf, welcome,
};
use crate::{
    api::body::JsonBody,
    auth::password::{self, By},
    error::{ApiError, ApiResult, Problem},
    invitations,
    sso::local_login_enabled,
    state::AppState,
    users::NewUser,
};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InvitationToken {
    /// The part of the emailed link after `#`.
    pub token: String,
}

/// What the page that accepts an invitation needs.
#[derive(Debug, Serialize, ToSchema)]
pub struct OpenInvitation {
    /// The address that was invited; the account gets it.
    pub email: String,
    pub expires_at: DateTime<Utc>,
    /// The minimum password length, for live feedback in forms.
    pub password_min_length: usize,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AcceptInvitation {
    /// The part of the emailed link after `#`.
    pub token: String,
    pub username: String,
    pub password: String,
    /// Defaults to the username.
    pub display_name: Option<String>,
}

/// The one answer for an invitation that cannot be used.
fn unusable() -> ApiError {
    ApiError::not_found("valid invitation")
}

/// Refuse what could only end in an account nobody can sign on to.
async fn require_password_sign_on(state: &AppState) -> ApiResult<()> {
    if local_login_enabled(&state.db, &state.config).await? {
        Ok(())
    } else {
        Err(password_sign_on_disabled())
    }
}

/// Count an attempt with `token`; 429 past the limits.
async fn admit(state: &AppState, client: &ClientInfo, token: &str) -> ApiResult<limiter::Attempt> {
    let key = &state.config.secret_key;
    limiter::admit(
        &state.db,
        key,
        &state.config.login_limits,
        limiter::Kind::Invitation,
        &limiter::name_key(key, token),
        client.ip.as_deref(),
    )
    .await?
    .ok_or(ApiError::RateLimited)
}

/// Look up an invitation by the token of its link. Public.
///
/// Requires `X-Requested-With: oxidocket`. Failed lookups are rate limited.
#[utoipa::path(
    post, path = "/auth/invitations/lookup", tag = "auth", operation_id = "lookUpInvitation",
    security(()),
    request_body = InvitationToken,
    responses(
        (status = 200, body = OpenInvitation),
        (status = 403, body = Problem, description = "Missing CSRF header, or password sign-on is disabled"),
        (status = 404, body = Problem, description = "The invitation cannot be used (or never existed)"),
        (status = 422, body = Problem),
        (status = 429, body = Problem, description = "Too many failed attempts"),
    )
)]
async fn look_up(
    State(state): State<AppState>,
    client: ClientInfo,
    headers: HeaderMap,
    JsonBody(req): JsonBody<InvitationToken>,
) -> ApiResult<Json<OpenInvitation>> {
    require_csrf(&headers)?;
    require_password_sign_on(&state).await?;
    let key = &state.config.secret_key;
    let Some(found) = invitations::find_usable(&state.db, key, &req.token, false).await? else {
        admit(&state, &client, &req.token).await?;
        return Err(unusable());
    };
    Ok(Json(OpenInvitation {
        email: found.email,
        expires_at: found.expires_at,
        password_min_length: password::MIN_LENGTH,
    }))
}

/// Accept an invitation: create the account and sign on. Works while
/// self-registration is off. An invitation can be used once.
///
/// Requires `X-Requested-With: oxidocket`. Failed attempts are rate limited.
#[utoipa::path(
    post, path = "/auth/invitations/accept", tag = "auth", operation_id = "acceptInvitation",
    security(()),
    request_body = AcceptInvitation,
    responses(
        (status = 201, body = LoginResponse, description = "Account created and signed on"),
        (status = 403, body = Problem, description = "Missing CSRF header, or password sign-on is disabled"),
        (status = 404, body = Problem, description = "The invitation cannot be used (or never existed)"),
        (status = 422, body = Problem, description = "Validation failed"),
        (status = 429, body = Problem, description = "Too many failed attempts"),
    )
)]
async fn accept(
    State(state): State<AppState>,
    client: ClientInfo,
    headers: HeaderMap,
    jar: CookieJar,
    JsonBody(req): JsonBody<AcceptInvitation>,
) -> ApiResult<(StatusCode, CookieJar, Json<LoginResponse>)> {
    require_csrf(&headers)?;
    require_password_sign_on(&state).await?;
    let username = req.username.trim().to_owned();
    NewUser::validate(
        &username,
        None,
        req.display_name.as_deref(),
        Some(&req.password),
    )?;
    let attempt = admit(&state, &client, &req.token).await?;
    let key = &state.config.secret_key;
    // Before the costly hash, and again under the lock.
    if invitations::find_usable(&state.db, key, &req.token, false)
        .await?
        .is_none()
    {
        return Err(unusable());
    }
    let hashed = password::hash(By::Anyone, req.password).await;
    let password_hash = attempt.counted(&state.db, hashed).await?;
    let mut tx = state.db.begin().await?;
    let invitation = invitations::find_usable(&mut *tx, key, &req.token, true)
        .await?
        .ok_or_else(unusable)?;
    let new = SelfMade {
        username,
        email: Some(invitation.email),
        display_name: req.display_name,
        password_hash,
    };
    let data = json!({ "invitation_id": invitation.id });
    let user_id = register(&mut tx, &state, &client, new, data)
        .await
        .map_err(|e| match e {
            // Someone took the address a moment ago.
            ApiError::Validation(errors) if errors.contains_key("email") => unusable(),
            other => other,
        })?;
    sqlx::query("UPDATE invitations SET accepted_at = now(), accepted_user_id = $2 WHERE id = $1")
        .bind(invitation.id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let welcomed = welcome(&state, tx, jar, &client, user_id, "invitation").await?;
    attempt.succeeded(&state.db).await?;
    Ok(welcomed)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(look_up))
        .routes(routes!(accept))
}
