// SPDX-License-Identifier: MPL-2.0

//! Single sign-on: LDAP, OpenID Connect and SAML 2.0 identity providers.
//!
//! Providers are configured at runtime by administrators (stored in
//! `auth_providers`, managed through `/api/v1/admin/auth-providers`). Every
//! protocol produces an [`ExternalIdentity`]; [`provision::resolve_user`]
//! maps it to an OxiDocket user (just-in-time provisioning) and the HTTP layer
//! finishes with [`crate::auth::session::create`].
//!
//! Secrets (LDAP bind password, OIDC client secret, SAML SP private key) are
//! write-only and sealed with [`crate::crypto::SecretKey`] before they are stored.

pub mod flow;
pub mod guards;
pub mod ldap;
pub mod oidc;
pub mod provision;
pub mod saml;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{config::Config, error::ApiError};

/// Kind of identity provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Ldap,
    Oidc,
    Saml,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ldap => "ldap",
            Self::Oidc => "oidc",
            Self::Saml => "saml",
        }
    }

    /// Settings a provider of this kind cannot work without.
    pub fn required_settings(self) -> &'static [&'static str] {
        match self {
            Self::Ldap => &["url", "user_base_dn"],
            Self::Oidc => &["issuer_url", "client_id"],
            Self::Saml => &["idp_entity_id", "idp_sso_url", "idp_certificate"],
        }
    }

    /// Names of the write-only secrets this kind accepts.
    pub fn secret_names(self) -> &'static [&'static str] {
        match self {
            Self::Ldap => &[ldap::BIND_PASSWORD],
            Self::Oidc => &[oidc::CLIENT_SECRET],
            Self::Saml => &[saml::SP_PRIVATE_KEY],
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "ldap" => Some(Self::Ldap),
            "oidc" => Some(Self::Oidc),
            "saml" => Some(Self::Saml),
            _ => None,
        }
    }
}

/// How identity-provider attributes map onto OxiDocket users. Attribute
/// names are LDAP attributes, OIDC claims or SAML attribute names; unset
/// names fall back to the provider kind's defaults when the provider is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    /// Attribute holding the username (SAML: empty means the `NameID`).
    #[serde(default)]
    pub username: Option<String>,
    /// Attribute holding the e-mail address.
    #[serde(default)]
    pub email: Option<String>,
    /// Attribute holding the display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Attribute holding group names (LDAP: e.g. `memberOf`; also see
    /// `group_base_dn`). Empty disables group mapping.
    #[serde(default)]
    pub groups: Option<String>,
    /// Members of any of these groups become administrators, everyone else
    /// loses administrator rights on login. Empty: admin rights are managed
    /// in OxiDocket only. An entry containing `=` is a DN and must equal the
    /// group's full DN; any other entry is a group name, compared with the
    /// group's name or the first RDN value of its DN. Case-insensitive.
    #[serde(default)]
    pub admin_groups: Vec<String>,
    /// Create accounts on first login (default true). When false, only users
    /// already linked to this provider may sign in.
    #[serde(default = "yes")]
    pub auto_create: bool,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            username: None,
            email: None,
            display_name: None,
            groups: None,
            admin_groups: Vec::new(),
            auto_create: true,
        }
    }
}

fn yes() -> bool {
    true
}

/// Lower-case a DN and drop spaces around `,` and `=`, so equivalent
/// spellings compare equal.
fn normalize_dn(dn: &str) -> String {
    dn.split(',')
        .map(|rdn| rdn.split('=').map(str::trim).collect::<Vec<_>>().join("="))
        .collect::<Vec<_>>()
        .join(",")
        .to_lowercase()
}

impl Mapping {
    /// Fill unset attribute names with defaults (`None` keeps them unset).
    #[must_use]
    pub fn with_defaults(
        mut self,
        username: Option<&str>,
        email: &str,
        display_name: &str,
        groups: Option<&str>,
    ) -> Self {
        fn fill(slot: &mut Option<String>, default: Option<&str>) {
            if slot.as_deref().is_none_or(|s| s.trim().is_empty()) {
                *slot = default.map(str::to_owned);
            }
        }
        fill(&mut self.username, username);
        fill(&mut self.email, Some(email));
        fill(&mut self.display_name, Some(display_name));
        fill(&mut self.groups, groups);
        self.admin_groups.retain(|g| !g.trim().is_empty());
        self
    }

