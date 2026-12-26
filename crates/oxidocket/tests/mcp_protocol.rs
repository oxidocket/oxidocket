// SPDX-License-Identifier: MPL-2.0

//! `/mcp`: the transport, the handshake and who may connect.
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::match_same_arms)]

mod common;
mod mcp_support;
mod work_support;

use common::TestApp;
use mcp_support::{ALL_GRANTS, call, rpc, tool_names};
use oxidocket::{app, config::Config, state::AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::team;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn initialize_then_list_then_call(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    work_support::issue(&app, &t.member, "OXI", "Login times out").await;
    let key = app.mcp_key(&t.member, &ALL_GRANTS).await;

    let init = rpc(
        &app,
        &key,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" }
        }),
    )
    .await;
    init.assert_status(200);
    let r = &init.json["result"];
    assert_eq!(init.json["jsonrpc"], "2.0");
    assert_eq!(init.json["id"], 1);
    assert_eq!(
        r["protocolVersion"], "2025-06-18",
        "the client's version, when we speak it"
    );
    assert_eq!(r["serverInfo"]["name"], "oxidocket");
    assert!(r["capabilities"]["tools"].is_object());
    assert!(
        r["instructions"]
            .as_str()
            .unwrap()
            .contains("search_issues")
    );
    assert_eq!(init.header("content-type"), Some("application/json"));
    assert_eq!(init.header("cache-control"), Some("no-store"));

    // A version we do not know: we answer with ours.
    let init = rpc(
        &app,
        &key,
        "initialize",
        json!({ "protocolVersion": "1999-01-01" }),
    )
    .await;
    assert_eq!(init.json["result"]["protocolVersion"], "2025-11-25");

    // The notification after the handshake is accepted without a body.
    let note = app
        .post("/mcp")
        .token(&key)
        .json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await;
    note.assert_status(202);
    assert!(note.bytes.is_empty());

    rpc(&app, &key, "ping", json!({})).await.assert_status(200);

    let list = rpc(&app, &key, "tools/list", json!({})).await;
    let tools = list.json["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 13);
    for t in tools {
        assert!(t["description"].as_str().unwrap().len() > 40);
        assert_eq!(t["inputSchema"]["type"], "object");
    }

    let found = call(&app, &key, "search_issues", json!({ "text": "login" })).await;
    assert_eq!(found.ok()["items"][0]["key"], "OXI-1");
    // The text content is the same data as JSON, with the same notice.
    let mut as_text = serde_json::from_str::<Value>(&found.text).unwrap();
    assert!(as_text.as_object_mut().unwrap().remove("notice").is_some());
    assert!(found.marked);
    assert_eq!(as_text, found.data);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_post_is_served_and_the_ui_fallback_does_not_answer(pool: PgPool) {
    let dir = std::env::temp_dir().join(format!("oxi-mcp-ui-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<html>the ui</html>").unwrap();
    let mut config = Config::for_tests("postgres://unused");
    config.ui_dir = Some(dir.clone());
    let app = TestApp::with_config(pool, config);
    let u = app.user("alice").await;
    let key = app.mcp_key(&u, &["issues.read"]).await;
    for method in ["GET", "PUT", "PATCH", "DELETE"] {
        let res = app
            .request(method.parse().unwrap(), "/mcp")
            .token(&key)
            .send()
            .await;
        res.assert_status(405);
        assert_eq!(res.header("allow"), Some("POST"), "{method}");
        assert!(!res.text().contains("the ui"));
    }
    // And the UI still serves other paths.
    assert!(app.get("/somewhere").send().await.text().contains("the ui"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_bearer_key_is_required_and_cookies_are_ignored(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    let anonymous = app.post("/mcp").json(body.clone()).send().await;
    anonymous.assert_status(401);
    assert!(
        anonymous
            .header("www-authenticate")
            .unwrap()
            .starts_with("Bearer")
    );

    // A signed-in browser session, with the CSRF header the UI sends: still no.
    let cookie = app.session(&alice).await;
    app.post("/mcp")
        .session(&cookie)
        .json(body.clone())
        .send()
        .await
        .assert_status(401);
    app.post("/mcp")
        .session_without_csrf(&cookie)
        .json(body.clone())
        .send()
        .await
        .assert_status(401);

    // An invalid key is an error, not an anonymous call; so is a wrong scheme.
    app.post("/mcp")
        .header("authorization", "Bearer odk_not-a-key")
        .json(body.clone())
        .send()
        .await
        .assert_status(401);
    let key = app.mcp_key(&alice, &["issues.read"]).await;
    app.post("/mcp")
        .header("authorization", &format!("Basic {}", key.token))
        .json(body.clone())
        .send()
        .await
        .assert_status(401);
    // A valid key and a cookie of someone else: the key's owner is the caller.
    let bob = app.user("bob").await;
    let bobs_cookie = app.session(&bob).await;
    let res = app
        .post("/mcp")
        .token(&key)
        .session(&bobs_cookie)
        .json(body)
        .send()
        .await;
    res.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn cross_origin_browser_requests_are_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let key = app.mcp_key(&alice, &["issues.read"]).await;
    let send = |origin: Option<&'static str>| {
        let mut req = app
            .post("/mcp")
            .token(&key)
            .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }));
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        req.send()
    };
    // The test instance's public URL is http://localhost:8080.
    send(None).await.assert_status(200);
    send(Some("http://localhost:8080")).await.assert_status(200);
    for bad in [
        "http://evil.example",
        "http://localhost:9999",
        "https://localhost:8080",
        "null",
    ] {
        let res = send(Some(bad)).await;
        res.assert_status(403);
        assert_eq!(res.json["error"]["code"], -32600, "{bad}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn malformed_requests_get_protocol_errors(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let key = app.mcp_key(&alice, &["issues.read"]).await;
    let send = |body: Value| app.post("/mcp").token(&key).json(body).send();

    let res = app
        .post("/mcp")
        .token(&key)
        .body("application/json", "{not json")
        .send()
        .await;
    res.assert_status(400);
    assert_eq!(res.json["error"]["code"], -32700);

    // Batches (removed from the protocol), non-objects, and other shapes.
    for bad in [
        json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }]),
        json!("ping"),
        json!({ "id": 1, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 1 }),
        json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
    ] {
        let res = send(bad.clone()).await;
        res.assert_status(400);
        assert_eq!(res.json["error"]["code"], -32600, "{bad}");
    }

    let res = send(json!({ "jsonrpc": "2.0", "id": 7, "method": "resources/list" })).await;
    res.assert_status(200);
    assert_eq!(res.json["id"], 7);
    assert_eq!(res.json["error"]["code"], -32601);

    let res = send(json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": { "name": "nope" } })).await;
    assert_eq!(res.json["id"], "a");
    assert_eq!(res.json["error"]["code"], -32602);
    let res =
        send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {} })).await;
    assert_eq!(res.json["error"]["code"], -32602);

    // A protocol version we do not speak is refused with the ones we do.
    let res = app
        .post("/mcp")
        .token(&key)
        .header("mcp-protocol-version", "2026-07-28")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await;
    res.assert_status(400);
    assert!(
        res.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("2025-11-25")
    );

    // 2025-03-26 allowed batches, which are not supported, so it is not offered.
    let res = app
        .post("/mcp")
        .token(&key)
        .header("mcp-protocol-version", "2025-03-26")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await;
    res.assert_status(400);
    assert!(
        !res.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("supported: 2025-11-25, 2025-06-18, 2025-03-26")
    );
    let init = rpc(
        &app,
        &key,
        "initialize",
        json!({ "protocolVersion": "2025-03-26" }),
    )
    .await;
    assert_eq!(init.json["result"]["protocolVersion"], "2025-11-25");

    // Ids are echoed exactly; ones that could not be are refused.
    for id in [
        json!(9_007_199_254_740_993_u64),
        json!(-5),
        json!("abc"),
        json!(0),
    ] {
        let res = send(json!({ "jsonrpc": "2.0", "id": id, "method": "ping" })).await;
        res.assert_status(200);
        assert_eq!(res.json["id"], id);
        // Byte for byte, not only as a parsed value.
        assert!(
            res.text().contains(&format!("\"id\":{id}")),
            "{}",
            res.text()
        );
    }
    for id in [
        "1.5",
        "1.0",
        "1e3",
        "18446744073709551616",
        "-9223372036854775809",
        "null",
        "true",
    ] {
        let body = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
        let res = app
            .post("/mcp")
            .token(&key)
            .body("application/json", body)
            .send()
            .await;
        res.assert_status(400);
        assert_eq!(res.json["error"]["code"], -32600, "{id}");
    }

    // Bodies have a limit, and the refusal is a JSON-RPC error too. Without a
    // key nothing of them is read.
    let big = "x".repeat(3 * 1024 * 1024);
    app.post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping", "params": { "pad": &big } }))
        .send()
        .await
        .assert_status(401);
    let res = app
        .post("/mcp")
        .token(&key)
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping", "params": { "pad": big } }))
        .send()
        .await;
    res.assert_status(413);
    assert_eq!(res.json["error"]["code"], -32600);
    assert_eq!(res.header("content-type"), Some("application/json"));
}

