//! In-flight browser logins (OIDC and SAML) without server-side state.
//!
//! Starting a login is anonymous, so it must not create database rows (an
//! attacker could otherwise flood the table or exhaust a global cap and block
//! everyone's SSO). Instead the flow state (OIDC `state`, `nonce` and PKCE
//! verifier, the SAML RelayState, `return_to`, expiry) is sealed with the
//! instance key (XChaCha20-Poly1305) into a short-lived, `HttpOnly`,
//! `SameSite=Lax` cookie in the browser that started the login. Any pod can
//! open it, it cannot be read or altered by the browser, and it binds the
//! callback to that browser (login CSRF protection): a callback without the
//! matching cookie is refused.
//!
//! Every flow has its own cookie, named after a tag derived from its public
//! state, so parallel logins in several tabs do not interfere. Over https the
//! name carries the `__Host-` prefix (Secure, `Path=/`, no `Domain`), so
//! neither a sibling subdomain nor a network attacker can plant one.
//!
//! **SAML** returns with a cross-site POST that carries no `SameSite=Lax`
//! cookie. The ACS therefore cannot read the flow cookie, so the SAML
//! AuthnRequest ID is not random but `HMAC(instance key, RelayState)`, and the
//! RelayState carries its own expiry: the ACS recomputes the ID it must see
//! in `InResponseTo` from the RelayState alone. After verifying the
//! assertion (so only an IdP-authenticated user can create a row) it stores a
//! one-time *ticket* and 303-redirects to [`COMPLETE_PATH`]; that top-level
//! GET does carry the cookie, which must contain the same RelayState.

use axum::http::HeaderMap;
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{auth::token, config::Config};

pub const COOKIE_PREFIX: &str = "oxidocket_sso_";
pub const SECURE_COOKIE_PREFIX: &str = "__Host-oxidocket_sso_";
pub const COOKIE_PATH: &str = "/api/v1/auth";
pub const COMPLETE_PATH: &str = "/api/v1/auth/sso/complete";
/// How long a user may spend at the identity provider.
pub const FLOW_TTL_MINUTES: i64 = 10;
/// How long the SAML ticket hop may take.
const TICKET_TTL_SECONDS: i64 = 120;
/// Keeps the sealed cookie well under the 4 KB browser limit.
const MAX_RETURN_TO: usize = 1024;
const TAG_LEN: usize = 16;
const SEAL_AAD: &[u8] = b"oxidocket:sso_flow:v1";
const SAML_REQUEST_ID_CONTEXT: &str = "saml-authn-request-id";

/// What a flow remembers between the redirect to the IdP and the callback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowState {
    #[serde(rename = "p")]
    pub provider_id: Uuid,
    /// The opaque value the IdP echoes back (OIDC `state`, SAML `RelayState`).
    #[serde(rename = "s")]
    pub state: String,
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(rename = "k", default, skip_serializing_if = "Option::is_none")]
    pub pkce_verifier: Option<String>,
    #[serde(rename = "r")]
    pub return_to: String,
    /// Unix seconds.
    #[serde(rename = "e")]
    expires: i64,
}

/// Parameters for a new flow.
#[derive(Debug, Default)]
pub struct NewFlow<'a> {
    pub provider_id: Uuid,
    pub state: &'a str,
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
    #[error("single sign-on needs OXIDOCKET_SECRET_KEY to be configured")]
    NoKey,
}

impl FlowError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Expired => "login_expired",
            Self::WrongBrowser => "login_wrong_browser",
            Self::NoKey => "idp_misconfigured",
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

fn cookie_name(config: &Config, tag: &str) -> String {
    if config.secure_cookies() {
        format!("{SECURE_COOKIE_PREFIX}{tag}")
    } else {
        format!("{COOKIE_PREFIX}{tag}")
    }
}

fn cookie(config: &Config, tag: &str, value: String) -> Cookie<'static> {
    // `__Host-` requires Secure and Path=/; over plain http (development)
    // the cookie is scoped to the auth endpoints instead.
    let path = if config.secure_cookies() {
        "/"
    } else {
        COOKIE_PATH
    };
    Cookie::build((cookie_name(config, tag), value))
        .path(path)
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(config.secure_cookies())
        .max_age(time::Duration::minutes(FLOW_TTL_MINUTES))
        .build()
}

