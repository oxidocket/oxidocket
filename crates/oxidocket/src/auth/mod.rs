// SPDX-License-Identifier: MPL-2.0

//! Request authentication (who is calling) — the shared core every feature uses.
//!
//! Two credentials are accepted:
//! * `Authorization: Bearer odk_...` — personal access tokens (API clients, CLI).
//! * `oxidocket_session` cookie — browser sessions, issued by the login flows.
//!
//! Administrator endpoints ([`AdminUser`]) also accept the operator's
//! [`master_key`], which belongs to no user.
//!
//! Cookie-authenticated requests with unsafe methods must carry the
//! `X-Requested-With: oxidocket` header. Browsers cannot attach custom headers
//! cross-origin without a CORS preflight (which we never grant), so this blocks
//! CSRF on top of `SameSite=Lax`.
//!
//! Login flows (local, LDAP, SAML, OIDC) live in `crate::api::auth` and its
//! submodules; they all end by calling [`session::create`].

pub mod authz;
pub mod grants;
pub mod master_key;
pub mod password;
pub mod session;
pub mod token;
pub mod token_policy;

use axum::{
    extract::{FromRequestParts, OptionalFromRequestParts},
    http::{Method, header, request::Parts},
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use uuid::Uuid;

use self::grants::Grant;
use crate::{audit::Actor, connections, error::ApiError, state::AppState};

pub const SESSION_COOKIE: &str = "oxidocket_session";
pub const CSRF_HEADER: &str = "x-requested-with";
pub const CSRF_VALUE: &str = "oxidocket";
/// The user the web UI is showing, sent on unsafe requests. With a session
/// credential, a different value means another tab switched accounts in this
/// browser: the write is refused (409 `identity_changed`) rather than saved
/// as someone the page does not show. Optional; API tokens ignore it.
pub const DISPLAYED_USER_HEADER: &str = "x-oxidocket-user";

/// How the current request authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Credential {
    Session,
    ApiToken,
    /// A tool of the `/mcp` endpoint, with an API token that has the grant
    /// for it.
    Tool,
}

/// How far a caller reaches into personal spaces (see `space_role_of` in
/// migration 1006). Set once, where a credential becomes an [`AuthUser`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Someone who is signed on. An administrator can also read the spaces
    /// that they opened for an hour.
    InPerson,
    /// A token with `spaces.include`: the spaces its owner can open, but not
    /// by that hour.
    Token,
    /// Any other token: there are no personal spaces for it.
    None,
}

impl Reach {
    /// As the SQL functions take it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InPerson => "in_person",
            Self::Token => "token",
            Self::None => "none",
        }
    }
}

// Written out: a derived type is looked up by its name, which takes each new
// connection a statement more, and this is bound in nearly every request.
impl sqlx::Type<sqlx::Postgres> for Reach {
    fn type_info() -> sqlx::postgres::PgTypeInfo {
        <str as sqlx::Type<sqlx::Postgres>>::type_info()
    }
}

impl sqlx::Encode<'_, sqlx::Postgres> for Reach {
    fn encode_by_ref(
        &self,
        buf: &mut sqlx::postgres::PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        <&str as sqlx::Encode<'_, sqlx::Postgres>>::encode(self.as_str(), buf)
    }
}

/// Who is asking, for all that depends on what they can see.
#[derive(Debug, Clone, Copy)]
pub struct Viewer {
    pub user_id: Uuid,
    pub reach: Reach,
}

impl Viewer {
    /// What this person can see when they are signed on.
    pub fn in_person(user_id: Uuid) -> Self {
        Self {
            user_id,
            reach: Reach::InPerson,
        }
    }
}

impl From<&AuthUser> for Viewer {
    fn from(user: &AuthUser) -> Self {
        user.viewer()
    }
}

