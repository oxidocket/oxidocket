// SPDX-License-Identifier: MPL-2.0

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

    // To change or delete a page needs reading it: the answers show it.
    for grant in ["pages.update", "pages.delete"] {
        let alone = json!({ "name": "x", "mcp_grants": ["pages.create", grant] });
        let res = create_key(&app, &cookie, alone).await;
        work_support::assert_invalid(&res, "mcp_grants");
        assert!(res.text().contains("pages.read"), "{}", res.text());
        let with = json!({ "name": "x", "mcp_grants": ["pages.read", grant] });
        create_key(&app, &cookie, with).await.assert_status(201);
    }
    let create = json!({ "name": "x", "mcp_grants": ["pages.create"] });
    create_key(&app, &cookie, create).await.assert_status(201);
    // However a token is changed, the database does not take one without.
    let changed = sqlx::query("UPDATE api_tokens SET mcp_grants = '{pages.update}'")
        .execute(app.db())
        .await;
    assert!(changed.unwrap_err().to_string().contains("need_reading"));

    // Personal spaces widen what else a key may do, and are nothing alone.
    let alone = json!({ "name": "x", "mcp_grants": ["issues.read", "spaces.include"] });
    work_support::assert_invalid(&create_key(&app, &cookie, alone).await, "mcp_grants");
    let rest = json!({ "name": "x", "scopes": ["read"], "mcp_grants": ["spaces.include"] });
    create_key(&app, &cookie, rest).await.assert_status(201);
    let with = json!({ "name": "x", "mcp_grants": ["spaces.include", "pages.read"] });
    let res = create_key(&app, &cookie, with).await;
    res.assert_status(201);
    assert_eq!(
        res.json["mcp_grants"],
        json!(["pages.read", "spaces.include"])
    );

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
            "users.find",
            "pages.search",
            "pages.read",
            "pages.create",
            "pages.update",
            "pages.delete",
            "spaces.include"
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

/// An MCP-only key is stored under a domain-separated digest, so a release
/// that predates grants (a pod mid-upgrade, or after a rollback) cannot find
/// it by the digest it computes and answers 401 instead of reading the scope
/// marker as "may read REST". Keys with REST scopes are stored as before.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_mcp_only_key_is_not_findable_by_the_legacy_digest(pool: PgPool) {
    use oxidocket::auth::token;
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;
    let only = create_key(
        &app,
        &cookie,
        json!({ "name": "agent", "mcp_grants": ["issues.read"] }),
    )
    .await;
    only.assert_status(201);
    let both = create_key(
        &app,
        &cookie,
        json!({ "name": "both", "scopes": ["read"], "mcp_grants": ["issues.read"] }),
    )
    .await;
    both.assert_status(201);
    let rest_only = create_key(&app, &cookie, json!({ "name": "ci", "scopes": ["read"] })).await;
    rest_only.assert_status(201);

    let raw = |r: &common::TestResponse| r.json["token"].as_str().unwrap().to_owned();
    let legacy_rows = |r: &common::TestResponse| {
        let hash = token::hash(&raw(r));
        let db = app.db().clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM api_tokens WHERE token_hash = $1")
                .bind(hash)
                .fetch_one(&db)
                .await
                .unwrap()
        }
    };
    assert_eq!(legacy_rows(&only).await, 0, "a legacy pod finds nothing");
    assert_eq!(legacy_rows(&both).await, 1);
    assert_eq!(legacy_rows(&rest_only).await, 1);

    // The new release still accepts all three, each for what it is.
    let key = |r: &common::TestResponse| common::TestUser {
        id: alice.id,
        username: "alice".into(),
        token: raw(r),
    };
    app.get("/api/v1/me")
        .token(&key(&only))
        .send()
        .await
        .assert_status(403);
    app.get("/api/v1/me")
        .token(&key(&both))
        .send()
        .await
        .assert_status(200);
    app.get("/api/v1/me")
        .token(&key(&rest_only))
        .send()
        .await
        .assert_status(200);
    for r in [&only, &both] {
        let res = app
            .post("/mcp")
            .token(&key(r))
            .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
            .send()
            .await;
        res.assert_status(200);
        assert_eq!(res.json["result"]["tools"].as_array().unwrap().len(), 1);
    }
}

/// One MCP request is one use of the key, however many REST calls its tool
/// makes (`get_issue` makes two).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_key_is_touched_once_per_mcp_request(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    work_support::issue(&app, &t.member, "OXI", "x").await;
    let key = app.mcp_key(&t.member, &["issues.read"]).await;
    for stmt in [
        "CREATE TABLE touches (n int NOT NULL)",
        "INSERT INTO touches VALUES (0)",
        "CREATE FUNCTION bump() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN UPDATE touches SET n = n + 1; RETURN NEW; END $$",
        "CREATE TRIGGER bump_after AFTER UPDATE ON api_tokens FOR EACH ROW EXECUTE FUNCTION bump()",
    ] {
        sqlx::query(stmt).execute(app.db()).await.unwrap();
    }
    let touches = || async {
        sqlx::query_scalar::<_, i32>("SELECT n FROM touches")
            .fetch_one(app.db())
            .await
            .unwrap()
    };
    let res = app
        .post("/mcp")
        .token(&key)
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": { "name": "get_issue", "arguments": { "issue": "OXI-1" } } }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["result"]["isError"], false);
    assert_eq!(touches().await, 1, "two REST calls, one use");
}
