//! Local authentication: login, logout and optional self-registration, plus
//! the pieces every login flow shares (SSO included): [`ClientInfo`],
//! [`require_csrf`], the Postgres-backed [`limiter`] and [`finish_login`].
//!
//! Login hardening:
//! * Unknown user, wrong password, inactive and password-less (SSO) accounts
//!   all get the same 401 body, after the same Argon2 work (a dummy hash is
//!   verified when there is no real one) so neither the response nor its
//!   timing reveals whether an account exists.
//! * Attempts are rate limited per identifier and per client IP in Postgres,
//!   so the limit holds across every pod.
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
use tokio::sync::OnceCell;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    audit,
    auth::{CSRF_HEADER, CSRF_VALUE, SESSION_COOKIE, password, session},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    users::{self, MAX_EMAIL, MAX_PASSWORD, NewUser, User},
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

/// Cluster-safe brute-force limiter backed by the `login_attempts` table.
///
/// Admission runs in a transaction holding advisory locks on the identifier
/// and the client IP, so concurrent attempts on any pod are serialised per
/// key: each one counts every attempt admitted before it, and a burst of
/// parallel requests cannot slip past the limit. Admitted attempts are
/// recorded as failures until [`Attempt::succeeded`]; rejected ones leave no
/// row, so the lockout ends when the oldest counted failure leaves the window
/// and a flood cannot grow the table without bound.
pub mod limiter {
    use sqlx::PgPool;

    use crate::{config::LoginLimits, error::ApiResult};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind {
        Login,
        Signup,
    }

