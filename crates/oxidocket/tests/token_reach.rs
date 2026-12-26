// SPDX-License-Identifier: MPL-2.0

//! How far a token reaches into personal spaces: not at all, unless
//! `spaces.include` was switched on for it, and never by the hour that an
//! administrator has in a space they opened. The tools have the same rule (see
//! `mcp_pages.rs`), and `spaces.rs` tests that hidden and missing look alike.
#![allow(clippy::unwrap_used)]

mod common;
mod portability_support;
mod work_support;

use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, own_pool};
use oxidocket::{
    auth::{Reach, Viewer},
    search::guard,
};
use portability_support::run_jobs;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{add_member, create_project, listen, open};

/// In the title or the text of every page in a space here.
const WORD: &str = "zqxdiary";
const INCLUDED: [&str; 1] = ["spaces.include"];

async fn send(
    app: &TestApp,
    by: &TestUser,
    method: Method,
    path: &str,
    body: Value,
) -> TestResponse {
    let req = app.request(method, &format!("/api/v1{path}")).token(by);
    if body.is_null() { req } else { req.json(body) }
        .send()
        .await
}

async fn get(app: &TestApp, by: &TestUser, path: &str) -> TestResponse {
    send(app, by, Method::GET, path, Value::Null).await
}

async fn post(app: &TestApp, by: &TestUser, path: &str, body: Value) -> TestResponse {
    send(app, by, Method::POST, path, body).await
}

/// What a `post` created.
async fn made(app: &TestApp, by: &TestUser, path: &str, body: Value) -> Value {
    let res = post(app, by, path, body).await;
    res.assert_status(201);
    res.json.clone()
}

fn text<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap()
}

/// Ada, with a space of her own, one that Bob shares with her and one that
/// Cy opened to everyone. Each has a page that links to a page of the project
/// DOC, mentions Ada, and was viewed by her.
struct World {
    ada: TestUser,
    bob: TestUser,
    /// By id: `~me` first.
    spaces: Vec<Value>,
    pages: Vec<Value>,
    doc: Value,
}

async fn world(app: &TestApp) -> World {
    let ada = app.user("ada").await;
    let bob = app.user("bob").await;
    let cy = app.user("cy").await;
    create_project(app, &bob, "DOC").await;
    add_member(app, "DOC", &bob, &ada, "admin").await;
    let doc = made(app, &bob, "/projects/DOC/pages", json!({ "title": "Plan" })).await;
    let link = format!("{WORD} @ada [plan](/p/{})", text(&doc, "short_id"));
    let (mut spaces, mut pages) = (Vec::new(), Vec::new());
    for (owner, visibility) in [(&ada, "private"), (&bob, "private"), (&cy, "internal")] {
        let s = made(app, owner, "/me/space", json!({ "visibility": visibility })).await;
        if owner.id == bob.id {
            add_member(app, text(&s, "id"), owner, &ada, "member").await;
        }
        let path = format!("/projects/{}/pages", text(&s, "id"));
        let body = json!({ "title": format!("{WORD} {}", owner.username), "body": link });
        let p = made(app, owner, &path, body).await;
        post(app, &ada, "/search/recent", json!({ "page": p["id"] }))
            .await
            .assert_status(204);
        spaces.push(s);
        pages.push(p);
    }
    run_jobs(app).await;
    World {
        ada,
        bob,
        spaces,
        pages,
        doc,
    }
}

