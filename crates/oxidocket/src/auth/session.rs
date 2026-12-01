//! Browser sessions backed by Postgres (works across any number of pods).

use axum_extra::extract::cookie::{Cookie, SameSite};
use chrono::{Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::{SESSION_COOKIE, token};
use crate::config::Config;

#[derive(Debug, sqlx::FromRow)]
pub struct SessionUser {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub is_admin: bool,
    /// The account may only change its password until it does.
    pub must_change_password: bool,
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
    let raw = token::generate("");
    let ttl = Duration::from_std(ttl).unwrap_or_else(|_| Duration::days(14));
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, user_agent, ip) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(token::hash(&raw))
    .bind(user_id)
    .bind(Utc::now() + ttl)
    .bind(user_agent)
    .bind(ip)
    .execute(db)
    .await?;
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1")
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(cookie(config, raw, Some(ttl)))
}

/// Resolve a raw session token to its active user, sliding `last_seen_at`.
pub async fn lookup(db: &PgPool, raw: &str) -> sqlx::Result<Option<SessionUser>> {
    sqlx::query_as(
        "UPDATE sessions s SET last_seen_at = now()
           FROM users u
          WHERE s.token_hash = $1 AND s.expires_at > now() AND u.id = s.user_id AND u.is_active
      RETURNING u.id, u.username, u.display_name, u.is_admin,
                u.must_change_password AND NOT s.via_sso AS must_change_password",
    )
    .bind(token::hash(raw))
    .fetch_optional(db)
    .await
}

/// Mark a session as started by an SSO sign-in (see `api::auth::finish_login`).
pub async fn mark_sso(db: &PgPool, raw: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE sessions SET via_sso = true WHERE token_hash = $1")
        .bind(token::hash(raw))
        .execute(db)
        .await?;
    Ok(())
}

/// Whether this session came from an SSO sign-in.
pub async fn is_sso(db: &PgPool, raw: &str) -> sqlx::Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT via_sso FROM sessions WHERE token_hash = $1")
            .bind(token::hash(raw))
            .fetch_optional(db)
            .await?
            .unwrap_or(false),
    )
}

pub async fn destroy(db: &PgPool, raw: &str) -> sqlx::Result<()> {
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
    Ok(sqlx::query("DELETE FROM sessions WHERE user_id = $1")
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