    impl Kind {
        fn as_str(self) -> &'static str {
            match self {
                Self::Login => "login",
                Self::Signup => "signup",
            }
        }
    }

    /// Advisory-lock classes (first key of the two-int form), so identifier
    /// and IP locks never collide with each other or with other features.
    const LOCK_CLASS_KEY: i32 = 0x0D0C_0001;
    const LOCK_CLASS_IP: i32 = 0x0D0C_0002;

    /// An attempt that was admitted; resolve it with [`Attempt::succeeded`]
    /// or leave it in place as a counted failure.
    #[derive(Debug)]
    pub struct Attempt {
        pub id: i64,
        kind: Kind,
        key: String,
    }

    /// Record an attempt and check it against the limits. `Ok(None)` means
    /// the caller is over a limit and must get a 429.
    ///
    /// Logins are limited per identifier (`limits.per_user`) and per IP
    /// (`limits.per_ip`). Signups count every attempt per IP against
    /// `limits.per_user`, the stricter figure.
    pub async fn admit(
        db: &PgPool,
        limits: &LoginLimits,
        kind: Kind,
        key: &str,
        ip: Option<&str>,
    ) -> ApiResult<Option<Attempt>> {
        let window = i64::try_from(limits.window.as_secs()).unwrap_or(i64::MAX);
        let mut tx = db.begin().await?;
        // Always identifier first, then IP: a fixed order cannot deadlock.
        sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2 || ':' || $3))")
            .bind(LOCK_CLASS_KEY)
            .bind(kind.as_str())
            .bind(key)
            .execute(&mut *tx)
            .await?;
        if let Some(ip) = ip {
            sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2 || ':' || $3))")
                .bind(LOCK_CLASS_IP)
                .bind(kind.as_str())
                .bind(ip)
                .execute(&mut *tx)
                .await?;
        }
        let (by_key, by_ip): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM login_attempts
                      WHERE kind = $1 AND username = $2
                        AND at >= now() - make_interval(secs => $4)),
                    (SELECT count(*) FROM login_attempts
                      WHERE kind = $1 AND ip = $3
                        AND at >= now() - make_interval(secs => $4))",
        )
        .bind(kind.as_str())
        .bind(key)
        .bind(ip)
        .bind(window)
        .fetch_one(&mut *tx)
        .await?;
        // Counts exclude this attempt, hence `>=`.
        let over = match kind {
            Kind::Login => {
                by_key >= i64::from(limits.per_user) || by_ip >= i64::from(limits.per_ip)
            }
            Kind::Signup => by_ip >= i64::from(limits.per_user),
        };
        if over {
            return Ok(None); // dropping the transaction releases the locks
        }
        sqlx::query("DELETE FROM login_attempts WHERE at < now() - make_interval(secs => $1)")
            .bind(window)
            .execute(&mut *tx)
            .await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO login_attempts (kind, username, ip) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(kind.as_str())
        .bind(key)
        .bind(ip)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(Attempt {
            id,
            kind,
            key: key.to_owned(),
        }))
    }

    impl Attempt {
        /// A successful login clears the identifier's failure history.
        /// Signups stay counted: the per-IP signup limit counts successes too.
        pub async fn succeeded(self, db: &PgPool) -> ApiResult<()> {
            if self.kind == Kind::Login {
                sqlx::query("DELETE FROM login_attempts WHERE kind = 'login' AND username = $1")
                    .bind(&self.key)
                    .execute(db)
                    .await?;
            }
            Ok(())
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LoginResponse {
    pub user: User,
}

/// Start a browser session for an authenticated user and audit the login.
/// Every login flow (local, LDAP, OIDC, SAML) ends here. Any existing session
/// cookie on the request is revoked first (session rotation).
pub async fn finish_login(
    state: &AppState,
    jar: CookieJar,
    client: &ClientInfo,
    user_id: Uuid,
    method: &str,
) -> ApiResult<(CookieJar, LoginResponse)> {
    if let Some(old) = jar.get(SESSION_COOKIE) {
        session::destroy(&state.db, old.value()).await?;
    }
    let cookie = session::create(
        &state.db,
        &state.config,
        user_id,
        client.user_agent.as_deref(),
        client.ip.as_deref(),
    )
    .await?;
    audit::record(
        &state.db,
        audit::Entry {
            actor_id: Some(user_id),
            action: "auth.login",
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: json!({ "method": method, "ip": client.ip }),
        },
    )
    .await?;
    let user = users::get(&state.db, user_id).await?;
    Ok((jar.add(cookie), LoginResponse { user }))
}

/// The one response for every failed credential check.
fn invalid_credentials() -> Response {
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

/// A real Argon2 hash of a random secret, verified when an account has no
/// usable hash so that every failure path costs the same.
async fn dummy_hash() -> ApiResult<&'static str> {
    static DUMMY: OnceCell<String> = OnceCell::const_new();
    DUMMY
        .get_or_try_init(|| password::hash(crate::auth::token::generate("")))
        .await
        .map(String::as_str)
}

#[derive(Debug, Deserialize, ToSchema)]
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

/// Sign in with a username (or email) and password. Sets the session cookie.
///
/// Requires `X-Requested-With: oxidocket`. Wrong usernames and wrong
/// passwords get the same 401. Too many failures return 429.
#[utoipa::path(
    post, path = "/auth/login", tag = "auth", operation_id = "login",
    security(()),
    request_body = LoginRequest,
    responses(
        (status = 200, body = LoginResponse, description = "Signed in; `oxidocket_session` cookie set"),
        (status = 401, body = Problem, description = "Invalid username or password"),
        (status = 403, body = Problem, description = "Missing CSRF header"),
        (status = 429, body = Problem, description = "Too many failed attempts"),
    )
)]
async fn login(
    State(state): State<AppState>,
    client: ClientInfo,
    headers: HeaderMap,
    jar: CookieJar,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    require_csrf(&headers)?;
    let identifier = req.username.trim().to_lowercase();
    if identifier.is_empty() || identifier.len() > MAX_EMAIL || req.password.len() > MAX_PASSWORD {
        return Ok(invalid_credentials());
    }
    let Some(attempt) = limiter::admit(
        &state.db,
        &state.config.login_limits,
        limiter::Kind::Login,
        &identifier,
        client.ip.as_deref(),
    )
    .await?
    else {
        tracing::warn!(ip = ?client.ip, "login rate limit hit");
        return Err(ApiError::RateLimited);
    };

    // Usernames cannot contain '@', so the identifier's shape picks the column.
    let sql = if identifier.contains('@') {
        "SELECT id, password_hash, is_active FROM users WHERE lower(email) = $1"
    } else {
        "SELECT id, password_hash, is_active FROM users WHERE lower(username) = $1"
    };
    let found: Option<Credentials> = sqlx::query_as(sql)
        .bind(&identifier)
        .fetch_optional(&state.db)
        .await?;
    let usable = found
        .as_ref()
        .filter(|c| c.is_active)
        .and_then(|c| c.password_hash.clone());
    let stored = match &usable {
        Some(h) => h.clone(),
        None => dummy_hash().await?.to_owned(),
    };
    let verified = password::verify(req.password, stored).await && usable.is_some();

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
                data: json!({ "ip": client.ip, "reason": reason }),
            },
        )
        .await?;
        return Ok(invalid_credentials());
    };
    let user_id = user.id;
    attempt.succeeded(&state.db).await?;
    let (jar, body) = finish_login(&state, jar, &client, user_id, "local").await?;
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
        if let Some(user) = session::lookup(&state.db, cookie.value()).await? {
            audit::record(
                &state.db,
                audit::Entry {
                    actor_id: Some(user.id),
                    action: "auth.logout",
                    target_type: "user",
                    target_id: user.id.to_string(),
                    project_id: None,
                    data: json!({ "ip": client.ip }),
                },
            )
            .await?;
        }
        session::destroy(&state.db, cookie.value()).await?;
    }
    let removal = session::cookie(&state.config, String::new(), None);
    Ok((jar.add(removal), StatusCode::NO_CONTENT))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SignupSettings {
    /// Whether `POST /auth/signup` is open (`OXIDOCKET_ALLOW_SIGNUP`).
    pub enabled: bool,
}

