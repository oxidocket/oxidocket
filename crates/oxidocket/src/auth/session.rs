// SPDX-License-Identifier: MPL-2.0

//! Browser sessions backed by Postgres (works across any number of pods).

use axum_extra::extract::cookie::{Cookie, SameSite};
use chrono::{Duration, Utc};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::{SESSION_COOKIE, token};
use crate::{
    config::Config,
    crypto::SecretKey,
    users::{name, sealed::Column},
};

/// The address and user agent a session was opened with, sealed and bound to
/// the session's id (`sessions.ip_ct`, `sessions.user_agent_ct`): they identify a
/// person, so they are not stored as text.
pub const IP: Column = Column {
    name: "sessions.ip",
};
pub const USER_AGENT: Column = Column {
    name: "sessions.user_agent",
};

#[derive(Debug)]
pub struct SessionUser {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub is_admin: bool,
    /// The account may only change its password until it does.
    pub must_change_password: bool,
}

/// [`SessionUser`] as stored: the names sealed.
#[derive(sqlx::FromRow)]
struct SessionUserRow {
    #[sqlx(flatten)]
    names: name::SealedNames,
    is_admin: bool,
    must_change_password: bool,
}

/// Create a session for `user_id` and return the cookie to set.
pub async fn create(
    db: &PgPool,
    config: &Config,
    user_id: Uuid,
    user_agent: Option<&str>,
    ip: Option<&str>,
) -> sqlx::Result<Cookie<'static>> {
    create_with_ttl(db, config, config.session_ttl, user_id, user_agent, ip).await
}

/// [`create`] with an explicit lifetime (the instance-settings override).
pub async fn create_with_ttl(
    db: &PgPool,
    config: &Config,
    ttl: std::time::Duration,
    user_id: Uuid,
    user_agent: Option<&str>,
    ip: Option<&str>,
) -> sqlx::Result<Cookie<'static>> {
    let mut conn = db.acquire().await?;
    let new = NewSession {
        user_agent,
        ip,
        ..NewSession::default()
    };
    create_in(&mut conn, config, ttl, user_id, new).await
}

/// How a session came to be, recorded on it.
#[derive(Debug, Default)]
pub struct NewSession<'a> {
    pub user_agent: Option<&'a str>,
    pub ip: Option<&'a str>,
    /// Started by an SSO sign-in (it never used the local password).
    pub via_sso: bool,
    /// [`password_proof`] of the password hash a local sign-in verified.
    pub proves_password: Option<Vec<u8>>,
}

/// One-shot proof marker for a verified password hash (SHA-256 of it).
pub fn password_proof(password_hash: &str) -> Vec<u8> {
    token::hash(password_hash)
}

/// Create a session on a connection (so callers can do it inside the
/// transaction that re-checked the credentials) and return its cookie.
pub async fn create_in(
    conn: &mut PgConnection,
    config: &Config,
    ttl: std::time::Duration,
    user_id: Uuid,
    new: NewSession<'_>,
) -> sqlx::Result<Cookie<'static>> {
    let raw = token::generate("");
    let ttl = Duration::from_std(ttl).unwrap_or_else(|_| Duration::days(14));
    // The session's id is bound into its sealed address and user agent, so it
    // exists before the row.
    let id = Uuid::now_v7();
    let key = &config.secret_key;
    sqlx::query(
    "INSERT INTO sessions (id, token_hash, user_id, expires_at, user_agent_ct, ip_ct, via_sso, proves_password)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
)
.bind(id)
.bind(token::hash(&raw))
.bind(user_id)
.bind(Utc::now() + ttl)
.bind(new.user_agent.map(|v| USER_AGENT.seal(key, id, v)))
.bind(new.ip.map(|v| IP.seal(key, id, v)))
    .bind(new.via_sso)
    .bind(new.proves_password)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    Ok(cookie(config, raw, Some(ttl)))
}

/// Resolve a raw session token to its active user, sliding `last_seen_at`.
pub async fn lookup(db: &PgPool, key: &SecretKey, raw: &str) -> sqlx::Result<Option<SessionUser>> {
    let row: Option<SessionUserRow> = sqlx::query_as(
        "UPDATE sessions s SET last_seen_at = now()
           FROM users u
          WHERE s.token_hash = $1 AND s.expires_at > now() AND u.id = s.user_id AND u.is_active
      RETURNING u.id, u.username_ct, u.display_name_ct, u.avatar_url_ct, u.is_admin,
                u.must_change_password AND NOT s.via_sso AS must_change_password",
    )
    .bind(token::hash(raw))
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| {
        let names = crate::users::open_names(key, &r.names);
        SessionUser {
            id: names.id,
            username: names.username,
            display_name: names.display_name,
            is_admin: r.is_admin,
            must_change_password: r.must_change_password,
        }
    }))
}

/// The user a session token belongs to if it is still valid (sliding
/// `last_seen_at` like [`lookup`]), without reading anything private.
pub async fn lookup_user_id(db: &PgPool, raw: &str) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "UPDATE sessions s SET last_seen_at = now()
           FROM users u
          WHERE s.token_hash = $1 AND s.expires_at > now() AND u.id = s.user_id AND u.is_active
      RETURNING u.id",
    )
    .bind(token::hash(raw))
    .fetch_optional(db)
    .await
}

/// Whether this session came from an SSO sign-in.
pub async fn is_sso(db: impl PgExecutor<'_>, raw: &str) -> sqlx::Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT via_sso FROM sessions WHERE token_hash = $1")
            .bind(token::hash(raw))
            .fetch_optional(db)
            .await?
            .unwrap_or(false),
    )
}

pub async fn destroy<'e>(db: impl PgExecutor<'e>, raw: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(token::hash(raw))
        .execute(db)
        .await?;
    Ok(())
}

/// Revoke every session of a user (password change, deactivation).
/// Takes any executor so callers can revoke inside their own transaction.
pub async fn destroy_all_for_user<'e>(
    db: impl sqlx::PgExecutor<'e>,
    user_id: Uuid,
) -> sqlx::Result<u64> {
    // By id, like everyone who locks several (docs/ARCHITECTURE.md).
    Ok(sqlx::query(
        "DELETE FROM sessions WHERE id IN
            (SELECT id FROM sessions WHERE user_id = $1 ORDER BY id FOR UPDATE)",
    )
    .bind(user_id)
    .execute(db)
    .await?
    .rows_affected())
}

/// Build the session cookie; `ttl = None` produces a removal cookie.
pub fn cookie(config: &Config, value: String, ttl: Option<Duration>) -> Cookie<'static> {
    let mut c = Cookie::build((SESSION_COOKIE, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(config.secure_cookies())
        .build();
    match ttl.map(|t| time::Duration::seconds(t.num_seconds())) {
        Some(max_age) => c.set_max_age(max_age),
        None => c.make_removal(),
    }
    c
}
