// SPDX-License-Identifier: MPL-2.0

//! Local authentication: login, logout and optional self-registration, plus
//! the pieces every login flow shares (SSO included): [`ClientInfo`],
//! [`require_csrf`], the Postgres-backed [`limiter`] and [`finish_login`].
//!
//! Login hardening:
//! * Unknown user, wrong password, inactive and password-less (SSO) accounts
//!   all get the same 401 body, after the same Argon2 work (a dummy hash is
//!   verified when there is no real one) so neither the response nor its
//!   timing reveals whether an account exists.
//! * Attempts are rate limited per account (username and email share a
//!   bucket) and client IP in Postgres, so limits hold across every pod; see
//!   [`limiter`] for why an anonymous attacker cannot lock a user out.
//! * Login and signup require the `X-Requested-With: oxidocket` header, which
//!   blocks login CSRF (a cross-site form cannot set it).

use std::net::SocketAddr;

use axum::{
    Json,
    extract::{ConnectInfo, FromRequestParts, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, Postgres, Transaction};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    admin::settings::{EffectiveSignup, signup_policy},
    api::body::JsonBody,
    audit,
    auth::{CSRF_HEADER, CSRF_VALUE, SESSION_COOKIE, password, session},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    users::{self, MAX_EMAIL, MAX_PASSWORD, NewUser, User, email},
};

const MAX_USER_AGENT: usize = 512;
const INVALID_CREDENTIALS: &str = "invalid username or password";

/// Who is on the other end: client IP (honouring `X-Forwarded-For` only for
/// the configured number of trusted proxy hops) and user agent.
#[derive(Debug, Clone, Default)]
pub struct ClientInfo {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

impl ClientInfo {
    /// `data` with the address and user agent sealed into it (they identify a
    /// person; see [`audit::seal_fields`]) for an audit entry.
    #[must_use]
    pub fn sealed_into(
        &self,
        key: &crate::crypto::SecretKey,
        data: serde_json::Value,
    ) -> serde_json::Value {
        audit::seal_fields(
            key,
            data,
            &[
                ("ip", self.ip.as_deref()),
                ("user_agent", self.user_agent.as_deref()),
            ],
        )
    }

    fn from_parts(parts: &Parts, trusted_hops: usize) -> Self {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip().to_string());
        let forwarded = (trusted_hops > 0)
            .then(|| {
                let hops: Vec<&str> = parts
                    .headers
                    .get_all("x-forwarded-for")
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .flat_map(|v| v.split(','))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                // Each trusted proxy appends the address it saw, so the client
                // is `trusted_hops` entries from the right; anything further
                // left is client-controlled and ignored.
                hops.len()
                    .checked_sub(trusted_hops)
                    .and_then(|i| hops.get(i))
                    .and_then(|s| s.parse::<std::net::IpAddr>().ok())
                    .map(|ip| ip.to_string())
            })
            .flatten();
        let user_agent = parts
            .headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|ua| ua.chars().take(MAX_USER_AGENT).collect());
        Self {
            ip: forwarded.or(peer),
            user_agent,
        }
    }
}

impl FromRequestParts<AppState> for ClientInfo {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Ok(Self::from_parts(parts, state.config.trusted_proxy_hops)))
    }
}

/// Enforce the anti-CSRF header on endpoints that do not go through the
/// `AuthUser` extractor (which enforces it for cookie-authenticated calls).
pub fn require_csrf(headers: &HeaderMap) -> ApiResult<()> {
    if headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok()) == Some(CSRF_VALUE) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "missing X-Requested-With: oxidocket header (CSRF protection)",
        ))
    }
}

pub mod invitations;
pub mod limiter;

#[derive(Debug, Serialize, ToSchema)]
pub struct LoginResponse {
    pub user: User,
}

/// Start a browser session for an authenticated user and audit the login.
/// Every SSO flow (LDAP, OIDC, SAML) and signup ends here; a local password
/// sign-on uses [`finish_login_checked`]. Any existing session cookie on the
/// request is revoked first (session rotation).
pub async fn finish_login(
    state: &AppState,
    jar: CookieJar,
    client: &ClientInfo,
    user_id: Uuid,
    method: &str,
    provider_id: Option<Uuid>,
) -> ApiResult<(CookieJar, LoginResponse)> {
    start_session(state, jar, client, user_id, method, provider_id, None)
        .await?
        .ok_or(ApiError::Unauthenticated)
}

