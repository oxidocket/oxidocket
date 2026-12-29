// SPDX-License-Identifier: MPL-2.0

//! The signed-in user: profile, UI preferences, password, personal access
//! tokens and browser sessions.
//!
//! **Credential management is session-only.** Minting tokens, changing the
//! password and listing or revoking sessions require a browser session: an
//! API token can never create another credential (so a short-lived or
//! revoked token cannot leave a long-lived child behind) or sign the owner
//! out. A token may still revoke *itself*, so a leaked one can be killed
//! from a script; revoking any other token needs a session.

use axum::{
    Json,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use axum_extra::extract::CookieJar;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{
    auth::{ClientInfo, limiter},
    body::JsonBody,
    pagination::{Page, PageParams},
};
use crate::{
    admin::settings::{self, Theme},
    audit,
    auth::{
        AuthUser, Credential, SESSION_COOKIE, bearer,
        grants::{Grant, MCP_ONLY_SCOPE, is_mcp_only},
        password::{self, By},
        session, token,
        token_policy::{self, Lifetime},
    },
    bodies,
    connections::Slot,
    crypto::SecretKey,
    error::{ApiError, ApiResult, MAX_MESSAGES, Problem},
    pi,
    state::AppState,
    users::{self, FieldErrors, User, UserChanges},
};

pub const THEMES: [&str; 3] = ["dark", "light", "system"];
pub const DEFAULT_THEME: &str = "dark";
/// Serialized preferences are capped so the column cannot be abused as storage.
pub const MAX_PREFERENCES_BYTES: usize = 16 * 1024;
/// Objects and lists in them. Each takes up to 1 KB of memory, however short its
/// text is, while the request waits for the database.
const MAX_PREFERENCES_GROUPS: usize = 200;
pub const MAX_TOKEN_NAME: usize = 100;
pub const MAX_ACTIVE_TOKENS: i64 = 100;
/// Token scopes, weakest first. Each scope implies the ones before it.
pub const SCOPES: [&str; 3] = ["read", "write", "admin"];

/// Refuse API tokens on credential-management endpoints.
fn require_session(user: &AuthUser) -> ApiResult<()> {
    if user.credential == Credential::Session {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "API tokens cannot manage credentials; sign on with a browser session",
        ))
    }
}

/// The current user's account plus their UI preferences.
#[derive(Debug, Serialize, ToSchema)]
pub struct Me {
    #[serde(flatten)]
    pub user: User,
    #[schema(value_type = Object)]
    pub preferences: Value,
}

/// Stored preferences with defaults applied (`theme` is always present;
/// `default_theme` is the instance default, see `admin::settings`).
fn with_defaults(stored: Value, default_theme: &str) -> Value {
    let mut map = match stored {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let theme_ok = map
        .get("theme")
        .and_then(Value::as_str)
        .is_some_and(|t| THEMES.contains(&t));
    if !theme_ok {
        map.insert("theme".into(), json!(default_theme));
    }
    Value::Object(map)
}

async fn load_preferences(
    db: impl PgExecutor<'_>,
    theme: Theme,
    user_id: Uuid,
) -> ApiResult<Value> {
    let stored: Value = sqlx::query_scalar("SELECT preferences FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(db)
        .await?;
    Ok(with_defaults(stored, theme.as_str()))
}

/// The caller as `Me`. A pending "must change password" does not apply to a
/// session started by an SSO sign-on (it never used the local password). Ask for the
/// default `theme` before you take the connection: that can need another one.
async fn load_me(
    conn: &mut PgConnection,
    key: &SecretKey,
    theme: Theme,
    caller: &AuthUser,
    jar: &CookieJar,
) -> ApiResult<Me> {
    let mut user = users::get(&mut *conn, key, caller.id).await?;
    if user.must_change_password == Some(true)
        && caller.credential == Credential::Session
        && let Some(cookie) = jar.get(SESSION_COOKIE)
        && session::is_sso(&mut *conn, cookie.value()).await?
    {
        user.must_change_password = Some(false);
    }
    Ok(Me {
        user,
        preferences: load_preferences(conn, theme, caller.id).await?,
    })
}

fn audit_self<'a>(user: &AuthUser, action: &'a str, data: Value) -> audit::Entry<'a> {
    audit::Entry {
        actor_id: Some(user.id),
        action,
        target_type: "user",
        target_id: user.id.to_string(),
        project_id: None,
        data,
    }
}

/// The signed-on user, with preferences.
#[utoipa::path(
    get, path = "/me", tag = "me", operation_id = "getMe",
    responses((status = 200, body = Me), (status = 401, body = Problem))
)]
async fn get_me(
    State(state): State<AppState>,
    user: AuthUser,
    jar: CookieJar,
) -> ApiResult<Json<Me>> {
    Ok(Json(me(&state, &user, &jar).await?))
}

async fn me(state: &AppState, user: &AuthUser, jar: &CookieJar) -> ApiResult<Me> {
    let theme = settings::default_theme(state).await?;
    let mut conn = state.db.acquire().await?;
    load_me(&mut conn, &state.config.secret_key, theme, user, jar).await
}

/// Who is signed on, if anyone.
#[derive(Debug, Serialize, ToSchema)]
pub struct SessionProbe {
    pub signed_in: bool,
    /// Present when signed on: the same body as `GET /me`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub me: Option<Me>,
}

