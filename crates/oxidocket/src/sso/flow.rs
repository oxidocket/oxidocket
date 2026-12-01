//! In-flight browser logins (OIDC and SAML), stored in Postgres so any pod
//! can finish a login another pod started.
//!
//! Each flow is bound to the browser that started it by the `oxidocket_sso`
//! cookie (only its SHA-256 is stored) and is single-use (`DELETE ...
//! RETURNING`). This stops login CSRF: an attacker cannot make a victim's
//! browser complete a login the attacker started, because the victim's
//! browser does not hold the attacker's cookie.
//!
//! SAML needs one extra hop: the IdP returns the assertion with a cross-site
//! POST, and browsers do not send `SameSite=Lax` cookies on cross-site POSTs.
//! The ACS therefore validates the assertion, swaps the flow for a one-time
//! *ticket* row (keeping the browser binding), and 303-redirects to
//! [`COMPLETE_PATH`]. That top-level GET does carry the cookie, so the binding
//! is checked there before the session is created.

use axum::http::HeaderMap;
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use chrono::{Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{auth::token, config::Config};

pub const BROWSER_COOKIE: &str = "oxidocket_sso";
pub const COOKIE_PATH: &str = "/api/v1/auth";
pub const COMPLETE_PATH: &str = "/api/v1/auth/sso/complete";
/// How long a user may spend at the identity provider.
pub const FLOW_TTL_MINUTES: i64 = 10;
/// How long the SAML ticket hop may take.
const TICKET_TTL_SECONDS: i64 = 120;
const MAX_RETURN_TO: usize = 2048;

/// What a flow remembers between the redirect to the IdP and the callback.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct Flow {
    pub id: Uuid,
    pub provider_id: Uuid,
    pub request_id: Option<String>,
    pub nonce: Option<String>,
    pub pkce_verifier: Option<String>,
    pub return_to: String,
    pub user_id: Option<Uuid>,
    browser_hash: Vec<u8>,
}

/// Parameters for a new flow.
#[derive(Debug, Default)]
pub struct NewFlow<'a> {
    pub provider_id: Uuid,
    /// The opaque value the IdP echoes back (OIDC `state`, SAML `RelayState`).
    pub state: &'a str,
    pub request_id: Option<&'a str>,
    pub nonce: Option<&'a str>,
    pub pkce_verifier: Option<&'a str>,
    pub return_to: &'a str,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FlowError {
    #[error("the login request expired or was already used; please try again")]
    Expired,
    #[error("this login was started in a different browser; please try again")]
    WrongBrowser,
}

impl FlowError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Expired => "login_expired",
            Self::WrongBrowser => "login_wrong_browser",
        }
    }
}

/// The browser-binding value: the existing cookie (so parallel logins in
/// several tabs keep working) or a fresh random one.
pub fn browser_binding(headers: &HeaderMap) -> String {
    CookieJar::from_headers(headers)
        .get(BROWSER_COOKIE)
        .map(|c| c.value().to_owned())
        .filter(|v| v.len() >= 32 && v.len() <= 128)
        .unwrap_or_else(|| token::generate(""))
}

fn presented_binding(headers: &HeaderMap) -> Option<String> {
    CookieJar::from_headers(headers)
        .get(BROWSER_COOKIE)
        .map(|c| c.value().to_owned())
}

/// The `oxidocket_sso` cookie. `SameSite=Lax`: sent on top-level GET
/// navigations back from the IdP (OIDC callback, SAML ticket hop) only.
pub fn browser_cookie(config: &Config, value: String) -> Cookie<'static> {
    let mut c = Cookie::build((BROWSER_COOKIE, value))
        .path(COOKIE_PATH)
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(config.secure_cookies())
        .build();
    c.set_max_age(time::Duration::minutes(FLOW_TTL_MINUTES));
    c
}

/// Store a new flow bound to `binding` (see [`browser_binding`]).
pub async fn start(db: &PgPool, binding: &str, new: NewFlow<'_>) -> sqlx::Result<()> {
    // Opportunistic cleanup keeps both tables small without a scheduler.
    sqlx::query("DELETE FROM sso_flows WHERE expires_at < now()")
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM saml_assertion_ids WHERE expires_at < now()")
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO sso_flows (id, provider_id, state_hash, browser_hash, request_id, nonce,
                                pkce_verifier, return_to, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::now_v7())
    .bind(new.provider_id)
    .bind(token::hash(new.state))
    .bind(token::hash(binding))
    .bind(new.request_id)
    .bind(new.nonce)
    .bind(new.pkce_verifier)
    .bind(new.return_to)
    .bind(Utc::now() + Duration::minutes(FLOW_TTL_MINUTES))
    .execute(db)
    .await?;
    Ok(())
}

