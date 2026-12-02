//! Shared user model: the public `User` and compact `UserRef` shapes, lookups,
//! validation, and the create/update primitives the identity API (and SSO
//! provisioning) build on.
//!
//! Other features embed users as [`UserRef`]:
//!
//! ```ignore
//! use oxidocket::users::{self, UserRef};
//! let lead: Option<UserRef> = users::get_ref(&db, project.lead_id).await?;
//! let refs = users::refs_by_ids(&db, &assignee_ids).await?; // HashMap<Uuid, UserRef>
//! ```
//!
//! Every query selects explicit columns (never `*`) so `password_hash` can
//! never end up in a serialized response.

pub mod backfill;
pub mod directory;
pub mod email;
pub mod external;
pub mod resolve;
pub mod sealed;

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::{AuthUser, password},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// The column list matching [`User`], usable in `concat!` for static SQL.
#[macro_export]
macro_rules! user_columns {
    () => {
        "id, username, email_ct, display_name, avatar_url, is_admin, is_active, auth_source, created_at, last_login_at, must_change_password"
    };
}

/// A user account as exposed by the API.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    /// Visible to the user themself and to administrators; `null` otherwise.
    #[sqlx(skip)]
    pub email: Option<String>,
    // The sealed address as stored (decrypted into `email` by `User::reveal`).
    #[serde(skip)]
    #[schema(ignore)]
    email_ct: Option<Vec<u8>>,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub is_admin: bool,
    pub is_active: bool,
    /// `local`, `ldap`, `saml` or `oidc`.
    pub auth_source: String,
    pub created_at: DateTime<Utc>,
    pub last_login_at: Option<DateTime<Utc>>,
    /// Administrators only: how the user can sign in right now, in one word:
    /// `sso`, `password` or `none` (the drawer's "Can't sign in").
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_method: Option<String>,
    /// Administrators only: each way in (local password, or a linked identity
    /// on an enabled provider, with whether it has been used yet).
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_methods: Option<Vec<crate::sso::guards::SignInMethod>>,
    /// The user themself and administrators: the password must be changed
    /// before anything else (set when an administrator hands one out).
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub must_change_password: Option<bool>,
    /// Administrators only, and only while sign-in is blocked by too many
    /// failed attempts (see `api::auth::limiter`).
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockout: Option<crate::api::auth::limiter::Lockout>,
}

/// Warn about an address that does not open, at most once a minute (a wrong
/// key would otherwise log a line per row per request); the count of the
/// ones skipped since is included.
fn warn_unreadable(user_id: Uuid, error: &crate::crypto::SecretError) {
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
    static LAST: AtomicI64 = AtomicI64::new(0);
    static SKIPPED: AtomicU64 = AtomicU64::new(0);
    let now = Utc::now().timestamp();
    let last = LAST.load(Relaxed);
    if now - last >= 60 && LAST.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
        tracing::warn!(
            %user_id, %error, skipped_since_last_warning = SKIPPED.swap(0, Relaxed),
            "stored email does not open (logged at most once a minute)"
        );
    } else {
        SKIPPED.fetch_add(1, Relaxed);
    }
}

impl User {
    /// Decrypt the stored email address into [`email`](Self::email). An address
    /// that does not open (wrong key, damaged row) is shown as `null` and
    /// logged by user id, so one bad row never takes down sign-in, the user
    /// list or the repair of that very row; the health check counts them.
    #[must_use]
    pub fn reveal(mut self, key: &SecretKey) -> Self {
        if let Some(ct) = self.email_ct.take() {
            match email::open(key, self.id, &ct) {
                Ok(address) => self.email = Some(address),
                Err(e) => warn_unreadable(self.id, &e),
            }
        }
        self
    }

    /// Fill in `sign_in_method(s)` for administrators (no-op for others):
    /// they reveal authentication details.
    pub async fn with_sign_in_methods(
        users: Vec<Self>,
        db: &sqlx::PgPool,
        viewer: &AuthUser,
    ) -> ApiResult<Vec<Self>> {
        if !viewer.is_admin {
            return Ok(users);
        }
        let ids: Vec<Uuid> = users.iter().map(|u| u.id).collect();
        let mut methods = crate::sso::guards::sign_in_methods(db, &ids).await?;
        Ok(users
            .into_iter()
            .map(|mut u| {
                let m = methods.remove(&u.id).unwrap_or_default();
                u.sign_in_method = Some(crate::sso::guards::summary(&m).to_owned());
                u.sign_in_methods = Some(m);
                u
            })
            .collect())
    }