    /// Whether the given groups grant administrator rights. `None` when the
    /// mapping does not manage admin rights.
    pub fn grants_admin(&self, groups: &[String]) -> Option<bool> {
        if self.admin_groups.is_empty() {
            return None;
        }
        Some(groups.iter().any(|g| {
            self.admin_groups.iter().any(|a| {
                if a.contains('=') {
                    normalize_dn(a) == normalize_dn(g)
                } else {
                    a.eq_ignore_ascii_case(g)
                        || ldap::dn_first_value(g).is_some_and(|cn| a.eq_ignore_ascii_case(cn))
                }
            })
        }))
    }
}

/// Kind-specific provider settings (everything except secrets).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ProviderConfig {
    Ldap(ldap::LdapConfig),
    Oidc(oidc::OidcConfig),
    Saml(saml::SamlConfig),
}

impl ProviderConfig {
    /// Parse, normalise (apply defaults) and validate `value` for `kind`.
    /// Validation errors are keyed `config.<field>`.
    pub fn parse(kind: ProviderKind, value: serde_json::Value) -> Result<Self, ApiError> {
        /// Serde errors become field errors on the offending input
        /// (`config.issuer_url`, `config.mapping.groups`, …). Serde stops at
        /// the first one, so the offending key is dropped and parsing retried
        /// to report every bad setting at once.
        fn de<T: serde::de::DeserializeOwned>(mut v: serde_json::Value) -> Result<T, ApiError> {
            let mut errors = Errors::default();
            for _ in 0..32 {
                let e = match serde_path_to_error::deserialize::<_, T>(v.clone()) {
                    Ok(parsed) if errors.0.is_empty() => return Ok(parsed),
                    Ok(_) => break,
                    Err(e) => e,
                };
                let path = e.path().to_string();
                let raw = e.inner().to_string();
                let mut segments: Vec<String> = if path == "." || path.is_empty() {
                    Vec::new()
                } else {
                    path.split('.').map(str::to_owned).collect()
                };
                let quoted = |prefix: &str| {
                    raw.strip_prefix(prefix)
                        .and_then(|r| r.split_once('`'))
                        .map(|(name, _)| name.to_owned())
                };
                let message = if let Some(name) = quoted("missing field `") {
                    segments.push(name);
                    "is required".to_owned()
                } else if let Some(name) = quoted("unknown field `") {
                    if segments.last() != Some(&name) {
                        segments.push(name);
                    }
                    "is not a setting for this kind of provider".to_owned()
                } else if segments.last().is_some_and(|k| k == "timeout_seconds") {
                    "must be between 1 and 120".to_owned()
                } else {
                    crate::api::body::plain_message(&raw)
                };
                errors.add(&segments.join("."), message);
                // Drop the offending key and try again; stop if it can't be.
                let Some((last, parents)) = segments.split_last() else {
                    break;
                };
                let parent = parents
                    .iter()
                    .try_fold(&mut v, |node, key| node.get_mut(key.as_str()));
                if parent
                    .and_then(serde_json::Value::as_object_mut)
                    .and_then(|o| o.remove(last.as_str()))
                    .is_none()
                {
                    break;
                }
            }
            Err(errors
                .into_result()
                .err()
                .unwrap_or_else(|| ApiError::invalid("config", "is not valid")))
        }
        // Report every missing required setting at once, before serde stops
        // at the first one.
        let Some(object) = value.as_object() else {
            return Err(ApiError::invalid("config", "must be an object"));
        };
        // Absent settings stop deserialization, so report them (and any blank
        // ones) together; if none is absent, blank ones are reported with the
        // rest of the validation below.
        let absent = |key: &str| object.get(key).is_none_or(serde_json::Value::is_null);
        let blank = |key: &str| {
            absent(key)
                || object
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| s.trim().is_empty())
        };
        if kind.required_settings().iter().any(|k| absent(k)) {
            let mut missing = Errors::default();
            for key in kind.required_settings().iter().filter(|k| blank(k)) {
                missing.add(key, "is required");
            }
            missing.into_result()?;
        }
        let config = match kind {
            ProviderKind::Ldap => Self::Ldap(de::<ldap::LdapConfig>(value)?.normalized()),
            ProviderKind::Oidc => Self::Oidc(de::<oidc::OidcConfig>(value)?.normalized()),
            ProviderKind::Saml => Self::Saml(de::<saml::SamlConfig>(value)?.normalized()),
        };
        let mut errors = Errors::default();
        match &config {
            Self::Ldap(c) => c.validate(&mut errors),
            Self::Oidc(c) => c.validate(&mut errors),
            Self::Saml(c) => c.validate(&mut errors),
        }
        errors.into_result()?;
        Ok(config)
    }

    pub fn mapping(&self) -> &Mapping {
        match self {
            Self::Ldap(c) => &c.mapping,
            Self::Oidc(c) => &c.mapping,
            Self::Saml(c) => &c.mapping,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// The fields that decide where (and as whom) this kind's secret is
    /// sent, and the secret's name. If any of them changes, the secret must
    /// be re-entered: otherwise an administrator could point the provider at
    /// their own server and harvest a write-only secret through `/test` or a
    /// login.
    fn secret_destination(&self) -> (&'static str, Vec<(&'static str, String)>) {
        match self {
            Self::Ldap(c) => (
                ldap::BIND_PASSWORD,
                vec![
                    ("url", c.url.clone()),
                    ("starttls", c.starttls.to_string()),
                    (
                        "ca_certificate",
                        c.ca_certificate.clone().unwrap_or_default(),
                    ),
                    ("bind_dn", c.bind_dn.clone().unwrap_or_default()),
                ],
            ),
            Self::Oidc(c) => (
                oidc::CLIENT_SECRET,
                vec![
                    ("issuer_url", c.issuer_url.clone()),
                    ("client_id", c.client_id.clone()),
                ],
            ),
            Self::Saml(c) => (
                saml::SP_PRIVATE_KEY,
                vec![
                    ("idp_entity_id", c.idp_entity_id.clone()),
                    ("idp_sso_url", c.idp_sso_url.clone()),
                ],
            ),
        }
    }

    /// Changes from `self` to `new` that require re-entering the secret:
    /// `(secret name, changed fields)`, or `None` if nothing relevant changed.
    pub fn secret_rebind(&self, new: &Self) -> Option<(&'static str, Vec<&'static str>)> {
        let (name, old) = self.secret_destination();
        let (_, new) = new.secret_destination();
        let changed: Vec<&'static str> = old
            .iter()
            .zip(&new)
            .filter(|((_, a), (_, b))| a != b)
            .map(|((k, _), _)| *k)
            .collect();
        (!changed.is_empty()).then_some((name, changed))
    }

    /// Audit-friendly description of a configuration change: the changed
    /// keys (`mapping.*` flattened) with their new values; certificates are
    /// recorded as SHA-256 fingerprints.
    pub fn audit_diff(&self, new: &Self) -> serde_json::Value {
        fn flatten(v: &serde_json::Value) -> BTreeMap<String, serde_json::Value> {
            let mut out = BTreeMap::new();
            if let Some(obj) = v.as_object() {
                for (k, v) in obj {
                    match v.as_object() {
                        Some(inner) => {
                            for (ik, iv) in inner {
                                out.insert(format!("{k}.{ik}"), iv.clone());
                            }
                        }
                        None => {
                            out.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
            out
        }
        let (old, new) = (flatten(&self.to_json()), flatten(&new.to_json()));
        let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        let changes: serde_json::Map<String, serde_json::Value> = keys
            .into_iter()
            .filter(|k| old.get(*k) != new.get(*k))
            .map(|k| {
                let v = new.get(k).cloned().unwrap_or(serde_json::Value::Null);
                let v = match v.as_str() {
                    Some(pem) if k.ends_with("certificate") => {
                        serde_json::json!({ "sha256": certificate_fingerprints(pem) })
                    }
                    _ => v,
                };
                (k.clone(), v)
            })
            .collect();
        serde_json::Value::Object(changes)
    }
}

/// Collects `config.<field>` validation messages.
#[derive(Default)]
pub struct Errors(BTreeMap<String, Vec<String>>);

impl Errors {
    pub fn add(&mut self, field: &str, message: impl Into<String>) {
        let key = if field.is_empty() {
            "config".to_owned()
        } else {
            format!("config.{field}")
        };
        self.0.entry(key).or_default().push(message.into());
    }

    /// Require a non-blank value.
    pub fn required(&mut self, field: &str, value: &str) {
        if value.trim().is_empty() {
            self.add(field, "is required");
        }
    }

    /// Require an absolute `http(s)` URL.
    pub fn http_url(&mut self, field: &str, value: &str) {
        match url::Url::parse(value) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host().is_some() => {}
            _ => self.add(field, "must be an absolute http(s) URL"),
        }
    }

    pub fn into_result(self) -> Result<(), ApiError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.0))
        }
    }
}