/// A cookie that deletes a flow's cookie once it has been used.
pub fn clear_cookie(config: &Config, tag: &str) -> Cookie<'static> {
    let mut c = cookie(config, tag, String::new());
    c.make_removal();
    c
}

fn key(config: &Config) -> Result<&super::secrets::SecretKey, FlowError> {
    config.secret_key.as_ref().ok_or(FlowError::NoKey)
}

/// Flow cookies one browser may hold at once. `__Host-` cookies must use
/// `Path=/`, so they travel with every request to the origin; starting a new
/// login prunes the oldest beyond this many, which bounds the header size.
pub const MAX_FLOW_COOKIES: usize = 4;

/// Seal a new flow into the cookie that carries it (no server-side state).
/// Returns the new cookie first, then removal cookies for the oldest flows
/// beyond [`MAX_FLOW_COOKIES`] (and for unreadable ones).
pub fn start(
    config: &Config,
    jar: &CookieJar,
    new: &NewFlow<'_>,
) -> Result<Vec<Cookie<'static>>, FlowError> {
    let fresh = seal_flow(config, new)?;
    let mut out = vec![fresh];
    out.extend(prune(config, jar));
    Ok(out)
}

/// Removal cookies for this browser's flow cookies beyond the newest
/// `MAX_FLOW_COOKIES - 1` (leaving room for the one being added).
fn prune(config: &Config, jar: &CookieJar) -> Vec<Cookie<'static>> {
    let prefix = if config.secure_cookies() {
        SECURE_COOKIE_PREFIX
    } else {
        COOKIE_PREFIX
    };
    let Ok(key) = key(config) else {
        return Vec::new();
    };
    let mut flows: Vec<(i64, String)> = jar
        .iter()
        .filter_map(|c| {
            let tag = c.name().strip_prefix(prefix)?.to_owned();
            let expires = URL_SAFE_NO_PAD
                .decode(c.value())
                .ok()
                .and_then(|b| key.open(SEAL_AAD, &b).ok())
                .and_then(|j| serde_json::from_slice::<FlowState>(&j).ok())
                .map_or(i64::MIN, |f| f.expires); // unreadable: prune first
            Some((expires, tag))
        })
        .collect();
    flows.sort_unstable_by_key(|f| std::cmp::Reverse(f.0)); // newest first
    flows
        .into_iter()
        .skip(MAX_FLOW_COOKIES - 1)
        .filter(|(_, tag)| valid_tag(tag))
        .map(|(_, tag)| clear_cookie(config, &tag))
        .collect()
}

