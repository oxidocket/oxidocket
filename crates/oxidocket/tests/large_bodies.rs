// SPDX-License-Identifier: MPL-2.0

//! What large request bodies and answers may cost: many small values are refused before
//! anything is made of them, the longest honest request of each route passes,
//! nobody can lock others out with large bodies or answers, and only the route for SAML
//! responses reads one of someone who is not signed on.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    http::Method,
};
use common::{TestApp, TestUser, fill_path};
use futures_util::{StreamExt, future::join_all, stream};
use oxidocket::answers::{Limits, Rooms};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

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

/// And that share is one person's: more SAML responses at a time are refused,
/// and nobody who is signed on notices.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn strangers_share_the_part_of_one_person(pool: PgPool) {
    const LARGE: usize = 250_000;
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let arrived = Arc::new(Semaphore::new(0));
    let path = format!("/api/v1/auth/saml/{}/acs", Uuid::now_v7());
    let send = |then_wait: bool| {
        let arrived = arrived.clone();
        let sent = stream::iter([Ok::<_, std::io::Error>(Bytes::from(vec![b' '; LARGE]))]);
        let waiting = stream::iter(then_wait.then_some(())).then(move |()| {
            arrived.add_permits(1);
            std::future::pending()
        });
        app.post(&path)
            .body(
                "application/x-www-form-urlencoded",
                Body::from_stream(sent.chain(waiting)),
            )
            .send()
    };
    // 16 MiB, without what is free of each.
    let many = u32::try_from((16 << 20) / (LARGE - 64 * 1024)).unwrap();
    let holders = join_all((0..many).map(|_| send(true)));
    let scenario = async {
        let _all = arrived.acquire_many(many).await.unwrap();
        send(false).await.assert_status(503);
        let project = json!({ "key": "ADA", "name": "x", "description": "y".repeat(9_000) });
        let created = app.post("/api/v1/projects").token(&ada).json(project);
        created.send().await.assert_status(201);
    };
    tokio::select! {
        done = holders => panic!("answered: {:?}", done.first().map(common::TestResponse::text)),
        () = scenario => {}
    }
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

/// Others hold all the memory for large answers: what is short still comes, a
/// list is shorter but complete, and only one long text has to wait. Then it is
/// free again.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn large_answers_lock_nobody_out(pool: PgPool) {
    let mut app = TestApp::new(pool);
    let limits = Limits {
        patience: Duration::from_millis(100),
        ..Limits::default()
    };
    app.state.answers = Rooms::new(limits);
    app.router = oxidocket::app::build(&app.state);
    let ada = app.user("ada").await;
    app.post("/api/v1/projects")
        .token(&ada)
        .json(json!({ "key": "OXI", "name": "Oxi" }))
        .send()
        .await
        .assert_status(201);
    let create = async |path: &str, body: Value| {
        let res = app
            .post(&format!("/api/v1{path}"))
            .token(&ada)
            .json(body)
            .send()
            .await;
        res.assert_status(201);
        res.json
    };
    let page = |body: String| json!({ "title": "Page", "body": body });
    let long = create("/projects/OXI/pages", page("x".repeat(100_000))).await;
    let short = create("/projects/OXI/pages", page("x".repeat(50_000))).await;
    let texts: Vec<String> = (0..5)
        .map(|n| n.to_string() + &"x".repeat(39_999))
        .collect();
    for text in &texts {
        let new = json!({ "summary": "Issue", "description": text });
        create("/projects/OXI/issues", new).await;
        create("/issues/OXI-1/comments", json!({ "body": text })).await;
    }
    let new = json!({ "key": "LNG", "name": "Long" });
    create("/projects", new).await;
    let new = json!({ "summary": "Issue", "description": "😀".repeat(100_000) });
    create("/projects/LNG/issues", new).await;
    let longest = "/projects/LNG/issues?include=description";
    let get = async |path: &str| app.get(&format!("/api/v1{path}")).token(&ada).send().await;
    let read = async |id: &Value| get(&format!("/pages/{}", id["id"].as_str().unwrap())).await;
    let key = app
        .mcp_key(&ada, &["pages.read", "issues.search", "pages.search"])
        .await;
    let tool = async |name: &str, arguments: Value| {
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": arguments } });
        let res = app
            .post("/mcp")
            .token(&key)
            .header("accept", "application/json, text/event-stream")
            .json(call)
            .send()
            .await;
        res.assert_status(200);
        res.json["result"].clone()
    };
    let lists = [
        ("/projects/OXI/issues?include=description", "description", 5),
        (
            "/search/issues?oql=project%20%3D%20OXI%20ORDER%20BY%20key&include=description",
            "description",
            5,
        ),
        ("/issues/OXI-1/comments?limit=200", "body", 5),
        ("/issues/OXI-1/activity?limit=200", "body", 6),
    ];
    let list = async |path: &str, field: &str| {
        let (mut found, mut pages, mut cursor) = (Vec::new(), 0, String::new());
        loop {
            let res = get(&format!("{path}{cursor}")).await;
            res.assert_status(200);
            pages += 1;
            for item in res.json["items"].as_array().unwrap() {
                found.push(item[field].as_str().unwrap_or_default().to_owned());
            }
            match res.json["next_cursor"].as_str() {
                Some(next) => cursor = format!("&cursor={next}"),
                None => return (found, pages),
            }
        }
    };

    let mut others = Vec::new();
    while let Ok(room) = app.state.answers.tool(Uuid::now_v7()).await {
        others.push(room);
    }
    assert_eq!(others.len(), 8);
    read(&short).await.assert_status(200);
    let refused = read(&long).await;
    refused.assert_status(503);
    assert!(refused.header("retry-after").is_some());
    for (path, field, entries) in lists {
        let (found, pages) = list(path, field).await;
        let with_text: Vec<&String> = found.iter().filter(|t| !t.is_empty()).collect();
        assert_eq!(with_text, texts.iter().collect::<Vec<_>>(), "{path}");
        assert_eq!((found.len(), pages), (entries, 5), "{path}");
    }
    // A list whose first text is very long is like that text.
    get(longest).await.assert_status(503);
    let id = json!({ "page": long["id"] });
    let busy = tool("get_page", id.clone()).await;
    assert_eq!(busy["isError"], true);
    assert!(busy.to_string().contains("try again"), "{busy}");
    let found = tool("search_pages", json!({ "query": "Page" })).await;
    assert_eq!(found["isError"], false, "{found}");

    others.clear();
    read(&long).await.assert_status(200);
    get(longest).await.assert_status(200);
    for (path, field, entries) in lists {
        let (found, pages) = list(path, field).await;
        assert_eq!((found.len(), pages), (entries, 1), "{path}");
    }
    assert_eq!(tool("get_page", id).await["isError"], false);
}