/// A configured identity provider, as loaded from the database.
#[derive(Debug, Clone)]
pub struct Provider {
    pub id: Uuid,
    pub kind: ProviderKind,
    pub name: String,
    pub enabled: bool,
    pub position: i32,
    pub config: ProviderConfig,
    pub secret_names: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    sealed_secrets: Option<Vec<u8>>,
}

#[derive(sqlx::FromRow)]
struct ProviderRow {
    id: Uuid,
    kind: String,
    name: String,
    enabled: bool,
    position: i32,
    config: serde_json::Value,
    secrets: Option<Vec<u8>>,
    secret_names: Vec<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

const PROVIDER_COLUMNS: &str =
    "id, kind, name, enabled, position, config, secrets, secret_names, created_at, updated_at";

impl TryFrom<ProviderRow> for Provider {
    type Error = anyhow::Error;

    fn try_from(r: ProviderRow) -> anyhow::Result<Self> {
        let kind = ProviderKind::parse(&r.kind)
            .ok_or_else(|| anyhow::anyhow!("unknown provider kind {:?}", r.kind))?;
        // Stored configs were validated on write; only deserialize here.
        let config = match kind {
            ProviderKind::Ldap => ProviderConfig::Ldap(serde_json::from_value(r.config)?),
            ProviderKind::Oidc => ProviderConfig::Oidc(serde_json::from_value(r.config)?),
            ProviderKind::Saml => ProviderConfig::Saml(serde_json::from_value(r.config)?),
        };
        Ok(Self {
            id: r.id,
            kind,
            name: r.name,
            enabled: r.enabled,
            position: r.position,
            config,
            secret_names: r.secret_names,
            created_at: r.created_at,
            updated_at: r.updated_at,
            sealed_secrets: r.secrets,
        })
    }
}

/// An identity provider's subject for the audit log and the logs. Some
/// providers use the email address as the subject (SAML `NameID`); that is
/// personal data, so it is recorded as a short keyed digest instead.
pub fn audit_subject(key: &crate::crypto::SecretKey, subject: &str) -> String {
    // An email address or a distinguished name (`cn=Alice Smith,...`).
    if subject.contains('@') || subject.contains('=') {
        let digest = key.mac("sso.subject.audit.v1", subject.to_lowercase().as_bytes());
        format!("identifying:{}", hex::encode(&digest[..8]))
    } else {
        subject.to_owned()
    }
}

/// Write-only provider secrets, by name.
pub type Secrets = BTreeMap<String, String>;

impl Provider {
    /// Associated data binding sealed secrets to this provider row.
    pub fn secrets_aad(id: Uuid) -> Vec<u8> {
        format!("oxidocket:auth_providers:{id}").into_bytes()
    }