/// Every way to a space or to what is in it, for a token of its owner and of
/// those it is shared with.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_token_finds_no_personal_space_unless_they_are_included(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let plain = app.key_with(&w.ada, &["read", "write"], &[]).await;
    let full = app.key_with(&w.ada, &["read", "write"], &INCLUDED).await;

    let mut single = vec!["/projects/~me/pages/top".to_owned()];
    for (s, p) in w.spaces.iter().zip(&w.pages) {
        let (space, name) = (text(s, "id"), text(s, "name"));
        let (id, short, path) = (text(p, "id"), text(p, "short_id"), text(p, "path"));
        // As in an old link: by the names in it.
        let slugs = path.rsplit_once('-').unwrap().0;
        single.extend([
            format!("/spaces/{name}"),
            format!("/projects/{space}/pages"),
            format!("/projects/{space}/pages/top"),
            format!("/projects/~{name}/pages"),
            format!("/projects/{space}/mentionable"),
            format!("/search/pages?q={WORD}&project={space}"),
            format!("/search/pages?q={WORD}&project=~{name}"),
            format!("/pages/{id}"),
            format!("/pages/{short}"),
            format!("/pages/{id}/children"),
            format!("/pages/{id}/versions"),
            format!("/pages/{id}/versions/1"),
            format!("/pages/{id}/backlinks"),
            format!("/pages/resolve?path={path}"),
            format!("/pages/resolve?path={slugs}"),
        ]);
    }
    single.push(format!("/projects/{}/members", text(&w.spaces[0], "id")));
    single.push(format!(
        "/projects/{}/pages/trash",
        text(&w.spaces[0], "id")
    ));
    for path in &single {
        get(&app, &full, path).await.assert_status(200);
        let res = get(&app, &plain, path).await;
        res.assert_status(404);
        assert!(!res.text().contains(WORD), "{path}");
    }
    for topic in [
        format!("project:{}", text(&w.spaces[0], "id")),
        format!("page:{}", text(&w.pages[0], "id")),
    ] {
        assert_eq!(open(&app, Some(&plain), &topic).await.0, 404);
        assert_eq!(open(&app, Some(&full), &topic).await.0, 200);
    }

    // Lists do not have them.
    let shorts: Vec<&str> = w.pages.iter().map(|p| text(p, "short_id")).collect();
    for (path, list, count) in [
        ("/spaces".to_owned(), "items", 2),
        ("/spaces?own=true".into(), "items", 3),
        ("/spaces?own=true&shared_with=me".into(), "items", 2),
        ("/spaces?own=true&q=b".into(), "items", 1),
        (format!("/search?q={WORD}&kinds=pages"), "pages", 3),
        (format!("/search/pages?q={WORD}"), "items", 3),
        ("/search/recent".into(), "pages", 3),
        ("/search/recent".into(), "order", 3),
        (
            format!("/references?pages={}", shorts.join(",")),
            "pages",
            3,
        ),
        (
            format!("/pages/{}/backlinks", text(&w.doc, "id")),
            "items",
            3,
        ),
        ("/notifications".into(), "items", 2),
    ] {
        let len = async |by: &TestUser| {
            let res = get(&app, by, &path).await;
            res.assert_status(200);
            res.json[list].as_array().unwrap().len()
        };
        assert_eq!(len(&full).await, count, "{path} {list}");
        assert_eq!(len(&plain).await, 0, "{path} {list}");
    }

    // Changes: as if there was nothing to change.
    let space = text(&w.spaces[0], "id");
    let page = text(&w.pages[0], "id");
    for (method, path, body) in [
        (
            Method::PATCH,
            "/me/space".to_owned(),
            json!({ "name": "den" }),
        ),
        (
            Method::POST,
            format!("/projects/{space}/pages"),
            json!({ "title": "x" }),
        ),
        (
            Method::POST,
            format!("/projects/{space}/members"),
            json!({ "user_id": w.bob.id, "role": "viewer" }),
        ),
        (
            Method::PATCH,
            format!("/pages/{page}"),
            json!({ "version": 1, "title": "x" }),
        ),
        (
            Method::POST,
            format!("/pages/{}/move", text(&w.doc, "id")),
            json!({ "project": "~me", "parent_id": null }),
        ),
        (
            Method::POST,
            "/search/recent".to_owned(),
            json!({ "page": page }),
        ),
        (Method::DELETE, format!("/pages/{page}"), Value::Null),
    ] {
        let res = send(&app, &plain, method.clone(), &path, body.clone()).await;
        if path.ends_with("/move") {
            assert_eq!(res.json["errors"]["project"][0], "no such project");
        } else {
            res.assert_status(404);
        }
        let res = send(&app, &full, method, &path, body).await;
        assert!(res.status.is_success(), "{path}: {}", res.text());
    }
}

