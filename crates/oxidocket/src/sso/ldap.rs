// SPDX-License-Identifier: MPL-2.0

//! LDAP authentication: bind as a service account, search for the user,
//! then bind as the user with the supplied password.
//!
//! Security notes:
//! * User input is escaped with `ldap3::ldap_escape` (RFC 4515) before it is
//!   placed into search filters, so it cannot change the filter structure.
//! * An empty password is rejected *before* any bind: many servers treat a
//!   simple bind with an empty password as an anonymous bind and report
//!   success (RFC 4513 "unauthenticated bind").
//! * TLS (`ldaps://` or StartTLS) always verifies the server certificate,
//!   against the configured CA certificate or the system roots. There is no
//!   "skip verification" switch.

use std::{sync::Arc, time::Duration};

use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry, ldap_escape};
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Errors, ExternalIdentity, Mapping, dedup};

pub const BIND_PASSWORD: &str = "bind_password";
/// Longest login name accepted (longer input is rejected before any I/O).
pub const MAX_USERNAME: usize = 256;
const MAX_PASSWORD: usize = 1024;

/// LDAP provider settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LdapConfig {
    /// `ldap://host:389` or `ldaps://host:636`.
    pub url: String,
    /// Upgrade an `ldap://` connection with StartTLS (recommended when not using `ldaps://`).
    #[serde(default)]
    pub starttls: bool,
    /// PEM CA certificate(s) to trust for TLS; empty uses the system roots.
    #[serde(default)]
    pub ca_certificate: Option<String>,
    /// Service account DN used to search for users; empty searches anonymously.
    /// Its password is the write-only secret `bind_password`.
    #[serde(default)]
    pub bind_dn: Option<String>,
    /// Where to search for users, e.g. `ou=people,dc=example,dc=org`.
    pub user_base_dn: String,
    /// Search filter; `{username}` is replaced by the escaped login name.
    #[serde(default = "default_user_filter")]
    pub user_filter: String,
    /// Attribute with a stable unique id (default `entryUUID`; falls back to the DN).
    #[serde(default = "default_id_attribute")]
    pub id_attribute: String,
    /// Optional group search base, e.g. `ou=groups,dc=example,dc=org`.
    #[serde(default)]
    pub group_base_dn: Option<String>,
    /// Group search filter; `{dn}` and `{username}` are replaced (escaped).
    #[serde(default = "default_group_filter")]
    pub group_filter: String,
    /// Attribute holding a group's name (default `cn`).
    #[serde(default = "default_group_name_attribute")]
    pub group_name_attribute: String,
    /// Network timeout in seconds (default 10).
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default)]
    pub mapping: Mapping,
}

fn default_user_filter() -> String {
    "(&(objectClass=person)(uid={username}))".into()
}
fn default_id_attribute() -> String {
    "entryUUID".into()
}
fn default_group_filter() -> String {
    "(|(member={dn})(uniqueMember={dn})(memberUid={username}))".into()
}
fn default_group_name_attribute() -> String {
    "cn".into()
}
fn default_timeout() -> u64 {
    10
}

impl LdapConfig {
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.mapping = self.mapping.with_defaults(Some("uid"), "mail", "cn", None);
        for opt in [
            &mut self.bind_dn,
            &mut self.group_base_dn,
            &mut self.ca_certificate,
        ] {
            if opt.as_deref().is_some_and(|s| s.trim().is_empty()) {
                *opt = None;
            }
        }
        self
    }

    pub fn validate(&self, e: &mut Errors) {
        match url::Url::parse(&self.url) {
            Ok(u) if matches!(u.scheme(), "ldap" | "ldaps") && u.host().is_some() => {
                if self.starttls && u.scheme() == "ldaps" {
                    e.add("starttls", "StartTLS cannot be combined with ldaps://");
                }
            }
            _ => e.add("url", "must be an ldap:// or ldaps:// URL"),
        }
        e.required("user_base_dn", &self.user_base_dn);
        if !self.user_filter.contains("{username}") {
            e.add("user_filter", "must contain {username}");
        }
        if !is_balanced_filter(&self.user_filter) {
            e.add("user_filter", "must be a parenthesised LDAP filter");
        }
        if self.group_base_dn.is_some() && !is_balanced_filter(&self.group_filter) {
            e.add("group_filter", "must be a parenthesised LDAP filter");
        }
        e.required("id_attribute", &self.id_attribute);
        if !(1..=120).contains(&self.timeout_seconds) {
            e.add("timeout_seconds", "must be between 1 and 120");
        }
        if let Some(pem) = &self.ca_certificate
            && super::pem_certificates(pem).is_err()
        {
            e.add("ca_certificate", "must contain PEM certificates");
        }
    }

    fn tls_config(&self) -> anyhow::Result<Option<Arc<ClientConfig>>> {
        let Some(pem) = &self.ca_certificate else {
            return Ok(None); // ldap3 then verifies against the system roots
        };
        let mut roots = RootCertStore::empty();
        for cert in super::pem_certificates(pem)? {
            roots.add(cert)?;
        }
        // rustls 0.23.48 deprecates the ring provider (no post-quantum key
        // exchange). ring is this project's TLS backend everywhere (sqlx,
        // ldap3); moving to aws-lc-rs is a separate decision.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Some(Arc::new(config)))
    }
}

