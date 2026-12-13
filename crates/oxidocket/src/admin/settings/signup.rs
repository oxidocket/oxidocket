// SPDX-License-Identifier: MPL-2.0

//! Self-registration policy: off, open, or restricted to email domains.
//!
//! Allow-list entries are either an exact domain (`acme.com`) or every
//! subdomain of one (`*.acme.com`, which does not include `acme.com` itself:
//! list both if you want both). Entries and email domains are compared in
//! their IDNA ASCII form, so `bücher.example` and `xn--bcher-kva.example`
//! are the same domain. IP literals and all-numeric top-level labels are
//! rejected.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SignupMode {
    /// Administrators create every account.
    Off,
    /// Anyone who can reach the instance may register.
    Open,
    /// Only addresses matching `allowed_domains` may register.
    Domains,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SignupPolicy {
    pub mode: SignupMode,
    /// `acme.com` (exactly that domain) or `*.acme.com` (any subdomain),
    /// stored lower-case in IDNA ASCII form. Required for `domains` mode.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

const WILDCARD: &str = "*.";

/// Best-effort normalisation of an allow-list entry: trimmed, a leading `@`
/// dropped, IDNA-encoded and lower-cased. Invalid input is returned
/// lower-cased so validation can report it.
pub fn normalize_entry(entry: &str) -> String {
    let e = entry.trim().trim_start_matches('@').to_lowercase();
    let (prefix, domain) = e
        .strip_prefix(WILDCARD)
        .map_or(("", e.as_str()), |d| (WILDCARD, d));
    match idna::domain_to_ascii(domain) {
        Ok(ascii) if !ascii.is_empty() => format!("{prefix}{ascii}"),
        _ => e.clone(),
    }
}

/// An ASCII DNS name with at least two labels of letters, digits and inner
/// hyphens, whose top-level label is not all digits (so no IP literals).
pub fn is_domain(d: &str) -> bool {
    let labels: Vec<&str> = d.split('.').collect();
    d.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        && labels
            .last()
            .is_some_and(|tld| !tld.chars().all(|c| c.is_ascii_digit()))
}

/// Problems with a policy's allow-list.
pub fn rule_errors(policy: &SignupPolicy, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    if policy.mode == SignupMode::Domains && policy.allowed_domains.is_empty() {
        out.push("must list at least one domain in `domains` mode".to_owned());
    }
    if policy.allowed_domains.len() > max {
        out.push(format!("must list at most {max} domains"));
    }
    for d in &policy.allowed_domains {
        if !is_domain(d.strip_prefix(WILDCARD).unwrap_or(d)) {
            out.push(format!(
                "{d:?} is not a domain name (use acme.com or *.acme.com; IP addresses are not allowed)"
            ));
        }
    }
    out
}

/// Does an (unverified) email domain match an allow-list entry?
fn matches(entry: &str, domain: &str) -> bool {
    match entry.strip_prefix(WILDCARD) {
        Some(parent) => domain
            .strip_suffix(parent)
            .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
        None => entry == domain,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Settings,
    Environment,
}

/// Whether and how people can register themselves right now.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EffectiveSignup {
    pub enabled: bool,
    pub mode: SignupMode,
    pub allowed_domains: Vec<String>,
    /// Where the policy comes from: instance settings or `OXIDOCKET_ALLOW_SIGNUP`.
    pub source: Source,
}

impl EffectiveSignup {
    /// The stored policy, else the environment's.
    pub fn resolve(stored: Option<&SignupPolicy>, env_allows: bool) -> Self {
        match stored {
            Some(p) => Self {
                enabled: p.mode != SignupMode::Off,
                mode: p.mode,
                allowed_domains: p.allowed_domains.clone(),
                source: Source::Settings,
            },
            None => Self {
                enabled: env_allows,
                mode: if env_allows {
                    SignupMode::Open
                } else {
                    SignupMode::Off
                },
                allowed_domains: Vec::new(),
                source: Source::Environment,
            },
        }
    }

    /// Check a signup request: 403 when signup is off, 422 on `email` when
    /// the address is missing or outside the allowed domains.
    pub fn check(&self, email: Option<&str>) -> ApiResult<()> {
        if !self.enabled {
            return Err(ApiError::forbidden("self-registration is disabled"));
        }
        if self.mode != SignupMode::Domains {
            return Ok(());
        }
        let list = self.allowed_domains.join(", ");
        let Some(email) = email else {
            return Err(ApiError::invalid(
                "email",
                format!("is required; use an address at {list}"),
            ));
        };
        let domain = email
            .rsplit_once('@')
            .and_then(|(_, d)| idna::domain_to_ascii(d).ok())
            .unwrap_or_default();
        if !domain.is_empty() && self.allowed_domains.iter().any(|e| matches(e, &domain)) {
            Ok(())
        } else {
            Err(ApiError::invalid(
                "email",
                format!("must be an address at {list}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(domains: &[&str]) -> EffectiveSignup {
        let p = SignupPolicy {
            mode: SignupMode::Domains,
            allowed_domains: domains.iter().map(|d| normalize_entry(d)).collect(),
        };
        EffectiveSignup::resolve(Some(&p), false)
    }

    #[test]
    fn domains_are_validated() {
        assert!(
            is_domain("acme.com") && is_domain("a-b.co.uk") && is_domain("xn--bcher-kva.example")
        );
        for bad in [
            "acme", "-a.com", "a..com", "a b.com", "ACME.com", "a.com.", "10.0.0.1", "a.123",
        ] {
            assert!(!is_domain(bad), "{bad}");
        }
        assert_eq!(
            normalize_entry(" @Bücher.Example "),
            "xn--bcher-kva.example"
        );
        assert_eq!(normalize_entry("*.Acme.COM"), "*.acme.com");
        let p = SignupPolicy {
            mode: SignupMode::Domains,
            allowed_domains: vec![
                "*.acme.com".into(),
                "192.168.1.1".into(),
                "*.*.x.com".into(),
            ],
        };
        assert_eq!(rule_errors(&p, 10).len(), 2);
    }

    #[test]
    fn emails_match_exact_and_wildcard_entries() {
        let p = policy(&["acme.test", "*.corp.test", "bücher.example"]);
        assert!(p.check(Some("a@ACME.test")).is_ok());
        assert!(p.check(Some("a@eu.corp.test")).is_ok());
        assert!(p.check(Some("a@x.eu.corp.test")).is_ok());
        assert!(p.check(Some("a@BÜCHER.example")).is_ok());
        assert!(p.check(Some("a@xn--bcher-kva.example")).is_ok());
        for bad in [
            "a@corp.test",
            "a@evilcorp.test",
            "a@evil-acme.test",
            "a@acme.test.evil.io",
            "a@sub.acme.test",
            "nope",
        ] {
            assert!(p.check(Some(bad)).is_err(), "{bad}");
        }
        assert!(p.check(None).is_err());
    }

    #[test]
    fn environment_fallback() {
        let on = EffectiveSignup::resolve(None, true);
        assert!(on.enabled && on.source == Source::Environment && on.check(None).is_ok());
        let off = EffectiveSignup::resolve(None, false);
        assert!(matches!(off.check(None), Err(ApiError::Forbidden(_))));
        let closed = EffectiveSignup::resolve(
            Some(&SignupPolicy {
                mode: SignupMode::Off,
                allowed_domains: vec![],
            }),
            true,
        );
        assert!(!closed.enabled);
    }
}