fn seal_flow(config: &Config, new: &NewFlow<'_>) -> Result<Cookie<'static>, FlowError> {
    let state = FlowState {
        provider_id: new.provider_id,
        state: new.state.to_owned(),
        nonce: new.nonce.map(str::to_owned),
        pkce_verifier: new.pkce_verifier.map(str::to_owned),
        return_to: safe_return_to(Some(new.return_to)),
        expires: (Utc::now() + Duration::minutes(FLOW_TTL_MINUTES)).timestamp(),
    };
    let json = serde_json::to_vec(&state).expect("flow state serializes");
    let sealed = URL_SAFE_NO_PAD.encode(key(config)?.seal(SEAL_AAD, &json));
    Ok(cookie(config, &tag(new.state), sealed))
}

/// Open the flow cookie for `tag` and check it belongs to `provider_id`,
/// carries `state` and has not expired.
fn open(
    config: &Config,
    headers: &HeaderMap,
    tag: &str,
    provider_id: Uuid,
    state: &str,
) -> Result<FlowState, FlowError> {
    let key = key(config)?;
    let raw = valid_tag(tag)
        .then(|| {
            CookieJar::from_headers(headers)
                .get(&cookie_name(config, tag))
                .map(|c| c.value().to_owned())
        })
        .flatten()
        .ok_or(FlowError::WrongBrowser)?;
    let flow: FlowState = URL_SAFE_NO_PAD
        .decode(raw)
        .ok()
        .and_then(|b| key.open(SEAL_AAD, &b).ok())
        .and_then(|j| serde_json::from_slice(&j).ok())
        .ok_or(FlowError::WrongBrowser)?;
    // Compare the state in constant time; it is a bearer value.
    let same_state: bool =
        subtle::ConstantTimeEq::ct_eq(flow.state.as_bytes(), state.as_bytes()).into();
    if flow.provider_id != provider_id || !same_state {
        return Err(FlowError::WrongBrowser);
    }
    if flow.expires < Utc::now().timestamp() {
        return Err(FlowError::Expired);
    }
    Ok(flow)
}

/// The OIDC callback: the cookie named after `state` must hold this flow.
pub fn finish(
    config: &Config,
    provider_id: Uuid,
    state: &str,
    headers: &HeaderMap,
) -> Result<FlowState, FlowError> {
    open(config, headers, &tag(state), provider_id, state)
}

/// Mark an OIDC `state` as used after its token exchange succeeded. Returns
/// `Ok(false)` if it was already used (a replayed callback), so a login can
/// complete at most once per state even when the IdP accepts a code twice.
/// Concurrent replays race on the primary key; exactly one wins.
pub async fn claim_oidc_state(db: &PgPool, state: &str) -> sqlx::Result<bool> {
    sqlx::query("DELETE FROM oidc_used_states WHERE expires_at < now()")
        .execute(db)
        .await?;
    let claimed = sqlx::query(
        "INSERT INTO oidc_used_states (state_hash, expires_at) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(token::hash(state))
    .bind(Utc::now() + Duration::minutes(FLOW_TTL_MINUTES))
    .execute(db)
    .await?
    .rows_affected();
    Ok(claimed == 1)
}

/// A fresh SAML `RelayState` (`2.<expiry>.<random>`, 56 bytes, within SAML's
/// 80-byte limit) and the AuthnRequest ID derived from it for `provider_id`.
pub fn saml_relay(config: &Config, provider_id: Uuid) -> Result<(String, String), FlowError> {
    let expires = (Utc::now() + Duration::minutes(FLOW_TTL_MINUTES)).timestamp();
    let relay = format!("2.{expires}.{}", token::generate(""));
    let id = saml_request_id(config, provider_id, &relay)?;
    Ok((relay, id))
}

/// The AuthnRequest ID a response to `relay` must answer (`InResponseTo`),
/// or an error if the RelayState is malformed or expired.
///
/// Version 2 relay states (`2.<expiry>.<random>`) bind the ID to the provider
/// as well, so a RelayState can never be replayed against another provider's
/// ACS. Version 1 relay states (`<expiry>.<random>`, issued before the
/// upgrade) are still accepted: they carry their own expiry, so the legacy
/// branch can only match for `FLOW_TTL_MINUTES` after an upgrade and may be
/// deleted in a later release.
pub fn saml_request_id(
    config: &Config,
    provider_id: Uuid,
    relay: &str,
) -> Result<String, FlowError> {
    let key = key(config)?;
    if relay.len() > 80 {
        return Err(FlowError::Expired);
    }
    let (bound, rest) = match relay.strip_prefix("2.") {
        Some(rest) => (true, rest),
        None => (false, relay),
    };
    let expires: i64 = rest
        .split_once('.')
        .and_then(|(e, random)| (random.len() >= 32).then_some(e))
        .and_then(|e| e.parse().ok())
        .ok_or(FlowError::Expired)?;
    if expires < Utc::now().timestamp() {
        return Err(FlowError::Expired);
    }
    let mac = if bound {
        key.mac(
            SAML_REQUEST_ID_CONTEXT,
            format!("{provider_id}\n{relay}").as_bytes(),
        )
    } else {
        key.mac(SAML_REQUEST_ID_CONTEXT, relay.as_bytes())
    };
    // An XML ID must not start with a digit; 128 bits of the MAC suffice.
    Ok(format!("id-{}", hex::encode(&mac[..16])))
}

/// After a verified assertion: store a one-time ticket for `user_id` bound to
/// the RelayState, and return the [`COMPLETE_PATH`] URL.
pub async fn issue_ticket(
    db: &PgPool,
    provider_id: Uuid,
    relay: &str,
    user_id: Uuid,
) -> sqlx::Result<String> {
    sqlx::query("DELETE FROM sso_flows WHERE expires_at < now()")
        .execute(db)
        .await?;
    let ticket = token::generate("");
    sqlx::query(
        "INSERT INTO sso_flows (id, provider_id, state_hash, browser_hash, user_id, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::now_v7())
    .bind(provider_id)
    .bind(token::hash(&ticket))
    .bind(token::hash(relay))
    .bind(user_id)
    .bind(Utc::now() + Duration::seconds(TICKET_TTL_SECONDS))
    .execute(db)
    .await?;
    Ok(format!("{COMPLETE_PATH}?ticket={ticket}&b={}", tag(relay)))
}

/// A redeemed ticket.
#[derive(Debug)]
pub struct Ticket {
    pub provider_id: Uuid,
    pub user_id: Uuid,
    pub return_to: String,
}

#[derive(sqlx::FromRow)]
struct TicketRow {
    provider_id: Uuid,
    user_id: Uuid,
    browser_hash: Vec<u8>,
}

/// Look at a ticket without using it up (for the confirmation page), in the
/// browser that started the login.
pub async fn peek_ticket(
    db: &PgPool,
    config: &Config,
    ticket: &str,
    tag: &str,
    headers: &HeaderMap,
) -> Result<Ticket, FlowError> {
    ticket_in_browser(db, config, ticket, tag, headers, false).await
}

/// Redeem a ticket (single use) in the browser that started the login.
pub async fn redeem_ticket(
    db: &PgPool,
    config: &Config,
    ticket: &str,
    tag: &str,
    headers: &HeaderMap,
) -> Result<Ticket, FlowError> {
    ticket_in_browser(db, config, ticket, tag, headers, true).await
}

/// Cancel a login in the browser that started it: the ticket is deleted only
/// when the flow cookie matches (another browser cannot cancel it).
pub async fn cancel_ticket(
    db: &PgPool,
    config: &Config,
    ticket: &str,
    tag: &str,
    headers: &HeaderMap,
) -> Result<(), FlowError> {
    ticket_in_browser(db, config, ticket, tag, headers, true)
        .await
        .map(|_| ())
}

async fn delete_ticket(db: &PgPool, ticket: &str) -> Result<bool, FlowError> {
    let deleted =
        sqlx::query("DELETE FROM sso_flows WHERE state_hash = $1 AND user_id IS NOT NULL")
            .bind(token::hash(ticket))
            .execute(db)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "failed to use SSO ticket");
                FlowError::Expired
            })?;
    Ok(deleted.rows_affected() == 1)
}