    /// Whether `viewer` may see this user's email address and password-change
    /// flag: the user themself and administrators.
    pub fn may_see_private(&self, viewer: &AuthUser) -> bool {
        viewer.is_admin || viewer.id == self.id
    }

    /// Apply the email visibility rule: the address is decrypted only for
    /// the user themself and administrators, and is `null` for everyone else.
    #[must_use]
    pub fn visible_to(mut self, viewer: &AuthUser, key: &SecretKey) -> Self {
        if self.may_see_private(viewer) {
            self.reveal(key)
        } else {
            self.email = None;
            self.email_ct = None;
            self.must_change_password = None;
            self
        }
    }
}

/// Compact user reference for embedding in other resources (assignees,
/// project leads, authors).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema, sqlx::FromRow)]
pub struct UserRef {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
}

impl From<&User> for UserRef {
    fn from(u: &User) -> Self {
        Self {
            id: u.id,
            username: u.username.clone(),
            display_name: u.display_name.clone(),
            avatar_url: u.avatar_url.clone(),
        }
    }
}

/// Decrypt a stored address (`users.email_ct`) of `user_id`, strictly: for the
/// paths where a silent gap would be a wrong result (archives, import matching).
pub fn reveal_email(key: &SecretKey, user_id: Uuid, ct: &[u8]) -> ApiResult<String> {
    email::open(key, user_id, ct).map_err(|e| {
        // Never the address: only whose row it is.
        ApiError::Internal(anyhow::anyhow!("user {user_id}: stored email: {e}"))
    })
}

/// A user by id, with the email address decrypted.
pub async fn find<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    id: Uuid,
) -> ApiResult<Option<User>> {
    Ok(sqlx::query_as::<_, User>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    .map(|u| u.reveal(key)))
}

/// Fetch a user that must exist (404 otherwise).
pub async fn get<'e>(db: impl PgExecutor<'e>, key: &SecretKey, id: Uuid) -> ApiResult<User> {
    find(db, key, id)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))
}

/// 404 unless the user exists (no decryption: for existence checks).
pub async fn require<'e>(db: impl PgExecutor<'e>, id: Uuid) -> ApiResult<()> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)")
        .bind(id)
        .fetch_one(db)
        .await?;
    if exists {
        Ok(())
    } else {
        Err(ApiError::not_found("user"))
    }
}

/// Resolve a path key that is either a UUID or a username.
pub async fn get_by_key(db: &PgPool, secret: &SecretKey, key: &str) -> ApiResult<User> {
    if let Ok(id) = key.parse::<Uuid>() {
        return get(db, secret, id).await;
    }
    // Anything that cannot be a username (NUL, '@', spaces) cannot exist.
    if !username_errors(key).is_empty() {
        return Err(ApiError::not_found("user"));
    }
    sqlx::query_as::<_, User>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE lower(username) = lower($1)"
    ))
    .bind(key)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| ApiError::not_found("user"))
    .map(|u| u.reveal(secret))
}

/// The id of the user a path key (UUID or username) names, without reading
/// anything private (404 if there is none).
pub async fn id_by_key<'e>(db: impl PgExecutor<'e>, key: &str) -> ApiResult<Uuid> {
    if let Ok(id) = key.parse::<Uuid>() {
        return sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?
            .ok_or_else(|| ApiError::not_found("user"));
    }
    if !username_errors(key).is_empty() {
        return Err(ApiError::not_found("user"));
    }
    sqlx::query_scalar("SELECT id FROM users WHERE lower(username) = lower($1)")
        .bind(key)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))
}