/// Browsers and most clients take compressed answers. Long ones go through all
/// layers then, whole, and give their room back, also if the client stops early.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn long_answers_arrive_compressed(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    // Not to be compressed much, so that it comes in many parts.
    let text = |bytes: usize| -> String {
        let ids = std::iter::repeat_with(|| Uuid::new_v4().to_string());
        ids.take(bytes / 36).collect()
    };
    let create = async |path: &str, body: Value| {
        let res = app
            .post(&format!("/api/v1{path}"))
            .token(&ada)
            .json(body)
            .send()
            .await;
        res.assert_status(201);
        res.json
    };
    create("/projects", json!({ "key": "OXI", "name": "Oxi" })).await;
    let page = json!({ "title": "Page", "body": text(190_000) });
    let page = create("/projects/OXI/pages", page).await;
    let page = page["id"].as_str().unwrap().to_owned();
    let new = json!({ "summary": "Issue", "description": text(90_000) });
    create("/projects/OXI/issues", new).await;
    for _ in 0..3 {
        create("/issues/OXI-1/comments", json!({ "body": text(45_000) })).await;
    }
    let key = app.mcp_key(&ada, &["issues.read"]).await;
    let ask = |path: &str, encoding: &str| {
        let req = if path == "/mcp" {
            let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "get_issue", "arguments": { "issue": "OXI-1" } } });
            app.post("/mcp")
                .token(&key)
                .header("accept", "application/json, text/event-stream")
                .json(call)
        } else {
            app.get(&format!("/api/v1{path}")).token(&ada)
        };
        req.header("accept-encoding", encoding)
    };
    for path in [
        &format!("/pages/{page}"),
        &format!("/pages/{page}/versions/1"),
        "/issues/OXI-1",
        "/issues/OXI-1/comments",
        "/issues/OXI-1/activity",
        "/projects/OXI/issues?include=description",
        "/mcp",
    ] {
        let plain = ask(path, "identity").send().await;
        plain.assert_status(200);
        assert!(plain.bytes.len() > 80_000, "{path}: {}", plain.bytes.len());
        let gzip = ask(path, "gzip").send().await;
        gzip.assert_status(200);
        assert_eq!(gzip.header("content-encoding"), Some("gzip"), "{path}");
        let mut unpacked = Vec::new();
        std::io::Read::read_to_end(
            &mut flate2::read::GzDecoder::new(&gzip.bytes[..]),
            &mut unpacked,
        )
        .unwrap();
        assert!(unpacked == plain.bytes, "{path}");
        // Brotli takes megabytes for each answer.
        for (offered, given) in [("br", None), ("br, gzip;q=0.1", Some("gzip"))] {
            let res = ask(path, offered).send().await;
            res.assert_status(200);
            assert_eq!(res.header("content-encoding"), given, "{path}");
        }
    }
}