/// The authenticated caller. Add it as a handler argument to require auth;
/// use `Option<AuthUser>` for endpoints that also serve anonymous callers.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub is_admin: bool,
    pub credential: Credential,
    pub reach: Reach,
    /// Scopes of the API token (empty = full access of the user). Sessions
    /// always have full access.
    pub scopes: Vec<String>,
}

impl AuthUser {
    /// An agent acts for the user, not the user in person.
    pub fn is_tool(&self) -> bool {
        self.credential == Credential::Tool
    }

    pub fn viewer(&self) -> Viewer {
        Viewer {
            user_id: self.id,
            reach: self.reach,
        }
    }

    pub fn require_admin(&self) -> Result<(), ApiError> {
        if self.is_admin {
            Ok(())
        } else {
            Err(ApiError::forbidden("administrator privileges required"))
        }
    }

    /// Token scopes: `read` allows only safe methods; empty scopes or `write`
    /// allow everything the user can do; `admin` is needed for admin APIs via token.
    pub fn has_scope(&self, scope: &str) -> bool {
        self.credential == Credential::Session
            || self.scopes.is_empty()
            || self.scopes.iter().any(|s| s == scope)
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    token_id: Uuid,
    #[sqlx(flatten)]
    names: crate::users::name::SealedNames,
    is_admin: bool,
    scopes: Vec<String>,
    mcp_grants: Vec<String>,
    must_change_password: bool,
}

/// A bearer token that passed every check: it exists, is neither revoked nor
/// expired, and its owner is active. The one place that validates API keys,
/// shared by the REST extractors and the `/mcp` endpoint.
#[derive(Debug, Clone)]
pub struct TokenIdentity {
    pub token_id: Uuid,
    /// The owner, as the key's REST scopes see them.
    pub user: AuthUser,
    /// What the key may do on `/mcp` (unknown stored values are dropped).
    pub grants: Vec<Grant>,
    /// The owner must change their password before anything else.
    pub must_change_password: bool,
}

/// What makes a token usable: found by one of its digests, an active owner,
/// not revoked, not expired. One text for both ways of reading it.
macro_rules! usable_token {
    () => {
        concat!(
            "t.token_hash = ANY($1) AND u.id = t.user_id AND u.is_active AND ",
            token_policy::active!()
        )
    };
}

/// The columns of [`Row`].
macro_rules! token_columns {
    () => {
        "t.id AS token_id, u.id, u.username_ct, u.display_name_ct, u.avatar_url_ct, u.is_admin, t.scopes,
                t.mcp_grants, u.must_change_password"
    };
}

/// Validate a raw bearer token. With `touch` the use is recorded
/// (`last_used_at`); the in-process calls of one `/mcp` request do not, since
/// the request itself already did. A presented but invalid token is an
/// error, never a silent anonymous fallback. The master admin API key is
/// refused here (403), before the database is asked: it has no user.
pub async fn validate_token(
    state: &AppState,
    raw: &str,
    touch: bool,
) -> Result<TokenIdentity, ApiError> {
    master_key::refuse(state, raw)?;
    let sql = if touch {
        concat!(
            "UPDATE api_tokens t SET last_used_at = now() FROM users u WHERE ",
            usable_token!(),
            " RETURNING ",
            token_columns!()
        )
    } else {
        concat!(
            "SELECT ",
            token_columns!(),
            " FROM api_tokens t JOIN users u ON u.id = t.user_id WHERE ",
            usable_token!()
        )
    };
    let row: Option<Row> = sqlx::query_as(sql)
        .bind(token::lookup_hashes(raw))
        .fetch_optional(&state.db)
        .await?;
    let Some(row) = row else {
        return Err(ApiError::Unauthenticated);
    };
    let names = crate::users::open_names(&state.config.secret_key, &row.names);
    let grants: Vec<Grant> = row
        .mcp_grants
        .iter()
        .filter_map(|g| Grant::parse(g))
        .collect();
    Ok(TokenIdentity {
        token_id: row.token_id,
        user: AuthUser {
            id: names.id,
            username: names.username,
            display_name: names.display_name,
            is_admin: row.is_admin,
            credential: Credential::ApiToken,
            reach: if grants.contains(&Grant::SpacesInclude) {
                Reach::Token
            } else {
                Reach::None
            },
            scopes: row.scopes,
        },
        grants,
        must_change_password: row.must_change_password,
    })
}

impl TokenIdentity {
    /// The caller of an in-process `/mcp` request: only if the request's
    /// [`grants::McpGrant`] names this very token, the token still holds the
    /// grant, and the request is a route that grant covers. The owner then
    /// acts with the REST rights their role gives them; the key's REST scopes
    /// play no part, so the user carries none.
    fn into_mcp_caller(self, mcp: &grants::McpGrant, parts: &Parts) -> Result<AuthUser, ApiError> {
        let matched = parts
            .extensions
            .get::<axum::extract::MatchedPath>()
            .map(axum::extract::MatchedPath::as_str);
        let ok = mcp.token_id() == self.token_id
            && self.grants.contains(&mcp.grant())
            && matched.is_some_and(|m| mcp.grant().permits(&parts.method, m));
        if !ok {
            return Err(ApiError::forbidden(
                "this key was not granted this operation on /mcp",
            ));
        }
        Ok(AuthUser {
            credential: Credential::Tool,
            scopes: vec![grants::MCP_ONLY_SCOPE.to_owned()],
            ..self.user
        })
    }
}

/// The raw `Authorization: Bearer` token of a request, if any.
pub fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// GET, HEAD and OPTIONS: requests that must not change anything.
pub fn is_safe(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// What an account that must change its password may still do: read who it
/// is and its preferences (the UI needs both to render the change step) and
/// change the password. Signing out needs no authentication. The session
/// probe returns the same body as `GET /me` and is how the UI loads it.
const PASSWORD_CHANGE_ALLOWED: [(Method, &str); 5] = [
    (Method::GET, "/api/v1/me"),
    (Method::GET, "/api/v1/auth/session"),
    (Method::GET, "/api/v1/me/preferences"),
    (Method::PUT, "/api/v1/me/preferences"),
    (Method::POST, "/api/v1/me/password"),
];

fn require_password_changed(parts: &Parts, must_change: bool) -> Result<(), ApiError> {
    if !must_change {
        return Ok(());
    }
    // Nested routers see a stripped URI; the original one has the full path.
    let path = parts
        .extensions
        .get::<axum::extract::OriginalUri>()
        .map_or_else(|| parts.uri.path(), |u| u.0.path());
    if PASSWORD_CHANGE_ALLOWED
        .iter()
        .any(|(m, p)| *m == parts.method && *p == path)
    {
        Ok(())
    } else {
        Err(ApiError::PasswordChangeRequired)
    }
}

async fn authenticate(parts: &Parts, state: &AppState) -> Result<Option<AuthUser>, ApiError> {
    if let Some(raw) = bearer(&parts.headers) {
        let internal = parts.extensions.get::<grants::McpGrant>().is_some();
        let ident = validate_token(state, raw, !internal).await?;
        require_password_changed(parts, ident.must_change_password)?;
        if let Some(mcp) = parts.extensions.get::<grants::McpGrant>() {
            return ident.into_mcp_caller(mcp, parts).map(Some);
        }
        // A key made for `/mcp` has no REST access at all, not even to read.
        if grants::is_mcp_only(&ident.user.scopes) {
            return Err(ApiError::forbidden(
                "this API key can only be used on the /mcp endpoint",
            ));
        }
        let user = ident.user;
        if !is_safe(&parts.method) && !user.has_scope("write") {
            return Err(ApiError::forbidden("this token is read-only"));
        }
        return Ok(Some(user));
    }

    let jar = CookieJar::from_headers(&parts.headers);
    let Some(cookie) = jar.get(SESSION_COOKIE) else {
        return Ok(None);
    };
    let Some(row) = session::lookup(&state.db, &state.config.secret_key, cookie.value()).await?
    else {
        return Ok(None);
    };
    if !is_safe(&parts.method)
        && parts.headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok()) != Some(CSRF_VALUE)
    {
        return Err(ApiError::forbidden(
            "missing X-Requested-With: oxidocket header (CSRF protection)",
        ));
    }
    if !is_safe(&parts.method)
        && let Some(shown) = parts.headers.get(DISPLAYED_USER_HEADER)
        && shown.to_str().ok().and_then(|v| Uuid::try_parse(v).ok()) != Some(row.id)
    {
        return Err(ApiError::IdentityChanged);
    }
    require_password_changed(parts, row.must_change_password)?;
    Ok(Some(AuthUser {
        id: row.id,
        username: row.username,
        display_name: row.display_name,
        is_admin: row.is_admin,
        credential: Credential::Session,
        reach: Reach::InPerson,
        scopes: Vec::new(),
    }))
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(user.clone());
        }
        let user = authenticate(parts, state)
            .await?
            .ok_or(ApiError::Unauthenticated)?;
        connections::admit(&parts.extensions, user.id).await?;
        parts.extensions.insert(user.clone());
        Ok(user)
    }
}

