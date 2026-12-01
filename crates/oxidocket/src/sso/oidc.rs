//! OpenID Connect: authorization code flow with PKCE (S256), `state` and
//! `nonce`, provider discovery, and ID-token validation (signature via the
//! provider's JWKS, issuer, audience, expiry, nonce) by the `openidconnect`
//! crate.
//!
//! The HTTP client never follows redirects (SSRF guidance from the crate).
//! Discovery documents are cached per pod for a few minutes and dropped
//! whenever a login fails, so key rotation is picked up promptly.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use openidconnect::{
    AdditionalClaims, AuthenticationFlow, AuthorizationCode, Client, ClientId, ClientSecret,
    CsrfToken, EndpointMaybeSet, EndpointNotSet, EndpointSet, IdTokenFields, IssuerUrl, Nonce,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, StandardErrorResponse,
    StandardTokenResponse, TokenResponse,
    core::{
        CoreAuthDisplay, CoreAuthPrompt, CoreErrorResponseType, CoreGenderClaim, CoreJsonWebKey,
        CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm, CoreProviderMetadata,
        CoreResponseType, CoreRevocableToken, CoreRevocationErrorResponse,
        CoreTokenIntrospectionResponse, CoreTokenType,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Errors, ExternalIdentity, Mapping, dedup};

pub const CLIENT_SECRET: &str = "client_secret";
const DISCOVERY_TTL: Duration = Duration::from_secs(300);
/// Failed discoveries are remembered briefly so a down IdP is not hammered.
const NEGATIVE_TTL: Duration = Duration::from_secs(30);

/// OpenID Connect provider settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OidcConfig {
    /// Issuer URL; `<issuer>/.well-known/openid-configuration` must exist.
    pub issuer_url: String,
    pub client_id: String,
    /// Scopes to request (default `openid email profile`; `openid` is always sent).
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
    /// ID-token signature algorithms accepted (JOSE names). Default: the
    /// asymmetric RSA, RSA-PSS, ECDSA and EdDSA algorithms. Listing an HMAC
    /// algorithm (`HS256`, keyed with the client secret) is an explicit opt-in;
    /// `none` is never accepted.
    #[serde(default = "default_algs")]
    pub id_token_signing_algs: Vec<String>,
    #[serde(default)]
    pub mapping: Mapping,
}

fn default_scopes() -> Vec<String> {
    vec!["openid".into(), "email".into(), "profile".into()]
}

fn default_algs() -> Vec<String> {
    [
        "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "ES512", "EdDSA",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn parse_alg(name: &str) -> Option<CoreJwsSigningAlgorithm> {
    match serde_json::from_value(Value::String(name.to_owned())) {
        Ok(CoreJwsSigningAlgorithm::None) | Err(_) => None,
        Ok(alg) => Some(alg),
    }
}

impl OidcConfig {
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.mapping =
            self.mapping
                .with_defaults(Some("preferred_username"), "email", "name", None);
        self.issuer_url = self.issuer_url.trim().to_owned();
        self.scopes = dedup(std::mem::take(&mut self.scopes));
        self.id_token_signing_algs = dedup(std::mem::take(&mut self.id_token_signing_algs));
        if !self.scopes.iter().any(|s| s == "openid") {
            self.scopes.insert(0, "openid".into());
        }
        self
    }

    pub fn validate(&self, e: &mut Errors) {
        e.http_url("issuer_url", &self.issuer_url);
        e.required("client_id", &self.client_id);
        if self
            .scopes
            .iter()
            .any(|s| s.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            e.add("scopes", "scopes must not contain whitespace");
        }
        if self.id_token_signing_algs.is_empty() {
            e.add(
                "id_token_signing_algs",
                "at least one algorithm is required",
            );
        }
        for alg in &self.id_token_signing_algs {
            if parse_alg(alg).is_none() {
                e.add(
                    "id_token_signing_algs",
                    format!("unsupported algorithm {alg:?}"),
                );
            }
        }
    }
}

/// Every claim of the ID token beyond the standard ones (groups, roles, ...).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllClaims(HashMap<String, Value>);
impl AdditionalClaims for AllClaims {}

type IdFields = IdTokenFields<
    AllClaims,
    openidconnect::EmptyExtraTokenFields,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJwsSigningAlgorithm,
>;
type OidcClient = Client<
    AllClaims,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    StandardTokenResponse<IdFields, CoreTokenType>,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

#[derive(Debug, thiserror::Error)]
pub enum OidcError {
    #[error("identity provider discovery failed: {0}")]
    Discovery(String),
    #[error("token exchange failed: {0}")]
    Exchange(String),
    #[error("ID token rejected: {0}")]
    InvalidToken(String),
    #[error("invalid configuration: {0}")]
    Config(String),
}

type Discovered = Result<CoreProviderMetadata, String>;
type Cache = Mutex<HashMap<Uuid, (Instant, DateTime<Utc>, Discovered)>>;
static DISCOVERY: LazyLock<Cache> = LazyLock::new(Cache::default);