/// [`finish_login`] for a local password sign-on that verified
/// `verified_hash`. The session is created in one transaction with a
/// row lock on the user that re-checks the hash is still current and the
/// account active, so a sign-on with an old password that was already in
/// flight when an administrator reset it (or deactivated the account) gets
/// no session: `Ok(None)`, to be answered with the usual 401. The session
/// carries the one-shot proof marker of that hash (see `POST /me/password`).
pub async fn finish_login_checked(
    state: &AppState,
    jar: CookieJar,
    client: &ClientInfo,
    user_id: Uuid,
    verified_hash: &str,
) -> ApiResult<Option<(CookieJar, LoginResponse)>> {
    start_session(
        state,
        jar,
        client,
        user_id,
        "local",
        None,
        Some(verified_hash),
    )
    .await
}

async fn start_session(
    state: &AppState,
    jar: CookieJar,
    client: &ClientInfo,
    user_id: Uuid,
    method: &str,
    provider_id: Option<Uuid>,
    verified_hash: Option<&str>,
) -> ApiResult<Option<(CookieJar, LoginResponse)>> {
    let ttl = crate::admin::settings::session_ttl(state).await?;
    let mut tx = state.db.begin().await?;
    if let Some(hash) = verified_hash {
        // Resets, password changes and deactivation update this row, so the
        // lock serialises them with this sign-in. NO KEY UPDATE, not SHARE:
        // the sign-in itself updates the row (`last_login_at`), and two
        // sign-ins each holding SHARE and then upgrading would deadlock.
        let still: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM users WHERE id = $1 AND password_hash = $2 AND is_active FOR NO KEY UPDATE",
        )
        .bind(user_id)
        .bind(hash)
        .fetch_optional(&mut *tx)
        .await?;
        if still.is_none() {
            return Ok(None);
        }
    }
    if let Some(old) = jar.get(SESSION_COOKIE) {
        session::destroy(&mut *tx, old.value()).await?;
    }
    let cookie = session::create_in(
        &mut tx,
        &state.config,
        ttl,
        user_id,
        session::NewSession {
            user_agent: client.user_agent.as_deref(),
            ip: client.ip.as_deref(),
            // SSO sign-ins (they name a provider) did not use the local
            // password, so a pending password change does not hold them up.
            via_sso: provider_id.is_some(),
            proves_password: verified_hash.map(session::password_proof),
        },
    )
    .await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user_id),
            action: "auth.login",
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: client.sealed_into(
                &state.config.secret_key,
                json!({ "method": method, "provider_id": provider_id }),
            ),
        },
    )
    .await?;
    tx.commit().await?;
    let mut user = users::get(&state.db, &state.config.secret_key, user_id).await?;
    if provider_id.is_some() {
        user.must_change_password = Some(false);
    }
    Ok(Some((jar.add(cookie), LoginResponse { user })))
}

/// The refusal while an administrator has turned password sign-on off.
fn password_sign_on_disabled() -> ApiError {
    ApiError::forbidden("username and password sign-on is disabled; use single sign-on")
}

/// The one response for every failed credential check.
pub fn invalid_credentials() -> Response {
    let body = Problem {
        kind: "invalid_credentials".into(),
        title: "Unauthorized".into(),
        status: StatusCode::UNAUTHORIZED.as_u16(),
        detail: Some(INVALID_CREDENTIALS.into()),
        errors: None,
    };
    (
        StatusCode::UNAUTHORIZED,
        [(header::CONTENT_TYPE, "application/problem+json")],
        Json(body),
    )
        .into_response()
}

/// A real Argon2id hash (production parameters) of a random secret that was
/// discarded. Verified when an account has no usable hash so that every
/// failure path costs the same, from the very first request. A unit test
/// keeps its parameters in step with `password::hash`.
const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$wGflNGRrUeSGrAgpTipZJg$r49sOomkTf9JAD5wA/ZNg6DIOPJc7f58M5yZ/5GuLqY";

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    /// Username or email address.
    pub username: String,
    pub password: String,
}