const FLOW_COLUMNS: &str =
    "id, provider_id, request_id, nonce, pkce_verifier, return_to, user_id, browser_hash";

async fn take(
    db: &PgPool,
    provider_id: Option<Uuid>,
    state: &str,
    ticket: bool,
) -> Result<Flow, FlowError> {
    let flow: Option<Flow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "DELETE FROM sso_flows
          WHERE state_hash = $1 AND ($2::uuid IS NULL OR provider_id = $2)
            AND (user_id IS NOT NULL) = $3 AND expires_at > now()
      RETURNING {FLOW_COLUMNS}"
    )))
    .bind(token::hash(state))
    .bind(provider_id)
    .bind(ticket)
    .fetch_optional(db)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "failed to load SSO flow");
        FlowError::Expired
    })?;
    flow.ok_or(FlowError::Expired)
}

fn check_binding(flow: &Flow, headers: &HeaderMap) -> Result<(), FlowError> {
    match presented_binding(headers) {
        Some(v) if token::hash(&v) == flow.browser_hash => Ok(()),
        _ => Err(FlowError::WrongBrowser),
    }
}

/// Consume a flow on a callback that carries the browser cookie (OIDC).
pub async fn finish(
    db: &PgPool,
    provider_id: Uuid,
    state: &str,
    headers: &HeaderMap,
) -> Result<Flow, FlowError> {
    let flow = take(db, Some(provider_id), state, false).await?;
    check_binding(&flow, headers)?;
    Ok(flow)
}

/// Consume a flow at the SAML ACS, which cannot see the browser cookie.
/// The caller must then call [`issue_ticket`] for the authenticated user.
pub async fn take_for_acs(db: &PgPool, provider_id: Uuid, state: &str) -> Result<Flow, FlowError> {
    take(db, Some(provider_id), state, false).await
}

/// Replace a consumed ACS flow by a one-time ticket for `user_id`. Returns
/// the raw ticket for [`COMPLETE_PATH`].
pub async fn issue_ticket(db: &PgPool, flow: &Flow, user_id: Uuid) -> sqlx::Result<String> {
    let ticket = token::generate("");
    sqlx::query(
        "INSERT INTO sso_flows (id, provider_id, state_hash, browser_hash, return_to, user_id, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(flow.provider_id)
    .bind(token::hash(&ticket))
    .bind(&flow.browser_hash)
    .bind(&flow.return_to)
    .bind(user_id)
    .bind(Utc::now() + Duration::seconds(TICKET_TTL_SECONDS))
    .execute(db)
    .await?;
    Ok(ticket)
}

/// Redeem a ticket in the browser that started the login. Returns the flow,
/// whose `user_id` is set.
pub async fn redeem_ticket(
    db: &PgPool,
    ticket: &str,
    headers: &HeaderMap,
) -> Result<Flow, FlowError> {
    let flow = take(db, None, ticket, true).await?;
    check_binding(&flow, headers)?;
    Ok(flow)
}

/// Accept only same-origin absolute paths as a post-login destination.
/// Anything else (absolute URLs, `//host`, `/\host`, control characters)
/// falls back to `/`, so the login cannot be turned into an open redirect.
pub fn safe_return_to(raw: Option<&str>) -> String {
    let Some(p) = raw.map(str::trim) else {
        return "/".to_owned();
    };
    let ok = p.starts_with('/')
        && !p.starts_with("//")
        && !p.starts_with("/\\")
        && p.len() <= MAX_RETURN_TO
        && !p.chars().any(|c| c.is_control() || c == '\\');
    if ok { p.to_owned() } else { "/".to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_to_only_allows_local_paths() {
        assert_eq!(
            safe_return_to(Some("/projects/OXI?x=1#y")),
            "/projects/OXI?x=1#y"
        );
        assert_eq!(safe_return_to(None), "/");
        for bad in [
            "https://evil.example/",
            "//evil.example",
            "/\\evil.example",
            "/a\\b",
            "javascript:alert(1)",
            "/a\nb",
            "",
            "evil",
        ] {
            assert_eq!(safe_return_to(Some(bad)), "/", "{bad:?}");
        }
        assert_eq!(safe_return_to(Some(&format!("/{}", "a".repeat(3000)))), "/");
    }

    #[test]
    fn binding_reuses_a_plausible_cookie_or_generates_one() {
        let mut h = HeaderMap::new();
        let fresh = browser_binding(&h);
        assert!(fresh.len() >= 32);
        h.insert(
            axum::http::header::COOKIE,
            format!("{BROWSER_COOKIE}={fresh}").parse().unwrap(),
        );
        assert_eq!(browser_binding(&h), fresh);
        h.insert(
            axum::http::header::COOKIE,
            format!("{BROWSER_COOKIE}=short").parse().unwrap(),
        );
        assert_ne!(browser_binding(&h), "short");
    }
}