fn is_balanced_filter(f: &str) -> bool {
    let f = f.trim();
    if !(f.starts_with('(') && f.ends_with(')')) {
        return false;
    }
    let mut depth = 0i32;
    for c in f.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// Substitute `{name}` placeholders with RFC 4515-escaped values.
pub fn fill_filter(template: &str, vars: &[(&str, &str)]) -> String {
    vars.iter().fold(template.to_owned(), |acc, (name, value)| {
        acc.replace(&format!("{{{name}}}"), &ldap_escape(*value))
    })
}

/// First RDN value of a DN (`cn=admins,ou=groups` -> `admins`), if it looks like a DN.
pub fn dn_first_value(dn: &str) -> Option<&str> {
    let first = dn.split(',').next()?;
    let (attr, value) = first.split_once('=')?;
    (!attr.trim().is_empty() && dn.contains(',')).then(|| value.trim())
}

#[derive(Debug, thiserror::Error)]
pub enum LdapError {
    /// Unknown user, wrong password, or ambiguous match. Callers must not
    /// reveal which.
    #[error("invalid username or password")]
    InvalidCredentials,
    #[error("directory error: {0}")]
    Directory(String),
}

impl From<ldap3::LdapError> for LdapError {
    fn from(e: ldap3::LdapError) -> Self {
        Self::Directory(e.to_string())
    }
}

async fn connect(config: &LdapConfig) -> Result<ldap3::Ldap, LdapError> {
    let timeout = Duration::from_secs(config.timeout_seconds);
    let mut settings = LdapConnSettings::new()
        .set_conn_timeout(timeout)
        .set_starttls(config.starttls);
    if let Some(tls) = config
        .tls_config()
        .map_err(|e| LdapError::Directory(format!("TLS configuration: {e}")))?
    {
        settings = settings.set_config(tls);
    }
    let (conn, mut ldap) = LdapConnAsync::with_settings(settings, &config.url).await?;
    ldap3::drive!(conn);
    ldap.with_timeout(timeout);
    Ok(ldap)
}

async fn service_bind(
    ldap: &mut ldap3::Ldap,
    config: &LdapConfig,
    bind_password: Option<&str>,
) -> Result<(), LdapError> {
    if let Some(dn) = &config.bind_dn {
        let pw = bind_password.unwrap_or_default();
        if pw.is_empty() {
            return Err(LdapError::Directory(
                "bind_dn is set but the bind_password secret is empty".into(),
            ));
        }
        ldap.simple_bind(dn, pw)
            .await?
            .success()
            .map_err(|e| LdapError::Directory(format!("service account bind failed: {e}")))?;
    }
    Ok(())
}

fn first(entry: &SearchEntry, attr: Option<&str>) -> Option<String> {
    let attr = attr?;
    entry
        .attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(attr))
        .and_then(|(_, v)| v.first().cloned())
        .filter(|v| !v.trim().is_empty())
}

fn all(entry: &SearchEntry, attr: &str) -> Vec<String> {
    entry
        .attrs
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(attr))
        .flat_map(|(_, v)| v.iter().cloned())
        .collect()
}