#[derive(sqlx::FromRow)]
struct Credentials {
    id: Uuid,
    password_hash: Option<String>,
    is_active: bool,
}

/// Sign on with a username (or email) and password. Sets the session cookie.
///
/// Requires `X-Requested-With: oxidocket`. Wrong usernames and wrong
/// passwords get the same 401. Repeated failures are slowed down and then
/// refused with 429.
#[utoipa::path(
    post, path = "/auth/login", tag = "auth", operation_id = "login",
    security(()),
    request_body = LoginRequest,
    responses(
        (status = 200, body = LoginResponse, description = "Signed on; `oxidocket_session` cookie set"),
        (status = 401, body = Problem, description = "Invalid username or password"),
        (status = 403, body = Problem, description = "Missing CSRF header, or local sign-on is disabled"),
        (status = 429, body = Problem, description = "Too many failed attempts"),
    )
)]
async fn login(
    State(state): State<AppState>,
    client: ClientInfo,
    headers: HeaderMap,
    jar: CookieJar,
    JsonBody(req): JsonBody<LoginRequest>,
) -> ApiResult<Response> {
    require_csrf(&headers)?;
    // An administrator may turn local accounts off in favour of SSO
    // (`OXIDOCKET_FORCE_LOCAL_LOGIN=1` always re-enables them).
    if !crate::sso::local_login_enabled(&state.db, &state.config).await? {
        return Err(password_sign_on_disabled());
    }
    // An email signs in under any spelling (case, domain in Unicode or ASCII
    // form): `email::normalize` is the one folding used everywhere.
    let identifier = email::normalize(&req.username);
    if identifier.is_empty()
        || identifier.len() > MAX_EMAIL
        || req.password.len() > MAX_PASSWORD
        || users::has_nul(&identifier)
        || users::has_nul(&req.password)
    {
        return Ok(invalid_credentials());
    }

    // Usernames cannot contain '@', so the identifier's shape picks the
    // column. Emails are found through their blind index.
    let found: Option<Credentials> = if identifier.contains('@') {
        sqlx::query_as("SELECT id, password_hash, is_active FROM users WHERE email_bidx = $1")
            .bind(email::blind_index(&state.config.secret_key, &identifier).as_slice())
            .fetch_optional(&state.db)
            .await?
    } else {
        sqlx::query_as("SELECT id, password_hash, is_active FROM users WHERE username_bidx = $1")
            .bind(users::name::username_index(&state.config.secret_key, &identifier).as_slice())
            .fetch_optional(&state.db)
            .await?
    };
    // Username and email of one account share a bucket.
    let key = found.as_ref().map_or_else(
        || limiter::name_key(&state.config.secret_key, &identifier),
        |c| limiter::account_key(c.id),
    );
    let Some(attempt) = limiter::admit(
        &state.db,
        &state.config.secret_key,
        &state.config.login_limits,
        limiter::Kind::Login,
        &key,
        client.ip.as_deref(),
    )
    .await?
    else {
        tracing::warn!("login rate limit hit");
        return Ok(limiter::too_many_attempts(&state.config.login_limits));
    };

    let usable = found
        .as_ref()
        .filter(|c| c.is_active)
        .and_then(|c| c.password_hash.clone());
    let stored = usable.clone().unwrap_or_else(|| DUMMY_HASH.to_owned());
    let verified = password::verify(attempt.by(), req.password, stored).await;
    let verified = attempt.counted(&state.db, verified).await? && usable.is_some();

    let Some(user) = found.as_ref().filter(|_| verified) else {
        let reason = match &found {
            None => "unknown_user",
            Some(c) if !c.is_active => "inactive",
            Some(c) if c.password_hash.is_none() => "no_local_password",
            Some(_) => "wrong_password",
        };
        audit::record(
            &state.db,
            audit::Entry {
                actor_id: None,
                action: "auth.login_failed",
                target_type: "user",
                target_id: found.map_or_else(|| "unknown".to_owned(), |c| c.id.to_string()),
                project_id: None,
                data: client.sealed_into(&state.config.secret_key, json!({ "reason": reason })),
            },
        )
        .await?;
        return Ok(invalid_credentials());
    };
    let user_id = user.id;
    attempt.succeeded(&state.db).await?;
    // `usable` is the hash just verified; if it was replaced (admin reset) or
    // the account deactivated meanwhile, no session: the same uniform 401.
    let verified_hash = usable.as_deref().unwrap_or_default();
    let Some((jar, body)) =
        finish_login_checked(&state, jar, &client, user_id, verified_hash).await?
    else {
        tracing::info!(%user_id, "password changed during sign-in; no session");
        return Ok(invalid_credentials());
    };
    Ok((jar, Json(body)).into_response())
}