/// Whether self-registration is enabled. Public.
#[utoipa::path(
    get, path = "/auth/signup", tag = "auth", operation_id = "getSignupSettings",
    security(()),
    responses((status = 200, body = SignupSettings))
)]
async fn signup_settings(State(state): State<AppState>) -> Json<SignupSettings> {
    Json(SignupSettings {
        enabled: state.config.allow_signup,
    })
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SignupRequest {
    pub username: String,
    pub password: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
}

/// Create an account and sign in. Only when `OXIDOCKET_ALLOW_SIGNUP` is on.
///
/// Requires `X-Requested-With: oxidocket`. Rate limited per client IP.
#[utoipa::path(
    post, path = "/auth/signup", tag = "auth", operation_id = "signup",
    security(()),
    request_body = SignupRequest,
    responses(
        (status = 201, body = LoginResponse, description = "Account created and signed in"),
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
    Json(req): Json<SignupRequest>,
) -> ApiResult<(StatusCode, CookieJar, Json<LoginResponse>)> {
    if !state.config.allow_signup {
        return Err(ApiError::forbidden("self-registration is disabled"));
    }
    require_csrf(&headers)?;
    let username = req.username.trim().to_owned();
    let email = users::normalize_email(req.email);
    NewUser::validate(
        &username,
        email.as_deref(),
        req.display_name.as_deref(),
        Some(&req.password),
    )?;
    if limiter::admit(
        &state.db,
        &state.config.login_limits,
        limiter::Kind::Signup,
        &username.to_lowercase(),
        client.ip.as_deref(),
    )
    .await?
    .is_none()
    {
        return Err(ApiError::RateLimited);
    }
    let password_hash = password::hash(req.password).await?;
    let mut tx = state.db.begin().await?;
    let user = NewUser {
        username,
        email,
        display_name: req.display_name,
        password_hash,
        is_admin: false,
    }
    .insert(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "user.signup",
            target_type: "user",
            target_id: user.id.to_string(),
            project_id: None,
            data: json!({ "username": user.username, "ip": client.ip }),
        },
    )
    .await?;
    tx.commit().await?;
    let (jar, body) = finish_login(&state, jar, &client, user.id, "signup").await?;
    Ok((StatusCode::CREATED, jar, Json(body)))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(login))
        .routes(routes!(logout))
        .routes(routes!(signup_settings, signup))
}
