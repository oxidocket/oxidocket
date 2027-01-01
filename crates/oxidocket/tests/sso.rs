// SPDX-License-Identifier: MPL-2.0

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

/// Create a provider, on unless the body says otherwise (the API default is off).
async fn create(app: &TestApp, admin: &TestUser, mut body: Value) -> TestResponse {
    if let Some(map) = body.as_object_mut() {
        map.entry("enabled").or_insert(json!(true));
    }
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
    assert_eq!(
        res.json["errors"]["config.bogus"],
        json!(["is not a setting for this kind of provider"])
    );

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
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": "a", "password": "b" }))
        .send()
        .await
        .assert_status(404);
    // Wrong kind for the id: also 404.
    app.post(&format!("/api/v1/auth/ldap/{oidc}/login"))
        .header("x-requested-with", "oxidocket")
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
    // A provider alone is not enough: some administrator must have a proven
    // identity on it (here: one who has signed in through the directory).
    app.patch(settings)
        .token(&root)
        .json(json!({ "local_login_enabled": false }))
        .send()
        .await
        .assert_status(409);
    let dir_admin = app.admin("diradmin").await;
    app.set_external_id(dir_admin.id, "ldap", &format!("{id}:uuid-1"))
        .await;
    sqlx::query("UPDATE users SET sso_proven_at = now() WHERE id = $1")
        .bind(dir_admin.id)
        .execute(app.db())
        .await
        .unwrap();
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

    // /auth/login honours the switch, even with correct credentials.
    let res = root_login(&app).await;
    res.assert_status(403);
    assert!(res.header("set-cookie").is_none());

    // Emergency override re-enables local login.
    let mut config = oxidocket::config::Config::for_tests("postgres://unused");
    config.force_local_login = true;
    let forced = TestApp::with_config(pool, config);
    let res = forced.get("/api/v1/auth/providers").send().await;
    assert_eq!(res.json[0]["kind"], "local");
    root_login(&forced).await.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ldap_login_rejects_empty_passwords_and_rate_limits(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = create_ok(&app, &root, ldap_body("Corp")).await;
    let url = format!("/api/v1/auth/ldap/{id}/login");
    let post = |body: Value| {
        app.post(&url)
            .header("x-requested-with", "oxidocket")
            .json(body)
    };
    // Like /auth/login, the endpoint needs the CSRF header.
    app.post(&url)
        .json(json!({ "username": "alice", "password": "x" }))
        .send()
        .await
        .assert_status(403);
    // The 401 body is byte-for-byte the local login's generic one.
    let local = app
        .post("/api/v1/auth/login")
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": "nobody", "password": "x" }))
        .send()
        .await;
    local.assert_status(401);
    for _ in 0..10 {
        let res = post(json!({ "username": "Alice", "password": "" }))
            .send()
            .await;
        res.assert_status(401);
        assert_eq!(res.bytes, local.bytes);
        assert!(res.header("set-cookie").is_none());
    }
    post(json!({ "username": "alice", "password": "" }))
        .send()
        .await
        .assert_status(429);
    // Oversized usernames are refused without touching the audit log.
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(app.db())
        .await
        .unwrap();
    let res = post(json!({ "username": "x".repeat(5000), "password": "pw" }))
        .send()
        .await;
    res.assert_status(401);
    assert_eq!(res.bytes, local.bytes);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(before, after);
    // Other usernames are unaffected.
    post(json!({ "username": "bob", "password": "" }))
        .send()
        .await
        .assert_status(401);
    let ip: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'auth.login_failed' AND data->>'method' = 'ldap' LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    // The client address, when there is one, is sealed inside the entry.
    assert!(
        ip.get("ip").is_none_or(|v| v.get("sealed").is_some()),
        "never in the clear: {ip}"
    );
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
        Some("/login?sso_error=login_wrong_browser")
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
    // The per-flow binding cookie, as a `name=value` pair.
    let cookie = res
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with("oxidocket_sso_"))
        .map(|c| c.split(';').next().unwrap().to_owned())
        .unwrap();
    // No server-side state: the request ID is derived from the RelayState.
    let request_id =
        oxidocket::sso::flow::saml_request_id(&app.state.config, s.id, &relay).unwrap();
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
    // Ordinary responses take no place among the large bodies.
    assert!(form(saml_response, &b.relay).len() < oxidocket::bodies::SMALL / 2);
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
    if !location.starts_with("/api/v1/auth/sso/complete?ticket=") {
        return Err(location);
    }
    assert!(
        res.header("set-cookie").is_none(),
        "no session from the cross-site POST"
    );
    let res = complete_login(app, &location, &b.cookie).await;
    res.assert_status(303);
    assert_eq!(res.header("location"), Some("/projects"));
    Ok(cookie_value(&res, "oxidocket_session").expect("session cookie"))
}

/// The form body the confirmation page posts for a `…/complete?ticket=&b=` URL.
fn complete_form(location: &str) -> String {
    let url = url::Url::parse(&format!("http://x{location}")).unwrap();
    let get = |k: &str| {
        url.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    form_pairs(&[("ticket", &get("ticket")), ("b", &get("b"))])
}

fn form_pairs(pairs: &[(&str, &str)]) -> String {
    let mut f = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        f.append_pair(k, v);
    }
    f.finish()
}