async fn ticket_in_browser(
    db: &PgPool,
    config: &Config,
    ticket: &str,
    tag: &str,
    headers: &HeaderMap,
    consume: bool,
) -> Result<Ticket, FlowError> {
    // Check the binding *before* using the ticket up: a request from another
    // browser must not be able to burn a victim's ticket.
    let row: Option<TicketRow> = sqlx::query_as(
        "SELECT provider_id, user_id, browser_hash FROM sso_flows
          WHERE state_hash = $1 AND user_id IS NOT NULL AND expires_at > now()",
    )
    .bind(token::hash(ticket))
    .fetch_optional(db)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "failed to load SSO ticket");
        FlowError::Expired
    })?;
    let row = row.ok_or(FlowError::Expired)?;
    // The flow cookie must hold the very RelayState the ticket was issued for.
    let key = key(config)?;
    let flow: FlowState = valid_tag(tag)
        .then(|| {
            CookieJar::from_headers(headers)
                .get(&cookie_name(config, tag))
                .map(|c| c.value().to_owned())
        })
        .flatten()
        .and_then(|raw| URL_SAFE_NO_PAD.decode(raw).ok())
        .and_then(|b| key.open(SEAL_AAD, &b).ok())
        .and_then(|j| serde_json::from_slice(&j).ok())
        .ok_or(FlowError::WrongBrowser)?;
    if flow.provider_id != row.provider_id || token::hash(&flow.state) != row.browser_hash {
        return Err(FlowError::WrongBrowser);
    }
    // Single use: of two concurrent requests from the right browser, only the
    // one whose DELETE removes the row proceeds.
    if consume && !delete_ticket(db, ticket).await? {
        return Err(FlowError::Expired);
    }
    Ok(Ticket {
        provider_id: row.provider_id,
        user_id: row.user_id,
        return_to: flow.return_to,
    })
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
    use axum::http::header::COOKIE;

    fn config(https: bool) -> Config {
        let mut c = Config::for_tests("postgres://unused");
        if https {
            c.public_url = "https://oxi.example".into();
        }
        c
    }

    fn headers(cookie: &Cookie<'_>) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            COOKIE,
            format!("{}={}", cookie.name(), cookie.value())
                .parse()
                .unwrap(),
        );
        h
    }

    fn new_flow(state: &str) -> NewFlow<'_> {
        NewFlow {
            provider_id: Uuid::nil(),
            state,
            nonce: Some("n"),
            pkce_verifier: Some("v"),
            return_to: "/projects",
        }
    }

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
    fn sealed_cookie_round_trips_and_binds_state_and_provider() {
        let c = config(false);
        let cookie = seal_flow(&c, &new_flow("state-1")).unwrap();
        assert!(cookie.name().starts_with(COOKIE_PREFIX));
        assert_eq!(cookie.path(), Some(COOKIE_PATH));
        assert!(!cookie.value().contains("state-1"), "sealed, not plain");
        let h = headers(&cookie);
        let flow = finish(&c, Uuid::nil(), "state-1", &h).unwrap();
        assert_eq!(flow.nonce.as_deref(), Some("n"));
        assert_eq!(flow.return_to, "/projects");
        assert_eq!(
            finish(&c, Uuid::now_v7(), "state-1", &h),
            Err(FlowError::WrongBrowser),
            "other provider"
        );
        assert_eq!(
            finish(&c, Uuid::nil(), "state-2", &h),
            Err(FlowError::WrongBrowser),
            "other state (and cookie name)"
        );
        assert_eq!(
            finish(&c, Uuid::nil(), "state-1", &HeaderMap::new()),
            Err(FlowError::WrongBrowser)
        );
    }

    #[test]
    fn forged_or_foreign_cookies_are_refused() {
        let c = config(false);
        let cookie = seal_flow(&c, &new_flow("s")).unwrap();
        let mut forged = cookie.clone();
        forged.set_value("AAAA");
        assert_eq!(
            finish(&c, Uuid::nil(), "s", &headers(&forged)),
            Err(FlowError::WrongBrowser)
        );
        // Sealed under another instance key.
        let mut other = config(false);
        other.secret_key = Some(crate::sso::secrets::SecretKey::from_bytes([9; 32]));
        let foreign = seal_flow(&other, &new_flow("s")).unwrap();
        assert_eq!(
            finish(&c, Uuid::nil(), "s", &headers(&foreign)),
            Err(FlowError::WrongBrowser)
        );
        let mut no_key = config(false);
        no_key.secret_key = None;
        assert_eq!(
            seal_flow(&no_key, &new_flow("s")).err(),
            Some(FlowError::NoKey)
        );
    }

    #[test]
    fn https_uses_host_prefixed_cookies() {
        let c = config(true);
        let cookie = seal_flow(&c, &new_flow("s")).unwrap();
        assert!(cookie.name().starts_with("__Host-"));
        assert_eq!(cookie.path(), Some("/"));
        assert_eq!(cookie.secure(), Some(true));
        assert!(cookie.domain().is_none());
        assert!(finish(&c, Uuid::nil(), "s", &headers(&cookie)).is_ok());
        // The non-prefixed name is ignored over https.
        let mut plain = cookie.clone();
        plain.set_name(format!("{COOKIE_PREFIX}{}", tag("s")));
        assert_eq!(
            finish(&c, Uuid::nil(), "s", &headers(&plain)),
            Err(FlowError::WrongBrowser)
        );
    }

    #[test]
    fn saml_request_ids_derive_from_relay_state_and_provider() {
        let c = config(false);
        let (p, other) = (Uuid::now_v7(), Uuid::now_v7());
        let (relay, id) = saml_relay(&c, p).unwrap();
        assert!(relay.starts_with("2.") && relay.len() <= 80);
        assert_eq!(saml_request_id(&c, p, &relay).unwrap(), id);
        assert!(id.starts_with("id-") && id.len() == 35);
        assert_ne!(
            saml_request_id(&c, other, &relay).unwrap(),
            id,
            "bound to the provider"
        );
        let (relay2, id2) = saml_relay(&c, p).unwrap();
        assert_ne!((relay.clone(), id.clone()), (relay2, id2));
        // Tampered, expired or malformed relay states are refused.
        let tampered = format!("{}x", &relay[..relay.len() - 1]);
        assert_ne!(saml_request_id(&c, p, &tampered).ok(), Some(id));
        for past in [
            format!("{}.{}", Utc::now().timestamp() - 1, "a".repeat(43)),
            format!("2.{}.{}", Utc::now().timestamp() - 1, "a".repeat(43)),
        ] {
            assert_eq!(saml_request_id(&c, p, &past), Err(FlowError::Expired));
        }
        assert_eq!(saml_request_id(&c, p, "nope"), Err(FlowError::Expired));
        assert_eq!(
            saml_request_id(&c, p, &"9".repeat(81)),
            Err(FlowError::Expired)
        );
    }

    #[test]
    fn legacy_relay_states_keep_working_until_they_expire() {
        // A version-1 RelayState issued just before an upgrade.
        let c = config(false);
        let legacy = format!("{}.{}", Utc::now().timestamp() + 300, "b".repeat(43));
        let expected = hex::encode(
            &c.secret_key
                .as_ref()
                .unwrap()
                .mac(SAML_REQUEST_ID_CONTEXT, legacy.as_bytes())[..16],
        );
        assert_eq!(
            saml_request_id(&c, Uuid::now_v7(), &legacy).unwrap(),
            format!("id-{expected}")
        );
    }

    #[test]
    fn starting_a_login_prunes_the_oldest_flow_cookies() {
        let c = config(false);
        // Five earlier flows in the browser, oldest first.
        let mut cookies = Vec::new();
        for i in 0..5 {
            let state = format!("s{i}");
            let mut cookie = seal_flow(&c, &new_flow(&state)).unwrap();
            // Re-seal with staggered expiries so the order is known.
            let flow = FlowState {
                provider_id: Uuid::nil(),
                state: state.clone(),
                nonce: None,
                pkce_verifier: None,
                return_to: "/".into(),
                expires: Utc::now().timestamp() + i64::from(i),
            };
            let sealed = c
                .secret_key
                .as_ref()
                .unwrap()
                .seal(SEAL_AAD, &serde_json::to_vec(&flow).unwrap());
            cookie.set_value(URL_SAFE_NO_PAD.encode(sealed));
            cookies.push(cookie);
        }
        let header = cookies
            .iter()
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect::<Vec<_>>()
            .join("; ");
        let mut h = HeaderMap::new();
        h.insert(COOKIE, header.parse().unwrap());
        let out = start(&c, &CookieJar::from_headers(&h), &new_flow("new")).unwrap();
        assert_eq!(out[0].name(), format!("{COOKIE_PREFIX}{}", tag("new")));
        let removed: Vec<String> = out[1..].iter().map(|c| c.name().to_owned()).collect();
        // Keep the 3 newest (s4, s3, s2) plus the new one; drop s1 and s0.
        let mut expected = vec![
            format!("{COOKIE_PREFIX}{}", tag("s1")),
            format!("{COOKIE_PREFIX}{}", tag("s0")),
        ];
        let mut got = removed.clone();
        expected.sort();
        got.sort();
        assert_eq!(got, expected);
        assert!(out[1..].iter().all(|c| c.value().is_empty()));
    }
}