impl OptionalFromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(Some(user.clone()));
        }
        let user = authenticate(parts, state).await?;
        if let Some(u) = &user {
            connections::admit(&parts.extensions, u.id).await?;
            parts.extensions.insert(u.clone());
        }
        Ok(user)
    }
}

/// Extractor for endpoints that need an administrator's own account, because
/// what they do belongs to a user (uploads and exports). Requires an
/// administrator (and, for tokens, the `admin` scope); the master admin API
/// key gets a 403. Prefer [`AdminUser`].
#[derive(Debug, Clone)]
pub struct AdminAccount(pub AuthUser);

impl FromRequestParts<AppState> for AdminAccount {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user =
            <AuthUser as FromRequestParts<AppState>>::from_request_parts(parts, state).await?;
        user.require_admin()?;
        if !user.has_scope("admin") {
            return Err(ApiError::forbidden("this token lacks the admin scope"));
        }
        Ok(Self(user))
    }
}

impl std::ops::Deref for AdminAccount {
    type Target = AuthUser;
    fn deref(&self) -> &AuthUser {
        &self.0
    }
}

/// Extractor that requires administrator rights: an administrator (see
/// [`AdminAccount`]) or the master admin API key ([`master_key`]).
///
/// It does not deref to a user, since there may be none. Write audit entries
/// with `admin.actor().entry(..)`, which records either kind of caller.
#[derive(Debug, Clone)]
pub enum AdminUser {
    User(AuthUser),
    MasterKey,
}