/// The browser's last two SAML steps: the "Continue as …?" page (GET), then
/// its same-origin form (POST). Returns the GET response if it did not show
/// the page (an error redirect), else the POST response.
async fn complete_login(app: &TestApp, location: &str, cookie: &str) -> TestResponse {
    let page = app.get(location).header("cookie", cookie).send().await;
    if page.status != 200 {
        return page;
    }
    assert!(page.text().contains("Continue as"));
    assert_eq!(
        page.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    app.post("/api/v1/auth/sso/complete")
        .header("cookie", cookie)
        .header("origin", PUBLIC)
        .body("application/x-www-form-urlencoded", complete_form(location))
        .send()
        .await
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_login_asks_before_signing_in(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let b = start_saml(&app, &s, "/p").await;
    let attrs = &[
        ("email", "x@example.org"),
        ("displayName", "Mallory O'Brien"),
    ];
    let res = post_acs(&app, &s, &b, &signed(&s, &b, "mallory", attrs)).await;
    let location = res.header("location").unwrap().to_owned();
    assert!(
        location.starts_with("/api/v1/auth/sso/complete"),
        "{location}"
    );
    // The page names the account (escaped) and signs nobody in; it can be
    // reloaded because looking does not use the ticket up.
    for _ in 0..2 {
        let page = app.get(&location).header("cookie", &b.cookie).send().await;
        page.assert_status(200);
        assert!(page.text().contains("Continue as Mallory O&#39;Brien?"));
        assert!(page.text().contains("Test IdP"));
        assert!(cookie_value(&page, "oxidocket_session").is_none());
        assert_eq!(page.header("cache-control"), Some("no-store"));
        // It needs nothing but its own styles and form.
        assert_eq!(
            page.header("content-security-policy"),
            Some(
                "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
                 frame-ancestors 'none'; base-uri 'none'"
            )
        );
    }
    // A cross-origin POST (an attacker page auto-submitting the form) is refused.
    let res = app
        .post("/api/v1/auth/sso/complete")
        .header("cookie", &b.cookie)
        .header("origin", "https://evil.example")
        .body(
            "application/x-www-form-urlencoded",
            complete_form(&location),
        )
        .send()
        .await;
    res.assert_status(403);
    // The deliberate click signs in.
    let res = complete_login(&app, &location, &b.cookie).await;
    res.assert_status(303);
    assert_eq!(res.header("location"), Some("/p"));
    assert!(cookie_value(&res, "oxidocket_session").is_some());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_login_provisions_and_signs_in(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;

    let session = saml_login(&app, &s, "alice", ALICE).await.unwrap();
    let who = oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(who.username, "alice");
    assert_eq!(who.display_name, "Alice Liddell");
    assert!(who.is_admin, "admin group mapped");
    let source: String = sqlx::query_scalar("SELECT auth_source FROM users WHERE id = $1")
        .bind(who.id)
        .fetch_one(app.db())
        .await
        .unwrap();
    let ext = app.external_id_of(who.id).await.unwrap();
    let email = app.email_of(who.id).await.unwrap();
    assert_eq!(source, "saml");
    assert_eq!(ext, format!("{}:alice", s.id));
    assert_eq!(email, "alice@example.org");

    // Second login links to the same user; losing the group revokes admin.
    let attrs = &[("email", "alice@example.org"), ("displayName", "Alice L.")];
    let session = saml_login(&app, &s, "alice", attrs).await.unwrap();
    let again = oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &session)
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
    // A POST (or cancel) from another browser neither signs in nor burns the
    // ticket: the binding is checked before the ticket is used up.
    let res = app
        .post("/api/v1/auth/sso/complete")
        .body(
            "application/x-www-form-urlencoded",
            complete_form(&location),
        )
        .send()
        .await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_wrong_browser")
    );
    let res = app
        .post("/api/v1/auth/sso/cancel")
        .body(
            "application/x-www-form-urlencoded",
            complete_form(&location),
        )
        .send()
        .await;
    assert_eq!(res.header("location"), Some("/login"));
    // The real browser can still finish, exactly once.
    let res = complete_login(&app, &location, &b.cookie).await;
    assert_eq!(res.header("location"), Some("/"));
    assert!(cookie_value(&res, "oxidocket_session").is_some());
    let res = complete_login(&app, &location, &b.cookie).await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_expired")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn cancelling_on_the_confirmation_page_drops_the_login(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let b = start_saml(&app, &s, "/").await;
    let res = post_acs(&app, &s, &b, &signed(&s, &b, "alice", ALICE)).await;
    let location = res.header("location").unwrap().to_owned();
    let page = app.get(&location).header("cookie", &b.cookie).send().await;
    assert!(
        page.text()
            .contains(r#"formaction="/api/v1/auth/sso/cancel""#)
    );
    // A cross-origin cancel is refused outright.
    app.post("/api/v1/auth/sso/cancel")
        .header("cookie", &b.cookie)
        .header("origin", "https://evil.example")
        .body(
            "application/x-www-form-urlencoded",
            complete_form(&location),
        )
        .send()
        .await
        .assert_status(403);
    let res = app
        .post("/api/v1/auth/sso/cancel")
        .header("cookie", &b.cookie)
        .header("origin", PUBLIC)
        .body(
            "application/x-www-form-urlencoded",
            complete_form(&location),
        )
        .send()
        .await;
    res.assert_status(303);
    assert_eq!(res.header("location"), Some("/login"));
    let cleared = res
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|c| c.starts_with("oxidocket_sso_") && c.contains("Max-Age=0"));
    assert!(cleared, "flow cookie cleared");
    assert!(cookie_value(&res, "oxidocket_session").is_none());
    // The ticket is gone.
    let res = complete_login(&app, &location, &b.cookie).await;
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

    // A forged response burns nothing: the genuine one for the same request
    // still works (replays are stopped by the assertion-id check below).
    let res = post_acs(&app, &s, &b, &signed(&s, &b, "alice", ALICE)).await;
    assert!(
        res.header("location")
            .unwrap()
            .starts_with("/api/v1/auth/sso/complete?ticket=")
    );
    // A RelayState we did not issue (or one past its expiry) is refused.
    let forged_relay = Browser {
        relay: format!(
            "{}.{}",
            chrono::Utc::now().timestamp() + 600,
            "x".repeat(43)
        ),
        ..start_saml(&app, &s, "/").await
    };
    let res = post_acs(&app, &s, &forged_relay, &signed(&s, &b, "alice", ALICE)).await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=saml_rejected")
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
    assert_eq!(users, 1, "only the genuine response provisioned a user");
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sso_never_links_by_email_and_admin_links_revoke_local_credentials(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // A squatter sets a colleague's address on their own local account
    // (`PATCH /me` does not verify e-mail addresses).
    let squatter = app.user("squatter").await;
    let squatter_session = app.session(&squatter).await;
    app.set_email(squatter.id, Some("alice@example.org")).await;

    // The real Alice signs in through the IdP: never linked into that account.
    let s = saml_provider(&app, &root, default_mapping()).await;
    let err = saml_login(&app, &s, "alice-idp", ALICE).await.unwrap_err();
    assert_eq!(err, "/login?sso_error=email_conflict");
    let (source, has_password): (String, bool) =
        sqlx::query_as("SELECT auth_source, password_hash IS NOT NULL FROM users WHERE id = $1")
            .bind(squatter.id)
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!((source.as_str(), has_password), ("local", true));
    // Unknown linking settings from older configurations are rejected.
    let mut config = serde_json::to_value(s.idp.config(&s.sp_entity)).unwrap();
    config["mapping"] = json!({ "link_by_email": true });
    app.patch(&format!("{PROVIDERS}/{}", s.id))
        .token(&root)
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_status(422);

    // An administrator links the account deliberately: from then on the IdP
    // is the only way in. Password, sessions and tokens are revoked.
    app.post(&format!("/api/v1/admin/users/{}/identities", squatter.id))
        .token(&root)
        .json(json!({ "provider_id": s.id, "subject": "alice-idp" }))
        .send()
        .await
        .assert_status(201);
    let has_password: bool =
        sqlx::query_scalar("SELECT password_hash IS NOT NULL FROM users WHERE id = $1")
            .bind(squatter.id)
            .fetch_one(app.db())
            .await
            .unwrap();
    assert!(!has_password, "local password removed");
    app.get(&format!("/api/v1/admin/users/{}/identities", squatter.id))
        .token(&squatter)
        .send()
        .await
        .assert_status(401);
    assert!(
        oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &squatter_session)
            .await
            .unwrap()
            .is_none(),
        "sessions revoked"
    );
    let audit: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'user.sso_linked' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(audit["password_cleared"], true);
    assert_eq!(audit["sessions_revoked"], 1);
    assert_eq!(audit["tokens_revoked"], 1);
    let session = saml_login(&app, &s, "alice-idp", ALICE).await.unwrap();
    let who = oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(who.id, squatter.id, "the linked identity signs on");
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
    let who = oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &session)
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
        let res = complete_login(&app, res.header("location").unwrap(), &b.cookie).await;
        assert_eq!(res.header("location"), Some("/"), "{evil}");
    }
}