/// One [`UserRef`], or `None` for a `None` id or a deleted user.
pub async fn get_ref<'e>(db: impl PgExecutor<'e>, id: Option<Uuid>) -> ApiResult<Option<UserRef>> {
    let Some(id) = id else { return Ok(None) };
    Ok(
        sqlx::query_as("SELECT id, username, display_name, avatar_url FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?,
    )
}

/// Batch-resolve [`UserRef`]s (one query), keyed by id. Missing ids are absent.
pub async fn refs_by_ids<'e>(
    db: impl PgExecutor<'e>,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, UserRef>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<UserRef> = sqlx::query_as(
        "SELECT id, username, display_name, avatar_url FROM users WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

pub const MAX_USERNAME: usize = 64;
pub const MAX_EMAIL: usize = 254;
pub const MAX_DISPLAY_NAME: usize = 100;
pub const MAX_URL: usize = 2048;
/// Upper bound on password input, so hashing cost stays bounded.
pub const MAX_PASSWORD: usize = 1024;

/// Accumulates field errors and turns them into a 422 `ApiError::Validation`.
#[derive(Debug, Default)]
pub struct FieldErrors(BTreeMap<String, Vec<String>>);

impl FieldErrors {
    pub fn add(&mut self, field: &str, messages: impl IntoIterator<Item = String>) {
        let messages: Vec<String> = messages.into_iter().collect();
        if !messages.is_empty() {
            self.0.entry(field.to_owned()).or_default().extend(messages);
        }
    }

    pub fn into_result(self) -> ApiResult<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.0))
        }
    }
}

/// 2–64 characters of letters, digits, `.`, `_` and `-`, starting with a
/// letter or digit. `@` is never allowed, so a username can never collide
/// with an email address at login.
pub fn username_errors(username: &str) -> Vec<String> {
    let mut out = Vec::new();
    let len = username.chars().count();
    if !(2..=MAX_USERNAME).contains(&len) {
        out.push(format!("must be 2 to {MAX_USERNAME} characters"));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        out.push("may only contain letters, digits, '.', '_' and '-'".into());
    }
    if !username.starts_with(|c: char| c.is_ascii_alphanumeric()) && len > 0 {
        out.push("must start with a letter or digit".into());
    }
    out
}

/// NUL can never be stored in Postgres `text`/`jsonb`; reject it at the edge
/// (as 422, or 401 at login) instead of failing in the database.
pub fn has_nul(s: &str) -> bool {
    s.contains('\0')
}

/// Shared check for free-text fields: bounded length (in characters) and no
/// control characters (which includes NUL).
pub fn text_errors(s: &str, min: usize, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let len = s.trim().chars().count();
    if len < min || len > max {
        out.push(if min > 0 {
            format!("must be {min} to {max} characters")
        } else {
            format!("must be at most {max} characters")
        });
    }
    if s.chars().any(char::is_control) {
        out.push("must not contain control characters".into());
    }
    out
}

/// A pragmatic email check: one `@`, non-empty local part, a dotted domain,
/// no whitespace or control characters. Deliverability is the mail server's
/// problem.
pub fn email_errors(email: &str) -> Vec<String> {
    let valid = email.len() <= MAX_EMAIL
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.contains('@')
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if valid {
        Vec::new()
    } else {
        vec!["must be a valid email address".into()]
    }
}

pub fn display_name_errors(name: &str) -> Vec<String> {
    if name.trim().is_empty() {
        return vec!["must not be blank".into()];
    }
    text_errors(name, 1, MAX_DISPLAY_NAME)
}

/// Avatars must be `https://` URLs (allowed by the CSP) or same-origin paths
/// with a single leading slash. Backslashes are refused everywhere: browsers
/// treat `/\host` like `//host`, a protocol-relative URL to another origin.
pub fn avatar_url_errors(url: &str) -> Vec<String> {
    let ok = url.len() <= MAX_URL
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        && (url.starts_with("https://") && url.len() > "https://".len()
            || url.starts_with('/') && !url.starts_with("//"));
    if ok {
        Vec::new()
    } else {
        vec!["must be an https:// URL or a path starting with a single /".into()]
    }
}

/// Password policy plus the hashing-cost cap.
pub fn password_errors(password: &str) -> Vec<String> {
    let mut out = password::policy_violations(password);
    if password.len() > MAX_PASSWORD {
        out.push(format!("must be at most {MAX_PASSWORD} bytes"));
    }
    if has_nul(password) {
        out.push("must not contain NUL characters".into());
    }
    out
}

/// Normalise an optional email: trimmed, empty means "none".
pub fn normalize_email(email: Option<String>) -> Option<String> {
    email
        .map(|e| canonical_email(e.trim()))
        .filter(|e| !e.is_empty())
}

