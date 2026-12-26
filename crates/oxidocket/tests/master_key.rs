// SPDX-License-Identifier: MPL-2.0

//! The master admin API key (`OXIDOCKET_ADMIN_API_KEY_HASH`): it administers an
//! instance without any account, and works nowhere else.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use axum::http::Method;
use common::{TestApp, TestResponse, app_with_key, fill_path};
use oxidocket::{auth::token, config::Config};
use serde_json::{Value, json};
use sqlx::PgPool;

const REFUSED: &str = "the master admin API key works only on administrator endpoints";

#[track_caller]
fn assert_refused(res: &TestResponse) {
    res.assert_status(403);
    assert!(
        res.json["detail"].as_str().unwrap().contains(REFUSED),
        "{}",
        res.text()
    );
}

/// Every audit entry so far, asserting that the key made each of them.
async fn audited_by_the_key(app: &TestApp) -> Vec<String> {
    let rows: Vec<(Option<uuid::Uuid>, String, Value)> =
        sqlx::query_as("SELECT actor_id, action, data FROM audit_log ORDER BY id")
            .fetch_all(app.db())
            .await
            .unwrap();
    rows.into_iter()
        .map(|(actor, action, data)| {
            assert_eq!(actor, None, "{action}");
            assert_eq!(data["via"], "master_key", "{action}: {data}");
            action
        })
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn it_sets_up_an_instance_that_has_no_users(pool: PgPool) {
    let (app, key) = app_with_key(pool);

    let settings = app.get("/api/v1/admin/settings").bearer(&key).send().await;
    settings.assert_status(200);
    let res = app
        .patch("/api/v1/admin/settings")
        .bearer(&key)
        .json(json!({ "instance_name": "Acme" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["instance_name"], "Acme");
    assert_eq!(res.json["updated_by"], Value::Null);

    let res = app
        .post("/api/v1/users")
        .bearer(&key)
        .json(json!({ "username": "root", "is_admin": true }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["is_admin"], true);
    assert_eq!(res.json["sign_in_method"], "password");

    assert_eq!(
        audited_by_the_key(&app).await,
        ["instance.settings_update", "user.create"]
    );
    let log = app.get("/api/v1/admin/audit").bearer(&key).send().await;
    log.assert_status(200);
    let newest = &log.json["items"][0];
    assert_eq!(newest["actor"], Value::Null);
    assert_eq!(
        newest["summary"],
        "The master admin API key created the account root"
    );
    // The key itself is nowhere in the log.
    assert!(!log.text().contains(&key));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn wrong_malformed_and_unconfigured_keys_are_unauthenticated(pool: PgPool) {
    let (app, key) = app_with_key(pool.clone());
    let another = token::generate(token::API_TOKEN_PREFIX);
    let hash = hex::encode(token::hash(&key));
    for bad in [another.as_str(), &key[..46], &key[4..], &hash, "odk_", "x"] {
        app.get("/api/v1/admin/settings")
            .bearer(bad)
            .send()
            .await
            .assert_status(401);
    }

    let without = TestApp::new(pool);
    for path in ["/api/v1/admin/settings", "/api/v1/me"] {
        without
            .get(path)
            .bearer(&key)
            .send()
            .await
            .assert_status(401);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_key_in_another_format_is_refused_even_if_its_hash_is_configured(pool: PgPool) {
    // Spare bits set: not how any 32 bytes are written in base64.
    let odd = format!("odk_{}B", "A".repeat(42));
    let mut config = Config::for_tests("postgres://unused");
    config.admin_api_key_hash =
        Config::admin_api_key_hash_from(Some(&hex::encode(token::hash(&odd)))).unwrap();
    TestApp::with_config(pool, config)
        .get("/api/v1/admin/settings")
        .bearer(&odd)
        .send()
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn everything_but_administration_refuses_it(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    let mia = app.user("mia").await;

    // Needs a user; also reads for anyone signed on.
    for path in ["/api/v1/me", "/api/v1/users", "/api/v1/projects"] {
        assert_refused(&app.get(path).bearer(&key).send().await);
    }
    // Serves anonymous callers too, but a presented key is never ignored.
    assert_refused(&app.get("/api/v1/auth/session").bearer(&key).send().await);
    // Live updates.
    let stream = format!("/api/v1/events/stream?topics=user:{}", mia.id);
    assert_refused(&app.get(&stream).bearer(&key).send().await);
    // MCP.
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    assert_refused(&app.post("/mcp").bearer(&key).json(ping).send().await);
    // A session beside the key does not take over.
    let cookie = app.session(&mia).await;
    assert_refused(
        &app.get("/api/v1/me")
            .session(&cookie)
            .bearer(&key)
            .send()
            .await,
    );
}

/// Administrator operations that belong to a user account (uploads and
/// exports are private to whoever made them, and the owner of a space learns who
/// opened it), so the key gets a 403.
const NEED_AN_ACCOUNT: [&str; 9] = [
    "applyImport",
    "deleteImport",
    "exportInstance",
    "getImport",
    "openSpaceAsAdmin",
    "planImport",
    "uploadInstanceImport",
    "uploadJiraImport",
    "uploadProjectImport",
];

/// Calls every documented operation with the key on an empty instance. A new
/// administrator operation must work for it, or be listed above.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_operation_accepts_or_clearly_refuses_it(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    let doc = app.get("/api/v1/openapi.json").send().await.json;
    let (mut admin_ops, mut user_ops) = (0, 0);
    let mut need_an_account = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            let Ok(method) = method.to_uppercase().parse::<Method>() else {
                continue;
            };
            let id = op["operationId"].as_str().unwrap();
            let call = || {
                let req = app.request(method.clone(), &fill_path(path));
                if method == Method::GET || method == Method::DELETE {
                    req
                } else {
                    req.json(json!({}))
                }
            };
            let admin = op.get("x-oxidocket-admin") == Some(&Value::Bool(true));
            // Without credentials: does it need a caller at all?
            if !admin && call().send().await.status != 401 {
                continue;
            }
            let res = call().bearer(&key).send().await;
            let refused = res.status == 403
                && res.json["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains(REFUSED));
            if admin {
                admin_ops += 1;
                assert!(
                    refused || (res.status != 401 && res.status != 403),
                    "{id}: {}",
                    res.text()
                );
                assert!(!res.status.is_server_error(), "{id}: {}", res.text());
                if refused {
                    need_an_account.insert(id.to_owned());
                }
            } else {
                user_ops += 1;
                assert!(refused, "{id}: {} {}", res.status, res.text());
            }
        }
    }
    assert!(admin_ops > 30, "only {admin_ops} admin operations found");
    assert!(user_ops > 60, "only {user_ops} user operations found");
    assert_eq!(
        need_an_account,
        NEED_AN_ACCOUNT.map(str::to_owned).into_iter().collect()
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn it_keeps_working_in_maintenance_mode(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    let mia = app.user("mia").await;
    let maintenance = |on: bool| {
        app.patch("/api/v1/admin/settings")
            .bearer(&key)
            .json(json!({ "maintenance": { "enabled": on } }))
    };
    maintenance(true).send().await.assert_status(200);
    app.patch("/api/v1/me")
        .token(&mia)
        .json(json!({ "display_name": "M" }))
        .send()
        .await
        .assert_status(503);
    app.patch(&format!("/api/v1/users/{}", mia.id))
        .bearer(&key)
        .json(json!({ "is_admin": true }))
        .send()
        .await
        .assert_status(200);
    // Passing the maintenance check is not a way around the refusal.
    assert_refused(
        &app.patch("/api/v1/me")
            .bearer(&key)
            .json(json!({}))
            .send()
            .await,
    );
    maintenance(false).send().await.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn it_promotes_a_user_and_cannot_remove_the_last_administrator(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    let mia = app.user("mia").await;
    let path = format!("/api/v1/users/{}", mia.id);
    let change = |body: Value| app.patch(&path).bearer(&key).json(body);

    let res = change(json!({ "is_admin": true })).send().await;
    res.assert_status(200);
    assert_eq!(res.json["is_admin"], true);
    app.get("/api/v1/admin/settings")
        .token(&mia)
        .send()
        .await
        .assert_status(200);
    let (actor, data): (Option<uuid::Uuid>, Value) =
        sqlx::query_as("SELECT actor_id, data FROM audit_log WHERE action = 'user.update'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(actor, None);
    assert_eq!(data["via"], "master_key");
    assert_eq!(data["changes"]["is_admin"], true);

    for body in [json!({ "is_admin": false }), json!({ "is_active": false })] {
        let res = change(body).send().await;
        res.assert_status(409);
        assert!(res.text().contains("last active administrator"));
    }
    // A second administrator, and the first can go.
    app.admin("root").await;
    change(json!({ "is_admin": false }))
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_kind_of_change_is_audited_without_an_actor(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    app.admin("root").await;
    let mia = app.user("mia").await;
    app.session(&mia).await;
    let session: uuid::Uuid = sqlx::query_scalar("SELECT id FROM sessions")
        .fetch_one(app.db())
        .await
        .unwrap();
    let token_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM api_tokens WHERE user_id = $1")
        .bind(mia.id)
        .fetch_one(app.db())
        .await
        .unwrap();
    let job: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO jobs (id, kind, payload) VALUES (gen_random_uuid(), 'test.none', '{}') RETURNING id",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    let send = async |method: Method, path: String, body: Value, status: u16| {
        let res = app
            .request(method, &format!("/api/v1{path}"))
            .bearer(&key)
            .json(body)
            .send()
            .await;
        res.assert_status(status);
        res.json
    };
    let (user, admin_user) = (
        format!("/users/{}", mia.id),
        format!("/admin/users/{}", mia.id),
    );
    let none = Value::Null;

    send(
        Method::DELETE,
        format!("/admin/sessions/{session}"),
        none.clone(),
        204,
    )
    .await;
    send(
        Method::DELETE,
        format!("{admin_user}/sessions"),
        none.clone(),
        200,
    )
    .await;
    send(
        Method::DELETE,
        format!("{admin_user}/tokens/{token_id}"),
        none.clone(),
        204,
    )
    .await;
    send(Method::POST, format!("{user}/unlock"), none.clone(), 204).await;
    send(
        Method::POST,
        format!("{user}/reset-password"),
        json!({}),
        200,
    )
    .await;
    send(
        Method::POST,
        format!("/admin/jobs/{job}/cancel"),
        none.clone(),
        200,
    )
    .await;
    send(
        Method::POST,
        format!("/admin/jobs/{job}/retry"),
        none.clone(),
        200,
    )
    .await;
    let address = json!({ "email": "ada@example.com" });
    send(Method::POST, "/admin/pi/find".into(), address.clone(), 200).await;
    send(Method::POST, "/admin/pi/erase".into(), address, 200).await;
    let provider = send(
        Method::POST,
        "/admin/auth-providers".into(),
        json!({
            "kind": "oidc", "name": "IdP", "enabled": false,
            "config": { "issuer_url": "https://idp.example.com", "client_id": "oxidocket" },
            "secrets": { "client_secret": "not-a-real-secret" },
        }),
        201,
    )
    .await;
    let provider = provider["id"].as_str().unwrap();
    let provider_path = format!("/admin/auth-providers/{provider}");
    send(
        Method::PATCH,
        provider_path.clone(),
        json!({ "name": "IdP 2" }),
        200,
    )
    .await;
    send(
        Method::POST,
        format!("{admin_user}/identities"),
        json!({ "provider_id": provider, "subject": "mia-at-idp" }),
        201,
    )
    .await;
    send(
        Method::DELETE,
        format!("{admin_user}/identities/{provider}"),
        none.clone(),
        200,
    )
    .await;
    send(Method::DELETE, provider_path, none.clone(), 204).await;
    send(
        Method::PATCH,
        "/admin/auth-settings".into(),
        json!({ "local_login_enabled": true }),
        200,
    )
    .await;
    send(
        Method::PATCH,
        "/admin/email".into(),
        json!({
            "provider": "sendgrid", "from_address": "noreply@acme.example",
            "secrets": { "api_key": "SG.not-a-real-key" },
        }),
        200,
    )
    .await;
    let invitation = send(
        Method::POST,
        "/admin/invitations".into(),
        json!({ "email": "ada@example.org" }),
        201,
    )
    .await;
    let invitation = format!("/admin/invitations/{}", invitation["id"].as_str().unwrap());
    for action in ["resend", "revoke"] {
        send(
            Method::POST,
            format!("{invitation}/{action}"),
            none.clone(),
            200,
        )
        .await;
    }
    send(Method::GET, "/admin/audit/export".into(), none, 200).await;

    assert_eq!(
        audited_by_the_key(&app).await,
        [
            "session.revoke",
            "user.sessions_revoke",
            "token.revoke",
            "user.unlock",
            "user.password_reset",
            "job.cancel",
            "job.retry",
            "pi.find",
            "pi.erase",
            "auth_provider.create",
            "auth_provider.update",
            "user.sso_linked",
            "user.sso_unlinked",
            "auth_provider.delete",
            "auth_settings.update",
            "email.update",
            "invitation.create",
            "invitation.resend",
            "invitation.revoke",
            "audit.export",
        ]
    );
}

/// The real binary: a malformed value stops every command that reads the
/// configuration, and its output never repeats the value.
#[test]
fn a_malformed_hash_stops_startup_without_repeating_it() {
    let key = format!("odk_{}", "A".repeat(43));
    let upper = "AB".repeat(32);
    for bad in [key.as_str(), "not-a-hash", &upper] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_oxidocket"))
            .arg("serve")
            .env("OXIDOCKET_DATABASE_URL", "postgres://unused.invalid/none")
            .env("OXIDOCKET_SECRET_KEY", format!("{}=", "A".repeat(43)))
            .env("OXIDOCKET_ADMIN_API_KEY_HASH", bad)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            said.contains("OXIDOCKET_ADMIN_API_KEY_HASH must be"),
            "{said}"
        );
        assert!(!said.contains(bad), "{said}");
    }
}