/// Sign out: revoke the current browser session and clear its cookie.
/// Idempotent; requires `X-Requested-With: oxidocket`.
#[utoipa::path(
    post, path = "/auth/logout", tag = "auth", operation_id = "logout",
    responses(
        (status = 204, description = "Signed out; cookie cleared"),
        (status = 403, body = Problem, description = "Missing CSRF header"),
    )
)]
async fn logout(
    State(state): State<AppState>,
    client: ClientInfo,
    headers: HeaderMap,
    jar: CookieJar,
) -> ApiResult<(CookieJar, StatusCode)> {
    require_csrf(&headers)?;
    if let Some(cookie) = jar.get(SESSION_COOKIE) {
        if let Some(user_id) = session::lookup_user_id(&state.db, cookie.value()).await? {
            audit::record(
                &state.db,
                audit::Entry {
                    actor_id: Some(user_id),
                    action: "auth.logout",
                    target_type: "user",
                    target_id: user_id.to_string(),
                    project_id: None,
                    data: client.sealed_into(&state.config.secret_key, json!({})),
                },
            )
            .await?;
        }
        session::destroy(&state.db, cookie.value()).await?;
    }
    let removal = session::cookie(&state.config, String::new(), None);
    Ok((jar.add(removal), StatusCode::NO_CONTENT))
}

/// The sign-up policy plus what a sign-up form needs to explain it.
#[derive(Debug, Serialize, ToSchema)]
pub struct SignupSettings {
    #[serde(flatten)]
    pub policy: EffectiveSignup,
    /// The minimum password length, for live feedback in forms.
    pub password_min_length: usize,
}