    /// Decrypt this provider's secrets.
    pub fn secrets(&self, config: &Config) -> Result<Secrets, ApiError> {
        let Some(sealed) = &self.sealed_secrets else {
            return Ok(Secrets::new());
        };
        let plain = config
            .secret_key
            .open(&Self::secrets_aad(self.id), sealed)
            .map_err(|e| ApiError::Internal(anyhow::anyhow!("provider {}: {e}", self.id)))?;
        serde_json::from_slice(&plain).map_err(|e| ApiError::Internal(e.into()))
    }

    pub fn secret(&self, config: &Config, name: &str) -> Result<Option<String>, ApiError> {
        Ok(self.secrets(config)?.remove(name))
    }

    /// Seal secrets for storage.
    pub fn seal_secrets(
        config: &Config,
        id: Uuid,
        secrets: &Secrets,
    ) -> Result<Option<Vec<u8>>, ApiError> {
        if secrets.is_empty() {
            return Ok(None);
        }
        let plain = serde_json::to_vec(secrets).map_err(|e| ApiError::Internal(e.into()))?;
        Ok(Some(config.secret_key.seal(&Self::secrets_aad(id), &plain)))
    }

    /// OIDC redirect URI to register at the identity provider.
    pub fn oidc_redirect_url(&self, config: &Config) -> String {
        endpoint_urls(config, ProviderKind::Oidc, self.id, None)
            .callback_url
            .unwrap_or_default()
    }

