//! Live identity-provider tests. Skipped unless `SSO_LIVE=1`; start the
//! servers first:
//!
//! ```sh
//! ruby scripts/sso_dev.rb up
//! eval "$(ruby scripts/sso_dev.rb env)"
//! cargo test --test sso_live -- --include-ignored
//! ```
//!
//! The OIDC and SAML browser flows (redirects, Keycloak login form, cross-site
//! POST to the ACS, cookies) are verified in a real browser; see `docs/sso.md`.
#![allow(clippy::unwrap_used)]

use oxidocket::sso::{
    ldap::{self, LdapConfig, LdapError},
    oidc::{self, OidcConfig},
};
use serde_json::json;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set; see the module docs"))
}

fn ldap_config(url: &str, starttls: bool) -> LdapConfig {
    serde_json::from_value::<LdapConfig>(json!({
        "url": url,
        "starttls": starttls,
        "ca_certificate": std::fs::read_to_string(env("SSO_LDAP_CA")).unwrap(),
        "bind_dn": "cn=admin,dc=example,dc=org",
        "user_base_dn": "ou=people,dc=example,dc=org",
        "group_base_dn": "ou=groups,dc=example,dc=org",
        "mapping": { "admin_groups": ["oxi-admins"] },
    }))
    .unwrap()
    .normalized()
}

async fn check_directory(config: &LdapConfig) {
    let pw = env("SSO_LDAP_BIND_PASSWORD");
    let alice = ldap::authenticate(config, Some(&pw), "alice", "alice-pw")
        .await
        .unwrap();
    assert_eq!(alice.username.as_deref(), Some("alice"));
    assert_eq!(alice.email.as_deref(), Some("alice@example.org"));
    assert_eq!(alice.display_name.as_deref(), Some("Alice Liddell"));
    assert!(alice.groups.contains(&"oxi-admins".to_owned()));
    assert_eq!(config.mapping.grants_admin(&alice.groups), Some(true));
    assert_ne!(alice.subject, "", "entryUUID");

    let bob = ldap::authenticate(config, Some(&pw), "bob", "bob-pw")
        .await
        .unwrap();
    assert_eq!(config.mapping.grants_admin(&bob.groups), Some(false));

    for (user, password) in [
        ("alice", "wrong"),
        ("nobody", "x"),
        ("*", "alice-pw"),
        ("al*", "alice-pw"),
        ("alice)(uid=*", "alice-pw"),
        ("alice", ""),
    ] {
        assert!(
            matches!(
                ldap::authenticate(config, Some(&pw), user, password).await,
                Err(LdapError::InvalidCredentials)
            ),
            "{user:?}/{password:?} must be rejected"
        );
    }
    assert!(
        ldap::test_connection(config, Some(&pw))
            .await
            .unwrap()
            .contains("TLS")
    );
}

#[tokio::test]
#[ignore = "needs live IdPs: SSO_LIVE=1 (scripts/sso_dev.rb)"]
async fn ldap_starttls_login_groups_and_injection() {
    check_directory(&ldap_config(&env("SSO_LDAP_URL"), true)).await;
}

#[tokio::test]
#[ignore = "needs live IdPs: SSO_LIVE=1 (scripts/sso_dev.rb)"]
async fn ldaps_login_groups_and_injection() {
    check_directory(&ldap_config(&env("SSO_LDAPS_URL"), false)).await;
}

#[tokio::test]
#[ignore = "needs live IdPs: SSO_LIVE=1 (scripts/sso_dev.rb)"]
async fn ldap_tls_rejects_an_untrusted_server_certificate() {
    let mut config = ldap_config(&env("SSO_LDAPS_URL"), false);
    config.ca_certificate = None; // system roots do not include the dev CA
    let err = ldap::test_connection(&config, Some(&env("SSO_LDAP_BIND_PASSWORD")))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("certificate"), "{err}");
}

#[tokio::test]
#[ignore = "needs live IdPs: SSO_LIVE=1 (scripts/sso_dev.rb)"]
async fn oidc_discovery_and_authorization_url() {
    let config: OidcConfig = serde_json::from_value(json!({
        "issuer_url": env("SSO_OIDC_ISSUER"), "client_id": "oxidocket",
    }))
    .unwrap();
    let id = uuid::Uuid::now_v7();
    let msg = oidc::test_connection(id, &config).await.unwrap();
    assert!(msg.contains("signing key"), "{msg}");
    let rp = oidc::Oidc::new(
        id,
        chrono::Utc::now(),
        &config.normalized(),
        Some("oxidocket-dev-oidc-secret".into()),
        "http://localhost:8104/api/v1/auth/oidc/x/callback".into(),
    )
    .await
    .unwrap();
    let auth = rp.authorize();
    let q: std::collections::HashMap<_, _> = auth.url.query_pairs().into_owned().collect();
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["state"], auth.state);
    assert_eq!(q["nonce"], auth.nonce);
    // An invalid code is refused by the IdP; nothing is accepted without it.
    assert!(
        rp.exchange("bogus".into(), auth.pkce_verifier, auth.nonce)
            .await
            .is_err()
    );
}