/// Whether self-registration is enabled, and its rules. Public. The policy
/// comes from the instance settings, else `OXIDOCKET_ALLOW_SIGNUP`.
#[utoipa::path(
    get, path = "/auth/signup", tag = "auth", operation_id = "getSignupSettings",
    security(()),
    responses((status = 200, body = SignupSettings))
)]
async fn signup_settings(State(state): State<AppState>) -> ApiResult<Json<SignupSettings>> {
    Ok(Json(SignupSettings {
        policy: signup_policy(&state).await?,
        password_min_length: password::MIN_LENGTH,
    }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SetupStatus {
    /// `true` until the first account exists. Create it with
    /// `oxidocket create-admin` or `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD`.
    pub setup_required: bool,
}

/// Whether the instance still needs its first account. Public; says nothing
/// else about the accounts.
#[utoipa::path(
    get, path = "/auth/setup", tag = "auth", operation_id = "getSetupStatus",
    security(()),
    responses((status = 200, body = SetupStatus))
)]
async fn setup_status(State(state): State<AppState>) -> ApiResult<Json<SetupStatus>> {
    Ok(Json(SetupStatus {
        setup_required: crate::bootstrap::setup_required(&state.db).await?,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SignupRequest {
    pub username: String,
    pub password: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
}

/// Create an account and sign on. Only when `OXIDOCKET_ALLOW_SIGNUP` is on.
///
/// Requires `X-Requested-With: oxidocket`. Rate limited per client IP.
#[utoipa::path(
    post, path = "/auth/signup", tag = "auth", operation_id = "signup",
    security(()),
    request_body = SignupRequest,
    responses(
        (status = 201, body = LoginResponse, description = "Account created and signed on"),
        (status = 403, body = Problem, description = "Signup disabled or missing CSRF header"),
        (status = 422, body = Problem, description = "Validation failed"),
        (status = 429, body = Problem, description = "Too many signups from this address"),
    )
)]
async fn signup(
    State(state): State<AppState>,
    client: ClientInfo,
    headers: HeaderMap,
    jar: CookieJar,
    JsonBody(req): JsonBody<SignupRequest>,
) -> ApiResult<(StatusCode, CookieJar, Json<LoginResponse>)> {
    let policy = signup_policy(&state).await?;
    if !policy.enabled {
        return Err(ApiError::forbidden("self-registration is disabled"));
    }
    require_csrf(&headers)?;
    let username = req.username.trim().to_owned();
    let email = users::normalize_email(req.email);
    policy.check(email.as_deref())?;
    NewUser::validate(
        &username,
        email.as_deref(),
        req.display_name.as_deref(),
        Some(&req.password),
    )?;
    let Some(attempt) = limiter::admit(
        &state.db,
        &state.config.secret_key,
        &state.config.login_limits,
        limiter::Kind::Signup,
        &limiter::name_key(&state.config.secret_key, &username),
        client.ip.as_deref(),
    )
    .await?
    else {
        return Err(ApiError::RateLimited);
    };
    let hashed = password::hash(attempt.by(), req.password).await;
    let password_hash = attempt.counted(&state.db, hashed).await?;
    let mut tx = state.db.begin().await?;
    let new = SelfMade {
        username,
        email,
        display_name: req.display_name,
        password_hash,
    };
    let user_id = register(&mut tx, &state, &client, new, json!({})).await?;
    welcome(&state, tx, jar, &client, user_id, "signup").await
}

/// An account its owner creates: never an administrator.
struct SelfMade {
    username: String,
    email: Option<String>,
    display_name: Option<String>,
    password_hash: String,
}

/// Create the (validated) account of someone who registers, announce it and
/// audit it as `user.signup` with `data`. Finish with [`welcome`].
async fn register(
    tx: &mut PgConnection,
    state: &AppState,
    client: &ClientInfo,
    new: SelfMade,
    data: serde_json::Value,
) -> ApiResult<Uuid> {
    let key = &state.config.secret_key;
    let user = NewUser {
        username: new.username,
        email: new.email,
        display_name: new.display_name,
        password_hash: new.password_hash,
        is_admin: false,
        must_change_password: false,
    }
    .insert(&mut *tx, key)
    .await?;
    users::directory::announce_users(&mut *tx, &[user.id]).await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "user.signup",
            target_type: "user",
            target_id: user.id.to_string(),
            project_id: None,
            data: client.sealed_into(key, data),
        },
    )
    .await?;
    Ok(user.id)
}

/// Commit what [`register`] did and sign the new user on.
async fn welcome(
    state: &AppState,
    tx: Transaction<'_, Postgres>,
    jar: CookieJar,
    client: &ClientInfo,
    user_id: Uuid,
    method: &str,
) -> ApiResult<(StatusCode, CookieJar, Json<LoginResponse>)> {
    tx.commit().await?;
    state.directory.changed_users(&[user_id]);
    let (jar, body) = finish_login(state, jar, client, user_id, method, None).await?;
    Ok((StatusCode::CREATED, jar, Json(body)))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(login))
        .routes(routes!(logout))
        .routes(routes!(signup_settings, signup))
        .routes(routes!(setup_status))
        .merge(invitations::router())
}

#[cfg(test)]
mod tests {
    use argon2::password_hash::phc::PasswordHash;

    use super::*;
    use crate::auth::password::By;

    /// The dummy hash must cost exactly what a real one does.
    #[tokio::test]
    async fn dummy_hash_matches_production_parameters() {
        let real = password::hash(By::SERVER, "anything at all".into());
        let real = real.await.unwrap();
        let real = PasswordHash::new(&real).unwrap();
        let dummy = PasswordHash::new(DUMMY_HASH).unwrap();
        assert_eq!(dummy.algorithm, real.algorithm);
        assert_eq!(dummy.version, real.version);
        assert_eq!(dummy.params, real.params);
        let empty = password::verify(By::SERVER, String::new(), DUMMY_HASH.into());
        assert!(!empty.await.unwrap());
    }
}
