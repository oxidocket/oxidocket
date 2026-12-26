// SPDX-License-Identifier: MPL-2.0

//! Administration: instance settings (live, cached, cross-pod), maintenance
//! mode, audit browser and export, jobs console, system overview and
//! doctor, and session administration.

mod common;
mod work_support;

use std::time::Duration;

use common::{TestApp, TestResponse, TestUser};
use oxidocket::{
    admin::settings::{TOPIC, UPDATED},
    config::Config,
    coord::{events::Event, jobs},
    state::AppState,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PASSWORD: &str = "password123!";

fn app_with(pool: PgPool, tweak: impl FnOnce(&mut Config)) -> TestApp {
    let mut config = Config::for_tests("postgres://unused");
    tweak(&mut config);
    let state = AppState::new(pool, config);
    let router = oxidocket::app::build(&state);
    TestApp { state, router }
}

/// An administrator whose token carries exactly `scopes`.
async fn scoped_admin(app: &TestApp, name: &str, scopes: &[&str]) -> TestUser {
    let u = app.user_with_scopes(name, scopes).await;
    sqlx::query("UPDATE users SET is_admin = true WHERE id = $1")
        .bind(u.id)
        .execute(app.db())
        .await
        .expect("promote");
    u
}

async fn patch_settings(app: &TestApp, admin: &TestUser, body: Value) -> TestResponse {
    app.patch("/api/v1/admin/settings")
        .token(admin)
        .json(body)
        .send()
        .await
}

async fn login(app: &TestApp, username: &str) -> TestResponse {
    app.post("/api/v1/auth/login")
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": username, "password": PASSWORD }))
        .send()
        .await
}

async fn audit_rows(app: &TestApp, action: &str) -> Vec<Value> {
    sqlx::query_scalar("SELECT data FROM audit_log WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(app.db())
        .await
        .expect("audit rows")
}

fn page_items(res: &TestResponse) -> &[Value] {
    res.json["items"].as_array().map_or(&[], Vec::as_slice)
}

fn error_fields(res: &TestResponse) -> Vec<String> {
    res.json["errors"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Access control
// ---------------------------------------------------------------------------

const ADMIN_GETS: [&str; 10] = [
    "/api/v1/admin/settings",
    "/api/v1/admin/audit",
    "/api/v1/admin/audit/export",
    "/api/v1/admin/jobs",
    "/api/v1/admin/jobs/stats",
    "/api/v1/admin/system",
    "/api/v1/admin/system/health-checks",
    "/api/v1/admin/sessions",
    "/api/v1/admin/token-policy/preview?max_lifetime_days=90",
    "/api/v1/admin/jobs/00000000-0000-0000-0000-000000000000",
];

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_admin_endpoint_requires_an_administrator(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let read_only_admin = scoped_admin(&app, "ro", &["read"]).await;
    let write_only_admin = scoped_admin(&app, "wo", &["write"]).await;
    let admin_scope = scoped_admin(&app, "adm", &["admin"]).await;
    let full_admin = scoped_admin(&app, "full", &["write", "admin"]).await;

    for path in ADMIN_GETS {
        app.get(path).send().await.assert_status(401);
        app.get(path).token(&alice).send().await.assert_status(403);
        app.get(path)
            .token(&read_only_admin)
            .send()
            .await
            .assert_status(403);
        app.get(path)
            .token(&write_only_admin)
            .send()
            .await
            .assert_status(403);
        let expected = if path.ends_with("0000") { 404 } else { 200 };
        app.get(path)
            .token(&admin_scope)
            .send()
            .await
            .assert_status(expected);
    }

    let id = Uuid::now_v7();
    let writes = [
        ("PATCH", "/api/v1/admin/settings".to_owned()),
        ("POST", format!("/api/v1/admin/jobs/{id}/retry")),
        ("POST", format!("/api/v1/admin/jobs/{id}/cancel")),
        ("DELETE", format!("/api/v1/admin/sessions/{id}")),
        (
            "DELETE",
            format!("/api/v1/admin/users/{}/sessions", alice.id),
        ),
    ];
    for (method, path) in &writes {
        let req = |u: Option<&TestUser>| {
            let r = app.request(method.parse().unwrap(), path).json(json!({}));
            match u {
                Some(u) => r.token(u),
                None => r,
            }
        };
        req(None).send().await.assert_status(401);
        req(Some(&alice)).send().await.assert_status(403);
        // A token with only `admin` cannot write: writes need `write` too.
        req(Some(&admin_scope)).send().await.assert_status(403);
        req(Some(&read_only_admin)).send().await.assert_status(403);
    }
    // With write + admin, the requests reach their handlers.
    patch_settings(&app, &full_admin, json!({}))
        .await
        .assert_status(200);
    app.delete(&format!("/api/v1/admin/sessions/{id}"))
        .token(&full_admin)
        .send()
        .await
        .assert_status(404);

    // Sessions are full-access, but need the CSRF header for writes.
    let cookie = app.session(&full_admin).await;
    app.get("/api/v1/admin/settings")
        .session_without_csrf(&cookie)
        .send()
        .await
        .assert_status(200);
    app.patch("/api/v1/admin/settings")
        .session_without_csrf(&cookie)
        .json(json!({}))
        .send()
        .await
        .assert_status(403);
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_have_defaults_and_effective_values(pool: PgPool) {
    let app = app_with(pool, |c| c.session_ttl = Duration::from_hours(5));
    let root = app.admin("root").await;
    let res = app.get("/api/v1/admin/settings").token(&root).send().await;
    res.assert_status(200);
    let s = &res.json;
    assert_eq!(s["instance_name"], "OxiDocket");
    assert_eq!(s["default_theme"], "dark");
    assert_eq!(s["default_project_visibility"], "private");
    assert!(s["banner"].is_null() && s["signup"].is_null() && s["logo_url"].is_null());
    assert_eq!(s["maintenance"]["enabled"], false);
    assert_eq!(s["effective"]["signup"]["enabled"], false);
    assert_eq!(s["effective"]["signup"]["source"], "environment");
    assert_eq!(s["effective"]["session_ttl_hours"], 5);
    assert_eq!(s["effective"]["session_ttl_source"], "environment");
    assert_eq!(s["version"], 0);
    assert!(s["updated_by"].is_null());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_updates_are_validated_audited_and_diffed(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;

    let res = patch_settings(
        &app,
        &root,
        json!({
            "instance_name": "  Acme Tracker ",
            "logo_url": "https://cdn.acme.test/logo.svg",
            "default_theme": "light",
            "banner": { "message": "**Maintenance** tonight\n22:00 UTC", "severity": "warning" },
            "signup": { "mode": "domains", "allowed_domains": ["Acme.TEST", "@corp.acme.test"] },
            "default_project_visibility": "internal",
            "session_ttl_hours": 12,
        }),
    )
    .await;
    res.assert_status(200);
    let s = &res.json;
    assert_eq!(s["instance_name"], "Acme Tracker");
    assert_eq!(
        s["signup"]["allowed_domains"],
        json!(["acme.test", "corp.acme.test"])
    );
    assert_eq!(s["effective"]["signup"]["source"], "settings");
    assert_eq!(s["effective"]["session_ttl_hours"], 12);
    assert_eq!(s["effective"]["banner_active"], true);
    assert_eq!(s["version"], 1);
    assert_eq!(s["updated_by"]["username"], "root");

    // Audited with a before/after diff of exactly the changed fields.
    let audits = audit_rows(&app, "instance.settings_update").await;
    assert_eq!(audits.len(), 1);
    let changes = audits[0]["changes"].as_object().unwrap();
    assert_eq!(changes.len(), 7);
    assert_eq!(changes["instance_name"]["before"], "OxiDocket");
    assert_eq!(changes["instance_name"]["after"], "Acme Tracker");
    assert_eq!(changes["session_ttl_hours"]["before"], Value::Null);

    // A no-op PATCH changes nothing and audits nothing.
    let same = patch_settings(&app, &root, json!({ "default_theme": "light" })).await;
    same.assert_status(200);
    assert_eq!(same.json["version"], 1);
    assert_eq!(audit_rows(&app, "instance.settings_update").await.len(), 1);

    // null clears nullable settings.
    let cleared = patch_settings(&app, &root, json!({ "banner": null, "signup": null })).await;
    cleared.assert_status(200);
    assert!(cleared.json["banner"].is_null());
    assert_eq!(cleared.json["effective"]["signup"]["source"], "environment");
    assert_eq!(cleared.json["version"], 2);

    // Validation: every problem is reported per field, nothing is saved.
    let bad = patch_settings(
        &app,
        &root,
        json!({
            "instance_name": "",
            "logo_url": "javascript:alert(1)",
            "default_theme": "neon",
            "session_ttl_hours": 0,
            "wat": 1,
        }),
    )
    .await;
    bad.assert_status(422);
    // Type and value errors are reported together, in plain words.
    assert_eq!(
        error_fields(&bad),
        [
            "default_theme",
            "instance_name",
            "logo_url",
            "session_ttl_hours",
            "wat"
        ]
    );
    assert_eq!(
        bad.json["errors"]["default_theme"],
        json!(["must be one of dark, light, system"])
    );
    let bad = patch_settings(
        &app,
        &root,
        json!({
            "instance_name": " ",
            "logo_url": "javascript:alert(1)",
            "session_ttl_hours": 0,
            "signup": { "mode": "domains", "allowed_domains": [] },
            "banner": { "message": "hi", "severity": "info", "expires_at": "2001-01-01T00:00:00Z" },
            "maintenance": { "enabled": true, "message": "x\u{0}y" },
        }),
    )
    .await;
    bad.assert_status(422);
    assert_eq!(
        error_fields(&bad),
        [
            "banner.expires_at",
            "instance_name",
            "logo_url",
            "maintenance.message",
            "session_ttl_hours",
            "signup.allowed_domains"
        ]
    );
    for body in [
        json!({ "banner": { "severity": "info" } }),
        json!({ "signup": { "mode": "everyone" } }),
        json!({ "default_project_visibility": "public" }),
        json!({ "session_ttl_hours": "12" }),
        json!({ "banner": { "message": "x".repeat(4001), "severity": "info" } }),
    ] {
        patch_settings(&app, &root, body).await.assert_status(422);
    }
    app.patch("/api/v1/admin/settings")
        .token(&root)
        .json(json!(["not", "an", "object"]))
        .send()
        .await
        .assert_status(422);
    let after = app.get("/api/v1/admin/settings").token(&root).send().await;
    assert_eq!(after.json["version"], 2, "failed patches save nothing");
    assert_eq!(after.json["instance_name"], "Acme Tracker");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn public_instance_info_brands_the_login_page(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app.get("/api/v1/instance").send().await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "OxiDocket");
    assert_eq!(res.json["default_theme"], "dark");
    assert!(res.json["banner"].is_null());
    assert_eq!(res.json["signup"]["enabled"], false);
    assert_eq!(res.json["maintenance"]["enabled"], false);

    patch_settings(
        &app,
        &root,
        json!({
            "instance_name": "Acme",
            "logo_url": "/static/acme.svg",
            "banner": { "message": "Hello *all*", "severity": "info",
                        "expires_at": "2999-01-01T00:00:00Z" },
            "signup": { "mode": "domains", "allowed_domains": ["acme.test"] },
        }),
    )
    .await
    .assert_status(200);
    let res = app.get("/api/v1/instance").send().await;
    assert_eq!(res.json["name"], "Acme");
    assert_eq!(res.json["logo_url"], "/static/acme.svg");
    assert_eq!(res.json["banner"]["message"], "Hello *all*");
    assert_eq!(res.json["signup"]["mode"], "domains");
    assert_eq!(res.json["signup"]["allowed_domains"], json!(["acme.test"]));
    // Nothing administrative leaks.
    for key in ["session_ttl_hours", "version", "updated_by", "effective"] {
        assert!(res.json.get(key).is_none(), "{key} must not be public");
    }

    // An expired banner disappears on its own (no edit needed).
    sqlx::query(
        "UPDATE instance_settings
            SET settings = jsonb_set(settings, '{banner,expires_at}', '\"2001-01-01T00:00:00Z\"'),
                version = version + 1",
    )
    .execute(app.db())
    .await
    .unwrap();
    app.state
        .events
        .deliver_local(Event::new(TOPIC, UPDATED, json!({})));
    let res = app.get("/api/v1/instance").send().await;
    assert!(res.json["banner"].is_null());
    let admin_view = app.get("/api/v1/admin/settings").token(&root).send().await;
    assert_eq!(admin_view.json["effective"]["banner_active"], false);
    assert!(!admin_view.json["banner"].is_null(), "admins still see it");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_cache_is_invalidated_across_pods(pool: PgPool) {
    let pod_a = TestApp::new(pool.clone());
    let pod_b = TestApp::new(pool);
    let root = pod_a.admin("root").await;

    // Pod B caches the current settings.
    let before = pod_b.get("/api/v1/instance").send().await;
    assert_eq!(before.json["name"], "OxiDocket");

    patch_settings(&pod_a, &root, json!({ "instance_name": "Renamed" }))
        .await
        .assert_status(200);
    // The writing pod sees its change at once.
    assert_eq!(
        pod_a.get("/api/v1/instance").send().await.json["name"],
        "Renamed"
    );
    // Pod B serves its cache until the event arrives...
    assert_eq!(
        pod_b.get("/api/v1/instance").send().await.json["name"],
        "OxiDocket"
    );
    // ...other events do not invalidate it...
    pod_b
        .state
        .events
        .deliver_local(Event::new("project:x", "issue.updated", json!({})));
    assert_eq!(
        pod_b.get("/api/v1/instance").send().await.json["name"],
        "OxiDocket"
    );
    // ...and the settings event (as relayed by NOTIFY) does.
    pod_b
        .state
        .events
        .deliver_local(Event::new(TOPIC, UPDATED, json!({ "version": 1 })));
    assert_eq!(
        pod_b.get("/api/v1/instance").send().await.json["name"],
        "Renamed"
    );
    // The admin API always reads the database.
    patch_settings(&pod_a, &root, json!({ "instance_name": "Again" }))
        .await
        .assert_status(200);
    let res = pod_b
        .get("/api/v1/admin/settings")
        .token(&root)
        .send()
        .await;
    assert_eq!(res.json["instance_name"], "Again");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn edits_after_a_rollback_keep_settings_from_a_newer_release(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // A newer release stored a setting this one does not know, and a value
    // this one cannot read.
    sqlx::query(
        "UPDATE instance_settings
            SET settings = '{\"future_setting\": {\"on\": true}, \"default_theme\": \"neon\"}'",
    )
    .execute(app.db())
    .await
    .unwrap();
    let res = app.get("/api/v1/admin/settings").token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json["default_theme"], "dark", "unreadable falls back");

    patch_settings(&app, &root, json!({ "instance_name": "Rolled back" }))
        .await
        .assert_status(200);
    let stored: Value = sqlx::query_scalar("SELECT settings FROM instance_settings")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(stored["instance_name"], "Rolled back");
    assert_eq!(stored["future_setting"], json!({ "on": true }));
    assert_eq!(stored["default_theme"], "neon", "untouched keys are kept");
    // Nested typos are rejected rather than silently ignored.
    let res = patch_settings(&app, &root, json!({ "maintenance": { "enable": true } })).await;
    res.assert_status(422);
    assert_eq!(error_fields(&res), ["maintenance.enable"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_changes_reach_other_pods_through_postgres(pool: PgPool) {
    let pod_a = TestApp::new(pool.clone());
    let pod_b = TestApp::new(pool.clone());
    let listener = pod_b.state.events.spawn_listener(pool.clone());
    let root = pod_a.admin("root").await;
    pod_b
        .get("/api/v1/instance")
        .send()
        .await
        .assert_status(200);

    let res = patch_settings(&pod_a, &root, json!({ "instance_name": "Via NOTIFY" })).await;
    res.assert_status(200);
    let version = res.json["version"].as_i64().unwrap();
    let mut name = Value::Null;
    for _ in 0..50 {
        name = pod_b.get("/api/v1/instance").send().await.json["name"].clone();
        if name == "Via NOTIFY" {
            break;
        }
        // The listener may not have been LISTENing yet when the change
        // was committed; publish the same event again as a real pod would
        // on its next change.
        pod_a
            .state
            .events
            .publish(&pool, &oxidocket::admin::settings::updated_event(version))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    listener.abort();
    assert_eq!(name, "Via NOTIFY");
}

// ---------------------------------------------------------------------------
// Settings integrations: signup, session TTL, default theme
// ---------------------------------------------------------------------------

async fn signup(app: &TestApp, username: &str, email: Option<&str>) -> TestResponse {
    app.post("/api/v1/auth/signup")
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": username, "password": "a long enough password", "email": email }))
        .send()
        .await
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn signup_policy_overrides_the_environment(pool: PgPool) {
    let app = app_with(pool, |c| c.allow_signup = true);
    let root = app.admin("root").await;

    // Environment says yes.
    let res = app.get("/api/v1/auth/signup").send().await;
    assert_eq!(res.json["enabled"], true);
    assert_eq!(res.json["source"], "environment");
    signup(&app, "early", None).await.assert_status(201);

    // Settings say off: the environment is overridden.
    patch_settings(&app, &root, json!({ "signup": { "mode": "off" } }))
        .await
        .assert_status(200);
    assert_eq!(
        app.get("/api/v1/auth/signup").send().await.json["enabled"],
        false
    );
    signup(&app, "blocked", None).await.assert_status(403);

    // Domain allow-list: exact domain match, email required.
    patch_settings(
        &app,
        &root,
        json!({ "signup": { "mode": "domains", "allowed_domains": ["acme.test"] } }),
    )
    .await
    .assert_status(200);
    let res = app.get("/api/v1/auth/signup").send().await;
    assert_eq!(res.json["enabled"], true);
    assert_eq!(res.json["mode"], "domains");
    for email in [
        None,
        Some("x@evil.test"),
        Some("x@acme.test.evil.test"),
        Some("x@sub.acme.test"),
    ] {
        let res = signup(&app, "outsider", email).await;
        res.assert_status(422);
        assert_eq!(error_fields(&res), ["email"], "{email:?}");
    }
    signup(&app, "insider", Some("Insider@ACME.test"))
        .await
        .assert_status(201);

    // Back to the environment's policy.
    patch_settings(&app, &root, json!({ "signup": null }))
        .await
        .assert_status(200);
    signup(&app, "later", None).await.assert_status(201);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn signup_can_be_opened_when_the_environment_disallows_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    signup(&app, "nope", None).await.assert_status(403);
    patch_settings(&app, &root, json!({ "signup": { "mode": "open" } }))
        .await
        .assert_status(200);
    signup(&app, "welcome", None).await.assert_status(201);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn session_ttl_and_default_theme_apply_live(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    app.user("alice").await;

    patch_settings(
        &app,
        &root,
        json!({ "session_ttl_hours": 2, "default_theme": "light" }),
    )
    .await
    .assert_status(200);
    login(&app, "alice").await.assert_status(200);
    let secs: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM s.expires_at - s.created_at)::float8
           FROM sessions s JOIN users u ON u.id = s.user_id WHERE u.username_bidx = $1",
    )
    .bind(oxidocket::users::name::username_index(&app.state.config.secret_key, "alice").as_slice())
    .fetch_one(app.db())
    .await
    .unwrap();
    assert!((7190.0..=7210.0).contains(&secs), "ttl was {secs}s");

    let alice = app.user("alice2").await;
    let prefs = app.get("/api/v1/me/preferences").token(&alice).send().await;
    assert_eq!(prefs.json["theme"], "light");
    // An explicit choice wins over the instance default.
    app.put("/api/v1/me/preferences")
        .token(&alice)
        .json(json!({ "theme": "dark" }))
        .send()
        .await
        .assert_status(200);
    let me = app.get("/api/v1/me").token(&alice).send().await;
    assert_eq!(me.json["preferences"]["theme"], "dark");
}

// ---------------------------------------------------------------------------
// Maintenance mode
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn maintenance_mode_blocks_non_admin_writes_only(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let alice = app.user("alice").await;

    patch_settings(
        &app,
        &root,
        json!({ "maintenance": { "enabled": true, "message": "Upgrading the database" } }),
    )
    .await
    .assert_status(200);

    // Non-admin writes: 503 with a problem body and Retry-After.
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "display_name": "Al" }))
        .send()
        .await;
    res.assert_status(503);
    assert_eq!(res.header("content-type"), Some("application/problem+json"));
    assert_eq!(res.header("retry-after"), Some("300"));
    assert_eq!(res.json["type"], "maintenance");
    assert_eq!(
        res.json["detail"],
        "Upgrading the database. Try again in about 5 minutes."
    );
    // Session writes and anonymous writes too; signup as well.
    let cookie = app.session(&alice).await;
    app.post("/api/v1/me/tokens")
        .session(&cookie)
        .json(json!({ "name": "x" }))
        .send()
        .await
        .assert_status(503);
    app.post("/api/v1/users")
        .json(json!({}))
        .send()
        .await
        .assert_status(503);
    signup(&app, "newbie", None).await.assert_status(503);

    // Reads keep working, for everyone.
    app.get("/api/v1/me")
        .token(&alice)
        .send()
        .await
        .assert_status(200);
    app.get("/healthz").send().await.assert_status(200);
    let info = app.get("/api/v1/instance").send().await;
    assert_eq!(info.json["maintenance"]["enabled"], true);
    assert_eq!(
        info.json["maintenance"]["message"],
        "Upgrading the database"
    );

    // Signing in and out still works, so an admin can always get in.
    let res = login(&app, "root").await;
    res.assert_status(200);
    // Administrators keep writing.
    app.patch(&format!("/api/v1/users/{}", alice.id))
        .token(&root)
        .json(json!({ "display_name": "Alice A." }))
        .send()
        .await
        .assert_status(200);

    // Retry-After follows the expected end time.
    let end = chrono::Utc::now() + chrono::Duration::minutes(20);
    patch_settings(
        &app,
        &root,
        json!({ "maintenance": { "enabled": true, "expected_end_at": end } }),
    )
    .await
    .assert_status(200);
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({}))
        .send()
        .await;
    res.assert_status(503);
    let secs: i64 = res.header("retry-after").unwrap().parse().unwrap();
    assert!((1190..=1200).contains(&secs), "{secs}");
    assert!(res.json["detail"].as_str().unwrap().contains("maintenance"));

    // Another pod honours it once it hears about it.
    let pod_b = TestApp::new(pool);
    pod_b
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({}))
        .send()
        .await
        .assert_status(503);

    patch_settings(&app, &root, json!({ "maintenance": { "enabled": false } }))
        .await
        .assert_status(200);
    app.patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "display_name": "Al" }))
        .send()
        .await
        .assert_status(200);
    // Pod B still has maintenance cached until the event arrives.
    pod_b
        .state
        .events
        .deliver_local(Event::new(TOPIC, UPDATED, json!({})));
    pod_b
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({}))
        .send()
        .await
        .assert_status(200);
}

// ---------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_sentences_name_targets_and_keep_ids_of_deleted_ones(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let jane = app.user("jane.doe").await;
    for active in [false, true] {
        app.patch(&format!("/api/v1/users/{}", jane.id))
            .token(&root)
            .json(json!({ "is_active": active }))
            .send()
            .await
            .assert_status(200);
    }
    let project = app
        .post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "WR", "name": "Website Relaunch" }))
        .send()
        .await;
    project.assert_status(201);
    let project_id: Uuid = project.json["id"].as_str().unwrap().parse().unwrap();
    // A board that has since been deleted: only its id is left.
    let gone = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO audit_log (actor_id, action, target_type, target_id, project_id, data)
         VALUES ($1, 'board.delete', 'board', $2, $3, '{}')",
    )
    .bind(root.id)
    .bind(gone.to_string())
    .bind(project_id)
    .execute(&pool)
    .await
    .unwrap();

    let res = app.get("/api/v1/admin/audit").token(&root).send().await;
    res.assert_status(200);
    let items = res.json["items"].as_array().unwrap();
    let by =
        |action: &str| -> Vec<&Value> { items.iter().filter(|e| e["action"] == action).collect() };

    let updates = by("user.update");
    assert_eq!(updates[0]["summary"], "root reactivated jane.doe");
    assert_eq!(updates[1]["summary"], "root deactivated jane.doe");
    assert_eq!(updates[0]["target_name"], "jane.doe");

    let created = by("project.create");
    assert_eq!(
        created[0]["summary"],
        "root created the project “Website Relaunch (WR)”"
    );
    assert_eq!(created[0]["target_name"], "Website Relaunch (WR)");
    assert_eq!(created[0]["project_key"], "WR");

    let deleted = by("board.delete");
    assert_eq!(deleted[0]["summary"], "root deleted a board");
    assert!(deleted[0]["target_name"].is_null());
    assert_eq!(deleted[0]["target_id"], gone.to_string());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_history_keeps_the_name_at_the_time(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    app.post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "NM", "name": "Names" }))
        .send()
        .await
        .assert_status(201);
    let created = |path: &str, body: Value| {
        let req = app.post(path).token(&root).json(body);
        async move {
            let res = req.send().await;
            res.assert_status(201);
            res.json["id"].as_str().unwrap().to_owned()
        }
    };
    let qa = created(
        "/api/v1/projects/NM/statuses",
        json!({ "name": "QA", "category": "in_progress", "color": "#123456" }),
    )
    .await;
    app.patch(&format!("/api/v1/projects/NM/statuses/{qa}"))
        .token(&root)
        .json(json!({ "name": "Testing" }))
        .send()
        .await
        .assert_status(200);
    let doomed = created(
        "/api/v1/projects/NM/statuses",
        json!({ "name": "Doomed", "category": "todo", "color": "#123456" }),
    )
    .await;
    app.delete(&format!("/api/v1/projects/NM/statuses/{doomed}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    let spike = created(
        "/api/v1/projects/NM/issue-types",
        json!({ "name": "Spike", "icon": "bolt", "color": "#123456" }),
    )
    .await;
    app.delete(&format!("/api/v1/projects/NM/issue-types/{spike}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);

    let res = app.get("/api/v1/admin/audit").token(&root).send().await;
    res.assert_status(200);
    let items = res.json["items"].as_array().unwrap();
    let one = |action: &str, id: &str| -> &Value {
        items
            .iter()
            .find(|e| e["action"] == action && e["target_id"] == id)
            .unwrap_or_else(|| panic!("{action} {id} in {items:?}"))
    };
    let added = one("status.created", &qa);
    assert_eq!(added["target_name"], "QA");
    assert_eq!(added["target_current_name"], "Testing");
    assert_eq!(added["summary"], "root added the status “QA” to NM");
    let renamed = one("status.updated", &qa);
    assert_eq!(renamed["target_name"], "Testing");
    assert!(renamed["target_current_name"].is_null());
    let gone = one("status.deleted", &doomed);
    assert_eq!(gone["summary"], "root deleted the status “Doomed” from NM");
    let gone_type = one("issue_type.deleted", &spike);
    assert_eq!(gone_type["target_name"], "Spike");
    assert!(gone_type["target_current_name"].is_null());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_log_browser_filters_resolves_actors_and_paginates(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    login(&app, "alice").await.assert_status(200);
    login(&app, "alice").await.assert_status(200);
    app.post("/api/v1/auth/login")
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": "alice", "password": "wrong password" }))
        .send()
        .await
        .assert_status(401);
    patch_settings(&app, &root, json!({ "instance_name": "Audited" }))
        .await
        .assert_status(200);

    let get = |q: &str| {
        app.get(&format!("/api/v1/admin/audit{q}"))
            .token(&root)
            .send()
    };

    let all = get("").await;
    all.assert_status(200);
    let items = all.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    // Newest first.
    assert_eq!(items[0]["action"], "instance.settings_update");
    assert_eq!(items[0]["actor"]["username"], "root");
    assert_eq!(items[0]["summary"], "root changed the instance name");
    assert_eq!(
        items[0]["data"]["changes"]["instance_name"]["after"],
        "Audited"
    );
    assert_eq!(items[1]["action"], "auth.login_failed");
    assert!(items[1]["actor"].is_null());
    assert_eq!(items[1]["summary"], "Someone failed to sign on as alice");

    // Filters: actor (by id or username), action prefix, target, time range.
    let by_id = get(&format!("?actor={}", alice.id)).await;
    assert_eq!(by_id.json["items"].as_array().unwrap().len(), 2);
    let by_name = get("?actor=ALICE").await;
    assert_eq!(by_name.json["items"], by_id.json["items"]);
    let logins = get("?action=auth.login").await;
    assert_eq!(
        logins.json["items"].as_array().unwrap().len(),
        3,
        "prefix match"
    );
    let exact = get("?action=auth.login_").await;
    assert_eq!(exact.json["items"].as_array().unwrap().len(), 1);
    let target = get(&format!("?target_type=user&target_id={}", alice.id)).await;
    assert_eq!(target.json["items"].as_array().unwrap().len(), 3);
    let instance = get("?target_type=instance").await;
    assert_eq!(instance.json["items"].as_array().unwrap().len(), 1);
    let future = get("?from=2999-01-01T00:00:00Z").await;
    assert_eq!(page_items(&future), [] as [Value; 0]);
    let past = get("?to=2000-01-01T00:00:00Z").await;
    assert_eq!(page_items(&past), [] as [Value; 0]);
    let window = get("?from=2000-01-01T00:00:00Z&to=2999-01-01T00:00:00Z&action=auth.").await;
    assert_eq!(window.json["items"].as_array().unwrap().len(), 3);
    // LIKE wildcards are literal.
    assert_eq!(page_items(&get("?action=%25").await), [] as [Value; 0]);
    let project = get(&format!("?project_id={}", Uuid::now_v7())).await;
    assert_eq!(page_items(&project), [] as [Value; 0]);

    // Keyset pagination: stable and complete.
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let q = cursor
            .as_ref()
            .map_or("?limit=3".to_owned(), |c| format!("?limit=3&cursor={c}"));
        let page = get(&q).await;
        page.assert_status(200);
        for item in page.json["items"].as_array().unwrap() {
            seen.push(item["id"].as_i64().unwrap());
        }
        match page.json["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    // The audit browser does not audit itself, so the log is unchanged.
    assert_eq!(seen.len(), 4);
    assert!(seen.windows(2).all(|w| w[0] > w[1]));

    // Validation.
    for (q, field) in [
        ("?actor=nobody", "actor"),
        ("?from=2020-01-02T00:00:00Z&to=2020-01-01T00:00:00Z", "to"),
        ("?cursor=@@@", "cursor"),
        (&*format!("?action={}", "a".repeat(201)), "action"),
    ] {
        let res = get(q).await;
        res.assert_status(422);
        assert_eq!(error_fields(&res), [field], "{q}");
    }
    // Unparsable values are field errors too (plain words, no serde text).
    for (q, field) in [
        ("?from=yesterday", "from"),
        ("?project_id=nope", "project_id"),
    ] {
        let res = get(q).await;
        res.assert_status(422);
        assert_eq!(error_fields(&res), [field], "{q}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_export_streams_ndjson_and_csv_with_the_same_filters(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // More rows than one export batch, plus a formula-looking value.
    sqlx::query(
        "INSERT INTO audit_log (actor_id, action, target_type, target_id, data)
         SELECT $1, 'bulk.event', 'thing', g::text, jsonb_build_object('n', g)
           FROM generate_series(1, 1203) g",
    )
    .bind(root.id)
    .execute(app.db())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_log (action, target_type, target_id) VALUES ('evil.event', 'x', '=1+1')",
    )
    .execute(app.db())
    .await
    .unwrap();

    let res = app
        .get("/api/v1/admin/audit/export?action=bulk.")
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.header("content-type"), Some("application/x-ndjson"));
    assert!(
        res.header("content-disposition")
            .unwrap()
            .contains(".ndjson")
    );
    let text = res.text();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1203);
    assert_eq!(lines[0]["target_id"], "1203", "newest first");
    assert_eq!(lines[0]["actor_username"], "root");
    assert_eq!(lines[1202]["data"]["n"], 1);
    let mut ids: Vec<i64> = lines.iter().map(|l| l["id"].as_i64().unwrap()).collect();
    ids.dedup();
    assert_eq!(ids.len(), 1203, "no duplicates across batches");

    let csv = app
        .get("/api/v1/admin/audit/export?format=csv&action=evil.")
        .token(&root)
        .send()
        .await;
    csv.assert_status(200);
    assert_eq!(csv.header("content-type"), Some("text/csv; charset=utf-8"));
    let text = csv.text();
    let rows: Vec<&str> = text.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].starts_with("id,at,actor_id"));
    assert!(
        rows[1].contains("\"'=1+1\""),
        "formula neutralised: {}",
        rows[1]
    );

    // Same validation as the browser; bad formats are rejected.
    app.get("/api/v1/admin/audit/export?actor=nobody")
        .token(&root)
        .send()
        .await
        .assert_status(422);
    app.get("/api/v1/admin/audit/export?format=xml")
        .token(&root)
        .send()
        .await
        .assert_status(422);

    // Each export is itself audited, with its filter.
    let exports = audit_rows(&app, "audit.export").await;
    assert_eq!(exports.len(), 2);
    assert_eq!(exports[0]["format"], "ndjson");
    assert_eq!(
        exports[0]["in_personal_spaces"]["filter"]["action"],
        "bulk."
    );
    assert_eq!(exports[1]["format"], "csv");
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

async fn job_with(app: &TestApp, kind: &str, by: Option<Uuid>, sql_set: &str) -> Uuid {
    let id = jobs::enqueue(app.db(), kind, json!({}), by)
        .await
        .expect("enqueue");
    if !sql_set.is_empty() {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE jobs SET {sql_set} WHERE id = $1"
        )))
        .bind(id)
        .execute(app.db())
        .await
        .expect("update job");
    }
    id
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn export_jobs_say_what_they_export(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let wr = app
        .post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "WR", "name": "Website" }))
        .send()
        .await;
    wr.assert_status(201);
    let wr_id = wr.json["id"].as_str().unwrap().to_owned();
    let whole = jobs::enqueue(
        app.db(),
        "portability.export",
        json!({ "scope": "instance", "include_emails": false, "include_password_hashes": false }),
        None,
    )
    .await
    .unwrap();
    let one = jobs::enqueue(app.db(), "portability.export", json!({ "scope": "project", "project_ids": [wr_id], "include_emails": false, "include_password_hashes": false }), None)
        .await
        .unwrap();
    let label = |id: Uuid| {
        let req = app.get(&format!("/api/v1/admin/jobs/{id}")).token(&root);
        async move { req.send().await.json["label"].as_str().unwrap().to_owned() }
    };
    assert_eq!(label(whole).await, "Instance export");
    assert_eq!(label(one).await, "Project export (WR)");
    let list = app.get("/api/v1/admin/jobs").token(&root).send().await;
    assert!(
        list.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["label"] == "Project export (WR)"),
        "{}",
        list.json
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn housekeeping_jobs_are_not_cancellable(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let cleanup = job_with(
        &app,
        "portability.cleanup",
        None,
        "run_at = now() + interval '24 hours'",
    )
    .await;
    let export = job_with(&app, "export.project", None, "").await;
    let get = |id: Uuid| {
        app.get(&format!("/api/v1/admin/jobs/{id}"))
            .token(&root)
            .send()
    };

    let c = get(cleanup).await;
    c.assert_status(200);
    assert_eq!(c.json["cancellable"], false);
    assert!(
        c.json["hint"].as_str().unwrap().contains("deletes expired"),
        "{}",
        c.json["hint"]
    );
    assert!(
        !c.json["hint"]
            .as_str()
            .unwrap()
            .contains(|ch: char| ch.is_ascii_digit()),
        "no raw timestamp: {}",
        c.json["hint"]
    );
    assert_eq!(get(export).await.json["cancellable"], true);

    let res = app
        .post(&format!("/api/v1/admin/jobs/{cleanup}/cancel"))
        .token(&root)
        .send()
        .await;
    res.assert_status(409);
    assert!(
        res.json["detail"]
            .as_str()
            .unwrap()
            .contains("housekeeping")
    );
    assert_eq!(get(cleanup).await.json["status"], "queued");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn jobs_console_lists_filters_retries_and_cancels(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let queued = job_with(&app, "export.project", Some(alice.id), "").await;
    let failed = job_with(
        &app,
        "export.project",
        None,
        "status = 'failed', attempts = 3, last_error = 'disk full', finished_at = now()",
    )
    .await;
    let running = job_with(
        &app,
        "ldap.sync",
        None,
        "status = 'running', attempts = 1, locked_by = 'pod-1#0', locked_until = now() + interval '5 minutes'",
    )
    .await;
    let done = job_with(
        &app,
        "ldap.sync",
        None,
        "status = 'succeeded', finished_at = now()",
    )
    .await;

    let list = |q: &str| {
        app.get(&format!("/api/v1/admin/jobs{q}"))
            .token(&root)
            .send()
    };
    let all = list("").await;
    all.assert_status(200);
    assert_eq!(all.json["total"], 4);
    let items = all.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(items[0]["id"], done.to_string(), "newest first");
    let q = items
        .iter()
        .find(|j| j["id"] == queued.to_string())
        .unwrap();
    assert_eq!(q["creator"]["username"], "alice");
    assert_eq!(q["handler_registered"], false);
    assert!(q["hint"].as_str().unwrap().contains("No handler"));
    let f = items
        .iter()
        .find(|j| j["id"] == failed.to_string())
        .unwrap();
    assert!(f["hint"].as_str().unwrap().contains("disk full"));
    let r = items
        .iter()
        .find(|j| j["id"] == running.to_string())
        .unwrap();
    assert_eq!(r["locked_by"], "pod-1#0");

    let failed_only = list("?status=failed").await;
    assert_eq!(failed_only.json["total"], 1);
    assert_eq!(failed_only.json["items"][0]["id"], failed.to_string());
    let ldap = list("?kind=ldap.sync").await;
    assert_eq!(ldap.json["total"], 2);
    let both = list("?kind=ldap.sync&status=running").await;
    assert_eq!(both.json["total"], 1);
    let page = list("?limit=3").await;
    assert_eq!(page.json["items"].as_array().unwrap().len(), 3);
    assert_eq!(page.json["total"], 4);
    let rest = list(&format!(
        "?limit=3&cursor={}",
        page.json["next_cursor"].as_str().unwrap()
    ))
    .await;
    assert_eq!(rest.json["items"].as_array().unwrap().len(), 1);
    assert!(rest.json["next_cursor"].is_null());
    let bad = list("?status=exploded").await;
    bad.assert_status(422);
    assert_eq!(error_fields(&bad), ["status"]);

    // Detail.
    let one = app
        .get(&format!("/api/v1/admin/jobs/{failed}"))
        .token(&root)
        .send()
        .await;
    one.assert_status(200);
    assert_eq!(one.json["last_error"], "disk full");

    // Retry: failed -> queued with fresh attempts.
    let post = |path: String| app.post(&path).token(&root).send();
    let res = post(format!("/api/v1/admin/jobs/{failed}/retry")).await;
    res.assert_status(200);
    assert_eq!(res.json["status"], "queued");
    assert_eq!(res.json["attempts"], 0);
    assert!(res.json["finished_at"].is_null());
    let res = post(format!("/api/v1/admin/jobs/{failed}/retry")).await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("queued"));
    post(format!("/api/v1/admin/jobs/{done}/retry"))
        .await
        .assert_status(409);
    post(format!("/api/v1/admin/jobs/{}/retry", Uuid::now_v7()))
        .await
        .assert_status(404);

    // Cancel: queued only.
    let res = post(format!("/api/v1/admin/jobs/{queued}/cancel")).await;
    res.assert_status(200);
    assert_eq!(res.json["status"], "cancelled");
    let res = post(format!("/api/v1/admin/jobs/{running}/cancel")).await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("running"));
    post(format!("/api/v1/admin/jobs/{}/cancel", Uuid::now_v7()))
        .await
        .assert_status(404);
    // A cancelled job can be retried.
    post(format!("/api/v1/admin/jobs/{queued}/retry"))
        .await
        .assert_status(200);

    let retries = audit_rows(&app, "job.retry").await;
    assert_eq!(retries.len(), 2);
    assert_eq!(retries[0]["previous_status"], "failed");
    assert_eq!(retries[1]["previous_status"], "cancelled");
    assert_eq!(audit_rows(&app, "job.cancel").await.len(), 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn job_stats_summarise_the_queue(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    job_with(
        &app,
        "a.kind",
        None,
        "run_at = now() - interval '20 minutes'",
    )
    .await;
    job_with(
        &app,
        "a.kind",
        None,
        "status = 'failed', finished_at = now()",
    )
    .await;
    job_with(
        &app,
        "b.kind",
        None,
        "status = 'running', locked_until = now() - interval '1 minute'",
    )
    .await;

    let res = app
        .get("/api/v1/admin/jobs/stats")
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    let s = &res.json;
    assert_eq!(s["total"], 3);
    assert_eq!(
        s["by_status"],
        json!({ "queued": 1, "running": 1, "succeeded": 0, "failed": 1, "cancelled": 0 })
    );
    assert_eq!(s["by_kind"][0]["kind"], "a.kind");
    assert_eq!(s["by_kind"][0]["total"], 2);
    assert_eq!(s["by_kind"][0]["by_status"]["failed"], 1);
    assert_eq!(s["by_kind"][1]["handler_registered"], false);
    assert!(s["oldest_queued_age_seconds"].as_f64().unwrap() >= 1190.0);
    assert_eq!(s["expired_leases"], 1);
    assert_eq!(s["failed_last_24h"], 1);
}

// ---------------------------------------------------------------------------
// System overview and doctor
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn system_overview_reports_inventory_and_detects_optional_tables(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(alice.id)
        .execute(app.db())
        .await
        .unwrap();

    let get = || app.get("/api/v1/admin/system").token(&root).send();
    let res = get().await;
    res.assert_status(200);
    let s = &res.json;
    assert_eq!(s["version"], env!("CARGO_PKG_VERSION"));
    assert!(s["uptime_seconds"].as_i64().unwrap() >= 0);
    assert_ne!(s["database"]["server_version"].as_str(), Some(""));
    assert!(s["database"]["size_bytes"].as_i64().unwrap() > 0);
    let applied = s["migrations"]["applied"].as_array().unwrap();
    assert!(
        applied
            .iter()
            .any(|m| m["version"] == 800 && m["known"] == true)
    );
    assert_eq!(s["migrations"]["pending"], json!([]));
    assert_eq!(
        s["counts"]["users"],
        json!({ "total": 2, "active": 1, "inactive": 1, "admins": 1 })
    );
    assert_eq!(s["counts"]["projects"], 0);
    assert_eq!(s["counts"]["issues"], 0, "work tracking is installed");
    assert_eq!(
        s["subsystems"]["sso_providers"],
        json!({ "total": 0, "enabled": 0 }),
        "SSO is installed"
    );
    assert_eq!(s["subsystems"]["redis_configured"], false);
    assert_eq!(s["jobs"]["total"], 0);
    // No secrets, ever.
    let text = res.text();
    assert!(!text.contains("postgres://"));

    // Optional tables are detected: absent -> null, present -> counted.
    for sql in [
        "ALTER TABLE issues RENAME TO issues_elsewhere",
        "ALTER TABLE auth_providers RENAME TO auth_providers_elsewhere",
        "CREATE TABLE auth_providers (id int, enabled boolean)",
        "INSERT INTO auth_providers VALUES (1, true), (2, false)",
    ] {
        sqlx::query(sql).execute(app.db()).await.unwrap();
    }
    let res = get().await;
    assert!(res.json["counts"]["issues"].is_null(), "no issues table");
    assert_eq!(
        res.json["subsystems"]["sso_providers"],
        json!({ "total": 2, "enabled": 1 })
    );
}

fn check<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no check {id}"))
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn doctor_flags_configuration_problems_with_hints(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.bootstrap_admin_password = Some(PASSWORD.into());
    });
    // `admin` is the bootstrap account, still on the bootstrap password.
    let admin = app.admin("admin").await;
    let get = |xff: bool| {
        let r = app.get("/api/v1/admin/system/health-checks").token(&admin);
        if xff {
            r.header("x-forwarded-for", "203.0.113.9")
        } else {
            r
        }
    };

    let res = get(false).send().await;
    res.assert_status(200);
    let r = &res.json;
    assert_eq!(r["status"], "fail");
    let statuses: Vec<&str> = r["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].as_str().unwrap())
        .collect();
    let mut sorted = statuses.clone();
    sorted.sort_by_key(|s| match *s {
        "fail" => 0,
        "warn" => 1,
        _ => 2,
    });
    assert_eq!(statuses, sorted, "worst first");
    for c in r["checks"].as_array().unwrap() {
        assert_ne!(c["hint"].as_str(), Some(""));
        assert_ne!(c["title"].as_str(), Some(""));
    }
    let b = check(r, "bootstrap_password");
    assert_eq!(b["status"], "fail");
    assert_eq!(b["title"], "Admin still uses the bootstrap password");
    assert_eq!(
        b["action"],
        json!({ "label": "Change password", "href": "/settings/security" })
    );
    let a = check(r, "admins");
    assert_eq!(a["status"], "warn");
    assert_eq!(a["title"], "Only one administrator");
    assert_eq!(
        a["action"],
        json!({ "label": "Promote someone", "href": "/admin/users" })
    );
    let u = check(r, "public_url_https");
    assert_eq!(u["title"], "Public URL is plain HTTP (local only)");
    assert!(
        u["snippet"]
            .as_str()
            .unwrap()
            .starts_with("OXIDOCKET_PUBLIC_URL=")
    );
    assert_eq!(u["docs"], "operations.md#configuration-reference");
    assert_eq!(check(r, "public_url_https")["status"], "warn");
    assert_eq!(check(r, "trusted_proxy_hops")["status"], "ok");
    assert_eq!(check(r, "migrations")["status"], "ok");
    assert_eq!(check(r, "jobs_stuck")["status"], "ok");
    assert_eq!(
        r["ok"].as_u64().unwrap() + r["warn"].as_u64().unwrap() + r["fail"].as_u64().unwrap(),
        r["checks"].as_array().unwrap().len() as u64
    );
    // The hint never echoes the password.
    assert!(!res.text().contains(PASSWORD));

    // Behind a proxy with TRUSTED_PROXY_HOPS=0.
    let res = get(true).send().await;
    assert_eq!(check(&res.json, "trusted_proxy_hops")["status"], "warn");

    // A changed password, a second admin, a migration from a newer release,
    // stuck jobs and maintenance mode.
    app.post(&format!("/api/v1/users/{}/reset-password", admin.id))
        .token(&admin)
        .json(json!({ "new_password": "a brand new password" }))
        .send()
        .await
        .assert_status(200);
    let admin = app.admin("second").await;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (99999999, 'from a newer release', true, '\\x00', 0)",
    )
    .execute(app.db())
    .await
    .unwrap();
    job_with(
        &app,
        "orphan.kind",
        None,
        "run_at = now() - interval '2 hours'",
    )
    .await;
    patch_settings(
        &app,
        &admin,
        json!({ "maintenance": { "enabled": true }, "signup": { "mode": "open" } }),
    )
    .await
    .assert_status(200);

    let res = app
        .get("/api/v1/admin/system/health-checks")
        .token(&admin)
        .send()
        .await;
    let r = &res.json;
    assert_eq!(check(r, "bootstrap_password")["status"], "warn");
    assert_eq!(check(r, "admins")["status"], "ok");
    let m = check(r, "migrations");
    assert_eq!(m["status"], "warn");
    assert!(m["hint"].as_str().unwrap().contains("99999999"));
    assert_eq!(check(r, "jobs_stuck")["status"], "fail", "waited 2 hours");
    let j = check(r, "jobs_unhandled");
    assert_eq!(j["status"], "fail");
    assert!(j["hint"].as_str().unwrap().contains("orphan.kind"));
    assert_eq!(j["title"], "Some queued jobs can't run on this version");
    assert_eq!(
        j["action"]["href"],
        "/admin/jobs?status=queued&kind=orphan.kind"
    );
    let m = check(r, "maintenance_mode");
    assert_eq!(m["status"], "warn");
    assert_eq!(m["title"], "Maintenance mode is on");
    assert_eq!(m["action"]["href"], "/admin/settings");
    let s = check(r, "signup_policy");
    assert_eq!(s["status"], "warn");
    assert_eq!(s["title"], "Anyone can sign up");
    assert_eq!(s["action"]["href"], "/admin/settings#signup");
    assert_eq!(check(r, "admins")["title"], "2 administrators");
    assert!(check(r, "admins")["action"].is_null());

    // The system overview marks the unknown migration.
    let sys = app.get("/api/v1/admin/system").token(&admin).send().await;
    let applied = sys.json["migrations"]["applied"].as_array().unwrap();
    assert!(
        applied
            .iter()
            .any(|m| m["version"] == 99_999_999 && m["known"] == false)
    );
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_list_and_revoke_sessions_across_users(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let alice_1 = app.session(&alice).await;
    let alice_2 = app.session(&alice).await;
    let bob_1 = app.session(&bob).await;
    let root_cookie = app.session(&root).await;
    // An expired session is not listed.
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ('\\x01', $1, now() - interval '1 minute')",
    )
    .bind(bob.id)
    .execute(app.db())
    .await
    .unwrap();

    let res = app
        .get("/api/v1/admin/sessions")
        .session(&root_cookie)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["total"], 4);
    let items = res.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(items[0]["user"]["username"], "root", "newest first");
    assert_eq!(items[0]["current"], true);
    assert!(items[1..].iter().all(|s| s["current"] == false));
    assert!(items.iter().all(|s| s.get("token_hash").is_none()));

    let mine = app
        .get(&format!("/api/v1/admin/sessions?user_id={}", alice.id))
        .token(&root)
        .send()
        .await;
    assert_eq!(mine.json["total"], 2);
    assert!(
        mine.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["user"]["id"] == alice.id.to_string())
    );
    let page = app
        .get("/api/v1/admin/sessions?limit=3")
        .token(&root)
        .send()
        .await;
    assert_eq!(page.json["items"].as_array().unwrap().len(), 3);
    let next = page.json["next_cursor"].as_str().unwrap();
    let rest = app
        .get(&format!("/api/v1/admin/sessions?limit=3&cursor={next}"))
        .token(&root)
        .send()
        .await;
    assert_eq!(rest.json["items"].as_array().unwrap().len(), 1);

    // Revoke one of Bob's sessions.
    let bob_session = items
        .iter()
        .find(|s| s["user"]["username"] == "bob")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    app.delete(&format!("/api/v1/admin/sessions/{bob_session}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .session(&bob_1)
        .send()
        .await
        .assert_status(401);
    app.delete(&format!("/api/v1/admin/sessions/{bob_session}"))
        .token(&root)
        .send()
        .await
        .assert_status(404);

    // Sign Alice out everywhere, keeping her tokens...
    let res = app
        .delete(&format!("/api/v1/admin/users/{}/sessions", alice.id))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!({ "sessions_revoked": 2, "tokens_revoked": 0 })
    );
    for c in [&alice_1, &alice_2] {
        app.get("/api/v1/me")
            .session(c)
            .send()
            .await
            .assert_status(401);
    }
    app.get("/api/v1/me")
        .token(&alice)
        .send()
        .await
        .assert_status(200);
    // ...then with her tokens too.
    let res = app
        .delete(&format!(
            "/api/v1/admin/users/{}/sessions?revoke_tokens=true",
            alice.id
        ))
        .token(&root)
        .send()
        .await;
    assert_eq!(
        res.json,
        json!({ "sessions_revoked": 0, "tokens_revoked": 1 })
    );
    app.get("/api/v1/me")
        .token(&alice)
        .send()
        .await
        .assert_status(401);
    app.delete(&format!("/api/v1/admin/users/{}/sessions", Uuid::now_v7()))
        .token(&root)
        .send()
        .await
        .assert_status(404);

    assert_eq!(audit_rows(&app, "session.revoke").await.len(), 1);
    let everywhere = audit_rows(&app, "user.sessions_revoke").await;
    assert_eq!(everywhere.len(), 2);
    assert_eq!(everywhere[0]["sessions_revoked"], 2);
}