impl AdminUser {
    /// Whose turn it is when they have a password hashed.
    pub fn hashes(&self) -> password::By<'static> {
        match self {
            Self::User(user) => password::By::Person(user.id),
            Self::MasterKey => password::By::SERVER,
        }
    }

    /// Who to record as the author of a change.
    pub fn actor(&self) -> Actor {
        match self {
            Self::User(user) => Actor::User(user.id),
            Self::MasterKey => Actor::MasterKey,
        }
    }

    /// Whether what this caller reads has personal spaces, and traces of them,
    /// in it: see `spaces::admin::knows_spaces`.
    pub fn knows_spaces(&self) -> bool {
        crate::spaces::admin::knows_spaces(self.user().map(AuthUser::viewer))
    }

    /// The administrator's account, if the caller has one.
    pub fn user(&self) -> Option<&AuthUser> {
        match self {
            Self::User(user) => Some(user),
            Self::MasterKey => None,
        }
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if bearer(&parts.headers).is_some_and(|raw| master_key::is_master_key(state, raw)) {
            connections::admit(&parts.extensions, Uuid::nil()).await?;
            return Ok(Self::MasterKey);
        }
        let AdminAccount(user) = AdminAccount::from_request_parts(parts, state).await?;
        Ok(Self::User(user))
    }
}