    /// SAML metadata URL (also the default SP entity ID).
    pub fn saml_metadata_url(&self, config: &Config) -> String {
        endpoint_urls(config, ProviderKind::Saml, self.id, None)
            .sp_metadata_url
            .unwrap_or_default()
    }

    /// Our SAML entity ID and ACS URL for this provider.
    pub fn saml_urls(&self, config: &Config, saml: &saml::SamlConfig) -> saml::SpUrls {
        let urls = endpoint_urls(
            config,
            ProviderKind::Saml,
            self.id,
            saml.sp_entity_id.as_deref(),
        );
        saml::SpUrls {
            entity_id: urls.sp_entity_id.unwrap_or_default(),
            acs_url: urls.callback_url.unwrap_or_default(),
        }
    }

    /// Path (under the public URL) that starts a browser login, if any.
    pub fn login_path(&self) -> String {
        match self.kind {
            ProviderKind::Ldap => format!("/api/v1/auth/ldap/{}/login", self.id),
            ProviderKind::Oidc => format!("/api/v1/auth/oidc/{}/login", self.id),
            ProviderKind::Saml => format!("/api/v1/auth/saml/{}/login", self.id),
        }
    }
}

pub async fn list_providers(db: &PgPool) -> anyhow::Result<Vec<Provider>> {
    let rows: Vec<ProviderRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PROVIDER_COLUMNS} FROM auth_providers ORDER BY position, lower(name)"
    )))
    .fetch_all(db)
    .await?;
    rows.into_iter().map(Provider::try_from).collect()
}

pub async fn get_provider<'e>(
    db: impl PgExecutor<'e>,
    id: Uuid,
) -> anyhow::Result<Option<Provider>> {
    let row: Option<ProviderRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PROVIDER_COLUMNS} FROM auth_providers WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?;
    row.map(Provider::try_from).transpose()
}

/// An enabled provider of `kind`, or 404 (disabled providers do not exist
/// for login purposes).
pub async fn enabled_provider(
    db: &PgPool,
    id: Uuid,
    kind: ProviderKind,
) -> Result<Provider, ApiError> {
    get_provider(db, id)
        .await?
        .filter(|p| p.enabled && p.kind == kind)
        .ok_or_else(|| ApiError::not_found("identity provider"))
}

/// The URLs an identity-provider administrator must register for a provider
/// of `kind` with `id`. Known before the provider is saved (the admin UI
/// picks the id), because the IdP client usually has to exist first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct EndpointUrls {
    /// OIDC redirect URI or SAML assertion consumer service (ACS) URL.
    pub callback_url: Option<String>,
    /// SAML only: our entity ID (the metadata URL unless configured).
    pub sp_entity_id: Option<String>,
    /// SAML only: where our SP metadata is served.
    pub sp_metadata_url: Option<String>,
}