/// An email address with its domain in IDNA ASCII form (lower-cased, UTS-46
/// mapped: `x@ＡＣＭＥ.com` and `x@acme.com` are the same address, as are
/// `bücher.example` and `xn--bcher-kva.example`), so the blind index (see
/// [`email::normalize`]) sees one spelling. The local part is kept as typed. A
/// domain that IDNA rejects is left as is for validation to report.
pub fn canonical_email(email: &str) -> String {
    match email.rsplit_once('@') {
        Some((local, domain)) => match idna::domain_to_ascii(domain) {
            Ok(ascii) if !ascii.is_empty() => format!("{local}@{ascii}"),
            _ => email.to_owned(),
        },
        None => email.to_owned(),
    }
}

/// Map unique-index violations on `users` to field-level 422 errors.
pub fn map_unique_violation(err: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(db) = &err {
        match db.constraint() {
            Some("users_username_key") => {
                return ApiError::invalid("username", "is already taken");
            }
            Some("users_email_bidx_key") => {
                return ApiError::invalid("email", "is already in use");
            }
            _ => {}
        }
    }
    err.into()
}

// ---------------------------------------------------------------------------
// Create / update
// ---------------------------------------------------------------------------

/// A validated password hash, plus the plaintext if it was generated for the
/// caller (to be shown exactly once).
pub struct PasswordChoice {
    pub hash: String,
    pub generated: Option<String>,
}

/// Hash the supplied password, or generate a strong one when `None`.
/// Validation of a supplied password is the caller's job (`password_errors`).
pub async fn choose_password(supplied: Option<String>) -> ApiResult<PasswordChoice> {
    let generated = supplied.is_none().then(generate_password);
    let plain = supplied.or_else(|| generated.clone()).unwrap_or_default();
    Ok(PasswordChoice {
        hash: password::hash(plain).await?,
        generated,
    })
}

/// Letters for generated passwords: lower-case, without look-alikes
/// (`0 o 1 l i`) or `u` (avoids most accidental words). 30 symbols.
const PASSWORD_ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstvwxyz";
const PASSWORD_GROUPS: usize = 6;
const PASSWORD_GROUP_LEN: usize = 5;

/// A password that is easy to read out and type: six groups of five
/// unambiguous characters, e.g. `k7m2q-9xqta-3fzw8-...`. 30 random symbols
/// from an alphabet of 30 is about 147 bits of entropy, far beyond online or
/// offline guessing against Argon2id.
pub fn generate_password() -> String {
    let n = PASSWORD_ALPHABET.len();
    // Rejection sampling keeps every symbol uniformly likely.
    let limit = u8::try_from(256 - 256 % n).unwrap_or(u8::MAX);
    let mut out = String::with_capacity(PASSWORD_GROUPS * (PASSWORD_GROUP_LEN + 1));
    let mut count = 0;
    while count < PASSWORD_GROUPS * PASSWORD_GROUP_LEN {
        let b: u8 = rand::random();
        if b >= limit {
            continue;
        }
        if count > 0 && count % PASSWORD_GROUP_LEN == 0 {
            out.push('-');
        }
        out.push(char::from(PASSWORD_ALPHABET[usize::from(b) % n]));
        count += 1;
    }
    out
}

/// A new local account. Validate first with [`NewUser::validate`].
pub struct NewUser {
    pub username: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub password_hash: String,
    pub is_admin: bool,
    /// Require a password change at the first sign-in.
    pub must_change_password: bool,
}

impl NewUser {
    /// Field errors for the user-supplied parts (and an optional password).
    pub fn validate(
        username: &str,
        email: Option<&str>,
        display_name: Option<&str>,
        password: Option<&str>,
    ) -> ApiResult<()> {
        let mut errs = FieldErrors::default();
        errs.add("username", username_errors(username));
        if let Some(e) = email {
            errs.add("email", email_errors(e));
        }
        if let Some(d) = display_name {
            errs.add("display_name", display_name_errors(d));
        }
        if let Some(p) = password {
            errs.add("password", password_errors(p));
        }
        errs.into_result()
    }