/// Whether they have a space or not: they are not told.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_token_is_not_told_whether_there_is_a_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let none = app.user("dan").await;
    let mut answers = Vec::new();
    for owner in [&w.ada, &none] {
        let key = app.key_with(owner, &["write", "read"], &[]).await;
        let own = get(&app, &key, "/me/space").await;
        assert_eq!(
            (own.status.as_u16(), text(&own.json, "type")),
            (404, "no_space")
        );
        let create = post(&app, &key, "/me/space", json!({})).await;
        create.assert_status(403);
        assert!(create.text().contains("does not include personal spaces"));
        // Ada's own name is hers to use, and Dan's is his.
        let name = format!("/me/space/name?name={}", owner.username);
        let name = get(&app, &key, &name).await;
        name.assert_status(403);
        let taken = get(&app, &key, "/me/space/name?name=bob").await;
        answers.push([own, create, name, taken].map(|r| r.json["detail"].clone()));
    }
    assert_eq!(answers[0], answers[1]);
}

/// What waits for someone about a space is not for a token: nor in the count,
/// nor when it marks everything read.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn notifications_about_spaces_need_the_grant(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let root = app.in_person(&app.admin("root").await).await;
    let ada = app.in_person(&w.ada).await;
    let plain = app.key_with(&w.ada, &["read", "write"], &[]).await;
    let full = app.key_with(&w.ada, &["read", "write"], &INCLUDED).await;
    listen(&app).await;
    let topic = format!("user:{}", w.ada.id);
    let follow = async |by: &TestUser| {
        let (_, mut stream, _) = open(&app, Some(by), &topic).await;
        assert_eq!(stream.next().await.0, "ready");
        stream
    };
    let mut streams = [follow(&ada).await, follow(&full).await];
    let mut limited = follow(&plain).await;
    let unread = async |by: &TestUser| {
        let res = get(&app, by, "/notifications/unread-count").await;
        res.json["unread"].as_i64().unwrap()
    };
    assert_eq!((unread(&ada).await, unread(&full).await), (2, 2));
    assert_eq!(unread(&plain).await, 0);

    let mut heard = async |expected: &str| {
        for stream in &mut streams {
            let (kind, event) = stream.next().await;
            let about = ["space_id", "page_id"].map(|k| event["data"][k].is_string());
            let got = format!("{kind} {about:?} {}", event["data"]["unread"]);
            assert_eq!(got, expected);
        }
    };
    // The space is opened, renamed, and Ada is mentioned in Bob's again.
    let space = text(&w.spaces[0], "id");
    let path = format!("/admin/spaces/{space}/access");
    made(&app, &root, &path, json!({ "reason": "ticket 7" })).await;
    heard("notification.created [true, false] 3").await;
    let den = json!({ "name": "den" });
    send(&app, &ada, Method::PATCH, "/me/space", den)
        .await
        .assert_status(200);
    heard("space.updated [true, false] null").await;
    let path = format!("/projects/{}/pages", text(&w.spaces[1], "id"));
    let body = json!({ "title": "More", "body": "@ada" });
    made(&app, &w.bob, &path, body).await;
    run_jobs(&app).await;
    heard("notification.created [false, true] 4").await;
    // Then in the project: all that the limited token hears of.
    let body = json!({ "title": "News", "body": "@ada" });
    made(&app, &w.bob, "/projects/DOC/pages", body).await;
    run_jobs(&app).await;
    heard("notification.created [false, true] 5").await;
    let (kind, event) = limited.next().await;
    assert_eq!(
        (kind.as_str(), &event["data"]["unread"]),
        ("notification.created", &json!(1))
    );
    assert_eq!((unread(&full).await, unread(&plain).await), (5, 1));

    // One of each kind, read by the owner: the token hears of what it knows.
    let inbox = get(&app, &ada, "/notifications").await.json;
    let ids = |about: &str| -> Vec<Value> {
        let items = inbox["items"].as_array().unwrap().iter();
        items
            .filter(|n| match about {
                "space" => !n["space"].is_null(),
                _ => n["page"]["title"] == about,
            })
            .map(|n| n["id"].clone())
            .collect()
    };
    let (opened, news) = (ids("space"), ids("News"));
    let read = json!({ "ids": opened });
    let res = post(&app, &plain, "/notifications/read", read.clone()).await;
    assert_eq!(res.json, json!({ "marked": 0, "unread": 1 }));
    let res = post(&app, &ada, "/notifications/read", read).await;
    assert_eq!(res.json, json!({ "marked": 1, "unread": 4 }));
    let both = json!({ "ids": [opened[0], news[0]] });
    let res = post(&app, &ada, "/notifications/read", both).await;
    assert_eq!(res.json, json!({ "marked": 1, "unread": 3 }));
    let (kind, event) = limited.next().await;
    assert_eq!(kind, "notifications.read");
    assert_eq!(event["data"], json!({ "ids": news, "unread": 0 }));

    // All of them, as far as it knows.
    let res = post(&app, &plain, "/notifications/read", json!({ "all": true })).await;
    assert_eq!(res.json, json!({ "marked": 0, "unread": 0 }));
    assert_eq!(unread(&ada).await, 3);
}