/// Drop the cached discovery document (after failures, or config changes).
pub fn forget(provider_id: Uuid) {
    DISCOVERY.lock().expect("cache lock").remove(&provider_id);
}

async fn metadata(
    provider_id: Uuid,
    version: DateTime<Utc>,
    config: &OidcConfig,
) -> Result<CoreProviderMetadata, OidcError> {
    if let Some((at, v, m)) = DISCOVERY.lock().expect("cache lock").get(&provider_id)
        && *v == version
        && at.elapsed()
            < if m.is_ok() {
                DISCOVERY_TTL
            } else {
                NEGATIVE_TTL
            }
    {
        return m.clone().map_err(OidcError::Discovery);
    }
    let issuer =
        IssuerUrl::new(config.issuer_url.clone()).map_err(|e| OidcError::Config(e.to_string()))?;
    // The crate checks that the document's `issuer` equals the configured one.
    let m = CoreProviderMetadata::discover_async(issuer, super::http_client())
        .await
        .map_err(|e| error_chain(&e));
    DISCOVERY
        .lock()
        .expect("cache lock")
        .insert(provider_id, (Instant::now(), version, m.clone()));
    m.map_err(OidcError::Discovery)
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        out.push_str(": ");
        out.push_str(&s.to_string());
        src = s.source();
    }
    out
}

/// What [`Oidc::authorize`] hands back to the caller to persist.
pub struct Authorization {
    pub url: url::Url,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

/// A ready-to-use relying party for one provider.
pub struct Oidc {
    client: OidcClient,
    scopes: Vec<String>,
    algs: Vec<CoreJwsSigningAlgorithm>,
}

impl Oidc {
    pub async fn new(
        provider_id: Uuid,
        version: DateTime<Utc>,
        config: &OidcConfig,
        client_secret: Option<String>,
        redirect_url: String,
    ) -> Result<Self, OidcError> {
        let meta = metadata(provider_id, version, config).await?;
        let redirect =
            RedirectUrl::new(redirect_url).map_err(|e| OidcError::Config(e.to_string()))?;
        let client: OidcClient = Client::from_provider_metadata(
            meta,
            ClientId::new(config.client_id.clone()),
            client_secret
                .filter(|s| !s.is_empty())
                .map(ClientSecret::new),
        )
        .set_redirect_uri(redirect);
        Ok(Self {
            client,
            scopes: config.scopes.clone(),
            algs: config
                .id_token_signing_algs
                .iter()
                .filter_map(|a| parse_alg(a))
                .collect(),
        })
    }

    /// Build the authorization URL with fresh `state`, `nonce` and PKCE.
    pub fn authorize(&self) -> Authorization {
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut req = self
            .client
            .authorize_url(
                AuthenticationFlow::<CoreResponseType>::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(challenge);
        for s in self.scopes.iter().filter(|s| *s != "openid") {
            req = req.add_scope(Scope::new(s.clone()));
        }
        let (url, state, nonce) = req.url();
        Authorization {
            url,
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            pkce_verifier: verifier.secret().clone(),
        }
    }

    /// Exchange the code and validate the ID token; returns all claims.
    pub async fn exchange(
        &self,
        code: String,
        pkce_verifier: String,
        nonce: String,
    ) -> Result<Value, OidcError> {
        let response = self
            .client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|e| OidcError::Config(e.to_string()))?
            .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier))
            .request_async(super::http_client())
            .await
            .map_err(|e| OidcError::Exchange(error_chain(&e)))?;
        let id_token = response
            .id_token()
            .ok_or_else(|| OidcError::InvalidToken("the token response has no id_token".into()))?;
        let claims = id_token
            .claims(
                &self
                    .client
                    .id_token_verifier()
                    .set_allowed_algs(self.algs.iter().cloned()),
                &Nonce::new(nonce),
            )
            .map_err(|e| OidcError::InvalidToken(error_chain(&e)))?;
        serde_json::to_value(claims).map_err(|e| OidcError::InvalidToken(e.to_string()))
    }
}

/// Look up a claim by name; dots address nested objects (`realm_access.roles`).
fn claim<'a>(claims: &'a Value, name: &str) -> Option<&'a Value> {
    claims
        .get(name)
        .or_else(|| name.split('.').try_fold(claims, |v, part| v.get(part)))
}

fn claim_str(claims: &Value, name: Option<&str>) -> Option<String> {
    let v = claim(claims, name?)?;
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        // Localised claims (`name#de`) serialise as an object keyed by locale.
        Value::Object(map) => map
            .get("")
            .or_else(|| map.values().next())?
            .as_str()
            .map(str::to_owned),
        _ => None,
    }
}

