// SPDX-License-Identifier: MPL-2.0

//! What large request bodies may cost: many small values are refused before
//! anything is made of them, the longest honest request of each route passes,
//! nobody can lock others out with large bodies, and only the route for SAML
//! responses reads one of someone who is not signed on.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    body::{Body, Bytes},
    http::Method,
};
use common::{TestApp, TestUser, fill_path};
use futures_util::{StreamExt, future::join_all, stream};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Semaphore;

/// `n` characters, each escaped as a pair: the most bytes a text can take.
fn escaped(n: usize) -> String {
    r"\ud83d\ude00".repeat(n)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn many_small_values_are_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let session = app.in_person(&root).await;
    let key = app.mcp_key(&root, &["pages.create"]).await;
    app.post("/api/v1/projects")
        .token(&session)
        .json(json!({ "key": "ENG", "name": "Engineering" }))
        .send()
        .await
        .assert_status(201);
    let many = format!("[{}0]", r#"{"a":0},"#.repeat(200_000));
    let rpc = |method: &str, params: &str| {
        format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{params}}}"#)
    };
    for body in [
        rpc("ping", &format!(r#"{{"j":{many}}}"#)),
        rpc("tools/list", &many),
        rpc(
            "tools/call",
            &format!(r#"{{"name":"create_page","arguments":{{"j":{many}}}}}"#),
        ),
        many.clone(),
    ] {
        let res = app
            .post("/mcp")
            .token(&key)
            .body("application/json", body)
            .send()
            .await;
        res.assert_status(400);
        assert_eq!(res.json["error"]["code"], -32700);
        assert!(res.text().contains("values"), "{}", res.text());
    }
    for (method, path) in [
        ("POST", "/api/v1/projects/ENG/pages"),
        ("POST", "/api/v1/projects/ENG/issues"),
        ("PATCH", "/api/v1/admin/settings"),
    ] {
        let res = app
            .request(method.parse().unwrap(), path)
            .token(&session)
            .body("application/json", format!(r#"{{"j":{many}}}"#))
            .send()
            .await;
        res.assert_status(400);
        assert!(res.text().contains("values"), "{path}: {}", res.text());
    }
    // Any tree is fine for preferences, but no large one, nor one of many
    // objects: those take far more memory than their text.
    for (objects, status) in [(198, 200), (199, 422)] {
        let list = vec![json!({}); objects];
        app.put("/api/v1/me/preferences")
            .token(&session)
            .json(json!({ "j": list }))
            .send()
            .await
            .assert_status(status);
    }
    app.put("/api/v1/me/preferences")
        .token(&session)
        .body("application/json", format!(r#"{{"j":{many}}}"#))
        .send()
        .await
        .assert_status(413);
    // Many wrong values, but not an answer about each.
    let wrong = vec!["no label"; 15_000];
    for (path, field, body) in [
        (
            "/api/v1/projects/ENG/issues",
            "labels",
            json!({ "summary": "x", "labels": wrong }),
        ),
        (
            "/api/v1/me/tokens",
            "scopes",
            json!({ "name": "x", "scopes": wrong }),
        ),
    ] {
        let res = app.post(path).token(&session).json(body).send().await;
        res.assert_status(422);
        assert!(res.json["errors"][field].is_array(), "{path}");
        assert!(res.bytes.len() < 10_000, "{path}: {}", res.bytes.len());
    }
}

/// Every text of a request as long as allowed, every character escaped.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_longest_honest_requests_pass(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let key = app
        .mcp_key(
            &ada,
            &[
                "pages.create",
                "issues.create",
                "issues.read",
                "issues.update",
            ],
        )
        .await;
    let send = |method: &str, path: &str, body: String| {
        app.request(method.parse().unwrap(), path)
            .token(&ada)
            .body("application/json", body)
            .send()
    };
    let (line, text) = (escaped(255), escaped(100_000));
    send(
        "POST",
        "/api/v1/projects",
        format!(
            r#"{{"key":"ENG","name":"Eng","description":"{}"}}"#,
            escaped(10_000)
        ),
    )
    .await
    .assert_status(201);
    let issue = format!(r#""summary":"{line}","description":"{text}""#);
    send(
        "POST",
        "/api/v1/projects/ENG/issues",
        format!("{{{issue}}}"),
    )
    .await
    .assert_status(201);
    send("PATCH", "/api/v1/issues/ENG-1", format!("{{{issue}}}"))
        .await
        .assert_status(200);
    send(
        "POST",
        "/api/v1/issues/ENG-1/comments",
        format!(r#"{{"body":"{}"}}"#, escaped(50_000)),
    )
    .await
    .assert_status(201);
    let page = format!(r#""title":"{line}","body":"{}""#, escaped(200_000));
    send("POST", "/api/v1/projects/ENG/pages", format!("{{{page}}}"))
        .await
        .assert_status(201);
    for (tool, arguments) in [
        ("create_page", format!(r#""project":"ENG",{page}"#)),
        ("create_issue", format!(r#""project":"ENG",{issue}"#)),
        (
            "update_issue",
            format!(r#""issue":"ENG-1",{issue},"comment":"{}""#, escaped(50_000)),
        ),
    ] {
        let res = app
            .post("/mcp")
            .token(&key)
            .body(
                "application/json",
                format!(
                    r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{tool}","arguments":{{{arguments}}}}}}}"#
                ),
            )
            .send()
            .await;
        res.assert_status(200);
        assert_eq!(res.json["result"]["isError"], false, "{tool}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nobody_locks_others_out(pool: PgPool) {
    const PART: usize = 3_100_000;
    let app = TestApp::new(pool);
    // Ada may import archives.
    let (ada, grace) = (app.admin("ada").await, app.user("grace").await);
    for (user, key) in [(&ada, "ADA"), (&grace, "GRA")] {
        app.post("/api/v1/projects")
            .token(user)
            .json(json!({ "key": key, "name": key }))
            .send()
            .await
            .assert_status(201);
    }
    let arrived = Arc::new(Semaphore::new(0));
    let slow = || {
        let arrived = arrived.clone();
        let sent = stream::iter([Ok::<_, std::io::Error>(Bytes::from(vec![b' '; PART]))]);
        let waiting = stream::once(async move {
            arrived.add_permits(1);
            std::future::pending().await
        });
        app.post("/api/v1/projects/ADA/pages")
            .token(&ada)
            .body("application/json", Body::from_stream(sent.chain(waiting)))
            .send()
    };
    let save = |user: &TestUser, key: &str, characters: usize| {
        app.post(&format!("/api/v1/projects/{key}/pages"))
            .token(user)
            .json(json!({ "title": "Long", "body": "x".repeat(characters) }))
            .send()
    };
    // Five of these are nearly all that one person may have.
    let holders = join_all((0..5).map(|_| slow()));
    let scenario = async {
        let _all = arrived.acquire_many(5).await.unwrap();
        let refused = save(&ada, "ADA", 1_900_000).await;
        refused.assert_status(503);
        assert!(refused.header("retry-after").is_some());
        // Small ones of the same person, large ones of others, signing on,
        // health checks, and archives, which are not held.
        save(&ada, "ADA", 1_000).await.assert_status(201);
        save(&grace, "GRA", 199_000).await.assert_status(201);
        app.get("/healthz").send().await.assert_status(200);
        let login = app
            .post("/api/v1/auth/login")
            .json(json!({ "username": "ada", "password": "wrong" }))
            .header("x-requested-with", "oxidocket")
            .send()
            .await;
        assert_eq!(login.status, 401, "{}", login.text());
        let archive = app
            .post("/api/v1/projects/import")
            .token(&ada)
            .body(
                "multipart/form-data; boundary=b",
                format!(
                    "--b\r\ncontent-disposition: form-data; name=\"file\"; filename=\"a.zip\"\r\n\r\n{}\r\n--b--\r\n",
                    "x".repeat(20_000_000)
                ),
            )
            .send()
            .await;
        // It was read, and is no archive.
        let status = archive.status.as_u16();
        assert!(matches!(status, 400 | 422), "{status}: {}", archive.text());
    };
    tokio::select! {
        _ = holders => panic!("a stalled request was answered"),
        () = scenario => {}
    }
    // They are gone, and with them what they held.
    save(&ada, "ADA", 199_000).await.assert_status(201);
}

/// The share of large bodies for people who are not signed on is for SAML
/// responses alone. Everywhere else, a request without a credential is refused
/// before its body is read, but for the routes that need no credential, and
/// those take only what is free.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn strangers_send_large_bodies_only_to_saml(pool: PgPool) {
    const PART: usize = 16 * 1024;
    const PARTS: usize = 6;
    let app = TestApp::new(pool);
    let ask = async |method: Method, path: &str, content_type: &str| {
        let read = Arc::new(AtomicUsize::new(0));
        let counter = read.clone();
        let parts = stream::iter(0..PARTS).map(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok::<_, std::io::Error>(Bytes::from(vec![b' '; PART]))
        });
        let res = app
            .request(method, path)
            .header("x-requested-with", "oxidocket")
            .body(content_type, Body::from_stream(parts))
            .send()
            .await;
        (read.load(Ordering::Relaxed), res.status.as_u16())
    };
    let mut readers = Vec::new();
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    for (template, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            let Ok(method) = method.to_uppercase().parse::<Method>() else {
                continue;
            };
            let Some(content) = op["requestBody"]["content"].as_object() else {
                continue;
            };
            let name = op["operationId"].as_str().unwrap().to_owned();
            let content_type = content.keys().next().unwrap();
            let (read, status) = ask(method, &fill_path(template), content_type).await;
            if read > 0 {
                readers.push((name, read, status));
            } else {
                // 400: an id in the address that is none.
                assert!(matches!(status, 400 | 401), "{name}: {status}");
            }
        }
    }
    readers.sort_unstable();
    // The fifth part is the first that is not free.
    let refused = |name: &str| (name.to_owned(), 5_usize, 413_u16);
    assert_eq!(
        readers,
        [
            refused("acceptInvitation"),
            refused("cancelSsoLogin"),
            refused("completeSsoLogin"),
            refused("ldapLogin"),
            refused("login"),
            refused("lookUpInvitation"),
            ("samlAcs".to_owned(), PARTS, 422),
            refused("signup"),
        ]
    );
    assert_eq!(
        ask(Method::POST, "/mcp", "application/json").await,
        (0, 401)
    );
}