/// An administrator opens a space in person. Their tokens neither do that nor
/// get in with them, whatever is switched on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_administrators_hour_is_not_for_tokens(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let root = app.admin("root").await;
    let person = app.in_person(&root).await;
    let plain = app.key_with(&root, &["read", "write", "admin"], &[]).await;
    let full = app
        .key_with(&root, &["read", "write", "admin"], &INCLUDED)
        .await;
    let (space, page) = (text(&w.spaces[0], "id"), text(&w.pages[0], "id"));
    let access = format!("/admin/spaces/{space}/access");
    let reason = json!({ "reason": "ticket 7" });
    for key in [&plain, &full] {
        post(&app, key, &access, reason.clone())
            .await
            .assert_status(403);
    }
    made(&app, &person, &access, reason).await;
    let name = text(&w.spaces[0], "name");
    for path in [
        format!("/pages/{page}"),
        format!("/projects/{space}/pages/top"),
        format!("/spaces/{name}"),
        format!("/projects/{space}/mentionable"),
    ] {
        get(&app, &person, &path).await.assert_status(200);
        for key in [&plain, &full] {
            get(&app, key, &path).await.assert_status(404);
        }
    }
    // Cy's is open to everyone, also to a token that includes spaces.
    let found = async |by: &TestUser, path: &str, list: &str| {
        let res = get(&app, by, path).await;
        res.assert_status(200);
        res.json[list].as_array().unwrap().len()
    };
    let search = format!("/search/pages?q={WORD}");
    for (path, list) in [(search.as_str(), "items"), ("/spaces", "items")] {
        assert_eq!(found(&person, path, list).await, 2, "{path}");
        assert_eq!(found(&full, path, list).await, 1, "{path}");
        assert_eq!(found(&plain, path, list).await, 0, "{path}");
    }
    // Which spaces there are is for administrators to know, and so for a token
    // that includes them. It is not told of the hour.
    let listed = get(&app, &full, "/admin/spaces").await.json;
    let listed = listed["items"].as_array().unwrap().clone();
    assert_eq!(listed.len(), 3);
    assert!(listed.iter().all(|s| s["access_expires_at"].is_null()));
    assert_eq!(found(&plain, "/admin/spaces", "items").await, 0);
    let give = format!("/admin/spaces/{space}/owner");
    let to = json!({ "user_id": root.id });
    post(&app, &plain, &give, to.clone())
        .await
        .assert_status(404);
    post(&app, &full, &give, to).await.assert_status(409);
}

/// What a token does not reach cannot influence its searches either (see
/// `search::guard`): it is a restricted caller as soon as there is a space.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_token_searches_as_someone_from_whom_things_are_hidden(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let s = made(&app, &ada, "/me/space", json!({})).await;
    let space: Uuid = text(&s, "id").parse().unwrap();
    for (reach, projects, restricted) in [
        (Reach::InPerson, vec![space], false),
        (Reach::Token, vec![space], false),
        (Reach::None, vec![], true),
    ] {
        let viewer = Viewer {
            user_id: ada.id,
            reach,
        };
        let mut tx = app.db().begin().await.unwrap();
        let scope = guard::page_scope(&mut tx, viewer, None).await.unwrap();
        assert_eq!((scope.projects, scope.restricted), (projects, restricted));
        let bitmaps: String = sqlx::query_scalar("SELECT current_setting('enable_bitmapscan')")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(bitmaps == "off", restricted, "{reach:?}");
    }
}