// ------------------------------------------------------- round 2 fixes ----

fn config_with_key(byte: u8) -> oxidocket::config::Config {
    let mut c = oxidocket::config::Config::for_tests("postgres://unused");
    c.secret_key = oxidocket::crypto::SecretKey::from_bytes([byte; 32]);
    c
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn secrets_sealed_under_a_lost_key_can_be_reentered(pool: PgPool) {
    let old = TestApp::with_config(pool.clone(), config_with_key(1));
    let root = old.admin("root").await;
    let id = create_ok(&old, &root, ldap_body("Corp")).await;

    // The instance key was rotated (or lost): the stored secret is unreadable.
    let app = TestApp::with_config(pool, config_with_key(2));
    let url = format!("{PROVIDERS}/{id}");
    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "name": "Corp directory" }))
        .send()
        .await;
    res.assert_status(422);
    assert!(
        res.json["errors"]["secrets.bind_password"][0]
            .as_str()
            .unwrap()
            .contains("cannot be decrypted")
    );
    let res = app.post(&format!("{url}/test")).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json["ok"], false);
    assert!(res.json["message"].as_str().unwrap().contains("decrypted"));

    // Re-entering the secret repairs the provider without deleting it (which
    // would orphan every linked user).
    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "secrets": { "bind_password": "new-pw" } }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["secrets_set"], json!(["bind_password"]));
    let res = app.post(&format!("{url}/test")).token(&root).send().await;
    assert!(
        !res.json["message"].as_str().unwrap().contains("decrypted"),
        "readable again: {}",
        res.json
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn moving_a_secret_to_another_endpoint_requires_reentering_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = create_ok(&app, &root, ldap_body("Corp")).await;
    let url = format!("{PROVIDERS}/{id}");
    let config = |ldap_url: &str, bind_dn: &str| {
        json!({ "url": ldap_url, "user_base_dn": "ou=people,dc=example,dc=org",
                "bind_dn": bind_dn, "mapping": { "admin_groups": ["admins"] } })
    };
    for (u, dn, field) in [
        (
            "ldap://attacker.example:389",
            "cn=admin,dc=example,dc=org",
            "Server URL",
        ),
        (
            "ldap://127.0.0.1:1",
            "cn=other,dc=example,dc=org",
            "Service account DN",
        ),
    ] {
        let res = app
            .patch(&url)
            .token(&root)
            .json(json!({ "config": config(u, dn) }))
            .send()
            .await;
        res.assert_status(422);
        let msg = res.json["errors"]["secrets.bind_password"][0]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(msg.contains(field), "{msg}");
    }
    // Same endpoint, other settings: no re-entry needed. Audit names the change.
    app.patch(&url)
        .token(&root)
        .json(json!({ "config": config("ldap://127.0.0.1:1", "cn=admin,dc=example,dc=org") }))
        .send()
        .await
        .assert_status(200);
    let changes: Value = sqlx::query_scalar(
        "SELECT data->'config_changes' FROM audit_log WHERE action = 'auth_provider.update' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(changes, json!({ "mapping.admin_groups": ["admins"] }));
    // With the secret re-entered, the endpoint may change.
    app.patch(&url)
        .token(&root)
        .json(
            json!({ "config": config("ldaps://ldap2.example", "cn=admin,dc=example,dc=org"),
                      "secrets": { "bind_password": "pw-for-new-server" } }),
        )
        .send()
        .await
        .assert_status(200);

    // OIDC: issuer and client id bind the client secret.
    let oidc = create_ok(
        &app,
        &root,
        json!({ "kind": "oidc", "name": "Keycloak",
                "config": { "issuer_url": "https://idp.example/realms/x", "client_id": "oxi" },
                "secrets": { "client_secret": "cs" } }),
    )
    .await;
    for cfg in [
        json!({ "issuer_url": "https://attacker.example", "client_id": "oxi" }),
        json!({ "issuer_url": "https://idp.example/realms/x", "client_id": "other" }),
    ] {
        let res = app
            .patch(&format!("{PROVIDERS}/{oidc}"))
            .token(&root)
            .json(json!({ "config": cfg }))
            .send()
            .await;
        res.assert_status(422);
        assert!(res.json["errors"]["secrets.client_secret"].is_array());
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saml_certificate_changes_are_audited_by_fingerprint(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let other = TestIdp::new();
    let mut config = serde_json::to_value(other.config(&s.sp_entity)).unwrap();
    config["mapping"] = default_mapping();
    app.patch(&format!("{PROVIDERS}/{}", s.id))
        .token(&root)
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_status(200);
    let changes: Value = sqlx::query_scalar(
        "SELECT data->'config_changes' FROM audit_log WHERE action = 'auth_provider.update'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    let fp = changes["idp_certificate"]["sha256"][0].as_str().unwrap();
    assert_eq!(fp.len(), 32 * 3 - 1, "{changes}");
    assert!(!changes.to_string().contains("BEGIN CERTIFICATE"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn omitted_mapping_keeps_auto_create_on(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let idp = TestIdp::new();
    let mut config = serde_json::to_value(idp.config("https://oxidocket.test/sp")).unwrap();
    config.as_object_mut().unwrap().remove("mapping");
    let res = create(
        &app,
        &root,
        json!({ "kind": "saml", "name": "Bare", "config": config }),
    )
    .await;
    res.assert_status(201);
    assert_eq!(res.json["config"]["mapping"]["auto_create"], true);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_first_logins_resolve_to_one_user(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let provider = oxidocket::sso::get_provider(app.db(), s.id)
        .await
        .unwrap()
        .unwrap();
    let ident = oxidocket::sso::ExternalIdentity {
        subject: "erin".into(),
        username: Some("erin".into()),
        email: Some("erin@example.org".into()),
        ..Default::default()
    };
    // tx1 inserts (uncommitted); tx2's insert waits for it, then must find
    // tx1's row instead of failing with a unique violation.
    let mut tx1 = app.db().begin().await.unwrap();
    let id1 = oxidocket::sso::provision::resolve_user(
        &mut tx1,
        &app.state.config.secret_key,
        &provider,
        &ident,
    )
    .await
    .unwrap()
    .unwrap();
    let (db, p2, i2) = (app.db().clone(), provider.clone(), ident.clone());
    let key = app.state.config.secret_key.clone();
    let second = tokio::spawn(async move {
        let mut tx2 = db.begin().await.unwrap();
        let r = oxidocket::sso::provision::resolve_user(&mut tx2, &key, &p2, &i2).await;
        tx2.commit().await.unwrap();
        r
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    tx1.commit().await.unwrap();
    let id2 = second.await.unwrap().unwrap().unwrap();
    assert_eq!(id1, id2);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE username_bidx = $1")
        .bind(
            oxidocket::users::name::username_index(&app.state.config.secret_key, "erin").as_slice(),
        )
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(n, 1);
}

/// The first login commits at any moment of the second one: that finds the
/// account, and does not take its address for that of somebody else.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_first_login_that_commits_meanwhile_is_no_conflict(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let provider = oxidocket::sso::get_provider(app.db(), s.id)
        .await
        .unwrap()
        .unwrap();
    for n in 0..300_u64 {
        let ident = oxidocket::sso::ExternalIdentity {
            subject: format!("erin{n}"),
            username: Some(format!("erin{n}")),
            email: Some(format!("erin{n}@example.org")),
            ..Default::default()
        };
        let key = &app.state.config.secret_key;
        let mut tx1 = app.db().begin().await.unwrap();
        let mut tx2 = app.db().begin().await.unwrap();
        let first = oxidocket::sso::provision::resolve_user(&mut tx1, key, &provider, &ident)
            .await
            .unwrap();
        let (second, ()) = tokio::join!(
            oxidocket::sso::provision::resolve_user(&mut tx2, key, &provider, &ident),
            async {
                tokio::time::sleep(std::time::Duration::from_micros(n % 30 * 100)).await;
                tx1.commit().await.unwrap();
            }
        );
        tx2.commit().await.unwrap();
        assert_eq!(second.unwrap().unwrap(), first.unwrap(), "round {n}");
    }
}

/// Someone calls their space like the person who signs on for the first time,
/// before that and at the same moment: the account gets another username.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_first_login_finds_its_name_taken_by_a_space(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let provider = oxidocket::sso::get_provider(app.db(), s.id)
        .await
        .unwrap()
        .unwrap();
    let key = app.state.config.secret_key.clone();
    let sign_on = async |name: &str| {
        let ident = oxidocket::sso::ExternalIdentity {
            subject: name.into(),
            username: Some(name.into()),
            ..Default::default()
        };
        let mut tx = app.db().begin().await.unwrap();
        let id = oxidocket::sso::provision::resolve_user(&mut tx, &key, &provider, &ident)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        oxidocket::users::get(app.db(), &key, id)
            .await
            .unwrap()
            .username
    };
    let space = json!({ "name": "erin" });
    app.post("/api/v1/me/space")
        .token(&root)
        .json(space)
        .send()
        .await
        .assert_status(201);
    assert_eq!(sign_on("erin").await, "erin-2");

    let zed = app.user("zed").await;
    let mut tx = app.db().begin().await.unwrap();
    let mut writer = oxidocket::spaces::Writer {
        conn: &mut tx,
        events: &app.state.events,
        secret: &key,
    };
    let new = serde_json::from_value(json!({ "name": "finn" })).unwrap();
    oxidocket::spaces::store::create(&mut writer, oxidocket::auth::Viewer::in_person(zed.id), new)
        .await
        .unwrap();
    let commit = async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    };
    let (name, ()) = tokio::join!(sign_on("finn"), commit);
    assert_eq!(name, "finn-2");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn planted_binding_cookies_are_never_adopted(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let res = app
        .get(&format!("/api/v1/auth/saml/{}/login", s.id))
        .header(
            "cookie",
            "oxidocket_sso=planted-value-planted-value-planted-value-xx",
        )
        .send()
        .await;
    res.assert_status(303);
    let set = res.header("set-cookie").unwrap();
    assert!(set.starts_with("oxidocket_sso_"), "{set}");
    assert!(!set.contains("planted"));

    // Two parallel logins (tabs) keep separate bindings.
    let a = start_saml(&app, &s, "/a").await;
    let b = start_saml(&app, &s, "/b").await;
    assert_ne!(a.cookie.split('=').next(), b.cookie.split('=').next());
    for (browser, dest) in [(&a, "/a"), (&b, "/b")] {
        let res = post_acs(&app, &s, browser, &signed(&s, browser, "alice", ALICE)).await;
        let both = format!("{}; {}", a.cookie, b.cookie);
        let res = complete_login(&app, res.header("location").unwrap(), &both).await;
        assert_eq!(res.header("location"), Some(dest));
        assert!(cookie_value(&res, "oxidocket_session").is_some());
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_link_and_unlink_external_identities(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let url = format!("/api/v1/admin/users/{}/identities", alice.id);

    app.get(&url).token(&alice).send().await.assert_status(403);
    app.get(&url).send().await.assert_status(401);
    let res = app.get(&url).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json, json!([]));

    let link = json!({ "provider_id": s.id, "subject": "alice-idp" });
    app.post(&url)
        .token(&alice)
        .json(link.clone())
        .send()
        .await
        .assert_status(403);
    let res = app.post(&url).token(&root).json(link.clone()).send().await;
    res.assert_status(201);
    assert_eq!(res.json["kind"], "saml");
    assert_eq!(res.json["provider_name"], "Test IdP");
    app.post(&url)
        .token(&root)
        .json(link.clone())
        .send()
        .await
        .assert_status(409);
    // The same identity cannot be linked to a second user.
    app.post(&format!("/api/v1/admin/users/{}/identities", bob.id))
        .token(&root)
        .json(link)
        .send()
        .await
        .assert_status(409);
    let res = app
        .post(&url)
        .token(&root)
        .json(json!({ "provider_id": Uuid::now_v7(), "subject": "x" }))
        .send()
        .await;
    res.assert_status(422);

    // Alice can now sign in through the IdP as herself.
    let session = saml_login(&app, &s, "alice-idp", ALICE).await.unwrap();
    let who = oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(who.id, alice.id);

    app.delete(&format!("{url}/{}", s.id))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    app.delete(&format!("{url}/{}", s.id))
        .token(&root)
        .send()
        .await
        .assert_status(404);
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'user.sso_%link%' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(actions, ["user.sso_linked", "user.sso_unlinked"]);
}

async fn root_login(app: &TestApp) -> TestResponse {
    app.post("/api/v1/auth/login")
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": "root", "password": "password123!" }))
        .send()
        .await
}

// ------------------------------------------------------- round 3 fixes ----

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_starts_are_stateless_so_floods_cannot_block_sso(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    // An anonymous flood of login starts creates no rows at all...
    for _ in 0..300 {
        app.get(&format!("/api/v1/auth/saml/{}/login", s.id))
            .send()
            .await
            .assert_status(303);
    }
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM sso_flows")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(rows, 0);
    // ...so a real user's login still goes through.
    let session = saml_login(&app, &s, "alice", ALICE).await.unwrap();
    assert!(
        oxidocket::auth::session::lookup(app.db(), &app.state.config.secret_key, &session)
            .await
            .unwrap()
            .is_some()
    );
    // The auth.login audit entry names the provider.
    let data: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'auth.login' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(data["provider_id"], s.id.to_string());
    assert_eq!(data["method"], "saml");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn https_flows_use_host_prefixed_cookies(pool: PgPool) {
    let mut config = oxidocket::config::Config::for_tests("postgres://unused");
    config.public_url = "https://oxidocket.test".into();
    let app = TestApp::with_config(pool, config);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    let res = app
        .get(&format!("/api/v1/auth/saml/{}/login", s.id))
        .send()
        .await;
    res.assert_status(303);
    let set = res.header("set-cookie").unwrap();
    assert!(set.starts_with("__Host-oxidocket_sso_"), "{set}");
    assert!(set.contains("Secure") && set.contains("Path=/;") && !set.contains("Domain"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admin_unlock_clears_ldap_lockouts(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let id = create_ok(&app, &root, ldap_body("Corp")).await;
    let url = format!("/api/v1/auth/ldap/{id}/login");
    let attempt = || async {
        app.post(&url)
            .header("x-requested-with", "oxidocket")
            .json(json!({ "username": "Alice", "password": "" }))
            .send()
            .await
    };
    for _ in 0..10 {
        attempt().await.assert_status(401);
    }
    attempt().await.assert_status(429);
    app.post(&format!("/api/v1/users/{}/unlock", alice.id))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    attempt().await.assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn migration_0202_strips_removed_linking_settings(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = create_ok(&app, &root, ldap_body("Corp")).await;
    // A provider saved before e-mail linking was removed.
    sqlx::query(
        "UPDATE auth_providers SET config = jsonb_set(config, '{mapping}',
             config->'mapping' || '{\"link_by_email\": true, \"trust_email\": true}')",
    )
    .execute(app.db())
    .await
    .unwrap();
    app.get(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .send()
        .await
        .assert_status(500);
    sqlx::raw_sql(include_str!(
        "../migrations/0202_sso_remove_email_linking.sql"
    ))
    .execute(app.db())
    .await
    .unwrap();
    let res = app
        .get(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert!(res.json["config"]["mapping"].get("link_by_email").is_none());
}

// ------------------------------------------------------ lock-out guards ----

async fn link(
    app: &TestApp,
    by: &TestUser,
    user: Uuid,
    provider: Uuid,
    subject: &str,
) -> TestResponse {
    app.post(&format!("/api/v1/admin/users/{user}/identities"))
        .token(by)
        .json(json!({ "provider_id": provider, "subject": subject }))
        .send()
        .await
}

async fn clear_password(app: &TestApp, user: Uuid) {
    sqlx::query("UPDATE users SET password_hash = NULL WHERE id = $1")
        .bind(user)
        .execute(app.db())
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_cannot_link_their_own_account(pool: PgPool) {
    let app = TestApp::new(pool);
    let carol = app.admin("carol").await;
    let _other = app.admin("other").await;
    let s = saml_provider(&app, &carol, default_mapping()).await;
    let res = link(&app, &carol, carol.id, s.id, "carol-typo").await;
    res.assert_status(422);
    assert!(
        res.text().contains("ask another administrator"),
        "{}",
        res.text()
    );
    // Nothing changed: she can still use her token and password.
    app.get(PROVIDERS)
        .token(&carol)
        .send()
        .await
        .assert_status(200);
    let has_password: bool =
        sqlx::query_scalar("SELECT password_hash IS NOT NULL FROM users WHERE id = $1")
            .bind(carol.id)
            .fetch_one(app.db())
            .await
            .unwrap();
    assert!(has_password);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn linking_the_last_admin_who_can_sign_in_is_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let boss = app.admin("boss").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    // boss has no password, so root is the only admin who can sign in.
    clear_password(&app, boss.id).await;
    let res = link(&app, &boss, root.id, s.id, "root-idp").await;
    res.assert_status(409);
    assert!(res.text().contains("no administrator"), "{}", res.text());
    app.get(PROVIDERS)
        .token(&root)
        .send()
        .await
        .assert_status(200);

    // With another admin able to sign in, the link is allowed.
    let third = app.admin("third").await;
    link(&app, &third, root.id, s.id, "root-idp")
        .await
        .assert_status(201);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unlinking_reports_the_remaining_sign_in_method(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    link(&app, &root, alice.id, s.id, "alice-idp")
        .await
        .assert_status(201);
    let res = app
        .delete(&format!(
            "/api/v1/admin/users/{}/identities/{}",
            alice.id, s.id
        ))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["sign_in_method"], "none");
    assert!(res.json["message"].as_str().unwrap().contains("reset"));

    // Unlinking the only admin who can sign in is refused.
    let boss = app.admin("boss").await;
    link(&app, &root, boss.id, s.id, "boss-idp")
        .await
        .assert_status(201);
    // Prove the identity by signing in through it once.
    saml_login(&app, &s, "boss-idp", BOSS).await.unwrap();
    clear_password(&app, root.id).await; // now only boss (via SSO) can sign on
    let res = app
        .delete(&format!(
            "/api/v1/admin/users/{}/identities/{}",
            boss.id, s.id
        ))
        .token(&root)
        .send()
        .await;
    res.assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn provider_impact_and_lockout_guard(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let s = saml_provider(&app, &root, default_mapping()).await;
    link(&app, &root, alice.id, s.id, "alice-idp")
        .await
        .assert_status(201);

    let url = format!("{PROVIDERS}/{}", s.id);
    let res = app.get(&format!("{url}/impact")).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!({ "affected_users": 1, "affected_admins": 0, "locks_out_all_admins": false, "linked_users": 1 })
    );
    app.get(&format!("{url}/impact"))
        .token(&alice)
        .send()
        .await
        .assert_status(401); // alice's token was revoked by the link

    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "enabled": false }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["affected_users"], 1);
    app.patch(&url)
        .token(&root)
        .json(json!({ "enabled": true }))
        .send()
        .await
        .assert_status(200);

    // Only boss can sign in (through this provider; local login is off):
    // disabling or deleting the provider would lock every admin out.
    let boss = app.admin("boss").await;
    link(&app, &root, boss.id, s.id, "boss-idp")
        .await
        .assert_status(201);
    // Prove the identity by signing in through it once.
    saml_login(&app, &s, "boss-idp", BOSS).await.unwrap();
    app.patch("/api/v1/admin/auth-settings")
        .token(&root)
        .json(json!({ "local_login_enabled": false }))
        .send()
        .await
        .assert_status(200);
    let res = app.get(&format!("{url}/impact")).token(&root).send().await;
    assert_eq!(res.json["locks_out_all_admins"], true);
    assert_eq!(res.json["affected_admins"], 1);
    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "enabled": false }))
        .send()
        .await;
    res.assert_status(409);
    assert!(res.text().contains("administrator"), "{}", res.text());
    app.delete(&url)
        .token(&root)
        .send()
        .await
        .assert_status(409);
}

// ------------------------------------------- local login switch / views ----

/// Attributes for boss signing in through the test IdP (keeps admin rights:
/// the default mapping makes `oxi-admins` members administrators).
const BOSS: &[(&str, &str)] = &[("email", "boss@example.org"), ("groups", "oxi-admins")];

const SETTINGS: &str = "/api/v1/admin/auth-settings";

async fn disable_local(app: &TestApp, by: &TestUser) -> TestResponse {
    app.patch(SETTINGS)
        .token(by)
        .json(json!({ "local_login_enabled": false }))
        .send()
        .await
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn disabling_local_login_needs_an_admin_with_a_proven_identity(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let boss = app.admin("boss").await;
    let alice = app.user("alice").await;
    let s = saml_provider(&app, &root, default_mapping()).await;

    // Dry run: everyone with only a password would be locked out.
    let res = app
        .get(&format!("{SETTINGS}/impact?local_login_enabled=false"))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!({ "affected_users": 3, "affected_admins": 2, "locks_out_all_admins": true })
    );
    let res = disable_local(&app, &root).await;
    res.assert_status(409);
    assert!(res.text().contains("administrator"), "{}", res.text());

    // A hand-linked identity is unproven (it might be a typo): still refused.
    link(&app, &root, boss.id, s.id, "boss-idp")
        .await
        .assert_status(201);
    disable_local(&app, &root).await.assert_status(409);

    // Once boss has actually signed in through the provider, it is allowed.
    saml_login(&app, &s, "boss-idp", BOSS).await.unwrap();
    let res = app
        .get(&format!("{SETTINGS}/impact?local_login_enabled=false"))
        .token(&root)
        .send()
        .await;
    assert_eq!(
        res.json,
        json!({ "affected_users": 2, "affected_admins": 1, "locks_out_all_admins": false })
    );
    disable_local(&app, &root).await.assert_status(200);
    let _ = alice;
    // Turning it back on never locks anyone out.
    let res = app
        .get(&format!("{SETTINGS}/impact?local_login_enabled=true"))
        .token(&root)
        .send()
        .await;
    assert_eq!(res.json["locks_out_all_admins"], false);
    assert_eq!(res.json["affected_users"], 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_see_how_users_can_sign_in(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let s = saml_provider(&app, &root, default_mapping()).await;

    let url = format!("/api/v1/users/{}", alice.id);
    let res = app.get(&url).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json["sign_in_method"], "password");
    assert_eq!(
        res.json["sign_in_methods"],
        json!([{ "method": "password" }])
    );
    // Auth details are for administrators only.
    let res = app.get(&url).token(&bob).send().await;
    assert!(res.json.get("sign_in_methods").is_none() && res.json.get("sign_in_method").is_none());
    let res = app.get(&url).token(&alice).send().await;
    assert!(res.json.get("sign_in_methods").is_none());

    // Linked by an admin: SSO only, not yet proven.
    link(&app, &root, alice.id, s.id, "alice-idp")
        .await
        .assert_status(201);
    let res = app.get(&url).token(&root).send().await;
    assert_eq!(res.json["sign_in_method"], "sso");
    assert_eq!(
        res.json["sign_in_methods"],
        json!([{ "method": "saml", "provider_id": s.id, "provider_name": "Test IdP", "proven": false }])
    );
    // Provider disabled: no way in, which the drawer shows as "Can't sign in".
    app.patch(&format!("{PROVIDERS}/{}", s.id))
        .token(&root)
        .json(json!({ "enabled": false }))
        .send()
        .await
        .assert_status(200);
    let res = app.get(&url).token(&root).send().await;
    assert_eq!(res.json["sign_in_method"], "none");
    assert_eq!(res.json["sign_in_methods"], json!([]));

    // Admin lists carry it too; other users' lists do not.
    let list = app.get("/api/v1/users").token(&root).send().await;
    list.assert_status(200);
    let items = list.json["items"].as_array().unwrap();
    assert!(items.iter().all(|u| u.get("sign_in_method").is_some()));
    let list = app.get("/api/v1/users").token(&bob).send().await;
    let items = list.json["items"].as_array().unwrap();
    assert!(items.iter().all(|u| u.get("sign_in_method").is_none()));
}

// ---------------------------------------------------------- UX review ----

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn redirect_urls_are_known_before_the_provider_is_saved(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = Uuid::now_v7();
    let res = app
        .get(&format!(
            "{PROVIDERS}/urls?kind=saml&id={id}&sp_entity_id=oxi-sp"
        ))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!({
            "callback_url": format!("{PUBLIC}/api/v1/auth/saml/{id}/acs"),
            "sp_entity_id": "oxi-sp",
            "sp_metadata_url": format!("{PUBLIC}/api/v1/auth/saml/{id}/metadata"),
        })
    );
    let res = app
        .get(&format!("{PROVIDERS}/urls?kind=oidc&id={id}"))
        .token(&root)
        .send()
        .await;
    assert_eq!(
        res.json["callback_url"],
        format!("{PUBLIC}/api/v1/auth/oidc/{id}/callback")
    );
    let alice = app.user("alice").await;
    app.get(&format!("{PROVIDERS}/urls?kind=oidc&id={id}"))
        .token(&alice)
        .send()
        .await
        .assert_status(403);

    // Creating with that id yields exactly those URLs.
    let res = create(
        &app,
        &root,
        json!({ "id": id, "kind": "oidc", "name": "Pre-registered",
                "config": { "issuer_url": "https://idp.example/realms/x", "client_id": "oxi" } }),
    )
    .await;
    res.assert_status(201);
    assert_eq!(res.json["id"], id.to_string());
    assert_eq!(
        res.json["callback_url"],
        format!("{PUBLIC}/api/v1/auth/oidc/{id}/callback")
    );
    // The same id again conflicts.
    let res = create(
        &app,
        &root,
        json!({ "id": id, "kind": "oidc", "name": "Again",
                "config": { "issuer_url": "https://idp.example/realms/x", "client_id": "oxi" } }),
    )
    .await;
    res.assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn create_errors_are_plain_and_on_the_right_fields(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = create(
        &app,
        &root,
        json!({ "kind": "oidc", "name": "  ", "config": {} }),
    )
    .await;
    res.assert_status(422);
    let e = &res.json["errors"];
    assert_eq!(e["name"], json!(["is required"]));
    assert_eq!(e["config.issuer_url"], json!(["is required"]));
    assert_eq!(e["config.client_id"], json!(["is required"]));
    assert!(e.get("config").is_none(), "no raw serde message: {e}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn test_results_explain_failures_plainly(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let oidc = create_ok(
        &app,
        &root,
        json!({ "kind": "oidc", "name": "Down", "enabled": false,
                "config": { "issuer_url": "http://127.0.0.1:1/realms/x", "client_id": "oxi" } }),
    )
    .await;
    let res = app
        .post(&format!("{PROVIDERS}/{oidc}/test"))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["ok"], false);
    assert_eq!(
        res.json["message"],
        "Couldn't reach http://127.0.0.1:1/realms/x (connection refused)."
    );
    let detail = res.json["detail"].as_str().unwrap();
    assert!(detail.contains("discovery"), "{detail}");

    let ldap = create_ok(&app, &root, ldap_body("Corp")).await;
    let res = app
        .post(&format!("{PROVIDERS}/{ldap}/test"))
        .token(&root)
        .send()
        .await;
    assert_eq!(
        res.json["message"],
        "Couldn't reach ldap://127.0.0.1:1 (connection refused)."
    );

    // SAML: the reqwest source chain reaches the classifier too.
    let saml = saml_provider(&app, &root, json!({})).await;
    let res = app
        .post(&format!("{PROVIDERS}/{}/test", saml.id))
        .token(&root)
        .send()
        .await;
    assert_eq!(res.json["ok"], false, "{}", res.json);
    assert!(
        res.json["message"]
            .as_str()
            .unwrap()
            .starts_with("Couldn't "),
        "{}",
        res.json
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn providers_are_created_off_by_default(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post(PROVIDERS)
        .token(&root)
        .json(ldap_body("Untested"))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["enabled"], false);
    let listed = app.get("/api/v1/auth/providers").send().await;
    listed.assert_status(200);
    assert!(
        !listed.json.to_string().contains("Untested"),
        "an untested provider must not be offered: {}",
        listed.json
    );
}

// ----------------------------------------------------- UX review, round 2

fn oidc_body(name: &str) -> Value {
    json!({ "kind": "oidc", "name": name,
            "config": { "issuer_url": "https://idp.example/realms/x", "client_id": "oxi" } })
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_deleted_providers_id_cannot_reattach_its_users(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let id = Uuid::now_v7();
    let mut body = oidc_body("Old");
    body["id"] = json!(id);
    create(&app, &root, body.clone()).await.assert_status(201);
    link(&app, &root, alice.id, id, "alice-sub")
        .await
        .assert_status(201);
    // Linked users show in the impact dry run, also for critical edits.
    let res = app
        .get(&format!("{PROVIDERS}/{id}/impact"))
        .token(&root)
        .send()
        .await;
    assert_eq!(res.json["linked_users"], 1);

    app.delete(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    body["name"] = json!("New");
    let res = create(&app, &root, body).await;
    res.assert_status(409);
    let detail = res.json["detail"].as_str().unwrap();
    assert!(
        detail.contains("1 user") && detail.contains("Unlink"),
        "{detail}"
    );

    for bad in [Uuid::nil(), Uuid::max()] {
        let mut body = oidc_body("Odd");
        body["id"] = json!(bad);
        let res = create(&app, &root, body).await;
        res.assert_status(422);
        assert!(res.json["errors"]["id"].is_array(), "{}", res.json);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn body_errors_are_field_level_and_plain(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = create(&app, &root, json!({ "kind": "oidc", "name": "x" })).await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["config"], json!(["is required"]));

    let mut body = oidc_body("x");
    body["kind"] = json!("kerberos");
    let res = create(&app, &root, body).await;
    res.assert_status(422);
    assert_eq!(
        res.json["errors"]["kind"],
        json!(["must be one of ldap, oidc, saml"])
    );

    let mut body = oidc_body("x");
    body["id"] = json!("not-a-uuid");
    let res = create(&app, &root, body).await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["id"], json!(["must be a UUID"]));

    let res = app
        .get(&format!("{PROVIDERS}/urls?kind=oidc&id=nope"))
        .token(&root)
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["id"], json!(["must be a UUID"]));

    // Every wrong-typed setting at once; ranges say the range.
    let mut body = ldap_body("Types");
    body["config"]["timeout_seconds"] = json!(-5);
    body["config"]["starttls"] = json!("yes");
    let res = create(&app, &root, body).await;
    res.assert_status(422);
    let e = &res.json["errors"];
    assert_eq!(
        e["config.timeout_seconds"],
        json!(["must be between 1 and 120"])
    );
    assert_eq!(e["config.starttls"], json!(["must be true or false"]));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn secret_reentry_names_the_setting(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let mut body = oidc_body("Secretive");
    body["secrets"] = json!({ "client_secret": "s" });
    let id = create_ok(&app, &root, body.clone()).await;
    body["config"]["client_id"] = json!("other");
    let res = app
        .patch(&format!("{PROVIDERS}/{id}"))
        .token(&root)
        .json(json!({ "config": body["config"] }))
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(
        res.json["errors"]["secrets.client_secret"],
        json!(["must be re-entered because Client ID changed"])
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_database_defaults_providers_to_off(pool: PgPool) {
    let enabled: bool = sqlx::query_scalar(
        "INSERT INTO auth_providers (id, kind, name, config)
         VALUES (gen_random_uuid(), 'oidc', 'raw', '{}') RETURNING enabled",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!enabled);
}

/// A subject that is an email address (a SAML `NameID`) is not written to the
/// audit log when a login is refused.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn refused_logins_do_not_audit_an_email_shaped_subject(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = saml_provider(&app, &root, json!({ "auto_create": false })).await;
    let err = saml_login(&app, &s, "Refused.Probe@Corp.Example", &[])
        .await
        .unwrap_err();
    assert_eq!(err, "/login?sso_error=not_provisioned");
    let subject: String = sqlx::query_scalar(
        "SELECT data ->> 'subject' FROM audit_log WHERE action = 'auth.sso_refused'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert!(subject.starts_with("identifying:"), "{subject}");
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE data::text ILIKE '%refused.probe%'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(leaked, 0);
}