pub fn endpoint_urls(
    config: &Config,
    kind: ProviderKind,
    id: Uuid,
    sp_entity_id: Option<&str>,
) -> EndpointUrls {
    let base = &config.public_url;
    match kind {
        ProviderKind::Ldap => EndpointUrls::default(),
        ProviderKind::Oidc => EndpointUrls {
            callback_url: Some(format!("{base}/api/v1/auth/oidc/{id}/callback")),
            ..EndpointUrls::default()
        },
        ProviderKind::Saml => {
            let metadata = format!("{base}/api/v1/auth/saml/{id}/metadata");
            EndpointUrls {
                callback_url: Some(format!("{base}/api/v1/auth/saml/{id}/acs")),
                sp_entity_id: Some(
                    sp_entity_id
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map_or_else(|| metadata.clone(), str::to_owned),
                ),
                sp_metadata_url: Some(metadata),
            }
        }
    }
}

/// Whether username/password login against local accounts is allowed.
/// `OXIDOCKET_FORCE_LOCAL_LOGIN=1` overrides the administrator's setting so an
/// instance can always be recovered. The identity team's `/auth/login` must
/// call this.
pub async fn local_login_enabled(db: &PgPool, config: &Config) -> sqlx::Result<bool> {
    if config.force_local_login {
        return Ok(true);
    }
    let enabled: Option<bool> =
        sqlx::query_scalar("SELECT local_login_enabled FROM auth_settings WHERE singleton")
            .fetch_optional(db)
            .await?;
    Ok(enabled.unwrap_or(true))
}

/// Identity asserted by an identity provider, normalised across protocols.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalIdentity {
    /// Stable, provider-unique subject (LDAP entryUUID/DN, OIDC `sub`, SAML NameID).
    pub subject: String,
    pub username: Option<String>,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub groups: Vec<String>,
}

/// Parse one or more PEM certificates (DER bytes out).
pub fn pem_certificates(
    pem: &str,
) -> anyhow::Result<Vec<rustls::pki_types::CertificateDer<'static>>> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let certs = CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<Result<Vec<_>, _>>()?;
    anyhow::ensure!(!certs.is_empty(), "no certificates found");
    Ok(certs)
}

/// SHA-256 fingerprints (`AB:CD:…`) of PEM certificates, for audit logs.
pub fn certificate_fingerprints(pem: &str) -> Vec<String> {
    use sha2::{Digest, Sha256};
    pem_certificates(pem)
        .unwrap_or_default()
        .iter()
        .map(|c| {
            Sha256::digest(c.as_ref())
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":")
        })
        .collect()
}

/// The one outbound HTTP client for identity providers (OIDC discovery,
/// token exchange, SAML reachability checks). It never follows redirects,
/// which would open it to SSRF, and times out after 10 seconds.
pub fn http_client() -> &'static openidconnect::reqwest::Client {
    use openidconnect::reqwest;
    static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
        reqwest::ClientBuilder::new()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("static reqwest client configuration is valid")
    });
    &CLIENT
}

/// The admin UI's label for a configuration setting, for messages.
pub fn setting_label(key: &str) -> &str {
    match key {
        "url" => "Server URL",
        "starttls" => "StartTLS",
        "bind_dn" => "Service account DN",
        "user_base_dn" => "User search base",
        "issuer_url" => "Issuer URL",
        "client_id" => "Client ID",
        "idp_entity_id" => "Identity provider entity ID",
        "idp_sso_url" => "Single sign-on URL",
        "idp_certificate" => "Identity provider signing certificate",
        other => other,
    }
}

/// An error with its sources ("a: b: c"), for logs and test details.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        out.push_str(": ");
        out.push_str(&s.to_string());
        source = s.source();
    }
    out
}