/// Whether this browser (or token) is signed on, and as whom. Public: answers
/// 200 for anonymous callers, so clients can check without provoking a 401.
/// An invalid API token is still rejected.
#[utoipa::path(
    get, path = "/auth/session", tag = "auth", operation_id = "getSession",
    security(()),
    responses((status = 200, body = SessionProbe), (status = 401, body = Problem, description = "An invalid API token was presented"))
)]
async fn get_session(
    State(state): State<AppState>,
    user: Option<AuthUser>,
    jar: CookieJar,
) -> ApiResult<Json<SessionProbe>> {
    let me = match user {
        Some(user) => Some(me(&state, &user, &jar).await?),
        None => None,
    };
    Ok(Json(SessionProbe {
        signed_in: me.is_some(),
        me,
    }))
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMe {
    pub display_name: Option<String>,
    /// `null` or `""` removes the email address.
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub email: Option<Option<String>>,
    /// `null` removes the avatar. Must be `https://` or a same-origin path.
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub avatar_url: Option<Option<String>>,
}

/// Update your own profile. Admin flags cannot be changed here.
#[utoipa::path(
    patch, path = "/me", tag = "me", operation_id = "updateMe",
    request_body = UpdateMe,
    responses(
        (status = 200, body = Me), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Read-only token or missing CSRF header"),
        (status = 422, body = Problem),
    )
)]
async fn update_me(
    State(state): State<AppState>,
    user: AuthUser,
    jar: CookieJar,
    JsonBody(req): JsonBody<UpdateMe>,
) -> ApiResult<Json<Me>> {
    let changes = UserChanges {
        display_name: req.display_name,
        email: req.email,
        avatar_url: req.avatar_url,
        ..UserChanges::default()
    }
    .normalized()?;
    let theme = settings::default_theme(&state).await?;
    let mut tx = state.db.begin().await?;
    let before = users::get(&mut *tx, &state.config.secret_key, user.id).await?;
    changes
        .apply(&mut *tx, &state.config.secret_key, user.id)
        .await?;
    if changes.display_name.is_some() || changes.email.is_some() {
        users::directory::announce_users(&mut *tx, &[user.id]).await?;
    }
    audit::record(
        &mut *tx,
        audit_self(
            &user,
            "user.update",
            changes.audit_data(&state.config.secret_key, &before),
        ),
    )
    .await?;
    let me = load_me(&mut tx, &state.config.secret_key, theme, &user, &jar).await?;
    tx.commit().await?;
    state.directory.changed_users(&[user.id]);
    Ok(Json(me))
}

/// Your UI preferences. `theme` defaults to `"dark"`.
#[utoipa::path(
    get, path = "/me/preferences", tag = "me", operation_id = "getPreferences",
    responses((status = 200, body = Object), (status = 401, body = Problem))
)]
async fn get_preferences(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let theme = settings::default_theme(&state).await?;
    Ok(Json(load_preferences(&state.db, theme, user.id).await?))
}

/// How many objects and lists `value` has, itself included.
fn groups(value: &Value) -> usize {
    match value {
        Value::Object(members) => 1 + members.values().map(groups).sum::<usize>(),
        Value::Array(items) => 1 + items.iter().map(groups).sum::<usize>(),
        _ => 0,
    }
}

/// Replace your UI preferences: `{ "theme": "dark" | "light" | "system", ... }`.
/// Other keys are free-form UI settings (16 KiB max in total, with at most
/// 200 objects and lists).
#[utoipa::path(
    put, path = "/me/preferences", tag = "me", operation_id = "putPreferences",
    request_body = Object,
    responses(
        (status = 200, body = Object), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Read-only token or missing CSRF header"),
        (status = 422, body = Problem),
    )
)]
async fn put_preferences(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(prefs): JsonBody<Value>,
) -> ApiResult<Json<Value>> {
    let Value::Object(map) = &prefs else {
        return Err(ApiError::invalid("preferences", "must be a JSON object"));
    };
    let mut errs = FieldErrors::default();
    if let Some(theme) = map.get("theme")
        && !theme.as_str().is_some_and(|t| THEMES.contains(&t))
    {
        errs.add("theme", [format!("must be one of {}", THEMES.join(", "))]);
    }
    let serialized = prefs.to_string();
    if serialized.len() > MAX_PREFERENCES_BYTES {
        errs.add(
            "preferences",
            [format!("must be at most {MAX_PREFERENCES_BYTES} bytes")],
        );
    }
    if groups(&prefs) > MAX_PREFERENCES_GROUPS {
        errs.add(
            "preferences",
            [format!(
                "must have at most {MAX_PREFERENCES_GROUPS} objects and lists"
            )],
        );
    }
    // serde_json escapes NUL as \u0000, which jsonb cannot store.
    if serialized.contains("\\u0000") {
        errs.add(
            "preferences",
            ["must not contain NUL characters".to_owned()],
        );
    }
    errs.into_result()?;
    let theme = settings::default_theme(&state).await?;
    sqlx::query("UPDATE users SET preferences = $2, updated_at = now() WHERE id = $1")
        .bind(user.id)
        .bind(&prefs)
        .execute(&state.db)
        .await?;
    Ok(Json(with_defaults(prefs, theme.as_str())))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangePassword {
    /// Required, except right after signing on with an administrator-issued
    /// temporary password (see `PROOF_CONDITION`).
    #[serde(default)]
    pub current_password: Option<String>,
    pub new_password: String,
    /// Also revoke all your API tokens (default false).
    #[serde(default)]
    pub revoke_tokens: bool,
}

/// Backstop on top of the one-shot marker: a sign-on older than this no
/// longer stands in for the current password.
const PROOF_MAX_AGE_MINUTES: i32 = 5;

/// The session-proof condition, shared by the check and the consume:
/// `$1` session token hash, `$2` user id, `$3` proof of the current hash.
///
/// During a forced change (`must_change_password`) the person signed on with
/// the temporary password seconds ago, so asking for it again adds nothing.
/// That sign-on left a one-shot marker on its session: the SHA-256 of the
/// password hash it verified (`api::auth::finish_login_checked`, which also
/// refuses to create the session if the hash was replaced meanwhile). The
/// marker only counts while it matches the *current* hash (an admin reset in
/// between invalidates it), on a password (not SSO) session, for a few
/// minutes, and once. A cookie without it (stolen, or from an SSO sign-on)
/// must give the current password like any other change.
const PROOF_CONDITION: &str = "s.token_hash = $1 AND s.user_id = $2 AND NOT s.via_sso
     AND s.proves_password = $3
     AND s.created_at > now() - make_interval(mins => $4)
     AND (SELECT must_change_password FROM users WHERE id = $2)";

/// Does this request's session carry a usable proof for `stored`? (Read-only:
/// lets the form ask for the current password before any work is done.)
async fn session_proves(
    db: impl sqlx::PgExecutor<'_>,
    user: &AuthUser,
    jar: &CookieJar,
    stored: &str,
) -> ApiResult<bool> {
    let Some(hash) = current_session_hash(user, jar) else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM sessions s WHERE {PROOF_CONDITION})"
    )))
    .bind(hash)
    .bind(user.id)
    .bind(session::password_proof(stored))
    .bind(PROOF_MAX_AGE_MINUTES)
    .fetch_one(db)
    .await?)
}

