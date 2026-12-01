//! Brute-force limiter for directory (LDAP) logins.
//!
//! TEMPORARY: the identity team's cluster-wide limiter
//! (`api::auth::limiter::admit` with `name_key`) replaces this module once it
//! is on `develop`. Keep this the only call site (`ldap_login`) so the swap is
//! one change.
//!
//! Failures are the `auth.login_failed` audit entries. Within the window an
//! attempt is refused when:
//! * this username has [`PER_USER_IP`] failures from this client address
//!   (an attacker can only lock a user out for their own address), or
//! * this address has [`PER_IP`] failures across all usernames (password
//!   spraying), or
//! * this username has [`PER_ACCOUNT`] failures from all addresses (a
//!   distributed attack; this one is a lockout, so it is set high).

use serde_json::json;
use uuid::Uuid;

use crate::{
    audit::{self, Entry},
    error::{ApiError, ApiResult},
    state::AppState,
};

pub const PER_USER_IP: i64 = 10;
pub const PER_IP: i64 = 50;
pub const PER_ACCOUNT: i64 = 100;
const WINDOW_MINUTES: i32 = 15;

#[derive(sqlx::FromRow)]
struct Counts {
    user_ip: i64,
    ip: i64,
    user: i64,
}

/// Refuse the attempt with 429 if a limit is reached.
pub async fn admit(state: &AppState, login: &str, ip: Option<&str>) -> ApiResult<()> {
    let c: Counts = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE target_id = $1 AND data->>'ip' IS NOT DISTINCT FROM $2) AS user_ip,
                count(*) FILTER (WHERE $2::text IS NOT NULL AND data->>'ip' = $2) AS ip,
                count(*) FILTER (WHERE target_id = $1) AS user
           FROM audit_log
          WHERE action = 'auth.login_failed' AND target_type = 'login'
            AND at > now() - make_interval(mins => $3)
            AND (target_id = $1 OR data->>'ip' = $2)",
    )
    .bind(login)
    .bind(ip)
    .bind(WINDOW_MINUTES)
    .fetch_one(&state.db)
    .await?;
    if c.user_ip >= PER_USER_IP || c.ip >= PER_IP || c.user >= PER_ACCOUNT {
        return Err(ApiError::RateLimited);
    }
    Ok(())
}

/// Record a failed attempt (counts towards the limits; audited).
pub async fn failed(
    state: &AppState,
    provider_id: Uuid,
    login: &str,
    ip: Option<&str>,
) -> ApiResult<()> {
    audit::record(
        &state.db,
        Entry {
            actor_id: None,
            action: "auth.login_failed",
            target_type: "login",
            target_id: login.to_owned(),
            project_id: None,
            data: json!({ "provider_id": provider_id, "method": "ldap", "ip": ip }),
        },
    )
    .await?;
    Ok(())
}