/// A short, plain-language cause for a failed connectivity test against
/// `target` (the URL the administrator typed), from the technical error
/// chain. The chain itself is still returned as the details.
pub fn explain_failure(target: &str, technical: &str) -> String {
    let t = technical.to_lowercase();
    let host = url::Url::parse(target)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| target.to_owned());
    let has = |needles: &[&str]| needles.iter().any(|n| t.contains(n));
    if has(&["oxidocket_secret_key"]) {
        return "The stored secret can't be decrypted (was OXIDOCKET_SECRET_KEY changed?). Enter it again."
            .into();
    }
    if has(&["connection refused"]) {
        return format!("Couldn't reach {target} (connection refused).");
    }
    if has(&[
        "dns error",
        "failed to lookup address",
        "nodename nor servname",
        "name or service not known",
        "no such host",
    ]) {
        return format!("Couldn't find the server {host} (the name doesn't resolve).");
    }
    if has(&["timed out", "timeout", "deadline"]) {
        return format!("Couldn't reach {target} (no answer in time).");
    }
    if has(&["certificate", "unknownissuer", "tls", "handshake"]) {
        return format!(
            "Couldn't verify the TLS certificate of {host}. Add its CA certificate or fix the server's certificate."
        );
    }
    if has(&["unexpected issuer", "issuer mismatch"]) {
        return "The issuer in the discovery document doesn't match the Issuer URL exactly (host, port and trailing slash must be identical)."
            .into();
    }
    if has(&["404", "not found"]) && has(&["openid-configuration", "discovery"]) {
        return format!(
            "{target}/.well-known/openid-configuration was not found. Check the Issuer URL."
        );
    }
    if has(&[
        "service account bind failed",
        "invalidcredentials",
        "invalid credentials",
    ]) {
        return "The directory rejected the service account. Check its DN and password.".into();
    }
    if has(&["user_base_dn"]) {
        return "Connected, but the user search base wasn't found. Check the DN.".into();
    }
    if has(&["bind_password secret is empty"]) {
        return "A service account DN is set but its password isn't.".into();
    }
    "The test failed. See the details.".into()
}