/// Store the new hash inside the change transaction. A session proof is
/// consumed first (one-shot, valid only for the hash it proved). The update
/// is a compare-and-swap on the verified hash: if an administrator reset the
/// password meanwhile, this change must not override it.
async fn swap_password(
    tx: &mut sqlx::PgConnection,
    user: &AuthUser,
    jar: &CookieJar,
    stored: &str,
    new_hash: String,
    proven: bool,
) -> ApiResult<()> {
    // Before the session: see the lock order in docs/ARCHITECTURE.md.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    // All of them, by id: this one gives its proof, and the others end.
    sqlx::query("SELECT 1 FROM sessions WHERE user_id = $1 ORDER BY id FOR UPDATE")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    if proven && !consume_session_proof(tx, user, jar, stored).await? {
        return Err(ApiError::invalid("current_password", "is required"));
    }
    let changed = sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = false, updated_at = now()
          WHERE id = $1 AND password_hash = $3",
    )
    .bind(user.id)
    .bind(new_hash)
    .bind(stored)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(ApiError::conflict(
            "your password was changed meanwhile; sign on again with the new one",
        ));
    }
    Ok(())
}

/// Use up the proof (inside the change's transaction): true only for the
/// first caller, and only if it still matches `stored`.
async fn consume_session_proof(
    tx: &mut sqlx::PgConnection,
    user: &AuthUser,
    jar: &CookieJar,
    stored: &str,
) -> ApiResult<bool> {
    let Some(hash) = current_session_hash(user, jar) else {
        return Ok(false);
    };
    Ok(sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE sessions s SET proves_password = NULL WHERE {PROOF_CONDITION}"
    )))
    .bind(hash)
    .bind(user.id)
    .bind(session::password_proof(stored))
    .bind(PROOF_MAX_AGE_MINUTES)
    .execute(tx)
    .await?
    .rows_affected()
        == 1)
}
/// The raw session token hash of this request, if it is cookie-authenticated.
pub(crate) fn current_session_hash(user: &AuthUser, jar: &CookieJar) -> Option<Vec<u8>> {
    (user.credential == Credential::Session)
        .then(|| jar.get(SESSION_COOKIE).map(|c| token::hash(c.value())))
        .flatten()
}

/// A password change that was checked.
struct NewPassword {
    /// The hash of the password that was checked.
    stored: String,
    /// By the session, not by the password.
    proven: bool,
    new_hash: String,
}

/// Check a password change and hash the new password. It waits for its turn, so the
/// request has no slot for changes meanwhile.
async fn new_password(
    state: &AppState,
    user: &AuthUser,
    client: &ClientInfo,
    jar: &CookieJar,
    req: ChangePassword,
) -> ApiResult<NewPassword> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    let Some(stored) = stored else {
        return Err(ApiError::conflict(
            "this account signs on through an identity provider and has no local password",
        ));
    };
    let proven =
        req.current_password.is_none() && session_proves(&state.db, user, jar, &stored).await?;
    if req.current_password.is_none() && !proven {
        return Err(ApiError::invalid("current_password", "is required"));
    }
    let mut errs = FieldErrors::default();
    errs.add("new_password", users::password_errors(&req.new_password));
    let by = By::Person(user.id);
    let same = match &req.current_password {
        Some(current) => *current == req.new_password,
        // Proven by the session: compare with the stored one instead.
        None => password::verify(by, req.new_password.clone(), stored.clone()).await?,
    };
    if same {
        errs.add(
            "new_password",
            ["must differ from the current password".to_owned()],
        );
    }
    errs.into_result()?;
    let Some(attempt) = limiter::admit(
        &state.db,
        &state.config.secret_key,
        &state.config.login_limits,
        limiter::Kind::Password,
        &limiter::account_key(user.id),
        client.ip.as_deref(),
    )
    .await?
    else {
        return Err(ApiError::RateLimited);
    };
    let verified = match req.current_password {
        None => proven,
        Some(current) if current.len() > users::MAX_PASSWORD || users::has_nul(&current) => false,
        Some(current) => {
            let tried = password::verify(by, current, stored.clone()).await;
            attempt.counted(&state.db, tried).await?
        }
    };
    if !verified {
        audit::record(
            &state.db,
            audit_self(
                user,
                "user.password_change_failed",
                client.sealed_into(
                    &state.config.secret_key,
                    json!({ "reason": "wrong_current_password" }),
                ),
            ),
        )
        .await?;
        return Err(ApiError::invalid("current_password", "is incorrect"));
    }
    attempt.succeeded(&state.db).await?;

    let new_hash = password::hash(by, req.new_password).await?;
    Ok(NewPassword {
        stored,
        proven,
        new_hash,
    })
}