/// Authenticate `username`/`password` against the directory.
pub async fn authenticate(
    config: &LdapConfig,
    bind_password: Option<&str>,
    username: &str,
    password: &str,
) -> Result<ExternalIdentity, LdapError> {
    let username = username.trim();
    if username.is_empty()
        || password.is_empty()
        || username.len() > MAX_USERNAME
        || password.len() > MAX_PASSWORD
    {
        return Err(LdapError::InvalidCredentials);
    }
    let m = &config.mapping;
    let mut ldap = connect(config).await?;
    service_bind(&mut ldap, config, bind_password).await?;

    let filter = fill_filter(&config.user_filter, &[("username", username)]);
    let mut attrs: Vec<&str> = vec![config.id_attribute.as_str()];
    attrs.extend(
        [&m.username, &m.email, &m.display_name, &m.groups]
            .into_iter()
            .filter_map(|a| a.as_deref()),
    );
    let (entries, _) = ldap
        .search(&config.user_base_dn, Scope::Subtree, &filter, attrs)
        .await?
        .success()?;
    if entries.len() > 1 {
        tracing::warn!(
            count = entries.len(),
            "LDAP user filter matched more than one entry; refusing sign-on"
        );
    }
    let entry = (entries.len() == 1)
        .then(|| SearchEntry::construct(entries.into_iter().next().expect("one entry")));

    // Prove the password by binding as the user before anything else, and
    // bind as a DN that cannot exist when the name matched nothing: a failed
    // sign-in then does the same work (search + one refused bind) whether
    // or not the name is in the directory, so its timing doesn't tell.
    let dn = entry.as_ref().map_or_else(
        || {
            format!(
                "cn=oxidocket-absent-{},{}",
                uuid::Uuid::new_v4().simple(),
                config.user_base_dn
            )
        },
        |e| e.dn.clone(),
    );
    let bound = ldap.simple_bind(&dn, password).await?.success();
    let (Some(entry), Ok(_)) = (entry, bound) else {
        let _ = ldap.unbind().await;
        return Err(LdapError::InvalidCredentials);
    };

    let mut groups = m
        .groups
        .as_deref()
        .map(|a| all(&entry, a))
        .unwrap_or_default();
    if let Some(base) = &config.group_base_dn {
        // Group lookups run as the service account again, as before.
        service_bind(&mut ldap, config, bind_password).await?;
        let filter = fill_filter(
            &config.group_filter,
            &[("dn", &entry.dn), ("username", username)],
        );
        let (found, _) = ldap
            .search(
                base,
                Scope::Subtree,
                &filter,
                vec![config.group_name_attribute.as_str()],
            )
            .await?
            .success()?;
        groups.extend(found.into_iter().map(SearchEntry::construct).flat_map(|g| {
            let names = all(&g, &config.group_name_attribute);
            if names.is_empty() { vec![g.dn] } else { names }
        }));
    }
    let _ = ldap.unbind().await;

    identity(config, &entry, username, groups)
}

/// Map an authenticated user entry to an identity.
fn identity(
    config: &LdapConfig,
    entry: &SearchEntry,
    username: &str,
    groups: Vec<String>,
) -> Result<ExternalIdentity, LdapError> {
    let m = &config.mapping;
    // Never fall back to the DN: DNs change on renames and moves, and a
    // silently different subject would create a second account.
    let subject = stable_id(entry, &config.id_attribute).ok_or_else(|| {
        LdapError::Directory(format!(
            "user entry has no {} attribute (check id_attribute)",
            config.id_attribute
        ))
    })?;
    Ok(ExternalIdentity {
        subject,
        username: first(entry, m.username.as_deref()).or_else(|| Some(username.to_owned())),
        email: first(entry, m.email.as_deref()),
        display_name: first(entry, m.display_name.as_deref()),
        groups: dedup(groups),
    })
}

/// The entry's stable id. Text values (OpenLDAP `entryUUID`) are used as
/// is; binary values (Active Directory `objectGUID`, which ldap3 returns in
/// `bin_attrs`) are rendered as a GUID string when 16 bytes long, else hex.
fn stable_id(entry: &SearchEntry, attr: &str) -> Option<String> {
    if let Some(text) = first(entry, Some(attr)) {
        return Some(text);
    }
    let bytes = entry
        .bin_attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(attr))
        .and_then(|(_, v)| v.first())
        .filter(|b| !b.is_empty())?;
    Some(match <[u8; 16]>::try_from(bytes.as_slice()) {
        Ok(b) => guid_string(b),
        Err(_) => hex::encode(bytes),
    })
}

/// Microsoft GUID text form: the first three fields are little-endian.
fn guid_string(b: [u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{}-{}",
        b[3],
        b[2],
        b[1],
        b[0],
        b[5],
        b[4],
        b[7],
        b[6],
        hex::encode(&b[8..10]),
        hex::encode(&b[10..16])
    )
}