/// Case-insensitive de-duplication helper for multi-valued attributes.
pub fn dedup(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty() && seen.insert(v.to_lowercase()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_shaped_subjects_are_logged_as_a_digest() {
        let key = crate::crypto::SecretKey::from_bytes([1; 32]);
        assert_eq!(audit_subject(&key, "alice-sub-42"), "alice-sub-42");
        // A distinguished name carries a person's name.
        let dn = audit_subject(&key, "cn=Alice Smith,ou=people,dc=example");
        assert!(dn.starts_with("identifying:") && !dn.to_lowercase().contains("alice"));
        let a = audit_subject(&key, "Alice@Example.org");
        assert!(a.starts_with("identifying:") && !a.to_lowercase().contains("alice"));
        assert_eq!(a, audit_subject(&key, "alice@example.org"));
        assert_ne!(
            a,
            audit_subject(
                &crate::crypto::SecretKey::from_bytes([2; 32]),
                "alice@example.org"
            )
        );
    }

    fn field_errors(kind: ProviderKind, v: serde_json::Value) -> BTreeMap<String, Vec<String>> {
        match ProviderConfig::parse(kind, v) {
            Err(ApiError::Validation(map)) => map,
            other => panic!("expected field errors, got {other:?}"),
        }
    }

    #[test]
    fn test_failures_are_explained_plainly() {
        let t = "https://id.invalid.example/realms/acme";
        assert_eq!(
            explain_failure(
                t,
                "identity provider discovery failed: Request failed: client error (Connect): dns error: failed to lookup address information: nodename nor servname provided, or not known"
            ),
            "Couldn't find the server id.invalid.example (the name doesn't resolve)."
        );
        assert_eq!(
            explain_failure(
                "ldap://ad:389",
                "directory error: I/O error: Connection refused (os error 61)"
            ),
            "Couldn't reach ldap://ad:389 (connection refused)."
        );
        assert!(
            explain_failure(
                "ldaps://ad",
                "I/O error: invalid peer certificate: UnknownIssuer"
            )
            .contains("TLS certificate of ad")
        );
        assert!(
            explain_failure("ldap://ad", "service account bind failed: rc=49")
                .contains("service account")
        );
        assert_eq!(
            explain_failure(t, "something odd"),
            "The test failed. See the details."
        );
    }

    #[test]
    fn config_errors_land_on_the_right_fields() {
        use serde_json::json;
        // Every missing required setting at once, as "is required".
        let e = field_errors(ProviderKind::Oidc, json!({}));
        assert_eq!(e["config.issuer_url"], ["is required"]);
        assert_eq!(e["config.client_id"], ["is required"]);
        let e = field_errors(ProviderKind::Saml, json!({ "idp_entity_id": " " }));
        assert_eq!(
            e.keys().collect::<Vec<_>>(),
            [
                "config.idp_certificate",
                "config.idp_entity_id",
                "config.idp_sso_url"
            ]
        );
        // Wrong types and unknown keys name their path; no Rust type names.
        let e = field_errors(
            ProviderKind::Ldap,
            json!({ "url": "ldap://x", "user_base_dn": "dc=x", "timeout_seconds": "abc" }),
        );
        assert_eq!(e["config.timeout_seconds"], ["must be between 1 and 120"]);
        let e = field_errors(
            ProviderKind::Oidc,
            json!({ "issuer_url": "https://x", "client_id": "c", "mapping": { "usrname": "u" } }),
        );
        assert!(e.contains_key("config.mapping.usrname"), "{e:?}");
        let e = field_errors(ProviderKind::Oidc, json!("nope"));
        assert_eq!(e["config"], ["must be an object"]);
    }

    #[test]
    fn mapping_defaults_fill_only_unset_names() {
        let m = Mapping {
            email: Some("emailAddress".into()),
            username: Some("  ".into()),
            admin_groups: vec![String::new(), "admins".into()],
            ..Mapping::default()
        }
        .with_defaults(Some("uid"), "mail", "cn", None);
        assert_eq!(m.username.as_deref(), Some("uid"));
        assert_eq!(m.email.as_deref(), Some("emailAddress"));
        assert_eq!(m.display_name.as_deref(), Some("cn"));
        assert_eq!(m.groups, None);
        assert_eq!(m.admin_groups, vec!["admins".to_owned()]);
    }

    #[test]
    fn admin_groups_match_names_and_dns_case_insensitively() {
        let m = Mapping {
            admin_groups: vec!["OxiAdmins".into()],
            ..Mapping::default()
        };
        assert_eq!(m.grants_admin(&["oxiadmins".into()]), Some(true));
        assert_eq!(
            m.grants_admin(&["cn=OxiAdmins,ou=groups,dc=example,dc=org".into()]),
            Some(true)
        );
        assert_eq!(m.grants_admin(&["/oxiadmins".into()]), Some(false));
        // A DN entry matches only that exact DN, not any group with that CN.
        let dn = Mapping {
            admin_groups: vec!["CN=OxiAdmins, OU=Groups,DC=example,DC=org".into()],
            ..Mapping::default()
        };
        assert_eq!(
            dn.grants_admin(&["cn=oxiadmins,ou=groups,dc=example,dc=org".into()]),
            Some(true)
        );
        assert_eq!(
            dn.grants_admin(&["cn=oxiadmins,ou=evil,dc=example,dc=org".into()]),
            Some(false)
        );
        assert_eq!(dn.grants_admin(&["oxiadmins".into()]), Some(false));
        assert_eq!(m.grants_admin(&["users".into()]), Some(false));
        assert_eq!(m.grants_admin(&[]), Some(false));
        assert_eq!(Mapping::default().grants_admin(&["x".into()]), None);
    }

    #[test]
    fn mapping_rejects_unknown_fields_and_defaults_auto_create() {
        let m: Mapping = serde_json::from_str("{}").unwrap();
        assert!(m.auto_create);
        assert!(
            Mapping::default().auto_create,
            "an omitted mapping keeps auto_create"
        );
        assert!(serde_json::from_str::<Mapping>(r#"{"usrname":"x"}"#).is_err());
    }

    #[test]
    fn dedup_trims_and_ignores_case() {
        assert_eq!(
            dedup(vec!["a".into(), " A ".into(), String::new(), "b".into()]),
            vec!["a".to_owned(), "b".to_owned()]
        );
    }
}