/// Change your password. Signs out every other session; with
/// `revoke_tokens` also revokes all API tokens. Browser sessions only.
///
/// Wrong current passwords are audited and limited per account, separately
/// from anonymous login failures. `current_password` may be omitted only
/// during a forced change, once, from the session that just signed on with
/// the temporary password (within 5 minutes, and only while that password is
/// still current). The change applies only if the verified password is
/// still the current one.
#[utoipa::path(
    post, path = "/me/password", tag = "me", operation_id = "changePassword",
    request_body = ChangePassword,
    responses(
        (status = 204, description = "Password changed; other sessions revoked"),
        (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Not a browser session, or missing CSRF header"),
        (status = 409, body = Problem, description = "Account has no local password (SSO)"),
        (status = 422, body = Problem),
        (status = 429, body = Problem),
    )
)]
async fn change_password(
    State(state): State<AppState>,
    user: AuthUser,
    client: ClientInfo,
    jar: CookieJar,
    slot: Slot,
    JsonBody(req): JsonBody<ChangePassword>,
) -> ApiResult<StatusCode> {
    require_session(&user)?;
    let revoke_tokens = req.revoke_tokens;
    let NewPassword {
        stored,
        proven,
        new_hash,
    } = slot
        .after(new_password(&state, &user, &client, &jar, req))
        .await?;
    let keep = current_session_hash(&user, &jar);
    let mut tx = state.db.begin().await?;
    swap_password(&mut tx, &user, &jar, &stored, new_hash, proven).await?;
    let sessions_revoked = sqlx::query(
        "DELETE FROM sessions WHERE user_id = $1 AND ($2::bytea IS NULL OR token_hash <> $2)",
    )
    .bind(user.id)
    .bind(keep)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let tokens_revoked = if revoke_tokens {
        users::announce_revocation(&mut tx, &state.events, user.id, "token.revoked").await?;
        users::revoke_all_tokens(&mut tx, user.id).await?
    } else {
        0
    };
    audit::record(
        &mut *tx,
        audit_self(
            &user,
            "user.password_change",
            client.sealed_into(
                &state.config.secret_key,
                json!({
                    "sessions_revoked": sessions_revoked,
                    "tokens_revoked": tokens_revoked,
                    "current_password": if proven { "session" } else { "verified" },
                }),
            ),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Personal access tokens
// ---------------------------------------------------------------------------

/// Token metadata. The secret itself is only returned once, at creation.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct TokenInfo {
    pub id: Uuid,
    pub name: String,
    /// First characters of the token, to recognise it.
    pub token_prefix: String,
    /// Effective REST scopes, with implied ones expanded (`admin` ⇒ `write` ⇒
    /// `read`). `["mcp"]` marks a key made only for the `/mcp` endpoint: it has
    /// no REST access at all.
    pub scopes: Vec<String>,
    /// What the key may do on the `/mcp` endpoint (see `docs/mcp.md`). Empty:
    /// nothing. Independent of `scopes`, but for `spaces.include`: without it the
    /// key reaches no personal project over REST either.
    #[schema(value_type = Vec<Grant>)]
    pub mcp_grants: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

// Not `Debug`: it holds the raw key.
#[derive(Serialize, ToSchema)]
pub struct CreatedToken {
    /// The secret (`odk_...`). Shown once; store it now.
    pub token: String,
    #[serde(flatten)]
    pub info: TokenInfo,
}

/// A token scope, for the API description (requests carry plain strings).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TokenScope {
    Read,
    Write,
    Admin,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateToken {
    #[schema(example = "CI pipeline")]
    pub name: String,
    /// Any of `read`, `write`, `admin`. `admin` requires an administrator.
    /// May be empty when `mcp_grants` is given: the key then works on `/mcp`
    /// only and has no REST access.
    #[serde(default)]
    #[schema(value_type = Vec<TokenScope>, example = json!(["read"]))]
    pub scopes: Vec<String>,
    /// What the key may do on the `/mcp` endpoint (see `docs/mcp.md`). These
    /// grants never imply REST access, and never go beyond what the key's owner
    /// may do at the time of the call. `pages.update` and `pages.delete` need
    /// `pages.read`. `spaces.include` is for the whole key: without it, there are
    /// no personal projects for it, on `/mcp` or over REST.
    #[serde(default)]
    #[schema(value_type = Vec<Grant>, example = json!(["issues.search", "issues.read"]))]
    pub mcp_grants: Vec<String>,
    /// When the token stops working. Required, and at most the maximum after
    /// now, if the instance has one (`GET /me/token-policy`).
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateToken {
    /// When the token stops working; `null` for never. With a maximum
    /// lifetime (`GET /me/token-policy`) it must be set, and be at most the
    /// maximum after `created_at` or no later than it is now.
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    pub expires_at: Option<Option<DateTime<Utc>>>,
}

/// The rules for the expiry of API tokens.
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenPolicy {
    /// The longest a token may live after its creation, in days (of 24
    /// hours). `null`: no maximum, and tokens need no expiry.
    pub max_lifetime_days: Option<u32>,
}

const TOKEN_COLUMNS: &str =
    "id, name, token_prefix, scopes, mcp_grants, created_at, last_used_at, expires_at";

/// Validate requested MCP grants: known values only, deduplicated, in the
/// canonical order. Creating keys is session-only, so the creator holds every
/// right; the owner's rights are checked again at each call. `has_scopes`: the
/// key can use the REST API too.
fn effective_grants(requested: &[String], has_scopes: bool) -> Result<Vec<String>, Vec<String>> {
    let unknown: Vec<String> = requested
        .iter()
        .filter(|g| Grant::parse(g).is_none())
        .take(MAX_MESSAGES)
        .map(|g| {
            format!(
                "unknown grant {g:?}; use any of {}",
                Grant::ALL.map(Grant::as_str).join(", ")
            )
        })
        .collect();
    if !unknown.is_empty() {
        return Err(unknown);
    }
    let grants: Vec<Grant> = Grant::ALL
        .into_iter()
        .filter(|g| requested.iter().any(|r| r == g.as_str()))
        .collect();
    if !grants.contains(&Grant::PagesRead)
        && let Some(g) = grants.iter().find(|g| g.needs_reading())
    {
        return Err(vec![format!("{} needs pages.read as well", g.as_str())]);
    }
    let for_pages = grants.iter().any(|g| g.is_for_pages());
    if grants.contains(&Grant::SpacesInclude) && !for_pages && !has_scopes {
        return Err(vec![
            "spaces.include has nothing that it could apply to; add a scope or a grant for pages"
                .into(),
        ]);
    }
    Ok(grants.iter().map(|g| g.as_str().to_owned()).collect())
}

/// Validate requested scopes and expand implied ones. A caller can never mint
/// a token stronger than its own credential. No scopes is fine only for a key
/// with MCP grants: it is stored as [`MCP_ONLY_SCOPE`], which gives no REST
/// access (empty scopes would mean full access).
fn effective_scopes(
    user: &AuthUser,
    requested: &[String],
    has_grants: bool,
) -> Result<Vec<String>, Vec<String>> {
    if requested.is_empty() {
        return if has_grants {
            Ok(vec![MCP_ONLY_SCOPE.to_owned()])
        } else {
            Err(vec!["choose at least one scope or MCP grant".into()])
        };
    }
    let mut strongest = 0;
    let mut errs = Vec::new();
    for s in requested {
        match SCOPES.iter().position(|k| k == s) {
            Some(i) => strongest = strongest.max(i),
            None => errs.push(format!("unknown scope {s:?}; use read, write or admin")),
        }
    }
    let wanted = &SCOPES[..=strongest];
    if wanted.contains(&"admin") && !user.is_admin {
        errs.push("only administrators can create admin-scoped tokens".into());
    }
    if let Some(s) = wanted.iter().find(|s| !user.has_scope(s)) {
        errs.push(format!(
            "the current credential lacks the {s:?} scope, so it cannot grant it"
        ));
    }
    if errs.is_empty() {
        Ok(wanted.iter().map(|s| (*s).to_owned()).collect())
    } else {
        Err(errs)
    }
}

/// Your personal access tokens, newest first: also expired ones, but not
/// revoked ones.
#[utoipa::path(
    get, path = "/me/tokens", tag = "me", operation_id = "listTokens",
    params(PageParams),
    responses((status = 200, body = Page<TokenInfo>), (status = 401, body = Problem))
)]
async fn list_tokens(
    State(state): State<AppState>,
    user: AuthUser,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<Page<TokenInfo>>> {
    Ok(Json(
        token_page(&state.db, &state.config.secret_key, user.id, &page).await?,
    ))
}

/// A page of a user's tokens, newest first (also the admin view). Expired ones
/// are listed until they are revoked.
pub(crate) async fn token_page(
    db: &sqlx::PgPool,
    key: &SecretKey,
    user_id: Uuid,
    page: &PageParams,
) -> ApiResult<Page<TokenInfo>> {
    let after: Option<Uuid> = page.after()?;
    let rows: Vec<TokenInfo> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLUMNS} FROM api_tokens
          WHERE user_id = $1 AND revoked_at IS NULL AND ($2::uuid IS NULL OR id < $2)
          ORDER BY id DESC LIMIT $3"
    )))
    .bind(user_id)
    .bind(after)
    .bind(i64::from(page.limit()) + 1)
    .fetch_all(db)
    .await?;
    let mut rows = rows;
    let mut batch = pi::Batch::new();
    for t in &mut rows {
        batch.text(token_name_owner(t.id), &mut t.name);
    }
    batch.resolve(&mut *db.acquire().await?, key).await?;
    Ok(Page::from_rows(rows, page.limit(), |t| t.id))
}