/// Connectivity check for the admin "test" button: connect (with TLS as
/// configured), bind the service account and read the user search base.
pub async fn test_connection(
    config: &LdapConfig,
    bind_password: Option<&str>,
) -> Result<String, LdapError> {
    let mut ldap = connect(config).await?;
    service_bind(&mut ldap, config, bind_password).await?;
    let (entries, _) = ldap
        .search(
            &config.user_base_dn,
            Scope::Base,
            "(objectClass=*)",
            vec!["1.1"],
        )
        .await?
        .success()
        .map_err(|e| LdapError::Directory(format!("user_base_dn not readable: {e}")))?;
    let _ = ldap.unbind().await;
    if entries.is_empty() {
        return Err(LdapError::Directory("user_base_dn not found".into()));
    }
    Ok(format!(
        "connected{} and found {}",
        if config.starttls || config.url.starts_with("ldaps") {
            " over TLS"
        } else {
            ""
        },
        config.user_base_dn
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_input_is_escaped() {
        let f = fill_filter("(uid={username})", &[("username", "*)(uid=*))(|(uid=*")]);
        assert_eq!(f, r"(uid=\2a\29\28uid=\2a\29\29\28|\28uid=\2a)");
        assert_eq!(
            fill_filter("(cn={username})", &[("username", "a\\b\0c")]),
            r"(cn=a\5cb\00c)"
        );
        assert_eq!(
            fill_filter("(member={dn})", &[("dn", "cn=x (y),dc=z")]),
            r"(member=cn=x \28y\29,dc=z)"
        );
        assert_eq!(
            fill_filter("(uid={username})", &[("username", "alice")]),
            "(uid=alice)"
        );
    }

    #[test]
    fn dn_first_value_extracts_cn() {
        assert_eq!(dn_first_value("cn=admins,ou=groups,dc=x"), Some("admins"));
        assert_eq!(dn_first_value("admins"), None);
        assert_eq!(dn_first_value("a=b"), None);
    }

    fn base() -> LdapConfig {
        serde_json::from_value(serde_json::json!({
            "url": "ldap://ldap.example:389",
            "user_base_dn": "ou=people,dc=example,dc=org",
        }))
        .unwrap()
    }

    fn errors(c: &LdapConfig) -> Vec<String> {
        let mut e = Errors::default();
        c.validate(&mut e);
        e.0.into_keys().collect()
    }

    #[test]
    fn defaults_and_validation() {
        let c = base().normalized();
        assert_eq!(c.mapping.username.as_deref(), Some("uid"));
        assert_eq!(c.mapping.email.as_deref(), Some("mail"));
        assert_eq!(errors(&c), Vec::<String>::new());

        let mut bad = c.clone();
        bad.url = "http://x".into();
        bad.user_filter = "uid=x".into();
        bad.timeout_seconds = 0;
        bad.ca_certificate = Some("nope".into());
        assert_eq!(
            errors(&bad),
            [
                "config.ca_certificate",
                "config.timeout_seconds",
                "config.url",
                "config.user_filter"
            ]
        );
        let mut both = c;
        both.url = "ldaps://x".into();
        both.starttls = true;
        assert_eq!(errors(&both), ["config.starttls"]);
    }

    fn entry(attrs: &[(&str, &str)], bin: &[(&str, &[u8])]) -> SearchEntry {
        SearchEntry {
            dn: "CN=Alice,OU=People,DC=corp,DC=example".into(),
            attrs: attrs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), vec![(*v).to_owned()]))
                .collect(),
            bin_attrs: bin
                .iter()
                .map(|(k, v)| ((*k).to_owned(), vec![v.to_vec()]))
                .collect(),
        }
    }

    #[test]
    fn binary_object_guid_becomes_the_subject() {
        let mut c = base().normalized();
        c.id_attribute = "objectGUID".into();
        // GUID 01020304-0506-0708-090a-0b0c0d0e0f10, as AD stores it.
        let raw: [u8; 16] = [4, 3, 2, 1, 6, 5, 8, 7, 9, 10, 11, 12, 13, 14, 15, 16];
        let e = entry(&[("mail", "alice@corp.example")], &[("objectGUID", &raw)]);
        let id = identity(&c, &e, "alice", vec![]).unwrap();
        assert_eq!(id.subject, "01020304-0506-0708-090a-0b0c0d0e0f10");
        assert_eq!(id.email.as_deref(), Some("alice@corp.example"));

        let e = entry(&[], &[("objectGUID", &[1, 2, 3])]);
        assert_eq!(identity(&c, &e, "a", vec![]).unwrap().subject, "010203");
    }

    #[test]
    fn missing_id_attribute_fails_instead_of_using_the_dn() {
        let c = base().normalized(); // id_attribute = entryUUID
        let e = entry(&[("uid", "alice")], &[]);
        assert!(matches!(
            identity(&c, &e, "alice", vec![]),
            Err(LdapError::Directory(m)) if m.contains("entryUUID")
        ));
        let e = entry(&[("entryUUID", "42e3fa70-8174")], &[]);
        assert_eq!(
            identity(&c, &e, "alice", vec![]).unwrap().subject,
            "42e3fa70-8174"
        );
    }

    #[tokio::test]
    async fn empty_password_is_rejected_before_connecting() {
        // The URL is unreachable: an attempt to connect would yield a
        // Directory error, not InvalidCredentials.
        let mut c = base();
        c.url = "ldap://127.0.0.1:1".into();
        for (u, p) in [("alice", ""), ("", "pw"), ("  ", "pw")] {
            assert!(matches!(
                authenticate(&c, None, u, p).await,
                Err(LdapError::InvalidCredentials)
            ));
        }
        assert!(matches!(
            authenticate(&c, None, "alice", "pw").await,
            Err(LdapError::Directory(_))
        ));
    }
}
