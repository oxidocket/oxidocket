// SPDX-License-Identifier: MPL-2.0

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

pub mod directory;
pub mod email;
pub mod external;
pub mod name;
pub mod resolve;
pub mod sealed;

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::{
        AuthUser,
        password::{self, By},
    },
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// The column list matching [`UserRow`], usable in `concat!` for static SQL.
#[macro_export]
macro_rules! user_columns {
    () => {
        "id, username_ct, email_ct, display_name_ct, avatar_url_ct, is_admin, is_active, auth_source, created_at, last_login_at, must_change_password"
    };
}

/// The columns of a `LEFT JOIN users <alias>` that a [`UserRef`] is made of,
/// selected sealed (`<prefix>_id`, `<prefix>_username_ct`,
/// `<prefix>_display_name_ct`, `<prefix>_avatar_url_ct`). Open them with
/// [`user_ref`].
#[macro_export]
macro_rules! user_ref_columns {
    ($alias:literal, $prefix:literal) => {
        concat!(
            $alias,
            ".id AS ",
            $prefix,
            "_id, ",
            $alias,
            ".username_ct AS ",
            $prefix,
            "_username_ct, ",
            $alias,
            ".display_name_ct AS ",
            $prefix,
            "_display_name_ct, ",
            $alias,
            ".avatar_url_ct AS ",
            $prefix,
            "_avatar_url_ct"
        )
    };
}

/// A user account as exposed by the API. Read from the database as a
/// [`UserRow`], which holds the sealed columns.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    /// Visible to the user themself and to administrators; `null` otherwise.
    pub email: Option<String>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_method: Option<String>,
    /// Administrators only: each way in (local password, or a linked identity
    /// on an enabled provider, with whether it has been used yet).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_methods: Option<Vec<crate::sso::guards::SignInMethod>>,
    /// The user themself and administrators: the password must be changed
    /// before anything else (set when an administrator hands one out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub must_change_password: Option<bool>,
    /// Administrators only, and only while sign-in is blocked by too many
    /// failed attempts (see `api::auth::limiter`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockout: Option<crate::api::auth::limiter::Lockout>,
}

/// A `users` row as stored: names and address sealed. [`reveal`](Self::reveal)
/// or [`visible_to`](Self::visible_to) decrypts it into a [`User`], so a row
/// can never be serialised with ciphertext or with names left out.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserRow {
    id: Uuid,
    username_ct: Option<Vec<u8>>,
    email_ct: Option<Vec<u8>>,
    display_name_ct: Option<Vec<u8>>,
    avatar_url_ct: Option<Vec<u8>>,
    is_admin: bool,
    is_active: bool,
    auth_source: String,
    created_at: DateTime<Utc>,
    last_login_at: Option<DateTime<Utc>>,
    must_change_password: bool,
}

/// Warn about a stored value that does not open, at most once a minute (a
/// wrong key would otherwise log a line per row per request); the count of the
/// ones skipped since is included.
fn warn_unreadable(user_id: Uuid, what: &str, error: &crate::crypto::SecretError) {
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
    static LAST: AtomicI64 = AtomicI64::new(0);
    static SKIPPED: AtomicU64 = AtomicU64::new(0);
    let now = Utc::now().timestamp();
    let last = LAST.load(Relaxed);
    if now - last >= 60 && LAST.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
        tracing::warn!(
            %user_id, %error, skipped_since_last_warning = SKIPPED.swap(0, Relaxed),
            "stored {what} does not open (logged at most once a minute)"
        );
    } else {
        SKIPPED.fetch_add(1, Relaxed);
    }
}

/// What is shown for a user whose names do not open (wrong key, damaged row,
/// or sealed by neither pod yet): nothing identifying, and stable, so one bad
/// row never takes down a list or the repair of that very row.
fn unreadable_names(id: Uuid) -> name::Names {
    name::Names {
        id,
        username: id.to_string(),
        display_name: "(unreadable)".to_owned(),
        avatar_url: None,
    }
}