pub(crate) fn token_name_owner(id: Uuid) -> pi::Owner {
    pi::Owner::new("api_tokens", id, "name")
}

/// A token locked with [`lock_token`].
pub(crate) struct LockedToken {
    pub name: String,
    hash: Vec<u8>,
    lifetime: Lifetime,
}

/// One of `owner`'s tokens that was not revoked, locked for a change. 404
/// when it is not theirs, does not exist or is already revoked.
pub(crate) async fn lock_token(
    tx: &mut sqlx::PgConnection,
    key: &SecretKey,
    owner: Uuid,
    id: Uuid,
) -> ApiResult<LockedToken> {
    type Row = (String, Vec<u8>, DateTime<Utc>, Option<DateTime<Utc>>);
    let (mut name, hash, created_at, expires_at): Row = sqlx::query_as(
        "SELECT name, token_hash, created_at, expires_at FROM api_tokens
          WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL FOR UPDATE",
    )
    .bind(id)
    .bind(owner)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("token"))?;
    let mut batch = pi::Batch::new();
    batch.text(token_name_owner(id), &mut name);
    batch.resolve(tx, key).await?;
    Ok(LockedToken {
        name,
        hash,
        lifetime: Lifetime {
            created_at,
            expires_at,
        },
    })
}

/// Revoke a token locked with [`lock_token`]: announce it to the owner's
/// open tabs and audit it (`by`: `session`, `self` or `admin`).
pub(crate) async fn finish_revoke(
    tx: &mut sqlx::PgConnection,
    events: &crate::coord::events::Events,
    owner: Uuid,
    actor: audit::Actor,
    id: Uuid,
    name: &str,
    by: &str,
) -> ApiResult<()> {
    sqlx::query("UPDATE api_tokens SET revoked_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // A revoked token is never shown again: its name goes with it.
    sqlx::query("DELETE FROM pi_values WHERE owner_table = 'api_tokens' AND owner_id = $1")
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    users::announce_revocation(tx, events, owner, "token.revoked").await?;
    audit::record(
        &mut *tx,
        actor.entry(
            "token.revoke",
            "api_token",
            &id,
            // A copy in the permanent log: nothing recoverable.
            json!({ "name": pi::redact(name), "by": by, "user_id": owner }),
        ),
    )
    .await?;
    Ok(())
}

/// The maximum token lifetime in days, fixed until the transaction ends.
/// Call it before locking anything else (see [`settings::Lock`]).
async fn max_token_lifetime(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
) -> ApiResult<Option<u32>> {
    let stored = settings::hold(tx, settings::Lock::Share, state.config.settings_wait).await?;
    Ok(stored.settings.max_token_lifetime_days)
}

/// The rules for the expiry of your API tokens.
#[utoipa::path(
    get, path = "/me/token-policy", tag = "me", operation_id = "getTokenPolicy",
    responses((status = 200, body = TokenPolicy), (status = 401, body = Problem))
)]
async fn get_token_policy(
    State(state): State<AppState>,
    _user: AuthUser,
) -> ApiResult<Json<TokenPolicy>> {
    let stored = settings::current(&state).await?;
    Ok(Json(TokenPolicy {
        max_lifetime_days: stored.settings.max_token_lifetime_days,
    }))
}

