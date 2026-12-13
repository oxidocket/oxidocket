// SPDX-License-Identifier: MPL-2.0

//! SAML 2.0 service provider: SP-initiated login with the HTTP-Redirect
//! binding to the IdP and the HTTP-POST binding back to our ACS.
//!
//! XML signature verification is **not** implemented here. It is delegated
//! to `samael` with its `xmlsec` feature, i.e. to libxmlsec1, the reference
//! XML-DSig implementation (see `docs/sso.md` for the trade-off). We:
//! * pin the IdP signing certificate(s) from the provider configuration
//!   (never trusting `KeyInfo` from the message itself);
//! * restrict signature algorithms to SHA-2 RSA/ECDSA;
//! * read the assertion only from the signature-verified subtree, which
//!   defeats XML signature wrapping;
//! * require Destination/Recipient = our ACS, `InResponseTo` = the request we
//!   issued, a matching Audience, valid time conditions (samael), and a
//!   never-seen-before assertion ID (replay protection, see the API layer).

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Duration, Utc};
use samael::{
    attribute::Attribute,
    crypto::{AllowedSignatureAlgorithm, CertificateDer},
    key_info::{KeyInfo, X509Data},
    metadata::{
        Endpoint, EntityDescriptor, HTTP_POST_BINDING, HTTP_REDIRECT_BINDING, IdpSsoDescriptor,
        IndexedEndpoint, KeyDescriptor, SpSsoDescriptor,
    },
    schema::Assertion,
    service_provider::{ServiceProvider, ServiceProviderBuilder},
    traits::ToXml,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Errors, ExternalIdentity, Mapping, dedup, pem_certificates};

pub const SP_PRIVATE_KEY: &str = "sp_private_key";
const PROTOCOL: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
/// Upper bound on a base64 `SAMLResponse` we are willing to parse.
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;

/// SAML 2.0 provider settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SamlConfig {
    /// The IdP's entity ID (Issuer of its responses).
    pub idp_entity_id: String,
    /// The IdP's single sign-on URL for the HTTP-Redirect binding.
    pub idp_sso_url: String,
    /// PEM certificate(s) the IdP signs with. Required: unsigned or
    /// differently-signed responses are rejected.
    pub idp_certificate: String,
    /// Our entity ID (audience). Default: the SP metadata URL.
    #[serde(default)]
    pub sp_entity_id: Option<String>,
    /// Sign AuthnRequests with the SP key (secret `sp_private_key`) and
    /// publish this PEM certificate in our metadata.
    #[serde(default)]
    pub sign_requests: bool,
    #[serde(default)]
    pub sp_certificate: Option<String>,
    /// Requested `NameID` format, e.g.
    /// `urn:oasis:names:tc:SAML:2.0:nameid-format:persistent` (default: IdP's choice).
    #[serde(default)]
    pub name_id_format: Option<String>,
    #[serde(default)]
    pub mapping: Mapping,
}