/// Open a user's sealed names, falling back to [`unreadable_names`] (and
/// logging, rate limited, by user id only).
pub fn open_names(key: &SecretKey, sealed: &name::SealedNames) -> name::Names {
    sealed.open(key).unwrap_or_else(|e| {
        warn_unreadable(sealed.id, "user names", &e);
        unreadable_names(sealed.id)
    })
}

/// The [`UserRef`] of the sealed columns of a `LEFT JOIN users` (see
/// [`user_ref_columns!`]); `None` when there is no such user.
pub fn user_ref(
    key: &SecretKey,
    id: Option<Uuid>,
    username_ct: Option<Vec<u8>>,
    display_name_ct: Option<Vec<u8>>,
    avatar_url_ct: Option<Vec<u8>>,
) -> Option<UserRef> {
    let id = id?;
    Some(
        open_names(
            key,
            &name::SealedNames {
                id,
                username_ct,
                display_name_ct,
                avatar_url_ct,
            },
        )
        .into(),
    )
}

impl UserRow {
    fn into_user(self, key: &SecretKey, email: Option<String>, private: bool) -> User {
        let names = open_names(
            key,
            &name::SealedNames {
                id: self.id,
                username_ct: self.username_ct,
                display_name_ct: self.display_name_ct,
                avatar_url_ct: self.avatar_url_ct,
            },
        );
        User {
            id: self.id,
            username: names.username,
            email,
            display_name: names.display_name,
            avatar_url: names.avatar_url,
            is_admin: self.is_admin,
            is_active: self.is_active,
            auth_source: self.auth_source,
            created_at: self.created_at,
            last_login_at: self.last_login_at,
            sign_in_method: None,
            sign_in_methods: None,
            must_change_password: private.then_some(self.must_change_password),
            lockout: None,
        }
    }

    fn open_email(&self, key: &SecretKey) -> Option<String> {
        let ct = self.email_ct.as_deref()?;
        match email::open(key, self.id, ct) {
            Ok(address) => Some(address),
            Err(e) => {
                warn_unreadable(self.id, "email", &e);
                None
            }
        }
    }

    /// Decrypt everything, the address included. An address that does not
    /// open (wrong key, damaged row) is shown as `null` and logged by user id.
    #[must_use]
    pub fn reveal(self, key: &SecretKey) -> User {
        let email = self.open_email(key);
        self.into_user(key, email, true)
    }

    /// Apply the email visibility rule: the address (and the password-change
    /// flag) is shown only to the user themself and to administrators.
    #[must_use]
    pub fn visible_to(self, viewer: &AuthUser, key: &SecretKey) -> User {
        if viewer.is_admin || viewer.id == self.id {
            self.reveal(key)
        } else {
            self.into_user(key, None, false)
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    /// This user's names, decrypted.
    pub fn names(&self, key: &SecretKey) -> name::Names {
        open_names(
            key,
            &name::SealedNames {
                id: self.id,
                username_ct: self.username_ct.clone(),
                display_name_ct: self.display_name_ct.clone(),
                avatar_url_ct: self.avatar_url_ct.clone(),
            },
        )
    }
}

impl User {
    /// Fill in `sign_in_method(s)`. They reveal authentication details: only for
    /// responses to administrators.
    pub async fn with_sign_in_methods(
        users: Vec<Self>,
        db: impl PgExecutor<'_>,
    ) -> ApiResult<Vec<Self>> {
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
}

/// Compact user reference for embedding in other resources (assignees,
/// project leads, authors).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UserRef {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
}

impl UserRef {
    /// The order people are listed in where no other is asked for:
    /// `(lower(display name), id)`. Display names are encrypted, so lists
    /// sort after decrypting (`ORDER BY lower(display_name)` is gone).
    pub fn display_order(a: &Self, b: &Self) -> std::cmp::Ordering {
        (a.display_name.to_lowercase(), a.id).cmp(&(b.display_name.to_lowercase(), b.id))
    }
}

impl From<name::Names> for UserRef {
    fn from(n: name::Names) -> Self {
        Self {
            id: n.id,
            username: n.username,
            display_name: n.display_name,
            avatar_url: n.avatar_url,
        }
    }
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

/// Decrypt a user's sealed names, strictly: for the paths where a silent gap
/// would be a wrong result (archives, import matching).
pub fn reveal_names(key: &SecretKey, sealed: &name::SealedNames) -> ApiResult<name::Names> {
    sealed.open(key).map_err(|e| {
        // Never the names: only whose row it is.
        ApiError::Internal(anyhow::anyhow!("user {}: stored names: {e}", sealed.id))
    })
}

/// The stored row of a user by id.
pub async fn row<'e>(db: impl PgExecutor<'e>, id: Uuid) -> ApiResult<Option<UserRow>> {
    Ok(sqlx::query_as::<_, UserRow>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?)
}

/// A user by id, with the email address decrypted.
pub async fn find<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    id: Uuid,
) -> ApiResult<Option<User>> {
    Ok(row(db, id).await?.map(|u| u.reveal(key)))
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

/// The row of the user with this username (any case), if there is one.
pub async fn row_by_username<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    username: &str,
) -> ApiResult<Option<UserRow>> {
    Ok(sqlx::query_as::<_, UserRow>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE username_bidx = $1"
    ))
    .bind(name::username_index(key, username).as_slice())
    .fetch_optional(db)
    .await?)
}