/// Create a personal access token. The plaintext is in the response only.
/// Browser sessions only: tokens cannot mint tokens.
#[utoipa::path(
    post, path = "/me/tokens", tag = "me", operation_id = "createToken",
    request_body = CreateToken,
    responses(
        (status = 201, body = CreatedToken), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Not a browser session, or missing CSRF header"),
        (status = 422, body = Problem),
        (status = 503, body = Problem,
         description = "The settings are being changed or restored (`overloaded`), or maintenance mode is on: try again",
         headers(("Retry-After" = i64, description = "Seconds to wait"))),
    )
)]
async fn create_token(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(req): JsonBody<CreateToken>,
) -> ApiResult<(StatusCode, Json<CreatedToken>)> {
    require_session(&user)?;
    // An SSO session may work while a password change is pending, but a token
    // carries no such exemption: it would be refused on every call.
    let pending: bool = sqlx::query_scalar("SELECT must_change_password FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_one(&state.db)
        .await?;
    if pending {
        return Err(ApiError::conflict(
            "change your password before creating API tokens: an administrator set a temporary one",
        ));
    }
    let name = req.name.trim().to_owned();
    let mut errs = FieldErrors::default();
    errs.add("name", users::text_errors(&name, 1, MAX_TOKEN_NAME));
    let mcp_grants =
        effective_grants(&req.mcp_grants, !req.scopes.is_empty()).unwrap_or_else(|e| {
            errs.add("mcp_grants", e);
            Vec::new()
        });
    let scopes =
        effective_scopes(&user, &req.scopes, !req.mcp_grants.is_empty()).unwrap_or_else(|e| {
            errs.add("scopes", e);
            Vec::new()
        });
    let mut tx = state.db.begin().await?;
    let max = max_token_lifetime(&state, &mut tx).await?;
    // What `created_at` will be.
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *tx)
        .await?;
    let expires_at = token_policy::for_new(max, now, req.expires_at).unwrap_or_else(|e| {
        errs.add("expires_at", [e]);
        None
    });
    errs.into_result()?;

    let raw = token::generate(token::API_TOKEN_PREFIX);
    // Serialise token creation per user so the cap holds under concurrency.
    // Not FOR UPDATE: this holds the settings (docs/ARCHITECTURE.md, Database).
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    let active: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM api_tokens t WHERE t.user_id = $1 AND ",
        token_policy::active!()
    ))
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;
    if active >= MAX_ACTIVE_TOKENS {
        return Err(ApiError::invalid(
            "name",
            format!("you already have {MAX_ACTIVE_TOKENS} active tokens; revoke one first"),
        ));
    }
    let token_id = Uuid::now_v7();
    let stored_name = pi::tokenise(
        &mut tx,
        &state.config.secret_key,
        &token_name_owner(token_id),
        pi::Scope::None,
        pi::Mode::New,
        &name,
    )
    .await?;
    let mut info: TokenInfo = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes, mcp_grants, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {TOKEN_COLUMNS}"
    )))
    .bind(token_id)
    .bind(user.id)
    .bind(&stored_name)
    .bind(token::storage_hash(&raw, is_mcp_only(&scopes)))
    .bind(&raw[..12])
    .bind(&scopes)
    .bind(&mcp_grants)
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await?;
    info.name.clone_from(&name);
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "token.create",
            target_type: "api_token",
            target_id: info.id.to_string(),
            project_id: None,
            data: json!({
                "name": pi::redact(&name), "scopes": scopes, "mcp_grants": mcp_grants,
                "expires_at": expires_at
            }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(CreatedToken { token: raw, info })))
}