// ---------------------------------------------------------------------------
// Round 2: concurrency, project defaults, scopes, resilience, facets, SSE
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_settings_edits_cannot_silently_overwrite_each_other(pool: PgPool) {
    let app = TestApp::new(pool);
    let one = app.admin("one").await;
    let two = app.admin("two").await;
    patch_settings(
        &app,
        &one,
        json!({ "banner": { "message": "Deploy at 5pm", "severity": "info" } }),
    )
    .await
    .assert_status(200);
    let base = app.get("/api/v1/admin/settings").token(&one).send().await;
    let version = base.json["version"].as_i64().unwrap();
    assert_eq!(base.header("etag"), Some(format!("\"{version}\"").as_str()));
    let banner = base.json["banner"].clone();

    // One fixes the message, starting from `version`.
    let mut fixed = banner.clone();
    fixed["message"] = json!("Deploy at 6pm");
    let res = app
        .patch("/api/v1/admin/settings")
        .token(&one)
        .header("if-match", &format!("\"{version}\""))
        .json(json!({ "banner": fixed }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.header("etag"),
        Some(format!("\"{}\"", version + 1).as_str())
    );

    // Two edits a stale form: both precondition styles are refused, with the
    // current document so the console can show what changed.
    let mut stale = banner.clone();
    stale["severity"] = json!("critical");
    let by_body = patch_settings(
        &app,
        &two,
        json!({ "banner": stale, "expected_version": version }),
    )
    .await;
    by_body.assert_status(409);
    assert_eq!(
        by_body.header("content-type"),
        Some("application/problem+json")
    );
    assert_eq!(by_body.json["type"], "version_conflict");
    assert_eq!(
        by_body.json["current"]["banner"]["message"],
        "Deploy at 6pm"
    );
    assert_eq!(by_body.json["current"]["version"], version + 1);
    assert_eq!(
        by_body.header("etag"),
        Some(format!("\"{}\"", version + 1).as_str())
    );
    let by_header = app
        .patch("/api/v1/admin/settings")
        .token(&two)
        .header("if-match", &format!("W/\"{version}\""))
        .json(json!({ "banner": stale }))
        .send()
        .await;
    by_header.assert_status(409);
    assert_eq!(audit_rows(&app, "instance.settings_update").await.len(), 2);

    // Malformed preconditions.
    app.patch("/api/v1/admin/settings")
        .token(&two)
        .header("if-match", "yesterday")
        .json(json!({}))
        .send()
        .await
        .assert_status(400);
    let bad = patch_settings(&app, &two, json!({ "expected_version": "3" })).await;
    bad.assert_status(422);
    assert_eq!(error_fields(&bad), ["expected_version"]);

    // With the current version (or `*`), Two's edit applies on top of One's.
    let mut merged = by_body.json["current"]["banner"].clone();
    merged["severity"] = json!("critical");
    let res = app
        .patch("/api/v1/admin/settings")
        .token(&two)
        .header("if-match", &format!("\"{}\"", version + 1))
        .json(json!({ "banner": merged }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["banner"]["message"], "Deploy at 6pm");
    assert_eq!(res.json["banner"]["severity"], "critical");
    app.patch("/api/v1/admin/settings")
        .token(&two)
        .header("if-match", "*")
        .json(json!({ "instance_name": "Any version" }))
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn new_projects_use_the_instance_default_visibility(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let create = |key: &str, visibility: Option<&str>| {
        let mut body = json!({ "key": key, "name": key });
        if let Some(v) = visibility {
            body["visibility"] = json!(v);
        }
        app.post("/api/v1/projects").token(&alice).json(body).send()
    };
    let res = create("ONE", None).await;
    res.assert_status(201);
    assert_eq!(res.json["visibility"], "private");
    let info = app.get("/api/v1/instance").send().await;
    assert_eq!(info.json["default_project_visibility"], "private");

    patch_settings(
        &app,
        &root,
        json!({ "default_project_visibility": "internal" }),
    )
    .await
    .assert_status(200);
    let info = app.get("/api/v1/instance").send().await;
    assert_eq!(info.json["default_project_visibility"], "internal");
    let res = create("TWO", None).await;
    res.assert_status(201);
    assert_eq!(res.json["visibility"], "internal");
    let res = create("THREE", Some("private")).await;
    res.assert_status(201);
    assert_eq!(res.json["visibility"], "private", "an explicit choice wins");
    create("FOUR", Some("public")).await.assert_status(422);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn maintenance_exempts_only_admin_scoped_credentials(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let write_only = scoped_admin(&app, "wo", &["write"]).await;
    let full = scoped_admin(&app, "full", &["write", "admin"]).await;
    patch_settings(&app, &root, json!({ "maintenance": { "enabled": true } }))
        .await
        .assert_status(200);
    let res = app
        .patch("/api/v1/me")
        .token(&write_only)
        .json(json!({ "display_name": "Edited" }))
        .send()
        .await;
    res.assert_status(503);
    assert_eq!(res.json["type"], "maintenance");
    app.patch("/api/v1/me")
        .token(&full)
        .json(json!({ "display_name": "Edited" }))
        .send()
        .await
        .assert_status(200);
    // An administrator's browser session is full access.
    let cookie = app.session(&write_only).await;
    app.patch("/api/v1/me")
        .session(&cookie)
        .json(json!({ "display_name": "Edited" }))
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_are_served_stale_when_the_database_cannot_be_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    patch_settings(
        &app,
        &root,
        json!({ "instance_name": "Cached", "maintenance": { "enabled": true } }),
    )
    .await
    .assert_status(200);
    sqlx::query("ALTER TABLE instance_settings RENAME TO instance_settings_away")
        .execute(app.db())
        .await
        .unwrap();
    // Invalidate, so the next read must go to the (failing) database.
    app.state
        .events
        .deliver_local(Event::new(TOPIC, UPDATED, json!({})));
    let res = app.get("/api/v1/instance").send().await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "Cached");
    // Maintenance stays in force rather than failing open.
    app.patch("/api/v1/me")
        .token(&alice)
        .json(json!({}))
        .send()
        .await
        .assert_status(503);
    sqlx::query("ALTER TABLE instance_settings_away RENAME TO instance_settings")
        .execute(app.db())
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unreadable_stored_settings_are_reported_by_the_doctor(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    sqlx::query(
        "UPDATE instance_settings SET settings =
           '{\"default_theme\": \"neon\", \"session_ttl_hours\": -5, \"instance_name\": \"Fine\"}'",
    )
    .execute(app.db())
    .await
    .unwrap();
    let info = app.get("/api/v1/instance").send().await;
    assert_eq!(info.json["name"], "Fine");
    assert_eq!(
        info.json["default_theme"], "dark",
        "falls back to the default"
    );
    let res = app
        .get("/api/v1/admin/system/health-checks")
        .token(&root)
        .send()
        .await;
    let c = check(&res.json, "settings_readable");
    assert_eq!(c["status"], "warn");
    let hint = c["hint"].as_str().unwrap();
    assert!(
        hint.contains("default_theme") && hint.contains("session_ttl_hours"),
        "{hint}"
    );
    // Saving them again clears the warning.
    patch_settings(
        &app,
        &root,
        json!({ "default_theme": "dark", "session_ttl_hours": null }),
    )
    .await
    .assert_status(200);
    let res = app
        .get("/api/v1/admin/system/health-checks")
        .token(&root)
        .send()
        .await;
    assert_eq!(check(&res.json, "settings_readable")["status"], "ok");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn signup_domains_support_idna_and_subdomain_rules(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bad = patch_settings(
        &app,
        &root,
        json!({ "signup": { "mode": "domains", "allowed_domains": ["10.0.0.1", "acme.123"] } }),
    )
    .await;
    bad.assert_status(422);
    assert_eq!(error_fields(&bad), ["signup.allowed_domains"]);
    let res = patch_settings(
        &app,
        &root,
        json!({ "signup": { "mode": "domains", "allowed_domains": ["Bücher.Example", "*.Corp.Test"] } }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(
        res.json["signup"]["allowed_domains"],
        json!(["*.corp.test", "xn--bcher-kva.example"])
    );
    signup(&app, "reader", Some("r@bücher.example"))
        .await
        .assert_status(201);
    signup(&app, "dev", Some("d@eu.corp.test"))
        .await
        .assert_status(201);
    signup(&app, "apex", Some("a@corp.test"))
        .await
        .assert_status(422);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_facets_and_summaries_name_the_target(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bob").await;
    login(&app, "bob").await.assert_status(200);
    login(&app, "bob").await.assert_status(200);
    app.delete(&format!("/api/v1/admin/users/{}/sessions", bob.id))
        .token(&root)
        .send()
        .await
        .assert_status(200);

    let res = app
        .get("/api/v1/admin/audit/facets")
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json["actions"][0],
        json!({ "value": "auth.login", "count": 2 })
    );
    assert!(
        res.json["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["value"] == "user.sessions_revoke")
    );
    assert_eq!(
        res.json["target_types"],
        json!([{ "value": "user", "count": 3 }])
    );
    app.get("/api/v1/admin/audit/facets")
        .token(&bob)
        .send()
        .await
        .assert_status(403);

    let log = app
        .get("/api/v1/admin/audit?action=user.")
        .token(&root)
        .send()
        .await;
    assert_eq!(
        log.json["items"][0]["summary"],
        "root signed bob out everywhere"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn instance_changes_can_be_followed_over_sse(pool: PgPool) {
    let app = TestApp::new(pool);
    work_support::listen(&app).await;
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let (status, mut sse, _) = work_support::open(&app, Some(&alice), "instance").await;
    assert_eq!(status, 200);
    assert_eq!(sse.next().await.0, "ready");
    patch_settings(
        &app,
        &root,
        json!({ "banner": { "message": "Hi", "severity": "info" } }),
    )
    .await
    .assert_status(200);
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "settings.updated");
    assert_eq!(ev["topic"], "instance");
    assert_eq!(ev["data"]["version"], 1);
    // Anonymous callers cannot open streams.
    let (status, _, _) = work_support::open(&app, None, "instance").await;
    assert_eq!(status, 401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn writes_document_maintenance_in_openapi(pool: PgPool) {
    let app = TestApp::new(pool);
    let doc = app.get("/api/v1/openapi.json").send().await.json;
    let patch = &doc["paths"]["/api/v1/admin/settings"]["patch"]["responses"]["503"];
    assert!(patch["headers"]["Retry-After"].is_object(), "{patch}");
    assert!(doc["paths"]["/api/v1/projects"]["post"]["responses"]["503"].is_object());
    assert!(doc["paths"]["/api/v1/admin/settings"]["get"]["responses"]["503"].is_null());
    assert!(doc["paths"]["/api/v1/auth/login"]["post"]["responses"]["503"].is_null());
}

// ---------------------------------------------------------------------------
// Console follow-ups: docs URL, user filters, preference exemption
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn meta_exposes_the_configured_docs_url(pool: PgPool) {
    let plain = TestApp::new(pool.clone());
    let res = plain.get("/api/v1/meta").send().await;
    res.assert_status(200);
    assert!(
        res.json["docs_url"].is_null(),
        "no doc links unless configured"
    );

    let app = app_with(pool, |c| {
        c.docs_url =
            Config::docs_url_from(Some(" https://docs.example.com/oxidocket/0.1 ")).expect("valid");
    });
    let res = app.get("/api/v1/meta").send().await;
    assert_eq!(
        res.json["docs_url"],
        "https://docs.example.com/oxidocket/0.1/"
    );
    assert_eq!(Config::docs_url_from(None).unwrap(), None);
    assert_eq!(Config::docs_url_from(Some("  ")).unwrap(), None);
    for bad in [
        "docs.example.com",
        "javascript:alert(1)",
        "https://",
        "https://a b",
    ] {
        assert!(Config::docs_url_from(Some(bad)).is_err(), "{bad}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn user_list_filters_by_role_and_source_and_counts(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    app.admin("second").await;
    let alice = app.user("alice").await;
    app.user("bob").await;
    sqlx::query(
        "UPDATE users SET auth_source = 'ldap', password_hash = NULL WHERE username_bidx = $1",
    )
    .bind(oxidocket::users::name::username_index(&app.state.config.secret_key, "bob").as_slice())
    .execute(app.db())
    .await
    .unwrap();
    let list = |q: &str, u: &TestUser| app.get(&format!("/api/v1/users{q}")).token(u).send();
    let names = |res: &TestResponse| -> Vec<String> {
        page_items(res)
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };

    let all = list("", &root).await;
    all.assert_status(200);
    assert_eq!(all.json["total"], 4);
    let admins = list("?is_admin=true", &root).await;
    assert_eq!(names(&admins), ["root", "second"]);
    assert_eq!(admins.json["total"], 2);
    let others = list("?is_admin=false", &root).await;
    assert_eq!(names(&others), ["alice", "bob"]);
    let ldap = list("?auth_source=ldap", &root).await;
    assert_eq!(names(&ldap), ["bob"]);
    assert_eq!(ldap.json["total"], 1);
    let both = list("?is_admin=true&auth_source=ldap", &root).await;
    assert_eq!(both.json["total"], 0);

    // Keyset pagination is kept; `total` covers every page.
    let first = list("?limit=3", &root).await;
    assert_eq!(page_items(&first).len(), 3);
    assert_eq!(first.json["total"], 4);
    let next = first.json["next_cursor"].as_str().unwrap();
    let rest = list(&format!("?limit=3&cursor={next}"), &root).await;
    assert_eq!(names(&rest), ["second"]);
    assert_eq!(rest.json["total"], 4);

    // Everyone may list (pickers) and gets a total; role filters are admin-only.
    let mine = list("?q=ali", &alice).await;
    mine.assert_status(200);
    assert_eq!(mine.json["total"], 1);
    list("?is_admin=true", &alice).await.assert_status(403);
    list("?auth_source=local", &alice).await.assert_status(403);
    let bad = list("?auth_source=kerberos", &root).await;
    bad.assert_status(422);
    assert_eq!(error_fields(&bad), ["auth_source"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn preferences_stay_writable_during_maintenance(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    patch_settings(&app, &root, json!({ "maintenance": { "enabled": true } }))
        .await
        .assert_status(200);
    let cookie = app.session(&alice).await;
    let res = app
        .put("/api/v1/me/preferences")
        .session(&cookie)
        .json(json!({ "theme": "light" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["theme"], "light");
    // Other personal writes stay blocked, with a sentence-joined detail.
    let res = app
        .patch("/api/v1/me")
        .session(&cookie)
        .json(json!({ "display_name": "Al" }))
        .send()
        .await;
    res.assert_status(503);
    let detail = res.json["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("OxiDocket is undergoing maintenance.")
            && detail.ends_with("Try again in about 5 minutes."),
        "{detail}"
    );
    assert!(!detail.contains(".."));
    // OpenAPI agrees: no 503 on the exempt operation.
    let doc = app.get("/api/v1/openapi.json").send().await.json;
    assert!(doc["paths"]["/api/v1/me/preferences"]["put"]["responses"]["503"].is_null());
    assert!(doc["paths"]["/api/v1/me"]["patch"]["responses"]["503"].is_object());
}

/// Every payload is an object today, but the console takes what is there.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_job_without_a_payload_can_be_retried(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let id = oxidocket::coord::jobs::enqueue(app.db(), "unknown", Value::Null, None)
        .await
        .unwrap();
    sqlx::query("UPDATE jobs SET status = 'failed', finished_at = now()")
        .execute(app.db())
        .await
        .unwrap();
    app.post(&format!("/api/v1/admin/jobs/{id}/retry"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
}
