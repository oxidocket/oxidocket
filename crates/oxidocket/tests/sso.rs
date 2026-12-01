//! SSO: provider administration, public provider list, and the browser login
//! flows. SAML runs end to end against an in-process signing IdP; LDAP and
//! OIDC protocol success paths need real servers (see `tests/sso_live.rs`).
#![allow(clippy::unwrap_used)] // test helpers: a panic is the failure report

mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::{TestApp, TestResponse, TestUser};
use oxidocket::sso::saml::testing::TestIdp;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PROVIDERS: &str = "/api/v1/admin/auth-providers";
const PUBLIC: &str = "http://localhost:8080";

fn ldap_body(name: &str) -> Value {
    json!({
        "kind": "ldap",
        "name": name,
        "config": {
            "url": "ldap://127.0.0.1:1",
            "user_base_dn": "ou=people,dc=example,dc=org",
            "bind_dn": "cn=admin,dc=example,dc=org",
        },
        "secrets": { "bind_password": "s3cr3t-bind-pw" },
    })
}

async fn create(app: &TestApp, admin: &TestUser, body: Value) -> TestResponse {
    app.post(PROVIDERS).token(admin).json(body).send().await
}

async fn create_ok(app: &TestApp, admin: &TestUser, body: Value) -> Uuid {
    let res = create(app, admin, body).await;
    res.assert_status(201);
    res.json["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admin_api_requires_an_administrator(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let root = app.admin("root").await;
    // An administrator whose token lacks the admin scope.
    let scoped = app.user_with_scopes("scoped", &["read", "write"]).await;
    sqlx::query("UPDATE users SET is_admin = true WHERE id = $1")
        .bind(scoped.id)
        .execute(app.db())
        .await
        .unwrap();
    app.get(PROVIDERS).send().await.assert_status(401);
    app.get(PROVIDERS)
        .token(&alice)
        .send()
        .await
        .assert_status(403);
    create(&app, &alice, ldap_body("Corp"))
        .await
        .assert_status(403);
    app.get("/api/v1/admin/auth-settings")
        .token(&alice)
        .send()
        .await
        .assert_status(403);
    app.get(PROVIDERS)
        .token(&scoped)
        .send()
        .await
        .assert_status(403);
    app.get(PROVIDERS)
        .token(&root)
        .send()
        .await
        .assert_status(200);
    let cookie = app.session(&root).await;
    // Sessions work, but unsafe methods still need the CSRF header.
    app.get(PROVIDERS)
        .session(&cookie)
        .send()
        .await
        .assert_status(200);
    app.post(PROVIDERS)
        .session_without_csrf(&cookie)
        .json(ldap_body("Corp"))
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn secrets_are_write_only_encrypted_and_never_audited(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = create(&app, &root, ldap_body("Corp LDAP")).await;
    res.assert_status(201);
    assert!(!res.text().contains("s3cr3t"));
    assert_eq!(res.json["secrets_set"], json!(["bind_password"]));
    assert_eq!(
        res.json["config"]["mapping"]["username"], "uid",
        "defaults applied"
    );
    assert_eq!(
        res.json["config"]["user_filter"],
        "(&(objectClass=person)(uid={username}))"
    );
    let id = res.json["id"].as_str().unwrap();

    let listed = app.get(PROVIDERS).token(&root).send().await;
    listed.assert_status(200);
    assert!(!listed.text().contains("s3cr3t"));

    let raw: Vec<u8> = sqlx::query_scalar("SELECT secrets FROM auth_providers")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert!(!raw.windows(6).any(|w| w == b"s3cr3t"), "stored encrypted");
    let audit: String = sqlx::query_scalar("SELECT string_agg(data::text, ' ') FROM audit_log")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert!(audit.contains("auth_provider") || audit.contains("bind_password"));
    assert!(!audit.contains("s3cr3t"));

    // Rotate, then clearing is refused while bind_dn needs it.
    let res = app
        .patch(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .json(json!({ "secrets": { "bind_password": "rotated-pw" } }))
        .send()
        .await;
    res.assert_status(200);
    assert!(!res.text().contains("rotated"));
    let res = app
        .patch(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .json(json!({ "secrets": { "bind_password": null } }))
        .send()
        .await;
    res.assert_status(422);
    assert!(res.json["errors"]["secrets.bind_password"].is_array());

    // Anonymous search configuration: the secret can be cleared.
    let res = app
        .patch(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .json(json!({
            "config": { "url": "ldaps://ldap.example", "user_base_dn": "dc=example,dc=org" },
            "secrets": { "bind_password": null }
        }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["secrets_set"], json!([]));
    let raw: Option<Vec<u8>> = sqlx::query_scalar("SELECT secrets FROM auth_providers")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(raw, None);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn validation_errors_are_field_level(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = create(
        &app,
        &root,
        json!({
            "kind": "ldap", "name": "x",
            "config": { "url": "http://nope", "user_base_dn": "", "user_filter": "uid=x" },
            "secrets": { "client_secret": "x" }
        }),
    )
    .await;
    res.assert_status(422);
    let errors = &res.json["errors"];
    for field in [
        "config.url",
        "config.user_base_dn",
        "config.user_filter",
        "secrets.client_secret",
    ] {
        assert!(errors[field].is_array(), "{field} in {errors}");
    }

    let res = create(
        &app,
        &root,
        json!({ "kind": "oidc", "name": " ", "config": { "issuer_url": "x", "client_id": "c" } }),
    )
    .await;
    res.assert_status(422);
    assert!(res.json["errors"]["name"].is_array());

    let res = create(
        &app,
        &root,
        json!({ "kind": "oidc", "name": "o", "config": { "issuer_url": "https://x", "client_id": "c", "bogus": 1 } }),
    )
    .await;
    res.assert_status(422);
    assert!(res.json["errors"]["config"].is_array());

    let res = create(
        &app,
        &root,
        json!({ "kind": "saml", "name": "s", "config": {
            "idp_entity_id": "e", "idp_sso_url": "https://idp/sso", "idp_certificate": "nope"
        } }),
    )
    .await;
    res.assert_status(422);
    assert!(res.json["errors"]["config.idp_certificate"].is_array());

    // Unknown kinds are rejected by deserialization.
    let res = create(
        &app,
        &root,
        json!({ "kind": "kerberos", "name": "k", "config": {} }),
    )
    .await;
    assert!(res.status.is_client_error());

    // Duplicate names conflict.
    create_ok(&app, &root, ldap_body("Dup")).await;
    create(&app, &root, ldap_body("dup"))
        .await
        .assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn crud_round_trip_and_public_listing(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app.get("/api/v1/auth/providers").send().await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!([{ "id": "local", "kind": "local", "name": "Username and password", "login_url": "/api/v1/auth/login" }])
    );

    let ldap = create_ok(&app, &root, ldap_body("Corp")).await;
    let oidc = create_ok(
        &app,
        &root,
        json!({ "kind": "oidc", "name": "Keycloak", "position": -1,
                "config": { "issuer_url": "https://idp.example/realms/x", "client_id": "oxi" },
                "secrets": { "client_secret": "cs" } }),
    )
    .await;
    let res = app
        .get(&format!("{PROVIDERS}/{oidc}"))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json["callback_url"],
        format!("{PUBLIC}/api/v1/auth/oidc/{oidc}/callback")
    );

    let res = app.get("/api/v1/auth/providers").send().await;
    let ids: Vec<&str> = res
        .json
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["local".to_owned(), oidc.to_string(), ldap.to_string()]
    );
    assert_eq!(
        res.json[1]["login_url"],
        format!("/api/v1/auth/oidc/{oidc}/login")
    );
    assert!(
        !res.text().contains("issuer_url"),
        "public list exposes no config"
    );

    // Disabled providers disappear from the public list and their login 404s.
    app.patch(&format!("{PROVIDERS}/{ldap}"))
        .token(&root)
        .json(json!({ "enabled": false, "name": "Corp directory" }))
        .send()
        .await
        .assert_status(200);
    let res = app.get("/api/v1/auth/providers").send().await;
    assert_eq!(res.json.as_array().unwrap().len(), 2);
    app.post(&format!("/api/v1/auth/ldap/{ldap}/login"))
        .json(json!({ "username": "a", "password": "b" }))
        .send()
        .await
        .assert_status(404);
    // Wrong kind for the id: also 404.
    app.post(&format!("/api/v1/auth/ldap/{oidc}/login"))
        .json(json!({ "username": "a", "password": "b" }))
        .send()
        .await
        .assert_status(404);

    app.delete(&format!("{PROVIDERS}/{ldap}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    app.get(&format!("{PROVIDERS}/{ldap}"))
        .token(&root)
        .send()
        .await
        .assert_status(404);
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE target_type = 'auth_provider' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(
        actions,
        [
            "auth_provider.create",
            "auth_provider.create",
            "auth_provider.update",
            "auth_provider.delete"
        ]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn local_login_can_be_disabled_but_never_locks_everyone_out(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let settings = "/api/v1/admin/auth-settings";
    let res = app
        .patch(settings)
        .token(&root)
        .json(json!({ "local_login_enabled": false }))
        .send()
        .await;
    res.assert_status(409);

    let id = create_ok(&app, &root, ldap_body("Corp")).await;
    let res = app
        .patch(settings)
        .token(&root)
        .json(json!({ "local_login_enabled": false }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!({ "local_login_enabled": false, "local_login_forced": false })
    );
    let res = app.get("/api/v1/auth/providers").send().await;
    assert!(
        res.json
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["kind"] != "local")
    );
    assert!(
        !oxidocket::sso::local_login_enabled(app.db(), &app.state.config)
            .await
            .unwrap()
    );

    // The last enabled provider cannot be disabled or deleted now.
    app.patch(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .json(json!({ "enabled": false }))
        .send()
        .await
        .assert_status(409);
    app.delete(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .send()
        .await
        .assert_status(409);

    // Emergency override re-enables local login.
    let mut config = oxidocket::config::Config::for_tests("postgres://unused");
    config.force_local_login = true;
    let forced = TestApp::with_config(pool, config);
    let res = forced.get("/api/v1/auth/providers").send().await;
    assert_eq!(res.json[0]["kind"], "local");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn secrets_need_the_instance_key(pool: PgPool) {
    let mut config = oxidocket::config::Config::for_tests("postgres://unused");
    config.secret_key = None;
    let app = TestApp::with_config(pool, config);
    let root = app.admin("root").await;
    let res = create(&app, &root, ldap_body("Corp")).await;
    res.assert_status(422);
    assert!(
        res.json["errors"]["secrets"][0]
            .as_str()
            .unwrap()
            .contains("OXIDOCKET_SECRET_KEY")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ldap_login_rejects_empty_passwords_and_rate_limits(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = create_ok(&app, &root, ldap_body("Corp")).await;
    let url = format!("/api/v1/auth/ldap/{id}/login");
    for _ in 0..10 {
        let res = app
            .post(&url)
            .json(json!({ "username": "Alice", "password": "" }))
            .send()
            .await;
        res.assert_status(401);
        assert!(res.header("set-cookie").is_none());
    }
    app.post(&url)
        .json(json!({ "username": "alice", "password": "" }))
        .send()
        .await
        .assert_status(429);
    // Oversized usernames are refused without touching the audit log.
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(app.db())
        .await
        .unwrap();
    app.post(&url)
        .json(json!({ "username": "x".repeat(5000), "password": "pw" }))
        .send()
        .await
        .assert_status(401);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(before, after);
    // Other usernames are unaffected (the directory is unreachable: 500).
    app.post(&url)
        .json(json!({ "username": "bob", "password": "" }))
        .send()
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oidc_login_with_unreachable_issuer_redirects_with_error(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = create_ok(
        &app,
        &root,
        json!({ "kind": "oidc", "name": "Down", "config": { "issuer_url": "http://127.0.0.1:1/realms/x", "client_id": "oxi" } }),
    )
    .await;
    let res = app
        .get(&format!("/api/v1/auth/oidc/{id}/login"))
        .send()
        .await;
    res.assert_status(303);
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=idp_unavailable")
    );

    // A callback with an unknown state is refused without contacting the IdP.
    let res = app
        .get(&format!(
            "/api/v1/auth/oidc/{id}/callback?code=x&state=forged"
        ))
        .send()
        .await;
    res.assert_status(303);
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_expired")
    );
    let res = app
        .post(&format!("{PROVIDERS}/{id}/test"))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["ok"], false);
}

// ---------------------------------------------------------------- SAML ----

struct Saml {
    idp: TestIdp,
    id: Uuid,
    sp_entity: String,
    acs: String,
}

async fn saml_provider(app: &TestApp, root: &TestUser, mapping: Value) -> Saml {
    named_saml_provider(app, root, "Test IdP", mapping).await
}

async fn named_saml_provider(app: &TestApp, root: &TestUser, name: &str, mapping: Value) -> Saml {
    let idp = TestIdp::new();
    let sp_entity = format!("https://oxidocket.test/{}", name.replace(' ', "-"));
    let mut config = serde_json::to_value(idp.config(&sp_entity)).unwrap();
    config["mapping"] = mapping;
    let id = create_ok(
        app,
        root,
        json!({ "kind": "saml", "name": name, "config": config }),
    )
    .await;
    Saml {
        idp,
        id,
        sp_entity,
        acs: format!("{PUBLIC}/api/v1/auth/saml/{id}/acs"),
    }
}

fn default_mapping() -> Value {
    json!({ "groups": "groups", "admin_groups": ["oxi-admins"] })
}

/// The browser half of a SAML login: start, (IdP signs), ACS, complete.
struct Browser {
    cookie: String,
    relay: String,
    request_id: String,
}

fn cookie_value(res: &TestResponse, name: &str) -> Option<String> {
    res.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| c.strip_prefix(&format!("{name}=")))
        .map(|c| c.split(';').next().unwrap().to_owned())
}

async fn start_saml(app: &TestApp, s: &Saml, return_to: &str) -> Browser {
    let res = app
        .get(&format!(
            "/api/v1/auth/saml/{}/login?return_to={return_to}",
            s.id
        ))
        .send()
        .await;
    res.assert_status(303);
    let location = url::Url::parse(res.header("location").unwrap()).unwrap();
    assert!(
        location
            .as_str()
            .starts_with("https://idp.example/sso?SAMLRequest=")
    );
    let relay = location
        .query_pairs()
        .find(|(k, _)| k == "RelayState")
        .unwrap()
        .1
        .into_owned();
    let set = res.header("set-cookie").unwrap();
    assert!(
        set.contains("HttpOnly")
            && set.contains("SameSite=Lax")
            && set.contains("Path=/api/v1/auth")
    );
    let cookie = cookie_value(&res, "oxidocket_sso").unwrap();
    let request_id: String = sqlx::query_scalar(
        "SELECT request_id FROM sso_flows WHERE provider_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(s.id)
    .fetch_one(app.db())
    .await
    .unwrap();
    Browser {
        cookie,
        relay,
        request_id,
    }
}

const ALICE: &[(&str, &str)] = &[
    ("email", "alice@example.org"),
    ("displayName", "Alice Liddell"),
    ("groups", "oxi-admins"),
];

fn form(saml_response: &str, relay: &str) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("SAMLResponse", saml_response)
        .append_pair("RelayState", relay)
        .finish()
}

async fn post_acs(app: &TestApp, s: &Saml, b: &Browser, saml_response: &str) -> TestResponse {
    // A cross-site POST: the browser sends no SameSite=Lax cookie here.
    app.post(&format!("/api/v1/auth/saml/{}/acs", s.id))
        .body(
            "application/x-www-form-urlencoded",
            form(saml_response, &b.relay),
        )
        .send()
        .await
}

fn signed(s: &Saml, b: &Browser, name_id: &str, attrs: &[(&str, &str)]) -> String {
    s.idp.sign(
        &s.idp
            .response(&b.request_id, name_id, &s.sp_entity, &s.acs, attrs),
    )
}

/// Full login; returns the session cookie value.
async fn saml_login(
    app: &TestApp,
    s: &Saml,
    name_id: &str,
    attrs: &[(&str, &str)],
) -> Result<String, String> {
    let b = start_saml(app, s, "/projects").await;
    let res = post_acs(app, s, &b, &signed(s, &b, name_id, attrs)).await;
    res.assert_status(303);
    let location = res.header("location").unwrap().to_owned();
    let Some(ticket) = location.strip_prefix("/api/v1/auth/sso/complete?ticket=") else {
        return Err(location);
    };
    assert!(
        res.header("set-cookie").is_none(),
        "no session from the cross-site POST"
    );
    let res = app
        .get(&format!("/api/v1/auth/sso/complete?ticket={ticket}"))
        .header("cookie", &format!("oxidocket_sso={}", b.cookie))
        .send()
        .await;
    res.assert_status(303);
    assert_eq!(res.header("location"), Some("/projects"));
    Ok(cookie_value(&res, "oxidocket_session").expect("session cookie"))
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_login_provisions_and_signs_in(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;

    let session = saml_login(&app, &s, "alice", ALICE).await.unwrap();
    let who = oxidocket::auth::session::lookup(app.db(), &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(who.username, "alice");
    assert_eq!(who.display_name, "Alice Liddell");
    assert!(who.is_admin, "admin group mapped");
    let (source, ext, email): (String, String, String) =
        sqlx::query_as("SELECT auth_source, external_id, email FROM users WHERE id = $1")
            .bind(who.id)
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(source, "saml");
    assert_eq!(ext, format!("{}:alice", s.id));
    assert_eq!(email, "alice@example.org");

    // Second login links to the same user; losing the group revokes admin.
    let attrs = &[("email", "alice@example.org"), ("displayName", "Alice L.")];
    let session = saml_login(&app, &s, "alice", attrs).await.unwrap();
    let again = oxidocket::auth::session::lookup(app.db(), &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.id, who.id);
    assert!(!again.is_admin);
    assert_eq!(again.display_name, "Alice L.");

    // The flows are single-use and swept.
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sso_flows")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, 0);
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'user.%' OR action = 'auth.login' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(
        audit,
        [
            "user.sso_provisioned",
            "auth.login",
            "user.admin_revoked",
            "auth.login"
        ]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_ticket_only_works_in_the_starting_browser(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let b = start_saml(&app, &s, "/").await;
    let res = post_acs(&app, &s, &b, &signed(&s, &b, "alice", ALICE)).await;
    let location = res.header("location").unwrap().to_owned();
    // An attacker forwarding the ticket to a victim (login CSRF) fails.
    let res = app.get(&location).send().await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_wrong_browser")
    );
    assert!(cookie_value(&res, "oxidocket_session").is_none());
    // And the ticket is gone afterwards.
    let res = app
        .get(&location)
        .header("cookie", &format!("oxidocket_sso={}", b.cookie))
        .send()
        .await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_expired")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_rejects_bad_responses_and_replays(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;

    // Signed by a different IdP.
    let b = start_saml(&app, &s, "/").await;
    let other = TestIdp::new();
    let forged = other.sign(&other.response(&b.request_id, "alice", &s.sp_entity, &s.acs, ALICE));
    let res = post_acs(&app, &s, &b, &forged).await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=saml_rejected")
    );

    // The flow was consumed by the failed attempt: a retry needs a new login.
    let res = post_acs(&app, &s, &b, &signed(&s, &b, "alice", ALICE)).await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_expired")
    );

    // Wrong ACS (recipient/destination).
    let b = start_saml(&app, &s, "/").await;
    let wrong = s.idp.sign(&s.idp.response(
        &b.request_id,
        "alice",
        &s.sp_entity,
        "https://evil/acs",
        ALICE,
    ));
    let res = post_acs(&app, &s, &b, &wrong).await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=saml_rejected")
    );

    // Replayed assertion id.
    let b = start_saml(&app, &s, "/").await;
    let response = signed(&s, &b, "alice", ALICE);
    let xml = String::from_utf8(STANDARD.decode(&response).unwrap()).unwrap();
    let assertion_id = xml
        .split("Assertion ")
        .nth(1)
        .and_then(|a| a.split("ID=\"").nth(1))
        .and_then(|a| a.split('"').next())
        .unwrap()
        .to_owned();
    sqlx::query("INSERT INTO saml_assertion_ids VALUES ($1, $2, now() + interval '1 hour')")
        .bind(s.id)
        .bind(&assertion_id)
        .execute(app.db())
        .await
        .unwrap();
    let res = post_acs(&app, &s, &b, &response).await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=saml_replayed")
    );

    // IdP-initiated (no RelayState) is refused.
    let res = app
        .post(&format!("/api/v1/auth/saml/{}/acs", s.id))
        .body(
            "application/x-www-form-urlencoded",
            format!("SAMLResponse={}", urlencode(&response)),
        )
        .send()
        .await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_expired")
    );

    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE auth_source = 'saml'")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(users, 0);
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_never_takes_over_local_accounts_unless_linking_is_enabled(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // A local account already owns alice@example.org (TestApp uses <name>@example.com).
    let local = app.user("alice").await;
    sqlx::query("UPDATE users SET email = 'alice@example.org' WHERE id = $1")
        .bind(local.id)
        .execute(app.db())
        .await
        .unwrap();

    let s = saml_provider(&app, &root, default_mapping()).await;
    let err = saml_login(&app, &s, "alice-idp", ALICE).await.unwrap_err();
    assert_eq!(err, "/login?sso_error=email_conflict");

    app.patch(&format!("{PROVIDERS}/{}", s.id))
        .token(&root)
        .json(json!({ "config": {
            "idp_entity_id": oxidocket::sso::saml::testing::IDP_ENTITY,
            "idp_sso_url": "https://idp.example/sso",
            "idp_certificate": s.idp.cert_pem(),
            "sp_entity_id": s.sp_entity,
            "mapping": { "link_by_email": true },
        } }))
        .send()
        .await
        .assert_status(200);
    let session = saml_login(&app, &s, "alice-idp", ALICE).await.unwrap();
    let who = oxidocket::auth::session::lookup(app.db(), &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(who.id, local.id, "linked to the existing account");
    assert!(!who.is_admin);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_respects_auto_create_and_deactivation(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, json!({ "auto_create": false })).await;
    let err = saml_login(&app, &s, "carol", &[]).await.unwrap_err();
    assert_eq!(err, "/login?sso_error=not_provisioned");

    let s3 = named_saml_provider(&app, &root, "Third", json!({})).await;
    let session = saml_login(&app, &s3, "dave", &[]).await.unwrap();
    let who = oxidocket::auth::session::lookup(app.db(), &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(who.username, "dave");
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(who.id)
        .execute(app.db())
        .await
        .unwrap();
    let err = saml_login(&app, &s3, "dave", &[]).await.unwrap_err();
    assert_eq!(err, "/login?sso_error=account_inactive");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_metadata_and_open_redirect_protection(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let res = app
        .get(&format!("/api/v1/auth/saml/{}/metadata", s.id))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.header("content-type"),
        Some("application/samlmetadata+xml")
    );
    assert!(res.text().contains(&s.acs) && res.text().contains(&s.sp_entity));

    for evil in ["https://evil.example/", "//evil.example", r"/\evil.example"] {
        let b = start_saml(&app, &s, &urlencode(evil)).await;
        let res = post_acs(&app, &s, &b, &signed(&s, &b, "alice", ALICE)).await;
        let res = app
            .get(res.header("location").unwrap())
            .header("cookie", &format!("oxidocket_sso={}", b.cookie))
            .send()
            .await;
        assert_eq!(res.header("location"), Some("/"), "{evil}");
    }
}