/// Change when one of your tokens expires. Browser sessions only. An expired
/// token stays expired. If the instance has a maximum lifetime, it counts from
/// the token's creation: to go on for longer, create a new token.
#[utoipa::path(
    patch, path = "/me/tokens/{id}", tag = "me", operation_id = "updateToken",
    params(("id" = Uuid, Path, description = "Token id")),
    request_body = UpdateToken,
    responses(
        (status = 200, body = TokenInfo), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Not a browser session, or missing CSRF header"),
        (status = 404, body = Problem, description = "Not your token, or revoked"),
        (status = 409, body = Problem, description = "The token has expired (`token_expired`)"),
        (status = 422, body = Problem),
        (status = 503, body = Problem,
         description = "The settings are being changed or restored (`overloaded`), or maintenance mode is on: try again",
         headers(("Retry-After" = i64, description = "Seconds to wait"))),
    )
)]
async fn update_token(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    JsonBody(req): JsonBody<UpdateToken>,
) -> ApiResult<Json<TokenInfo>> {
    require_session(&user)?;
    let mut tx = state.db.begin().await?;
    let max = max_token_lifetime(&state, &mut tx).await?;
    let LockedToken { name, lifetime, .. } =
        lock_token(&mut tx, &state.config.secret_key, user.id, id).await?;
    // Not `now()`: the token may have been expired while this waited.
    let now = token_policy::clock(&mut *tx).await?;
    let before = lifetime.expires_at;
    if before.is_some_and(|t| t <= now) {
        return Err(ApiError::ConflictOf(
            "token_expired",
            "this token has expired and cannot be used again; create a new one".into(),
        ));
    }
    let after = match req.expires_at {
        None => before,
        Some(requested) => token_policy::for_existing(max, lifetime, now, requested)
            .map_err(|e| ApiError::invalid("expires_at", e))?,
    };
    let mut info: TokenInfo = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE api_tokens SET expires_at = $2 WHERE id = $1 RETURNING {TOKEN_COLUMNS}"
    )))
    .bind(id)
    .bind(after)
    .fetch_one(&mut *tx)
    .await?;
    if after != before {
        audit::record(
            &mut *tx,
            audit::Actor::User(user.id).entry(
                "token.update",
                "api_token",
                &id,
                json!({
                    "name": pi::redact(&name),
                    "changes": { "expires_at": { "before": before, "after": after } },
                }),
            ),
        )
        .await?;
        users::announce_token_updates(&mut tx, &state.events, vec![user.id]).await?;
    }
    tx.commit().await?;
    info.name = name;
    Ok(Json(info))
}

/// Revoke one of your tokens. With a browser session any of your tokens;
/// with an API token only that same token (self-revocation).
#[utoipa::path(
    delete, path = "/me/tokens/{id}", tag = "me", operation_id = "revokeToken",
    params(("id" = Uuid, Path, description = "Token id")),
    responses(
        (status = 204), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "A token revoking a different token, read-only token, or missing CSRF header"),
        (status = 404, body = Problem),
    )
)]
async fn revoke_token(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let locked = lock_token(&mut tx, &state.config.secret_key, user.id, id).await?;
    if user.credential == Credential::ApiToken
        && bearer(&headers).map(token::hash) != Some(locked.hash)
    {
        return Err(ApiError::forbidden(
            "an API token can only revoke itself; use a browser session to revoke other tokens",
        ));
    }
    let by = if user.credential == Credential::Session {
        "session"
    } else {
        "self"
    };
    finish_revoke(
        &mut tx,
        &state.events,
        user.id,
        audit::Actor::User(user.id),
        id,
        &locked.name,
        by,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Revoke all of your tokens. Browser sessions only.
#[utoipa::path(
    delete, path = "/me/tokens", tag = "me", operation_id = "revokeAllTokens",
    responses(
        (status = 204), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Not a browser session, or missing CSRF header"),
    )
)]
async fn revoke_all_tokens(State(state): State<AppState>, user: AuthUser) -> ApiResult<StatusCode> {
    require_session(&user)?;
    let mut tx = state.db.begin().await?;
    let revoked = users::revoke_all_tokens(&mut tx, user.id).await?;
    users::announce_revocation(&mut tx, &state.events, user.id, "token.revoked").await?;
    audit::record(
        &mut *tx,
        audit_self(
            &user,
            "token.revoke_all",
            json!({ "tokens_revoked": revoked }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, ToSchema)]
pub struct SessionInfo {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    /// True for the session making this request.
    pub current: bool,
}

/// The columns of [`SessionRow`].
pub const SESSION_COLUMNS: &str = "id, created_at, last_seen_at, expires_at, user_agent_ct, ip_ct";

/// A session as stored: its address and user agent sealed (`*_ct`).
#[derive(Debug, sqlx::FromRow)]
pub struct SessionRow {
    id: Uuid,
    created_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    user_agent_ct: Option<Vec<u8>>,
    ip_ct: Option<Vec<u8>>,
    current: bool,
}

impl SessionRow {
    /// Decrypt the address and user agent (here, in the repository layer: no
    /// other code reads the sealed columns). A value that does not open is
    /// left out.
    pub fn open(self, key: &crate::crypto::SecretKey) -> SessionInfo {
        let opened = |column: &crate::users::sealed::Column, ct: Option<Vec<u8>>| {
            ct.and_then(|ct| column.open(key, self.id, &ct).ok())
        };
        SessionInfo {
            user_agent: opened(&session::USER_AGENT, self.user_agent_ct),
            ip: opened(&session::IP, self.ip_ct),
            id: self.id,
            created_at: self.created_at,
            last_seen_at: self.last_seen_at,
            expires_at: self.expires_at,
            current: self.current,
        }
    }
}

/// Your active browser sessions, newest first. Browser sessions only.
#[utoipa::path(
    get, path = "/me/sessions", tag = "me", operation_id = "listSessions",
    params(PageParams),
    responses(
        (status = 200, body = Page<SessionInfo>), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Not a browser session"),
    )
)]
async fn list_sessions(
    State(state): State<AppState>,
    user: AuthUser,
    jar: CookieJar,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<Page<SessionInfo>>> {
    require_session(&user)?;
    // Keyed on (created_at, id), which never change, so pages stay stable
    // while sessions are in use.
    let after: Option<(DateTime<Utc>, Uuid)> = page.after()?;
    let rows: Vec<SessionRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SESSION_COLUMNS},
                COALESCE(token_hash = $2, false) AS current
           FROM sessions
          WHERE user_id = $1 AND expires_at > now()
            AND ($3::timestamptz IS NULL OR (created_at, id) < ($3, $4))
          ORDER BY created_at DESC, id DESC LIMIT $5",
    )))
    .bind(user.id)
    .bind(current_session_hash(&user, &jar))
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(i64::from(page.limit()) + 1)
    .fetch_all(&state.db)
    .await?;
    let key = &state.config.secret_key;
    Ok(Json(Page::from_rows(
        rows.into_iter().map(|r| r.open(key)).collect(),
        page.limit(),
        |s: &SessionInfo| (s.created_at, s.id),
    )))
}