fn claim_list(claims: &Value, name: Option<&str>) -> Vec<String> {
    match name.and_then(|n| claim(claims, n)) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// Map validated ID-token claims to an identity.
pub fn identity(claims: &Value, mapping: &Mapping) -> ExternalIdentity {
    ExternalIdentity {
        subject: claim_str(claims, Some("sub")).unwrap_or_default(),
        username: claim_str(claims, mapping.username.as_deref()),
        email: claim_str(claims, mapping.email.as_deref()),
        email_verified: mapping.trust_email
            || claims.get("email_verified").and_then(Value::as_bool) == Some(true),
        display_name: claim_str(claims, mapping.display_name.as_deref()),
        groups: dedup(claim_list(claims, mapping.groups.as_deref())),
    }
}

/// Connectivity check: discovery succeeds and advertises the code flow.
pub async fn test_connection(provider_id: Uuid, config: &OidcConfig) -> Result<String, OidcError> {
    forget(provider_id);
    let issuer =
        IssuerUrl::new(config.issuer_url.clone()).map_err(|e| OidcError::Config(e.to_string()))?;
    let m = CoreProviderMetadata::discover_async(issuer, super::http_client())
        .await
        .map_err(|e| OidcError::Discovery(error_chain(&e)))?;
    let keys = m.jwks().keys().len();
    if m.token_endpoint().is_none() {
        return Err(OidcError::Discovery("no token_endpoint advertised".into()));
    }
    Ok(format!(
        "discovered {} ({keys} signing key{})",
        m.issuer().as_str(),
        if keys == 1 { "" } else { "s" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mapping() -> Mapping {
        Mapping {
            groups: Some("groups".into()),
            ..Mapping::default()
        }
        .with_defaults(Some("preferred_username"), "email", "name", None)
    }

    #[test]
    fn maps_standard_and_custom_claims() {
        let claims = json!({
            "iss": "https://idp", "sub": "248289761001", "aud": ["oxidocket"],
            "preferred_username": "alice", "email": "alice@example.org",
            "email_verified": true, "name": "Alice Liddell",
            "groups": ["oxi-admins", "staff", "Staff"],
        });
        let id = identity(&claims, &mapping());
        assert_eq!(id.subject, "248289761001");
        assert_eq!(id.username.as_deref(), Some("alice"));
        assert_eq!(id.email.as_deref(), Some("alice@example.org"));
        assert!(id.email_verified);
        assert_eq!(id.display_name.as_deref(), Some("Alice Liddell"));
        assert_eq!(id.groups, ["oxi-admins", "staff"]);
    }

    #[test]
    fn email_is_unverified_unless_asserted_and_nested_claims_work() {
        let claims = json!({
            "sub": "x", "email": "a@b", "email_verified": "true",
            "realm_access": { "roles": ["admin"] },
            "name": { "": "Plain", "de": "Schlicht" },
        });
        let mut m = mapping();
        m.groups = Some("realm_access.roles".into());
        let id = identity(&claims, &m);
        assert!(
            !id.email_verified,
            "string 'true' is not a verified boolean"
        );
        assert_eq!(id.groups, ["admin"]);
        assert_eq!(id.display_name.as_deref(), Some("Plain"));
        assert_eq!(id.username, None);
    }

    #[test]
    fn config_defaults_and_validation() {
        let c: OidcConfig = serde_json::from_value(json!({
            "issuer_url": " https://idp.example/realms/x ", "client_id": "oxi",
            "scopes": ["email", "groups"]
        }))
        .unwrap();
        let c = c.normalized();
        assert_eq!(c.issuer_url, "https://idp.example/realms/x");
        assert_eq!(c.scopes, ["openid", "email", "groups"]);
        assert_eq!(c.mapping.username.as_deref(), Some("preferred_username"));
        let mut e = Errors::default();
        c.validate(&mut e);
        assert!(e.0.is_empty());
        let algs: Vec<_> = c
            .id_token_signing_algs
            .iter()
            .map(|a| parse_alg(a).unwrap())
            .collect();
        assert!(algs.contains(&CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256));
        assert!(
            !algs.contains(&CoreJwsSigningAlgorithm::HmacSha256),
            "symmetric algorithms are opt-in"
        );

        let mut bad = c.clone();
        bad.issuer_url = "ftp://x".into();
        bad.client_id = " ".into();
        bad.scopes.push("a b".into());
        bad.id_token_signing_algs = vec!["none".into(), "XX999".into()];
        let mut e = Errors::default();
        bad.validate(&mut e);
        assert_eq!(
            e.0.into_keys().collect::<Vec<_>>(),
            [
                "config.client_id",
                "config.id_token_signing_algs",
                "config.issuer_url",
                "config.scopes"
            ]
        );

        // An explicit HMAC opt-in is honoured.
        let mut hs = c;
        hs.id_token_signing_algs = vec!["HS256".into()];
        let mut e = Errors::default();
        hs.validate(&mut e);
        assert!(e.0.is_empty());
    }
}