async fn list(app: &TestApp, key: &common::TestUser) -> common::TestResponse {
    rpc(app, key, "tools/list", json!({})).await
}

async fn last_used(app: &TestApp, key: &common::TestUser) -> Option<chrono::DateTime<chrono::Utc>> {
    sqlx::query_scalar("SELECT last_used_at FROM api_tokens WHERE token_hash = ANY($1)")
        .bind(oxidocket::auth::token::lookup_hashes(&key.token))
        .fetch_one(app.db())
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn keys_that_fail_the_ordinary_checks_are_rejected(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;

    let revoked = app.mcp_key(&alice, &["issues.read"]).await;
    list(&app, &revoked).await.assert_status(200);
    sqlx::query("UPDATE api_tokens SET revoked_at = now() WHERE token_hash = ANY($1)")
        .bind(oxidocket::auth::token::lookup_hashes(&revoked.token))
        .execute(app.db())
        .await
        .unwrap();
    list(&app, &revoked).await.assert_status(401);

    let expired = app.mcp_key(&alice, &["issues.read"]).await;
    sqlx::query(
        "UPDATE api_tokens SET expires_at = now() - interval '1 minute' WHERE token_hash = ANY($1)",
    )
    .bind(oxidocket::auth::token::lookup_hashes(&expired.token))
    .execute(app.db())
    .await
    .unwrap();
    list(&app, &expired).await.assert_status(401);

    let must_change = app.user("carol").await;
    let carols_key = app.mcp_key(&must_change, &["issues.read"]).await;
    list(&app, &carols_key).await.assert_status(200);
    sqlx::query("UPDATE users SET must_change_password = true WHERE id = $1")
        .bind(must_change.id)
        .execute(app.db())
        .await
        .unwrap();
    let res = list(&app, &carols_key).await;
    res.assert_status(403);
    assert_eq!(res.json["type"], "password_change_required");

    let inactive = app.user("dave").await;
    let daves_key = app.mcp_key(&inactive, &["issues.read"]).await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(inactive.id)
        .execute(app.db())
        .await
        .unwrap();
    list(&app, &daves_key).await.assert_status(401);

    // A key is marked as used when it is used on /mcp.
    let fresh = app.mcp_key(&alice, &["issues.read"]).await;
    assert!(last_used(&app, &fresh).await.is_none());
    list(&app, &fresh).await.assert_status(200);
    assert!(last_used(&app, &fresh).await.is_some());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_legacy_key_gets_nothing_on_mcp(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    work_support::issue(&app, &t.member, "OXI", "secret plans").await;
    // Full REST access (no scopes, as before this feature), an admin's, and
    // an explicit `admin` scope: none of it implies an MCP grant.
    let admin = app.admin("root").await;
    let admin_scoped = app.key_with(&admin, &["read", "write", "admin"], &[]).await;
    for key in [&t.member, &admin, &admin_scoped] {
        // Connecting works, so a client can see there is nothing to use.
        rpc(&app, key, "initialize", json!({}))
            .await
            .assert_status(200);
        assert!(tool_names(&app, key).await.is_empty());
        for (tool, args) in [
            ("search_issues", json!({})),
            ("get_issue", json!({ "issue": "OXI-1" })),
            ("create_issue", json!({ "project": "OXI", "summary": "x" })),
            ("update_issue", json!({ "issue": "OXI-1", "summary": "x" })),
            ("delete_issue", json!({ "issue": "OXI-1" })),
            ("find_users", json!({ "query": "alice" })),
        ] {
            let reply = call(&app, key, tool, args).await;
            assert!(
                reply.err().contains("not granted"),
                "{tool}: {}",
                reply.text
            );
        }
    }
    // Nothing happened.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM issues")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn tools_list_shows_only_the_granted_tools(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    for (grants, expected) in [
        (vec!["issues.read"], vec!["get_issue"]),
        (
            vec!["issues.search", "users.find"],
            vec!["search_issues", "find_users"],
        ),
        (
            vec!["issues.delete", "issues.create", "issues.update"],
            vec!["create_issue", "update_issue", "delete_issue"],
        ),
    ] {
        let key = app.mcp_key(&alice, &grants).await;
        assert_eq!(tool_names(&app, &key).await, expected, "{grants:?}");
        // The others cannot be called, with a message that names the grant.
        let missing = mcp_support::ALL_GRANTS
            .iter()
            .find(|g| !grants.contains(g))
            .unwrap();
        let tool = match *missing {
            "issues.search" => "search_issues",
            "issues.read" => "get_issue",
            "issues.create" => "create_issue",
            "issues.update" => "update_issue",
            "issues.delete" => "delete_issue",
            _ => "find_users",
        };
        let reply = call(&app, &key, tool, json!({})).await;
        assert!(reply.err().contains(missing), "{}", reply.text);
    }
}

/// A raw HTTP/1.1 exchange, to prove the protocol over a real socket.
async fn http(addr: std::net::SocketAddr, token: &str, body: &Value) -> (u16, Value) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let payload = body.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, rest) = text.split_once("\r\n\r\n").unwrap();
    let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
    // Connection: close, but the body may still be chunked.
    let json = rest
        .lines()
        .find_map(|l| serde_json::from_str::<Value>(l).ok())
        .unwrap_or(Value::Null);
    (status, json)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_protocol_works_over_a_real_socket(pool: PgPool) {
    let state = AppState::new(pool, Config::for_tests("postgres://unused"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app::build(&state);
    tokio::spawn(async move { axum::serve(listener, router).await });
    let app = TestApp {
        router: app::build(&state),
        state,
    };
    let t = team(&app, "OXI").await;
    work_support::issue(&app, &t.member, "OXI", "Over the wire").await;
    let key = app.mcp_key(&t.member, &ALL_GRANTS).await;

    let (status, init) = http(
        addr,
        &key.token,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                 "params": { "protocolVersion": "2025-11-25", "capabilities": {},
                             "clientInfo": { "name": "socket-test", "version": "0" } } }),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(init["result"]["serverInfo"]["name"], "oxidocket");
    let (status, _) = http(
        addr,
        &key.token,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(status, 202);
    let (_, list) = http(
        addr,
        &key.token,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 13);
    let (_, called) = http(
        addr,
        &key.token,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                 "params": { "name": "get_issue", "arguments": { "issue": "OXI-1" } } }),
    )
    .await;
    assert_eq!(called["result"]["isError"], false);
    assert_eq!(
        called["result"]["structuredContent"]["issue"]["summary"],
        "Over the wire"
    );
}