/// Revoke one of your sessions. Revoking the current one signs you out.
/// Browser sessions only.
#[utoipa::path(
    delete, path = "/me/sessions/{id}", tag = "me", operation_id = "revokeSession",
    params(("id" = Uuid, Path, description = "Session id")),
    responses(
        (status = 204), (status = 401, body = Problem),
        (status = 403, body = Problem, description = "Not a browser session, or missing CSRF header"),
        (status = 404, body = Problem),
    )
)]
async fn revoke_session(
    State(state): State<AppState>,
    user: AuthUser,
    jar: CookieJar,
    Path(id): Path<Uuid>,
) -> ApiResult<(CookieJar, StatusCode)> {
    require_session(&user)?;
    let mut tx = state.db.begin().await?;
    let was_current: Option<bool> = sqlx::query_scalar(
        "DELETE FROM sessions WHERE id = $1 AND user_id = $2
         RETURNING COALESCE(token_hash = $3, false)",
    )
    .bind(id)
    .bind(user.id)
    .bind(current_session_hash(&user, &jar))
    .fetch_optional(&mut *tx)
    .await?;
    let was_current = was_current.ok_or_else(|| ApiError::not_found("session"))?;
    users::announce_revocation(&mut tx, &state.events, user.id, "session.revoked").await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "auth.session_revoke",
            target_type: "session",
            target_id: id.to_string(),
            project_id: None,
            data: json!({ "current": was_current }),
        },
    )
    .await?;
    tx.commit().await?;
    let jar = if was_current {
        jar.add(session::cookie(&state.config, String::new(), None))
    } else {
        jar
    };
    Ok((jar, StatusCode::NO_CONTENT))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_me, update_me))
        .routes(routes!(get_session))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(get_preferences, put_preferences))
                // They are read as a tree of any shape, so not a large one.
                .layer(DefaultBodyLimit::max(bodies::SMALL)),
        )
        .routes(routes!(change_password))
        .routes(routes!(list_tokens, create_token, revoke_all_tokens))
        .routes(routes!(get_token_policy))
        .routes(routes!(update_token, revoke_token))
        .routes(routes!(list_sessions))
        .routes(routes!(revoke_session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(is_admin: bool, credential: Credential, scopes: &[&str]) -> AuthUser {
        AuthUser {
            id: Uuid::nil(),
            username: "u".into(),
            display_name: "U".into(),
            is_admin,
            credential,
            reach: crate::auth::Reach::InPerson,
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn req(scopes: &[&str]) -> Vec<String> {
        scopes.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn scopes_expand_and_cannot_escalate() {
        let user = caller(false, Credential::Session, &[]);
        assert_eq!(
            effective_scopes(&user, &req(&["read"]), false).unwrap(),
            ["read"]
        );
        assert_eq!(
            effective_scopes(&user, &req(&["write"]), false).unwrap(),
            ["read", "write"]
        );
        assert!(effective_scopes(&user, &req(&["admin"]), false).is_err());
        assert!(effective_scopes(&user, &req(&[]), false).is_err());
        assert!(effective_scopes(&user, &req(&["root"]), false).is_err());

        let admin = caller(true, Credential::Session, &[]);
        assert_eq!(
            effective_scopes(&admin, &req(&["admin"]), false).unwrap(),
            ["read", "write", "admin"]
        );
        // Defence in depth (tokens are refused before this): a weaker
        // credential can never grant a stronger scope.
        let admin_write = caller(true, Credential::ApiToken, &["read", "write"]);
        assert!(effective_scopes(&admin_write, &req(&["admin"]), false).is_err());
    }

    #[test]
    fn a_key_with_grants_and_no_scopes_gets_the_mcp_only_marker() {
        let user = caller(false, Credential::Session, &[]);
        // Never empty scopes, which would mean full REST access.
        assert_eq!(
            effective_scopes(&user, &req(&[]), true).unwrap(),
            [MCP_ONLY_SCOPE]
        );
        // Both: the REST scopes stay what was asked.
        assert_eq!(
            effective_scopes(&user, &req(&["read"]), true).unwrap(),
            ["read"]
        );
    }

    #[test]
    fn grants_are_validated_deduplicated_and_ordered() {
        assert_eq!(
            effective_grants(&req(&["users.find", "issues.read", "issues.read"]), false).unwrap(),
            ["issues.read", "users.find"]
        );
        assert_eq!(
            effective_grants(&req(&[]), false).unwrap(),
            Vec::<String>::new()
        );
        assert!(effective_grants(&req(&["spaces.include", "issues.read"]), false).is_err());
        assert!(effective_grants(&req(&["spaces.include", "pages.read"]), false).is_ok());
        let errs =
            effective_grants(&req(&["issues.read", "issues.*", "admin"]), false).unwrap_err();
        assert_eq!(errs.len(), 2);
        assert!(errs[0].contains("issues.*"));
    }

    #[test]
    fn only_sessions_manage_credentials() {
        assert!(require_session(&caller(false, Credential::Session, &[])).is_ok());
        assert!(require_session(&caller(true, Credential::ApiToken, &["admin"])).is_err());
    }

    #[test]
    fn preference_defaults() {
        assert_eq!(with_defaults(json!({}), "dark")["theme"], "dark");
        assert_eq!(with_defaults(json!({}), "light")["theme"], "light");
        assert_eq!(
            with_defaults(json!({"theme": "light"}), "dark")["theme"],
            "light"
        );
        assert_eq!(
            with_defaults(json!({"theme": 3, "x": 1}), "dark")["theme"],
            "dark"
        );
        assert_eq!(with_defaults(json!({"x": 1}), "dark")["x"], 1);
    }
}