    /// Insert the account, sealing its email address (if any) for its row.
    pub async fn insert<'e>(self, db: impl PgExecutor<'e>, key: &SecretKey) -> ApiResult<User> {
        // The id is bound into the sealed address, so it exists before the row.
        let id = Uuid::now_v7();
        let stored = self.email.as_deref().map(|e| email::seal(key, id, e));
        Ok(self.insert_row(db, id, stored).await?.reveal(key))
    }

    /// [`insert`](Self::insert) for accounts that have no email address (the
    /// `create-admin` command), which need no key.
    pub async fn insert_without_email<'e>(self, db: impl PgExecutor<'e>) -> ApiResult<User> {
        assert!(
            self.email.is_none(),
            "use `insert` for accounts with an email"
        );
        self.insert_row(db, Uuid::now_v7(), None).await
    }

    async fn insert_row<'e>(
        self,
        db: impl PgExecutor<'e>,
        id: Uuid,
        stored: Option<email::Stored>,
    ) -> ApiResult<User> {
        let display_name = self
            .display_name
            .map_or_else(|| self.username.clone(), |d| d.trim().to_owned());
        sqlx::query_as::<_, User>(concat!(
            "INSERT INTO users (id, username, email_ct, email_bidx, display_name, password_hash, is_admin, must_change_password)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING ",
            user_columns!()
        ))
        .bind(id)
        .bind(&self.username)
        .bind(stored.as_ref().map(|s| &s.ct))
        .bind(stored.as_ref().map(|s| &s.bidx))
        .bind(display_name)
        .bind(&self.password_hash)
        .bind(self.is_admin)
        .bind(self.must_change_password)
        .fetch_one(db)
        .await
        .map_err(map_unique_violation)
    }
}

/// A partial update. `None` leaves a field unchanged; for nullable fields
/// `Some(None)` clears it.
#[derive(Debug, Default, Clone, Serialize)]
pub struct UserChanges {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Audited as `"changed"` or `"cleared"`, never as the address.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_email_marker"
    )]
    pub email: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_admin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub must_change_password: Option<bool>,
}

/// The audit log records that an address changed, not the address itself.
/// (serde passes the field by reference, hence the `&Option`.)
#[allow(clippy::ref_option)]
fn serialize_email_marker<S: serde::Serializer>(
    change: &Option<Option<String>>,
    s: S,
) -> Result<S::Ok, S::Error> {
    s.serialize_str(if matches!(change, Some(None)) {
        "cleared"
    } else {
        "changed"
    })
}

impl UserChanges {
    /// Normalise (trim, empty email = none) and validate the profile fields.
    pub fn normalized(mut self) -> ApiResult<Self> {
        self.display_name = self.display_name.map(|d| d.trim().to_owned());
        self.email = self.email.map(normalize_email);
        self.avatar_url = self
            .avatar_url
            .map(|u| u.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()));
        let mut errs = FieldErrors::default();
        if let Some(d) = &self.display_name {
            errs.add("display_name", display_name_errors(d));
        }
        if let Some(Some(e)) = &self.email {
            errs.add("email", email_errors(e));
        }
        if let Some(Some(u)) = &self.avatar_url {
            errs.add("avatar_url", avatar_url_errors(u));
        }
        errs.into_result()?;
        Ok(self)
    }

    pub async fn apply<'e>(
        &self,
        db: impl PgExecutor<'e>,
        key: &SecretKey,
        id: Uuid,
    ) -> ApiResult<User> {
        let stored = self
            .email
            .as_ref()
            .and_then(|e| e.as_deref())
            .map(|e| email::seal(key, id, e));
        // `email = NULL`: a plaintext copy left by an older release is dropped
        // together with the change (see `users::backfill`).
        sqlx::query_as::<_, User>(concat!(
            "UPDATE users SET
                display_name = COALESCE($2, display_name),
                email_ct     = CASE WHEN $3 THEN $4 ELSE email_ct END,
                email_bidx   = CASE WHEN $3 THEN $5 ELSE email_bidx END,
                email        = CASE WHEN $3 THEN NULL ELSE email END,
                avatar_url   = CASE WHEN $6 THEN $7 ELSE avatar_url END,
                is_admin     = COALESCE($8, is_admin),
                is_active    = COALESCE($9, is_active),
                must_change_password = COALESCE($10, must_change_password),
                updated_at   = now()
              WHERE id = $1 RETURNING ",
            user_columns!()
        ))
        .bind(id)
        .bind(&self.display_name)
        .bind(self.email.is_some())
        .bind(stored.as_ref().map(|s| &s.ct))
        .bind(stored.as_ref().map(|s| &s.bidx))
        .bind(self.avatar_url.is_some())
        .bind(self.avatar_url.clone().flatten())
        .bind(self.is_admin)
        .bind(self.is_active)
        .bind(self.must_change_password)
        .fetch_optional(db)
        .await
        .map_err(map_unique_violation)?
        .ok_or_else(|| ApiError::not_found("user"))
        .map(|u| u.reveal(key))
    }
}