/// The id of the user with this username (any case), if there is one.
pub async fn id_by_username<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    username: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM users WHERE username_bidx = $1")
        .bind(name::username_index(key, username).as_slice())
        .fetch_optional(db)
        .await
}

/// Resolve a path key that is either a UUID or a username to the stored row.
pub async fn get_by_key(db: &PgPool, secret: &SecretKey, key: &str) -> ApiResult<UserRow> {
    if let Ok(id) = key.parse::<Uuid>() {
        return row(db, id)
            .await?
            .ok_or_else(|| ApiError::not_found("user"));
    }
    // Anything that cannot be a username (NUL, '@', spaces) cannot exist.
    if !username_errors(key).is_empty() {
        return Err(ApiError::not_found("user"));
    }
    row_by_username(db, secret, key)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))
}

/// The id of the user a path key (UUID or username) names, without reading
/// anything private (404 if there is none).
pub async fn id_by_key<'e>(
    db: impl PgExecutor<'e>,
    secret: &SecretKey,
    key: &str,
) -> ApiResult<Uuid> {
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
    id_by_username(db, secret, key)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))
}

/// One [`UserRef`], or `None` for a `None` id or a deleted user.
pub async fn get_ref<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    id: Option<Uuid>,
) -> ApiResult<Option<UserRef>> {
    let Some(id) = id else { return Ok(None) };
    let sealed: Option<name::SealedNames> = sqlx::query_as(
        "SELECT id, username_ct, display_name_ct, avatar_url_ct FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(sealed.map(|s| open_names(key, &s).into()))
}

/// The user refs of sealed rows, opened and in [`UserRef::display_order`].
pub fn refs_in_display_order(key: &SecretKey, rows: &[name::SealedNames]) -> Vec<UserRef> {
    let mut refs: Vec<UserRef> = rows.iter().map(|r| open_names(key, r).into()).collect();
    refs.sort_by(UserRef::display_order);
    refs
}

/// The active users among `ids`, in the order of `ids`, at most `limit`
/// (the ids come from the directory, which knows names but not who is active).
pub async fn active_in_order<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    ids: &[Uuid],
    limit: i64,
) -> ApiResult<Vec<UserRef>> {
    let rows: Vec<name::SealedNames> = sqlx::query_as(
        "SELECT u.id, u.username_ct, u.display_name_ct, u.avatar_url_ct
           FROM users u JOIN unnest($1::uuid[]) WITH ORDINALITY AS o(oid, ord) ON o.oid = u.id
          WHERE u.is_active ORDER BY o.ord LIMIT $2",
    )
    .bind(ids)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(|r| open_names(key, r).into()).collect())
}