impl SamlConfig {
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.mapping = self
            .mapping
            .with_defaults(None, "email", "displayName", None);
        for opt in [
            &mut self.sp_entity_id,
            &mut self.sp_certificate,
            &mut self.name_id_format,
        ] {
            if opt.as_deref().is_some_and(|s| s.trim().is_empty()) {
                *opt = None;
            }
        }
        self
    }

    pub fn validate(&self, e: &mut Errors) {
        e.required("idp_entity_id", &self.idp_entity_id);
        e.http_url("idp_sso_url", &self.idp_sso_url);
        if pem_certificates(&self.idp_certificate).is_err() {
            e.add(
                "idp_certificate",
                "must contain the IdP's PEM signing certificate",
            );
        }
        match &self.sp_certificate {
            Some(pem) if pem_certificates(pem).is_err() => {
                e.add("sp_certificate", "must be a PEM certificate");
            }
            None if self.sign_requests => {
                e.add(
                    "sp_certificate",
                    "is required when sign_requests is enabled",
                );
            }
            _ => {}
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SamlError {
    #[error("invalid SAML configuration: {0}")]
    Config(String),
    #[error("SAML response rejected: {0}")]
    Rejected(String),
}

fn rejected(e: impl std::fmt::Display) -> SamlError {
    SamlError::Rejected(e.to_string())
}

/// URLs of our side of one provider.
#[derive(Debug, Clone)]
pub struct SpUrls {
    pub entity_id: String,
    pub acs_url: String,
}

fn der_certs(pem: &str) -> Result<Vec<CertificateDer>, SamlError> {
    Ok(pem_certificates(pem)
        .map_err(|e| SamlError::Config(e.to_string()))?
        .into_iter()
        .map(|c| CertificateDer::from(c.to_vec()))
        .collect())
}

fn key_descriptor(cert: &CertificateDer) -> KeyDescriptor {
    KeyDescriptor {
        key_use: Some("signing".into()),
        key_info: KeyInfo {
            id: None,
            x509_data: Some(X509Data {
                certificates: vec![STANDARD.encode(cert.der_data())],
            }),
        },
        encryption_methods: None,
    }
}

/// The IdP as samael expects it: entity id, SSO endpoint and the pinned
/// signing certificates. Built from our config, never from the message.
fn idp_metadata(config: &SamlConfig) -> Result<EntityDescriptor, SamlError> {
    let certs = der_certs(&config.idp_certificate)?;
    Ok(EntityDescriptor {
        entity_id: Some(config.idp_entity_id.clone()),
        idp_sso_descriptors: Some(vec![IdpSsoDescriptor {
            id: None,
            valid_until: None,
            cache_duration: None,
            protocol_support_enumeration: Some(PROTOCOL.into()),
            error_url: None,
            signature: None,
            key_descriptors: certs.iter().map(key_descriptor).collect(),
            organization: None,
            contact_people: Vec::new(),
            artifact_resolution_service: Vec::new(),
            single_logout_services: Vec::new(),
            manage_name_id_services: Vec::new(),
            name_id_formats: Vec::new(),
            want_authn_requests_signed: None,
            single_sign_on_services: vec![Endpoint {
                binding: HTTP_REDIRECT_BINDING.into(),
                location: config.idp_sso_url.clone(),
                response_location: None,
            }],
            name_id_mapping_services: Vec::new(),
            assertion_id_request_services: Vec::new(),
            attribute_profiles: Vec::new(),
            attributes: Vec::new(),
        }]),
        ..EntityDescriptor::default()
    })
}

/// Build the samael service provider for one configured IdP.
pub fn service_provider(
    config: &SamlConfig,
    urls: &SpUrls,
    sp_private_key_pem: Option<&str>,
) -> Result<ServiceProvider, SamlError> {
    let key = match sp_private_key_pem.filter(|k| !k.trim().is_empty()) {
        Some(pem) => Some(
            openssl::pkey::PKey::private_key_from_pem(pem.as_bytes())
                .map_err(|_| SamlError::Config("sp_private_key is not a PEM private key".into()))?,
        ),
        None => None,
    };
    let certificate = match &config.sp_certificate {
        Some(pem) => der_certs(pem)?.into_iter().next(),
        None => None,
    };
    ServiceProviderBuilder::default()
        .entity_id(Some(urls.entity_id.clone()))
        .acs_url(Some(urls.acs_url.clone()))
        .slo_url(None::<String>)
        .metadata_url(None::<String>)
        .idp_metadata(idp_metadata(config)?)
        .key(key)
        .certificate(certificate)
        .authn_name_id_format(config.name_id_format.clone())
        .allow_idp_initiated(false)
        .max_issue_delay(Duration::seconds(90))
        .max_clock_skew(Duration::seconds(120))
        .allowed_signature_algorithms(Some(vec![
            AllowedSignatureAlgorithm::RsaSha256,
            AllowedSignatureAlgorithm::RsaSha384,
            AllowedSignatureAlgorithm::RsaSha512,
            AllowedSignatureAlgorithm::EcdsaSha256,
            AllowedSignatureAlgorithm::EcdsaSha384,
            AllowedSignatureAlgorithm::EcdsaSha512,
        ]))
        .build()
        .map_err(|e| SamlError::Config(e.to_string()))
}

/// Build the HTTP-Redirect URL for a new AuthnRequest with the given ID
/// (see `flow::saml_relay`; samael's own IDs carry only 32 random bits).
pub fn authn_redirect(
    sp: &ServiceProvider,
    config: &SamlConfig,
    relay_state: &str,
    request_id: &str,
) -> Result<url::Url, SamlError> {
    let mut req = sp
        .make_authentication_request(&config.idp_sso_url)
        .map_err(|e| SamlError::Config(e.to_string()))?;
    request_id.clone_into(&mut req.id);
    let url = match (&sp.key, config.sign_requests) {
        (Some(key), true) => req.signed_redirect(relay_state, key),
        (None, true) => {
            return Err(SamlError::Config(
                "sign_requests is enabled but the sp_private_key secret is not set".into(),
            ));
        }
        _ => req.redirect(relay_state),
    }
    .map_err(|e| SamlError::Config(e.to_string()))?
    .ok_or_else(|| SamlError::Config("idp_sso_url missing".into()))?;
    Ok(url)
}

/// A verified assertion, reduced to what we need.
#[derive(Debug, Clone)]
pub struct Verified {
    pub assertion_id: String,
    /// When replay protection for this assertion id may be dropped.
    pub expires_at: DateTime<Utc>,
    pub identity: ExternalIdentity,
}

/// Verify a base64 `SAMLResponse` posted to the ACS against the request we
/// issued. Replay protection (assertion id uniqueness) is the caller's job.
pub fn verify_response(
    sp: &ServiceProvider,
    mapping: &Mapping,
    saml_response: &str,
    request_id: &str,
) -> Result<Verified, SamlError> {
    if saml_response.len() > MAX_RESPONSE_BYTES {
        return Err(rejected("response too large"));
    }
    // Some IdPs wrap the base64 at 76 columns.
    let compact: String = saml_response.split_ascii_whitespace().collect();
    let bytes = STANDARD
        .decode(compact)
        .map_err(|_| rejected("SAMLResponse is not base64"))?;
    let xml = std::str::from_utf8(&bytes).map_err(|_| rejected("SAMLResponse is not UTF-8"))?;
    // SAML forbids DTDs (SAML core 1.3.4 / profiles); refusing them up front
    // rules out entity expansion and external entity tricks entirely.
    if contains_dtd(xml) {
        return Err(rejected("DOCTYPE declarations are not allowed"));
    }
    check_structure(xml)?;
    // samael's errors are not Send; flatten them to strings right here.
    let assertion = sp
        .parse_xml_response(xml, Some(&[request_id]))
        .map_err(rejected)?;
    check_audience(&assertion, sp.entity_id.as_deref().unwrap_or_default())?;
    let identity = identity(&assertion, mapping)?;
    let expires_at = assertion
        .conditions
        .as_ref()
        .and_then(|c| c.not_on_or_after)
        .unwrap_or_else(Utc::now)
        .max(Utc::now())
        + Duration::hours(1);
    Ok(Verified {
        assertion_id: assertion.id,
        expires_at,
        identity,
    })
}

/// Whether the document declares a DTD (case-insensitive `<!DOCTYPE`).
fn contains_dtd(xml: &str) -> bool {
    xml.as_bytes()
        .windows(9)
        .any(|w| w.eq_ignore_ascii_case(b"<!doctype"))
}

const ASSERTION_NS: &[u8] = b"urn:oasis:names:tc:SAML:2.0:assertion";

/// Structural check before any signature work: the root must be the one and
/// only protocol `Response`, and the document must contain exactly one
/// `Assertion`. Every XML signature wrapping (XSW) variant needs a second
/// Response or Assertion element somewhere, so this refuses them outright
/// instead of relying only on reading the signed subtree.
fn check_structure(xml: &str) -> Result<(), SamlError> {
    use quick_xml::{events::Event, name::ResolveResult, reader::NsReader};
    let mut reader = NsReader::from_str(xml);
    let (mut responses, mut assertions, mut depth) = (0, 0, 0usize);
    loop {
        let (ns, start, is_empty) = match reader.read_resolved_event() {
            Ok((ns, Event::Start(e))) => (ns, e, false),
            Ok((ns, Event::Empty(e))) => (ns, e, true),
            Ok((_, Event::End(_))) => {
                depth = depth.saturating_sub(1);
                continue;
            }
            Ok((_, Event::Eof)) => break,
            Ok(_) => continue,
            Err(e) => return Err(rejected(format!("malformed XML: {e}"))),
        };
        let ns = match ns {
            ResolveResult::Bound(n) => n.as_ref().to_vec(),
            _ => Vec::new(),
        };
        match start.local_name().as_ref() {
            b"Response" if ns == PROTOCOL.as_bytes() => {
                if depth != 0 {
                    return Err(rejected("Response must be the document root"));
                }
                responses += 1;
            }
            b"Assertion" | b"EncryptedAssertion" if ns == ASSERTION_NS => assertions += 1,
            _ if depth == 0 => return Err(rejected("document root is not a SAML Response")),
            _ => {}
        }
        if !is_empty {
            depth += 1;
        }
    }
    match (responses, assertions) {
        (1, 1) => Ok(()),
        (1, _) => Err(rejected("exactly one Assertion is required")),
        _ => Err(rejected("exactly one Response is required")),
    }
}

/// samael checks the audience only if a restriction is present; we require one.
fn check_audience(assertion: &Assertion, entity_id: &str) -> Result<(), SamlError> {
    let ok = assertion
        .conditions
        .as_ref()
        .and_then(|c| c.audience_restrictions.as_ref())
        .is_some_and(|rs| {
            !rs.is_empty() && rs.iter().all(|r| r.audience.iter().any(|a| a == entity_id))
        });
    if ok {
        Ok(())
    } else {
        Err(rejected(
            "assertion is not restricted to this service provider's audience",
        ))
    }
}

fn attributes(assertion: &Assertion) -> impl Iterator<Item = &Attribute> {
    assertion
        .attribute_statements
        .iter()
        .flatten()
        .flat_map(|s| s.attributes.iter())
}

fn values(assertion: &Assertion, name: Option<&str>) -> Vec<String> {
    let Some(name) = name else {
        return Vec::new();
    };
    attributes(assertion)
        .filter(|a| a.name.as_deref() == Some(name) || a.friendly_name.as_deref() == Some(name))
        .flat_map(|a| a.values.iter().filter_map(|v| v.value.clone()))
        .filter(|v| !v.trim().is_empty())
        .collect()
}

/// Map a verified assertion to an identity.
pub fn identity(assertion: &Assertion, mapping: &Mapping) -> Result<ExternalIdentity, SamlError> {
    let name_id = assertion
        .subject
        .as_ref()
        .and_then(|s| s.name_id.as_ref())
        .map(|n| n.value.trim().to_owned())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| rejected("assertion has no NameID"))?;
    let one = |n: Option<&str>| values(assertion, n).into_iter().next();
    Ok(ExternalIdentity {
        username: one(mapping.username.as_deref()).or_else(|| Some(name_id.clone())),
        email: one(mapping.email.as_deref()),
        display_name: one(mapping.display_name.as_deref()),
        groups: dedup(values(assertion, mapping.groups.as_deref())),
        subject: name_id,
    })
}

/// Our SP metadata document (give it to the IdP administrator).
pub fn sp_metadata(sp: &ServiceProvider, config: &SamlConfig) -> Result<String, SamlError> {
    let descriptor = SpSsoDescriptor {
        protocol_support_enumeration: Some(PROTOCOL.into()),
        key_descriptors: sp.certificate.as_ref().map(|c| vec![key_descriptor(c)]),
        authn_requests_signed: Some(config.sign_requests),
        want_assertions_signed: Some(true),
        name_id_formats: config.name_id_format.clone().map(|f| vec![f]),
        assertion_consumer_services: vec![IndexedEndpoint {
            binding: HTTP_POST_BINDING.into(),
            location: sp.acs_url.clone().unwrap_or_default(),
            index: 0,
            is_default: Some(true),
            ..IndexedEndpoint::default()
        }],
        ..SpSsoDescriptor::default()
    };
    EntityDescriptor {
        entity_id: sp.entity_id.clone(),
        sp_sso_descriptors: Some(vec![descriptor]),
        ..EntityDescriptor::default()
    }
    .to_string()
    .map_err(|e| SamlError::Config(e.to_string()))
}

/// Configuration check: certificates parse, the SP can be built, and the
/// IdP SSO URL answers.
pub async fn test_connection(
    config: &SamlConfig,
    urls: &SpUrls,
    sp_private_key_pem: Option<&str>,
) -> Result<String, SamlError> {
    let sp = service_provider(config, urls, sp_private_key_pem)?;
    authn_redirect(&sp, config, "test", "id-test")?;
    let certs = der_certs(&config.idp_certificate)?;
    let status = super::http_client()
        .get(&config.idp_sso_url)
        .send()
        .await
        .map_err(|e| {
            SamlError::Config(format!(
                "IdP SSO URL unreachable: {}",
                super::error_chain(&e)
            ))
        })?
        .status();
    Ok(format!(
        "configuration valid ({} IdP certificate{}); IdP SSO URL answered HTTP {}{}",
        certs.len(),
        if certs.len() == 1 { "" } else { "s" },
        status.as_u16(),
        if status.is_client_error() {
            " (expected: a bare request without a SAML message is refused, so the URL is reachable)"
        } else {
            ""
        }
    ))
}

/// Test support: a throwaway IdP that signs responses with xmlsec.
#[cfg(any(test, feature = "testing"))]
#[allow(clippy::unwrap_used, clippy::missing_panics_doc)]
pub mod testing {
    use super::{CertificateDer, Duration, Engine, Mapping, STANDARD, SamlConfig, ToXml, Utc};
    use samael::{
        crypto::{Crypto, CryptoProvider},
        idp::{
            CertificateParams, IdentityProvider, KeyType, Rsa,
            response_builder::{ResponseAttribute, build_response_template},
            sp_extractor::RequiredAttribute,
        },
        schema::Response,
        signature::DigestAlgorithm,
    };

    pub const IDP_ENTITY: &str = "https://idp.example/realms/test";

    /// A throwaway IdP signing key and certificate.
    pub struct TestIdp {
        idp: IdentityProvider,
        cert: CertificateDer,
    }

    impl TestIdp {
        #[allow(clippy::new_without_default)]
        pub fn new() -> Self {
            let idp = IdentityProvider::generate_new(KeyType::Rsa(Rsa::Rsa2048)).unwrap();
            let cert = idp
                .create_certificate(&CertificateParams {
                    common_name: "test-idp",
                    issuer_name: "test-idp",
                    days_until_expiration: 30,
                })
                .unwrap();
            Self { idp, cert }
        }

        pub fn cert_pem(&self) -> String {
            let b64 = STANDARD.encode(self.cert.der_data());
            let lines: Vec<&str> = b64
                .as_bytes()
                .chunks(64)
                .map(|c| std::str::from_utf8(c).unwrap())
                .collect();
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                lines.join("\n")
            )
        }

        /// An unsigned response template; tweak it, then [`sign`](Self::sign).
        pub fn response(
            &self,
            request_id: &str,
            name_id: &str,
            audience: &str,
            acs: &str,
            attrs: &[(&str, &str)],
        ) -> Response {
            let attrs: Vec<ResponseAttribute> = attrs
                .iter()
                .map(|(n, v)| ResponseAttribute {
                    required_attribute: RequiredAttribute {
                        name: (*n).into(),
                        format: None,
                    },
                    value: v,
                })
                .collect();
            let mut r = build_response_template(
                &self.cert, name_id, audience, IDP_ENTITY, acs, request_id, &attrs,
            );
            // samael's template digests with SHA-1, which we (rightly) refuse.
            r.signature.as_mut().unwrap().signed_info.reference[0]
                .digest_method
                .algorithm = DigestAlgorithm::Sha256;
            // Real IdPs bound the bearer confirmation in time; samael requires it.
            let a = r.assertion.as_mut().unwrap();
            for sc in a
                .subject
                .as_mut()
                .unwrap()
                .subject_confirmations
                .iter_mut()
                .flatten()
            {
                if let Some(d) = sc.subject_confirmation_data.as_mut() {
                    d.not_on_or_after = Some(Utc::now() + Duration::minutes(5));
                }
            }
            let c = a.conditions.as_mut().unwrap();
            c.not_before = Some(Utc::now() - Duration::seconds(5));
            c.not_on_or_after = Some(Utc::now() + Duration::minutes(5));
            r
        }

        /// Sign only the Assertion (as many IdPs do), not the Response.
        pub fn sign_assertion_only(&self, response: &Response) -> String {
            let mut r = response.clone();
            r.signature = None;
            let a = r.assertion.as_mut().unwrap();
            let mut sig = samael::signature::Signature::template(&a.id, &self.cert);
            sig.signed_info.reference[0].digest_method.algorithm = DigestAlgorithm::Sha256;
            a.signature = Some(sig);
            self.sign(&r)
        }

        pub fn sign(&self, response: &Response) -> String {
            let xml = response.to_string().unwrap();
            let signed =
                Crypto::sign_xml(&xml, &self.idp.export_private_key_der().unwrap()).unwrap();
            STANDARD.encode(signed)
        }

        /// Provider config trusting this IdP, with `sp_entity_id` as our audience.
        pub fn config(&self, sp_entity_id: &str) -> SamlConfig {
            SamlConfig {
                idp_entity_id: IDP_ENTITY.into(),
                idp_sso_url: "https://idp.example/sso".into(),
                idp_certificate: self.cert_pem(),
                sp_entity_id: Some(sp_entity_id.into()),
                sign_requests: false,
                sp_certificate: None,
                name_id_format: None,
                mapping: Mapping {
                    groups: Some("groups".into()),
                    admin_groups: vec!["oxi-admins".into()],
                    ..Mapping::default()
                },
            }
            .normalized()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::*, *};
    use samael::signature::DigestAlgorithm;

    const SP_ENTITY: &str = "https://oxi.example/sp";
    const ACS: &str = "https://oxi.example/api/v1/auth/saml/x/acs";
    const ATTRS: &[(&str, &str)] = &[
        ("email", "alice@example.org"),
        ("displayName", "Alice"),
        ("groups", "oxi-admins"),
    ];

    fn response(
        idp: &TestIdp,
        request_id: &str,
        name_id: &str,
        audience: &str,
    ) -> samael::schema::Response {
        idp.response(request_id, name_id, audience, ACS, ATTRS)
    }

    fn urls() -> SpUrls {
        SpUrls {
            entity_id: SP_ENTITY.into(),
            acs_url: ACS.into(),
        }
    }

    fn verify(idp: &TestIdp, b64: &str, request_id: &str) -> Result<Verified, SamlError> {
        let config = idp.config(SP_ENTITY);
        let sp = service_provider(&config, &urls(), None).unwrap();
        verify_response(&sp, &config.mapping, b64, request_id)
    }

    #[track_caller]
    fn assert_rejected(r: Result<Verified, SamlError>, needle: &str) {
        let e = r.expect_err(needle).to_string();
        assert!(e.contains(needle), "expected {needle:?} in {e:?}");
    }

    #[test]
    fn accepts_a_valid_signed_response_and_maps_attributes() {
        let idp = TestIdp::new();
        let b64 = idp.sign(&response(&idp, "id-req1", "alice", SP_ENTITY));
        let v = verify(&idp, &b64, "id-req1").unwrap();
        assert_eq!(v.identity.subject, "alice");
        assert_eq!(v.identity.username.as_deref(), Some("alice"));
        assert_eq!(v.identity.email.as_deref(), Some("alice@example.org"));
        assert_eq!(v.identity.display_name.as_deref(), Some("Alice"));
        assert_eq!(v.identity.groups, ["oxi-admins"]);
        assert_ne!(v.assertion_id, "");
        assert!(v.expires_at > Utc::now());
    }

    #[test]
    fn rejects_unsigned_tampered_and_foreign_signed_responses() {
        let idp = TestIdp::new();
        let ok = response(&idp, "id-req1", "alice", SP_ENTITY);

        let unsigned = STANDARD.encode(ok.to_string().unwrap());
        assert_rejected(verify(&idp, &unsigned, "id-req1"), "must be signed");

        let signed = String::from_utf8(STANDARD.decode(idp.sign(&ok)).unwrap()).unwrap();
        let tampered = STANDARD.encode(signed.replace(">alice<", ">mallory<"));
        assert_rejected(verify(&idp, &tampered, "id-req1"), "must be signed");

        let mut sha1 = ok.clone();
        sha1.signature.as_mut().unwrap().signed_info.reference[0]
            .digest_method
            .algorithm = DigestAlgorithm::Sha1;
        assert_rejected(verify(&idp, &idp.sign(&sha1), "id-req1"), "must be signed");

        let other = TestIdp::new();
        let foreign = other.sign(&response(&other, "id-req1", "alice", SP_ENTITY));
        assert_rejected(verify(&idp, &foreign, "id-req1"), "must be signed");
    }

    #[test]
    fn rejects_signature_wrapping() {
        // Wrap a validly signed response for alice inside an evil response for
        // mallory: only the signed subtree may be read.
        let idp = TestIdp::new();
        let good = String::from_utf8(
            STANDARD
                .decode(idp.sign(&response(&idp, "id-req1", "alice", SP_ENTITY)))
                .unwrap(),
        )
        .unwrap();
        let evil = response(&idp, "id-req1", "mallory", SP_ENTITY)
            .to_string()
            .unwrap();
        // Nest the signed document (minus its XML declaration) inside the
        // unsigned one, just before the outer root closes.
        let signed_root = &good[good.find("?>").map_or(0, |i| i + 2)..];
        let close = evil.rfind("</").unwrap();
        let wrapped = format!("{}{signed_root}{}", &evil[..close], &evil[close..]);
        assert!(wrapped.contains(">mallory<") && wrapped.contains(">alice<"));
        assert_rejected(
            verify(&idp, &STANDARD.encode(&wrapped), "id-req1"),
            "Response must be the document root",
        );

        // Classic XSW: an extra unsigned Assertion next to the signed one.
        let evil_assertion = &evil[evil.find("<saml2:Assertion").unwrap()
            ..evil.find("</saml2:Assertion>").unwrap() + "</saml2:Assertion>".len()];
        let pos = good.find("<saml2:Assertion").unwrap();
        let sibling = format!("{}{evil_assertion}{}", &good[..pos], &good[pos..]);
        assert_rejected(
            verify(&idp, &STANDARD.encode(&sibling), "id-req1"),
            "exactly one Assertion",
        );
    }

    #[test]
    fn accepts_assertion_only_signatures_and_rejects_their_tampering() {
        let idp = TestIdp::new();
        let r = response(&idp, "id-req1", "alice", SP_ENTITY);
        let b64 = idp.sign_assertion_only(&r);
        let xml = String::from_utf8(STANDARD.decode(&b64).unwrap()).unwrap();
        assert_eq!(xml.matches("SignatureValue>").count(), 2, "one signature");
        let v = verify(&idp, &b64, "id-req1").unwrap();
        assert_eq!(v.identity.subject, "alice");
        assert_eq!(v.identity.groups, ["oxi-admins"]);

        let tampered = STANDARD.encode(xml.replace(">alice<", ">mallory<"));
        assert_rejected(verify(&idp, &tampered, "id-req1"), "must be signed");
        assert_rejected(verify(&idp, &b64, "id-other"), "InResponseTo");
    }

    #[test]
    fn rejects_doctype_and_non_response_documents() {
        let idp = TestIdp::new();
        let xml = String::from_utf8(
            STANDARD
                .decode(idp.sign(&response(&idp, "id-req1", "alice", SP_ENTITY)))
                .unwrap(),
        )
        .unwrap();
        let body = &xml[xml.find("?>").map_or(0, |i| i + 2)..];
        let dtd = format!("<!DOCTYPE r [<!ENTITY x \"alice\">]>{body}");
        assert_rejected(verify(&idp, &STANDARD.encode(&dtd), "id-req1"), "DOCTYPE");
        let lower = format!("<!doctype r>{body}");
        assert_rejected(verify(&idp, &STANDARD.encode(&lower), "id-req1"), "DOCTYPE");
        assert_rejected(
            verify(&idp, &STANDARD.encode("<Foo/>"), "id-req1"),
            "not a SAML Response",
        );
        assert_rejected(verify(&idp, "%%%", "id-req1"), "base64");
    }

    #[test]
    fn rejects_wrong_request_audience_recipient_and_expired() {
        let idp = TestIdp::new();
        let ok = response(&idp, "id-req1", "alice", SP_ENTITY);

        assert_rejected(verify(&idp, &idp.sign(&ok), "id-other"), "InResponseTo");

        let wrong_aud = response(&idp, "id-req1", "alice", "https://other.example/sp");
        assert_rejected(
            verify(&idp, &idp.sign(&wrong_aud), "id-req1"),
            "AudienceRequirement",
        );

        let mut no_aud = ok.clone();
        if let Some(a) = no_aud.assertion.as_mut()
            && let Some(c) = a.conditions.as_mut()
        {
            c.audience_restrictions = None;
        }
        assert_rejected(verify(&idp, &idp.sign(&no_aud), "id-req1"), "audience");

        let mut wrong_dest = ok.clone();
        wrong_dest.destination = Some("https://evil.example/acs".into());
        assert_rejected(
            verify(&idp, &idp.sign(&wrong_dest), "id-req1"),
            "destination",
        );

        let mut expired = ok.clone();
        if let Some(a) = expired.assertion.as_mut()
            && let Some(c) = a.conditions.as_mut()
        {
            c.not_on_or_after = Some(Utc::now() - Duration::minutes(30));
        }
        assert_rejected(
            verify(&idp, &idp.sign(&expired), "id-req1"),
            "Condition expired",
        );

        let mut not_yet = ok.clone();
        if let Some(a) = not_yet.assertion.as_mut()
            && let Some(c) = a.conditions.as_mut()
        {
            c.not_before = Some(Utc::now() + Duration::minutes(30));
        }
        assert_rejected(
            verify(&idp, &idp.sign(&not_yet), "id-req1"),
            "not valid until",
        );

        let mut old = ok;
        old.issue_instant = Utc::now() - Duration::hours(2);
        assert_rejected(verify(&idp, &idp.sign(&old), "id-req1"), "Response expired");
    }

    #[test]
    fn authn_request_redirect_and_metadata() {
        let idp = TestIdp::new();
        let config = idp.config(SP_ENTITY);
        let sp = service_provider(&config, &urls(), None).unwrap();
        let url = authn_redirect(&sp, &config, "relay-123", "id-0123456789abcdef").unwrap();
        assert!(
            url.as_str()
                .starts_with("https://idp.example/sso?SAMLRequest=")
        );
        assert!(
            url.query_pairs()
                .any(|(k, v)| k == "RelayState" && v == "relay-123")
        );

        let xml = sp_metadata(&sp, &config).unwrap();
        assert!(xml.contains(SP_ENTITY) && xml.contains(ACS));
        assert!(xml.contains(HTTP_POST_BINDING));

        let mut signing = config;
        signing.sign_requests = true;
        assert!(
            authn_redirect(&sp, &signing, "r", "id-r").is_err(),
            "no key -> refuse"
        );
    }

    #[test]
    fn config_validation() {
        let idp = TestIdp::new();
        let mut e = Errors::default();
        idp.config(SP_ENTITY).validate(&mut e);
        assert!(e.0.is_empty());

        let mut bad = idp.config(SP_ENTITY);
        bad.idp_certificate = "x".into();
        bad.idp_sso_url = "nope".into();
        bad.sign_requests = true;
        let mut e = Errors::default();
        bad.validate(&mut e);
        assert_eq!(
            e.0.into_keys().collect::<Vec<_>>(),
            [
                "config.idp_certificate",
                "config.idp_sso_url",
                "config.sp_certificate"
            ]
        );
    }
}