/// Revoke every active API token of a user (admin reset, deactivation, or
/// "sign out everywhere"). Returns how many were revoked.
pub async fn revoke_all_tokens<'e>(db: impl PgExecutor<'e>, user_id: Uuid) -> ApiResult<u64> {
    Ok(sqlx::query(
        "UPDATE api_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .execute(db)
    .await?
    .rows_affected())
}

/// Tell open event streams of `user_id` to re-validate their credential now
/// (`token.revoked` or `session.revoked` on the `user:<id>` topic; delivered
/// on commit).
pub async fn announce_revocation(
    conn: &mut sqlx::PgConnection,
    events: &crate::coord::events::Events,
    user_id: Uuid,
    kind: &str,
) -> ApiResult<()> {
    let event = crate::coord::events::Event::new(
        format!("user:{user_id}"),
        kind,
        serde_json::json!({ "user_id": user_id }),
    );
    events.publish(&mut *conn, &event).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::needless_pass_by_value)]
    fn ok(errors: Vec<String>) -> bool {
        errors.is_empty()
    }

    #[test]
    fn usernames() {
        assert!(ok(username_errors("alice")));
        assert!(ok(username_errors("a.b_c-9")));
        assert!(!ok(username_errors("a")));
        assert!(!ok(username_errors("alice@example.com")));
        assert!(!ok(username_errors("-alice")));
        assert!(!ok(username_errors("al ice")));
        assert!(!ok(username_errors("ad\0min")));
        assert!(!ok(username_errors(&"x".repeat(65))));
    }

    #[test]
    fn email_domains_become_ascii() {
        assert_eq!(canonical_email("x@ＡＣＭＥ.com"), "x@acme.com");
        assert_eq!(
            canonical_email("Anna@Bücher.Example"),
            "Anna@xn--bcher-kva.example"
        );
        assert_eq!(canonical_email("no-at-sign"), "no-at-sign");
        assert_eq!(normalize_email(Some("  ".into())), None);
    }

    #[test]
    fn emails() {
        assert!(ok(email_errors("a@b.co")));
        for bad in [
            "", "a", "a@b", "@b.co", "a@@b.co", "a b@c.co", "a@.co", "a@b.", "a\0@b.co",
        ] {
            assert!(!ok(email_errors(bad)), "{bad}");
        }
    }

    #[test]
    fn avatar_urls() {
        assert!(ok(avatar_url_errors("https://x.test/a.png")));
        assert!(ok(avatar_url_errors("/api/v1/attachments/1")));
        for bad in [
            "http://x.test/a.png",
            "javascript:alert(1)",
            "//evil.test/a",
            "/\\evil.test/a",
            "https://x.test\\@evil.test",
            "https://",
        ] {
            assert!(!ok(avatar_url_errors(bad)), "{bad}");
        }
    }

    #[test]
    fn text_fields_and_passwords() {
        assert!(!ok(display_name_errors("   ")));
        assert!(ok(display_name_errors("Zoë 🚀 管理者")));
        assert!(!ok(display_name_errors("A\0B")));
        assert!(!ok(display_name_errors(&"x".repeat(MAX_DISPLAY_NAME + 1))));
        assert!(ok(text_errors("ci token", 1, 100)));
        assert!(!ok(text_errors("", 1, 100)));
        assert!(!ok(text_errors("t\0", 1, 100)));
        assert!(!ok(password_errors(&"x".repeat(MAX_PASSWORD + 1))));
        assert!(!ok(password_errors("long enough\0pass")));
        assert!(ok(password_errors("long enough pass")));
        assert!(has_nul("a\0") && !has_nul("a"));
    }
}