/// Batch-resolve [`UserRef`]s (one query), keyed by id. Missing ids are absent.
pub async fn refs_by_ids<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, UserRef>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<name::SealedNames> = sqlx::query_as(
        "SELECT id, username_ct, display_name_ct, avatar_url_ct FROM users WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| (r.id, open_names(key, r).into()))
        .collect())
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
            // The second: a personal space has the name, or it is held.
            Some("users_username_bidx_key" | "space_names_taken") => {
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
pub async fn choose_password(by: By<'_>, supplied: Option<String>) -> ApiResult<PasswordChoice> {
    let generated = supplied.is_none().then(generate_password);
    let plain = supplied.or_else(|| generated.clone()).unwrap_or_default();
    Ok(PasswordChoice {
        hash: password::hash(by, plain).await?,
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

    /// Insert the account, sealing its names and its email address (if any)
    /// for its row.
    pub async fn insert<'e>(self, db: impl PgExecutor<'e>, key: &SecretKey) -> ApiResult<User> {
        // The id is bound into every sealed value, so it exists before the row.
        let id = Uuid::now_v7();
        let stored = self.email.as_deref().map(|e| email::seal(key, id, e));
        let display_name = self
            .display_name
            .as_ref()
            .map_or_else(|| self.username.clone(), |d| d.trim().to_owned());
        let names = name::seal(key, id, &self.username, &display_name, None);
        Ok(self.insert_row(db, id, stored, &names).await?.reveal(key))
    }

    async fn insert_row<'e>(
        self,
        db: impl PgExecutor<'e>,
        id: Uuid,
        stored: Option<email::Stored>,
        names: &name::Sealed,
    ) -> ApiResult<UserRow> {
        sqlx::query_as::<_, UserRow>(concat!(
            "INSERT INTO users (id, username_ct, username_bidx, email_ct, email_bidx,
                                display_name_ct, password_hash, is_admin, must_change_password)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING ",
            user_columns!()
        ))
        .bind(id)
        .bind(&names.username.ct)
        .bind(&names.username.bidx)
        .bind(stored.as_ref().map(|s| &s.ct))
        .bind(stored.as_ref().map(|s| &s.bidx))
        .bind(&names.display_name)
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
///
/// Serialised (as the audit payload's `changes`) it records *that* a name,
/// address or avatar changed, never the value: see [`UserChanges::audit_data`].
#[derive(Debug, Default, Clone, Serialize)]
pub struct UserChanges {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_changed_marker"
    )]
    pub display_name: Option<String>,
    /// Audited as `"changed"` or `"cleared"`, never as the address.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_cleared_marker"
    )]
    pub email: Option<Option<String>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_cleared_marker"
    )]
    pub avatar_url: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_admin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub must_change_password: Option<bool>,
}

/// The audit log records that a name changed, not the name itself.
#[allow(clippy::ref_option)]
fn serialize_changed_marker<S: serde::Serializer>(
    _: &Option<String>,
    s: S,
) -> Result<S::Ok, S::Error> {
    s.serialize_str("changed")
}

