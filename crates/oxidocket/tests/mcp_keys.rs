//! MCP grants on API keys: how they are created and listed, and that a key made
//! for `/mcp` has no REST access (and the other way round).
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::match_same_arms)]

mod common;
mod work_support;

use common::TestApp;
use serde_json::json;
use sqlx::PgPool;
use work_support::team;

async fn create_key(app: &TestApp, cookie: &str, body: serde_json::Value) -> common::TestResponse {
    app.post("/api/v1/me/tokens")
        .session(cookie)
        .json(body)
        .send()
        .await
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn creating_keys_with_grants(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;

    // Grants only: a key for /mcp, stored with the marker (never empty
    // scopes, which would be full REST access).
    let res = create_key(
        &app,
        &cookie,
        json!({ "name": "agent", "mcp_grants": ["issues.read", "issues.search", "issues.read"] }),
    )
    .await;
    res.assert_status(201);
    assert_eq!(
        res.json["mcp_grants"],
        json!(["issues.search", "issues.read"])
    );
    assert_eq!(res.json["scopes"], json!(["mcp"]));

    // Both: ordinary REST scopes and grants, independent of each other.
    let res = create_key(
        &app,
        &cookie,
        json!({ "name": "both", "scopes": ["read"], "mcp_grants": ["users.find"] }),
    )
    .await;
    res.assert_status(201);
    assert_eq!(res.json["scopes"], json!(["read"]));
    assert_eq!(res.json["mcp_grants"], json!(["users.find"]));

    // Scopes only: no grants, so nothing on /mcp.
    let res = create_key(&app, &cookie, json!({ "name": "ci", "scopes": ["write"] })).await;
    res.assert_status(201);
    assert_eq!(res.json["mcp_grants"], json!([]));

    // Listings return the grants.
    let list = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    list.assert_status(200);
    let items = list.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "three keys and the fixture token");
    assert!(items.iter().all(|t| t["mcp_grants"].is_array()));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn grant_validation(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;

    let res = create_key(
        &app,
        &cookie,
        json!({ "name": "x", "mcp_grants": ["issues.read", "issues.drop"] }),
    )
    .await;
    work_support::assert_invalid(&res, "mcp_grants");

    // `mcp` is not a scope a client can ask for.
    let res = create_key(&app, &cookie, json!({ "name": "x", "scopes": ["mcp"] })).await;
    work_support::assert_invalid(&res, "scopes");

    // Neither scopes nor grants.
    let res = create_key(&app, &cookie, json!({ "name": "x" })).await;
    work_support::assert_invalid(&res, "scopes");
    let res = create_key(
        &app,
        &cookie,
        json!({ "name": "x", "scopes": [], "mcp_grants": [] }),
    )
    .await;
    work_support::assert_invalid(&res, "scopes");

    // The scope enum in the API description is untouched, and the grants have one.
    let doc = app.get("/api/v1/openapi.json").send().await;
    let schemas = &doc.json["components"]["schemas"];
    assert!(schemas["Grant"]["enum"].is_array(), "{}", schemas["Grant"]);
    assert_eq!(
        schemas["Grant"]["enum"],
        json!([
            "issues.search",
            "issues.read",
            "issues.create",
            "issues.update",
            "issues.delete",
            "users.find"
        ])
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_token_cannot_mint_grants(pool: PgPool) {
    let app = TestApp::new(pool);
    let admin = app.admin("root").await; // a full-access token of an administrator
    let res = app
        .post("/api/v1/me/tokens")
        .token(&admin)
        .json(json!({ "name": "child", "mcp_grants": ["issues.delete"] }))
        .send()
        .await;
    res.assert_status(403);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM api_tokens WHERE name = 'child'")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn creating_a_key_with_grants_is_audited(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;
    create_key(
        &app,
        &cookie,
        json!({ "name": "agent", "mcp_grants": ["issues.read"] }),
    )
    .await
    .assert_status(201);
    let data: serde_json::Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'token.create' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(data["mcp_grants"], json!(["issues.read"]));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_key_made_for_mcp_has_no_rest_access(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    work_support::issue(&app, &t.member, "OXI", "visible to the owner").await;
    let key = app
        .mcp_key(
            &t.member,
            &[
                "issues.read",
                "issues.search",
                "issues.update",
                "issues.delete",
            ],
        )
        .await;

    // Reads, writes, the admin APIs, the event stream, the key's own owner:
    // everything is refused, with a message that says why.
    for path in [
        "/api/v1/me",
        "/api/v1/projects",
        "/api/v1/projects/OXI/issues",
        "/api/v1/issues/OXI-1",
        "/api/v1/users",
        "/api/v1/me/tokens",
        "/api/v1/auth/session",
        "/api/v1/events/stream?topics=instance",
    ] {
        let res = app.get(path).token(&key).send().await;
        res.assert_status(403);
        assert!(res.text().contains("/mcp"), "{path}: {}", res.text());
    }
    app.patch("/api/v1/issues/OXI-1")
        .token(&key)
        .json(json!({ "summary": "hijacked" }))
        .send()
        .await
        .assert_status(403);
    app.delete("/api/v1/issues/OXI-1")
        .token(&key)
        .send()
        .await
        .assert_status(403);
    // The same user's ordinary token still works.
    app.get("/api/v1/issues/OXI-1")
        .token(&t.member)
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn grants_imply_nothing_on_rest_for_a_key_that_also_has_scopes(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    work_support::issue(&app, &t.member, "OXI", "one").await;
    // A read-only REST key that also has delete granted on MCP: the grant does
    // not let it delete over REST.
    let key = app.key_with(&t.member, &["read"], &["issues.delete"]).await;
    app.get("/api/v1/issues/OXI-1")
        .token(&key)
        .send()
        .await
        .assert_status(200);
    app.delete("/api/v1/issues/OXI-1")
        .token(&key)
        .send()
        .await
        .assert_status(403);
}
