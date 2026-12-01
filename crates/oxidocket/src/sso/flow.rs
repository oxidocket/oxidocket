//! In-flight browser logins (OIDC and SAML), stored in Postgres so any pod
//! can finish a login another pod started.
//!
//! Each flow is bound to the browser that started it by a cookie holding a
//! fresh random value (only its SHA-256 is stored), and is single-use
//! (`DELETE ... RETURNING`). This stops login CSRF: an attacker cannot make
//! a victim's browser complete a login the attacker started, because the
//! victim's browser does not hold the attacker's cookie. The value is never
//! taken from the request, so a planted cookie cannot pre-bind a flow.
//!
//! Every flow gets its own cookie, `oxidocket_sso_<tag>`, where the tag is
//! derived from the flow's public state. Logins in several tabs therefore do
//! not overwrite each other's binding.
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

pub const COOKIE_PREFIX: &str = "oxidocket_sso_";
pub const COOKIE_PATH: &str = "/api/v1/auth";
pub const COMPLETE_PATH: &str = "/api/v1/auth/sso/complete";
/// How long a user may spend at the identity provider.
pub const FLOW_TTL_MINUTES: i64 = 10;
/// How long the SAML ticket hop may take.
const TICKET_TTL_SECONDS: i64 = 120;
const MAX_RETURN_TO: usize = 2048;
/// Anonymous login starts create rows; refuse new ones beyond this many
/// unexpired flows so a flood cannot grow the table without bound.
pub const MAX_ACTIVE_FLOWS: i64 = 10_000;
const TAG_LEN: usize = 16;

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
    #[error("too many logins are in progress; please try again shortly")]
    Busy,
}

impl FlowError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Expired => "login_expired",
            Self::WrongBrowser => "login_wrong_browser",
            Self::Busy => "login_busy",
        }
    }
}

/// Public, non-secret tag naming a flow's cookie (derived from its state).
pub fn tag(state: &str) -> String {
    hex::encode(token::hash(state))[..TAG_LEN].to_owned()
}

fn valid_tag(tag: &str) -> bool {
    tag.len() == TAG_LEN && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

fn cookie_name(tag: &str) -> String {
    format!("{COOKIE_PREFIX}{tag}")
}

fn cookie(config: &Config, tag: &str, value: String) -> Cookie<'static> {
    // SameSite=Lax: sent on the top-level GET navigations back from the IdP
    // (OIDC callback, SAML ticket hop) only.
    Cookie::build((cookie_name(tag), value))
        .path(COOKIE_PATH)
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(config.secure_cookies())
        .max_age(time::Duration::minutes(FLOW_TTL_MINUTES))
        .build()
}

/// A cookie that deletes a flow's binding cookie once it has been used.
pub fn clear_cookie(config: &Config, tag: &str) -> Cookie<'static> {
    let mut c = cookie(config, tag, String::new());
    c.make_removal();
    c
}

/// Store a new flow and return the cookie that binds it to this browser.
pub async fn start(
    db: &PgPool,
    config: &Config,
    new: NewFlow<'_>,
) -> Result<Cookie<'static>, FlowError> {
    let binding = token::generate("");
    insert(db, &binding, &new).await.map_err(|e| match e {
        Some(e) => {
            tracing::error!(error = %e, "failed to store SSO flow");
            FlowError::Expired
        }
        None => FlowError::Busy,
    })?;
    Ok(cookie(config, &tag(new.state), binding))
}

/// `Err(None)` when too many flows are active.
async fn insert(db: &PgPool, binding: &str, new: &NewFlow<'_>) -> Result<(), Option<sqlx::Error>> {
    // Opportunistic cleanup keeps both tables small without a scheduler.
    sqlx::query("DELETE FROM sso_flows WHERE expires_at < now()")
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM saml_assertion_ids WHERE expires_at < now()")
        .execute(db)
        .await?;
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM sso_flows")
        .fetch_one(db)
        .await?;
    if active >= MAX_ACTIVE_FLOWS {
        return Err(None);
    }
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

fn check_binding(flow: &Flow, tag: &str, headers: &HeaderMap) -> Result<(), FlowError> {
    let presented = valid_tag(tag)
        .then(|| {
            CookieJar::from_headers(headers)
                .get(&cookie_name(tag))
                .cloned()
        })
        .flatten();
    match presented {
        Some(c) if token::hash(c.value()) == flow.browser_hash => Ok(()),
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
    check_binding(&flow, &tag(state), headers)?;
    Ok(flow)
}

/// Consume a flow at the SAML ACS, which cannot see the browser cookie.
/// The caller must then call [`issue_ticket`] for the authenticated user.
pub async fn take_for_acs(db: &PgPool, provider_id: Uuid, state: &str) -> Result<Flow, FlowError> {
    take(db, Some(provider_id), state, false).await
}

/// Replace a consumed ACS flow by a one-time ticket for `user_id`. Returns
/// the [`COMPLETE_PATH`] URL (ticket plus the tag naming the flow's cookie).
pub async fn issue_ticket(
    db: &PgPool,
    flow: &Flow,
    relay_state: &str,
    user_id: Uuid,
) -> sqlx::Result<String> {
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
    Ok(format!(
        "{COMPLETE_PATH}?ticket={ticket}&b={}",
        tag(relay_state)
    ))
}

/// Redeem a ticket in the browser that started the login. Returns the flow,
/// whose `user_id` is set.
pub async fn redeem_ticket(
    db: &PgPool,
    ticket: &str,
    tag: &str,
    headers: &HeaderMap,
) -> Result<Flow, FlowError> {
    let flow = take(db, None, ticket, true).await?;
    check_binding(&flow, tag, headers)?;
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
    fn tags_are_stable_hex_and_validated() {
        assert_eq!(tag("abc"), tag("abc"));
        assert_ne!(tag("abc"), tag("abd"));
        assert!(valid_tag(&tag("abc")));
        assert!(!valid_tag("zz"));
        assert!(!valid_tag("../../etc/passwd"));
    }

    #[test]
    fn binding_requires_the_flows_own_cookie() {
        let binding = "v".repeat(43);
        let flow = Flow {
            browser_hash: token::hash(&binding),
            ..Flow::default()
        };
        let t = tag("state-1");
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::COOKIE,
            format!("{}={binding}", cookie_name(&t)).parse().unwrap(),
        );
        assert_eq!(check_binding(&flow, &t, &h), Ok(()));
        // Same value under another flow's name, or a different value: refused.
        assert_eq!(
            check_binding(&flow, &tag("state-2"), &h),
            Err(FlowError::WrongBrowser)
        );
        h.insert(
            axum::http::header::COOKIE,
            format!("{}=planted", cookie_name(&t)).parse().unwrap(),
        );
        assert_eq!(check_binding(&flow, &t, &h), Err(FlowError::WrongBrowser));
    }
}