/// The audit log records that an address or avatar changed, not its value.
/// (serde passes the field by reference, hence the `&Option`.)
#[allow(clippy::ref_option)]
fn serialize_cleared_marker<S: serde::Serializer>(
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

    /// The audit payload of these changes: the fields that changed (as
    /// markers) and, for a rename, the old and new display name sealed inside
    /// the payload (`display_name_from`, `display_name_to`: see
    /// [`crate::audit`]). `before` is the user as they were.
    #[must_use]
    pub fn audit_data(&self, key: &SecretKey, before: &User) -> serde_json::Value {
        let data = serde_json::json!({ "changes": self });
        match &self.display_name {
            Some(new) if *new != before.display_name => crate::audit::seal_fields(
                key,
                data,
                &[
                    ("display_name_from", Some(&before.display_name)),
                    ("display_name_to", Some(new)),
                ],
            ),
            _ => data,
        }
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
        let display_name = self
            .display_name
            .as_deref()
            .map(|d| name::DISPLAY_NAME.seal(key, id, d));
        let avatar_url = self
            .avatar_url
            .as_ref()
            .and_then(|u| u.as_deref())
            .map(|u| name::AVATAR_URL.seal(key, id, u));
        sqlx::query_as::<_, UserRow>(concat!(
            "UPDATE users SET
                display_name_ct = CASE WHEN $2 THEN $3 ELSE display_name_ct END,
                email_ct        = CASE WHEN $4 THEN $5 ELSE email_ct END,
                email_bidx      = CASE WHEN $4 THEN $6 ELSE email_bidx END,
                avatar_url_ct   = CASE WHEN $7 THEN $8 ELSE avatar_url_ct END,
                is_admin        = COALESCE($9, is_admin),
                is_active       = COALESCE($10, is_active),
                must_change_password = COALESCE($11, must_change_password),
                updated_at      = now()
              WHERE id = $1 RETURNING ",
            user_columns!()
        ))
        .bind(id)
        .bind(display_name.is_some())
        .bind(&display_name)
        .bind(self.email.is_some())
        .bind(stored.as_ref().map(|s| &s.ct))
        .bind(stored.as_ref().map(|s| &s.bidx))
        .bind(self.avatar_url.is_some())
        .bind(&avatar_url)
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

/// Revoke every API token of a user, also expired ones (admin reset,
/// deactivation, or "sign out everywhere"). Returns how many were revoked.
pub async fn revoke_all_tokens(conn: &mut sqlx::PgConnection, user_id: Uuid) -> ApiResult<u64> {
    // By id, like everyone who locks several tokens (docs/ARCHITECTURE.md).
    sqlx::query(
        "SELECT 1 FROM api_tokens WHERE user_id = $1 AND revoked_at IS NULL ORDER BY id FOR UPDATE",
    )
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    // A revoked token is never shown again: its name (tokenised, `crate::pi`)
    // goes with it.
    let revoked: i64 = sqlx::query_scalar(
        "WITH revoked AS (
             UPDATE api_tokens SET revoked_at = now()
              WHERE user_id = $1 AND revoked_at IS NULL RETURNING id),
         gone AS (
             DELETE FROM pi_values WHERE owner_table = 'api_tokens'
                AND owner_id IN (SELECT id::text FROM revoked))
         SELECT count(*) FROM revoked",
    )
    .bind(user_id)
    .fetch_one(conn)
    .await?;
    Ok(u64::try_from(revoked).unwrap_or_default())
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
    announce_revocations(conn, events, vec![user_id], kind).await
}

/// [`announce_revocation`] for several users (repetitions are told once).
pub async fn announce_revocations(
    conn: &mut sqlx::PgConnection,
    events: &crate::coord::events::Events,
    user_ids: Vec<Uuid>,
    kind: &str,
) -> ApiResult<()> {
    let data = |id| serde_json::json!({ "user_id": id });
    announce(conn, events, user_ids, kind, data).await
}

/// Tell the open tabs of `user_ids` that some of their tokens have another
/// expiry (`token.updated` on `user:<id>`; delivered on commit).
pub async fn announce_token_updates(
    conn: &mut sqlx::PgConnection,
    events: &crate::coord::events::Events,
    user_ids: Vec<Uuid>,
) -> ApiResult<()> {
    let data = |_| serde_json::json!({});
    announce(conn, events, user_ids, "token.updated", data).await
}

/// One `kind` event for each of `user_ids`, on their own topic.
async fn announce(
    conn: &mut sqlx::PgConnection,
    events: &crate::coord::events::Events,
    mut user_ids: Vec<Uuid>,
    kind: &str,
    data: impl Fn(Uuid) -> serde_json::Value,
) -> ApiResult<()> {
    user_ids.sort_unstable();
    user_ids.dedup();
    let told: Vec<_> = user_ids
        .iter()
        .map(|id| crate::coord::events::Event::new(format!("user:{id}"), kind, data(*id)))
        .collect();
    events.publish_many(&mut *conn, &told).await?;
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
