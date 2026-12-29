// SPDX-License-Identifier: MPL-2.0

//! How far a token reaches into personal spaces: not at all, unless
//! `spaces.include` was switched on for it, and never by the hour that an
//! administrator has in a space they opened. The tools have the same rule (see
//! `mcp_pages.rs`), and `spaces.rs` tests that hidden and missing look alike.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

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

/// The API's documentation says of every path in a project whether it takes a
/// personal space, and whether also by name.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_docs_say_how_to_name_a_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let ada = app.in_person(&w.ada).await;
    let (id, name) = (text(&w.spaces[0], "id"), text(&w.spaces[0], "name"));
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let paths = spec["paths"].as_object().unwrap();
    let mut named = 0;
    for (path, operations) in paths {
        let Some(rest) = path.strip_prefix("/api/v1/projects/{key}") else {
            continue;
        };
        // (Of one member it is as of the list of them.)
        let list = rest.split("/{").next().unwrap();
        let docs = &paths[&format!("/api/v1/projects/{{key}}{list}")];
        if docs["get"].is_null() {
            continue;
        }
        let mut takes = Vec::new();
        for space in [id, "~me", &format!("~{name}")] {
            let res = get(&app, &ada, &format!("/projects/{space}{list}")).await;
            takes.push(res.status != 404);
        }
        named += usize::from(takes[1]);
        for (method, operation) in operations.as_object().unwrap() {
            let mut parameters = operation["parameters"].as_array().unwrap().iter();
            let key = parameters.find(|p| p["name"] == "key").unwrap();
            let words = text(key, "description");
            let says = [
                words.contains("personal project"),
                words.contains("`~me`"),
                words.contains("`~<name>`"),
            ];
            assert_eq!(says[..], takes[..], "{method} {path}: {words}");
        }
    }
    assert_eq!(named, 3, "the lists of pages");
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
        assert!(create.text().contains("does not include personal projects"));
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
    let unread = async |by: &TestUser| app.unread(by).await;
    assert_eq!((unread(&ada).await, unread(&full).await), (2, 2));
    assert_eq!(unread(&plain).await, 0);

    let mut heard = async |expected: &str| {
        for stream in &mut streams {
            let (kind, event) = stream.next().await;
            let about = ["space_id", "page_id"].map(|k| event["data"][k].is_string());
            assert!(event["data"].get("unread").is_none(), "{event}");
            let got = format!("{kind} {about:?}");
            assert_eq!(got, expected);
        }
    };
    // The space is opened, renamed, and Ada is mentioned in Bob's again.
    let space = text(&w.spaces[0], "id");
    let path = format!("/admin/spaces/{space}/access");
    made(&app, &root, &path, json!({ "reason": "ticket 7" })).await;
    heard("notification.created [true, false]").await;
    let den = json!({ "name": "den" });
    send(&app, &ada, Method::PATCH, "/me/space", den)
        .await
        .assert_status(200);
    heard("space.updated [true, false]").await;
    let path = format!("/projects/{}/pages", text(&w.spaces[1], "id"));
    let body = json!({ "title": "More", "body": "@ada" });
    made(&app, &w.bob, &path, body).await;
    run_jobs(&app).await;
    heard("notification.created [false, true]").await;
    // Then in the project: all that the limited token hears of.
    let body = json!({ "title": "News", "body": "@ada" });
    made(&app, &w.bob, "/projects/DOC/pages", body).await;
    run_jobs(&app).await;
    heard("notification.created [false, true]").await;
    let (kind, event) = limited.next().await;
    assert_eq!(kind, "notification.created", "{event}");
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
    assert_eq!(event["data"], json!({ "ids": news }));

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

const EMAIL: &str = "find.me@example.com";

/// Traces of the spaces of [`World`] that administrators read: Ada's was opened
/// for a reason and a page of hers has two versions and the address [`EMAIL`],
/// one moved from the project DOC to Bob's (after it was in the trash) and one
/// the other way.
struct Traces {
    /// An administrator, signed on, and their tokens.
    person: TestUser,
    plain: TestUser,
    full: TestUser,
    /// The page that is in Bob's space now.
    moved: Value,
}

async fn traces(app: &TestApp, w: &World) -> Traces {
    let root = app.admin("root").await;
    let person = app.in_person(&root).await;
    let scopes = ["read", "write", "admin"];
    let plain = app.key_with(&root, &scopes, &[]).await;
    let full = app.key_with(&root, &scopes, &INCLUDED).await;
    let space = text(&w.spaces[0], "id");
    let path = format!("/admin/spaces/{space}/access");
    let reason = json!({ "reason": format!("{WORD}: {EMAIL} asked") });
    made(app, &person, &path, reason).await;
    let path = format!("/pages/{}", text(&w.pages[0], "id"));
    for (version, body) in [
        (1, format!("{WORD} {EMAIL}")),
        (2, format!("{EMAIL} again")),
    ] {
        let body = json!({ "version": version, "body": body });
        send(app, &w.ada, Method::PATCH, &path, body)
            .await
            .assert_status(200);
    }
    let contact = json!({ "title": "Contact", "body": EMAIL });
    made(app, &w.bob, "/projects/DOC/pages", contact).await;
    let theirs = format!("/projects/{}/pages", text(&w.spaces[1], "id"));
    let moved = made(
        app,
        &w.bob,
        "/projects/DOC/pages",
        json!({ "title": "Out" }),
    )
    .await;
    let back = made(app, &w.bob, &theirs, json!({ "title": "In" })).await;
    let trashed = format!("/pages/{}", text(&moved, "id"));
    send(app, &w.bob, Method::DELETE, &trashed, Value::Null)
        .await
        .assert_status(204);
    post(app, &w.bob, &format!("{trashed}/restore"), json!({}))
        .await
        .assert_status(200);
    for (page, to) in [(&moved, text(&w.spaces[1], "id")), (&back, "DOC")] {
        let path = format!("/pages/{}/move", text(page, "id"));
        let body = json!({ "project": to, "parent_id": null });
        post(app, &w.bob, &path, body).await.assert_status(200);
    }
    run_jobs(app).await;
    Traces {
        person,
        plain,
        full,
        moved,
    }
}

/// The log says who has a space and who opened it, which a token that does not
/// include spaces is not shown. That something may be missing it is told always.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_audit_log_leaves_out_personal_spaces(pool: PgPool) {
    let app = TestApp::new(pool);
    let empty = app.admin("early").await;
    let early = app.key_with(&empty, &["read", "admin"], &[]).await;
    let list = "/admin/audit?limit=200";
    let nothing_yet = get(&app, &early, list).await.json;
    assert_eq!(nothing_yet["personal_spaces_included"], false);
    let w = world(&app).await;
    let t = traces(&app, &w).await;

    let of_spaces = |e: &Value| {
        !e["space_owner_id"].is_null()
            || e["target_type"] == "space"
            || !e["data"]["other_side"].is_null()
            || w.spaces.iter().any(|s| s["id"] == e["project_id"])
    };
    let all = get(&app, &t.person, list).await.json;
    let all_items = all["items"].as_array().unwrap().clone();
    let mut kinds: Vec<&str> = all_items
        .iter()
        .filter(|e| of_spaces(e))
        .map(|e| text(e, "action"))
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(
        kinds,
        [
            "page.move_in",
            "page.move_out",
            "project.member_added",
            "space.create",
            "space.open"
        ]
    );
    for by in [&t.person, &t.full] {
        let seen = get(&app, by, list).await.json;
        assert_eq!(seen["personal_spaces_included"], true);
        assert_eq!(seen["items"], all["items"]);
    }
    let seen = get(&app, &t.plain, list).await.json;
    assert_eq!(seen["personal_spaces_included"], false);
    let expected: Vec<&Value> = all_items.iter().filter(|e| !of_spaces(e)).collect();
    let items = seen["items"].as_array().unwrap();
    let ids = |items: &[&Value]| -> Vec<Value> { items.iter().map(|e| e["id"].clone()).collect() };
    assert_eq!(ids(&items.iter().collect::<Vec<_>>()), ids(&expected));
    // Where a page of the project is now is not said either.
    let moved = items
        .iter()
        .filter(|e| e["target_id"] == t.moved["id"])
        .collect::<Vec<_>>();
    assert_eq!(moved.len(), 2, "to the trash and back");
    assert!(moved.iter().all(|e| e["target_name"].is_null()));

    // Asked for, there is nothing, as for a space that does not exist.
    let space = text(&w.spaces[0], "id");
    for filter in [
        "action=space.".to_owned(),
        "target_type=space".into(),
        format!("project_id={space}"),
        format!("target_id={space}"),
        "action=page.move".into(),
    ] {
        let path = format!("/admin/audit?{filter}");
        let seen = get(&app, &t.plain, &path).await.json;
        let none = json!({ "items": [], "next_cursor": null, "personal_spaces_included": false });
        assert_eq!(seen, none, "{filter}");
        let seen = get(&app, &t.full, &path).await.json;
        assert!(!seen["items"].as_array().unwrap().is_empty(), "{filter}");
    }

    let facets = get(&app, &t.plain, "/admin/audit/facets").await.json;
    assert_eq!(facets["personal_spaces_included"], false);
    let count = |facets: &Value, list: &str| -> i64 {
        let facets = facets[list].as_array().unwrap().iter();
        facets.map(|f| f["count"].as_i64().unwrap()).sum()
    };
    for list in ["actions", "target_types"] {
        assert_eq!(
            usize::try_from(count(&facets, list)).unwrap(),
            expected.len()
        );
        let told = facets[list].to_string().to_lowercase();
        assert!(
            !told.contains("space") && !told.contains("personal"),
            "{told}"
        );
    }
    let facets = get(&app, &t.person, "/admin/audit/facets").await.json;
    assert_eq!(facets["personal_spaces_included"], true);
    assert_eq!(
        usize::try_from(count(&facets, "actions")).unwrap(),
        all_items.len()
    );

    for (format, head) in [
        ("ndjson", "{\"personal_spaces_included\":false}\n"),
        (
            "csv",
            "id,at,actor_id,actor_username,action,target_type,target_id,project_id,data,\
             space_owner_id,personal_spaces_included\r\n",
        ),
    ] {
        let path = format!("/admin/audit/export?format={format}");
        let res = get(&app, &t.plain, &path).await;
        assert!(res.text().starts_with(head), "{format}");
        let name = res.header("content-disposition").unwrap();
        assert!(name.contains("-without-personal-spaces"), "{name}");
        // (The log also has the filter of each export, such as `space.` below.)
        for hidden in ["space.open", "space.create", "other_side", space] {
            assert!(!res.text().contains(hidden), "{format}: {hidden}");
        }
        // Also when there is nothing to export.
        let none = get(&app, &t.plain, &format!("{path}&action=space.")).await;
        assert_eq!(none.text(), head);
        let res = get(&app, &t.person, &path).await;
        assert!(!res.text().starts_with(head));
        assert!(res.text().contains("space.open") && res.text().contains("other_side"));
        let name = res.header("content-disposition").unwrap();
        assert!(!name.contains("without"), "{name}");
    }

    // What someone who may know of spaces exported can name one, so nothing of it
    // is shown.
    let path = format!("/admin/audit/export?target_type=space&target_id={space}");
    get(&app, &t.person, &path).await.assert_status(200);
    get(&app, &t.plain, "/admin/audit/export?action=page.").await;
    let exports = "/admin/audit?action=audit.export&limit=2";
    let seen = get(&app, &t.person, exports).await.json;
    let filter = &seen["items"][1]["data"]["in_personal_spaces"]["filter"];
    assert_eq!(filter["target_id"], space);
    let seen = get(&app, &t.plain, exports).await.json;
    assert_eq!(seen["items"][0]["data"]["filter"]["action"], "page.");
    assert!(seen["items"][1]["data"].get("filter").is_none(), "{seen}");
    assert!(!seen.to_string().contains(space), "{seen}");
    let file = get(&app, &t.plain, "/admin/audit/export").await;
    assert!(!file.text().contains(space));

    // Each sign of a space is enough: its owner's account or the space itself
    // can be gone, and then the others are missing.
    let owner = w.ada.id.to_string();
    let plain_before = get(&app, &t.plain, list).await.json["items"].clone();
    for (action, target_type, project, data, owner) in [
        ("page.update", "page", None, json!({}), Some(&owner)),
        ("other.change", "space", None, json!({}), None),
        ("space.other", "user", None, json!({}), None),
        (
            "page.other",
            "page",
            None,
            json!({ "other_side": {} }),
            None,
        ),
        ("project.other", "project", Some(space), json!({}), None),
    ] {
        sqlx::query(
            "INSERT INTO audit_log (action, target_type, target_id, project_id, data, space_owner_id)
             VALUES ($1, $2, $3, $4::uuid, $5, $6::uuid)",
        )
        .bind(action)
        .bind(target_type)
        .bind(space)
        .bind(project)
        .bind(data)
        .bind(owner)
        .execute(&app.state.db)
        .await
        .unwrap();
        let seen = get(&app, &t.plain, list).await.json;
        assert_eq!(seen["items"], plain_before, "{action}");
        let newest = get(&app, &t.person, list).await.json["items"][0].clone();
        assert_eq!(newest["action"], action);
        // What a space is called is not for the log, whoever reads it.
        assert!(newest["target_name"].is_null(), "{newest}");
    }
}

/// A search for personal data that is silently incomplete would be dangerous,
/// and where the address is in someone's space is not for such a token.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_address_in_a_personal_space_is_not_shown_but_erased(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let t = traces(&app, &w).await;
    let find = async |by: &TestUser, email: &str| {
        let res = post(&app, by, "/admin/pi/find", json!({ "email": email })).await;
        res.assert_status(200);
        res.json
    };
    // The page, its older version, the reason, and the page of the project.
    for by in [&t.person, &t.full] {
        let found = find(by, EMAIL).await;
        assert_eq!(found["personal_spaces_included"], true);
        let mut places: Vec<&str> = found["owners"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| text(o, "owner_table"))
            .collect();
        places.dedup();
        assert_eq!(places, ["page_versions", "pages", "space_access"]);
        assert!(found["count"].as_i64().unwrap() >= 4, "{found}");
    }
    // A reason is about a space, whatever else is known of it.
    sqlx::query("UPDATE pi_values SET project_id = NULL WHERE owner_table = 'space_access'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let found = find(&t.plain, EMAIL).await;
    assert_eq!(found["personal_spaces_included"], false);
    // The page of the project and its version.
    let outside = 2;
    assert_eq!(found["count"], outside);
    assert_eq!(found["exact"], outside);
    let owners = found["owners"].as_array().unwrap();
    assert_eq!(owners.len(), 2);
    assert!(owners.iter().all(|o| o["project_key"] == "DOC"), "{found}");
    // That spaces were left out is in the log, not that nothing was in them.
    let log = get(&app, &t.person, "/admin/audit?action=pi.find&limit=1")
        .await
        .json;
    let data = &log["items"][0]["data"];
    assert_eq!(data["found"], outside, "{log}");
    assert_eq!(data["personal_spaces_included"], false);
    assert!(data.get("in_personal_spaces").is_none(), "{log}");
    // The same where there is nothing to leave out.
    let found = find(&t.plain, "nobody@example.com").await;
    assert_eq!(found["personal_spaces_included"], false);
    assert_eq!(found["count"], 0);

    // Erasing is for the person whose address it is, so it is done everywhere.
    // The numbers leave spaces out, and the answer says so, always the same.
    let path = format!("/projects/{}/pages", text(&w.spaces[0], "id"));
    let glued = json!({ "title": "Glued", "body": format!("{EMAIL}.Thanks") });
    made(&app, &w.ada, &path, glued).await;
    let before = find(&t.person, EMAIL).await;
    let number = |v: &Value, field: &str| v[field].as_i64().unwrap();
    let (exact, aliases) = (number(&before, "exact"), number(&before, "aliases"));
    assert!(exact >= outside + 3 && aliases >= 1, "{before}");
    let erase = async |by: &TestUser, email: &str, include_aliases: bool| {
        let body = json!({ "email": email, "include_aliases": include_aliases });
        let res = post(&app, by, "/admin/pi/erase", body).await;
        res.assert_status(200);
        res.json
    };
    let answer = |exact: i64, aliases: i64, kept: i64, counted: bool| {
        json!({ "kind": "email", "erased": exact + aliases, "exact": exact, "aliases": aliases,
            "attachments_not_searched": 0,
            "aliases_kept": kept, "invitations": 0, "personal_spaces_erased": true,
            "personal_spaces_counted": counted })
    };
    assert_eq!(
        erase(&t.plain, EMAIL, false).await,
        answer(outside, 0, 0, false)
    );
    let nobody = erase(&t.plain, "nobody@example.com", false).await;
    assert_eq!(nobody, answer(0, 0, 0, false));
    let after = find(&t.person, EMAIL).await;
    assert_eq!(
        (&after["exact"], number(&after, "aliases")),
        (&json!(0), aliases)
    );
    assert_eq!(
        erase(&t.full, EMAIL, true).await,
        answer(0, aliases, 0, true)
    );
    assert_eq!(find(&t.person, EMAIL).await["count"], 0);

    // The log has all numbers, but shows those of spaces only to who may know.
    let log = async |by: &TestUser, action: &str| {
        let path = format!("/admin/audit?limit=200&action={action}");
        get(&app, by, &path).await.json["items"].clone()
    };
    // The newest first: with aliases, of nobody, and of the address.
    let entry = log(&t.person, "pi.erase").await[2].clone();
    assert_eq!(
        (&entry["data"]["erased"], &entry["data"]["exact"]),
        (&json!(outside), &json!(outside))
    );
    assert_eq!(
        entry["data"]["in_personal_spaces"],
        json!({ "erased": exact - outside, "exact": exact - outside, "aliases": 0, "aliases_kept": aliases })
    );
    let sentence = text(&entry, "summary").to_owned();
    assert!(sentence.contains(&format!("({exact} stored")), "{sentence}");
    let entry = log(&t.plain, "pi.erase").await[2].clone();
    assert!(text(&entry, "summary").contains("(2 stored"), "{entry}");
    for action in ["pi.erase", "pi.find"] {
        let seen = log(&t.person, action).await.to_string();
        assert!(seen.contains("in_personal_spaces"), "{action}: {seen}");
        let seen = log(&t.plain, action).await.to_string();
        assert!(!seen.contains("in_personal_spaces"), "{action}: {seen}");
        let path = format!("/admin/audit/export?action={action}");
        let seen = get(&app, &t.plain, &path).await.text();
        assert!(seen.contains(action), "{seen}");
        assert!(!seen.contains("in_personal_spaces"), "{action}: {seen}");
    }
}

/// Operations that change something and name no project, page or space, nor
/// answer with what is in one. A new one belongs here, or in [`ABOUT_SPACES`]
/// with a test of its own.
const WITHOUT_SPACES: &str = "
    acceptInvitation addSprintIssues addWatcher applyImport cancelAdminJob cancelJob
    cancelSsoLogin changePassword completeSprint completeSsoLogin createAuthProvider
    createComment createFilter createInvitation createIssueLink createProject createSprint
    createToken createUser deleteAuthProvider deleteBoard deleteComment deleteEmailSettings
    deleteFilter deleteImport deleteIssue deleteIssueLink deleteSprint exportInstance
    exportProjects ldapLogin linkUserIdentity login logout lookUpInvitation moveCard planImport
    putNotificationSettings putPreferences rankCards rankIssue removeSprintIssues removeWatcher
    resendInvitation resetUserPassword retryJob revokeAllTokens revokeAnySession
    revokeInvitation revokeSession revokeToken revokeUserSessions revokeUserToken samlAcs
    searchIssues sendTestEmail setBoardColumns signup starFilter startSprint testAuthProvider
    unlinkUserIdentity unlockUser unstarFilter updateAuthProvider updateAuthSettings
    updateBoard updateComment updateEmailSettings updateFilter updateInstanceSettings
    updateIssue updateMe updateSprint updateToken updateUser uploadInstanceImport
    uploadJiraImport uploadProjectImport";

/// Those that can reach a space by something else than its address: each has a
/// test above (`createMySpace` and `updateMySpace` for the owner's own), or in
/// `token_reach_files.rs`.
const ABOUT_SPACES: [&str; 9] = [
    "createMySpace",
    "deleteAttachment",
    "erasePersonalInformation",
    "exportMySpace",
    "findPersonalInformation",
    "markNotificationsRead",
    "recordRecentIssue",
    "requestAttachmentPreview",
    "updateMySpace",
];

/// A body with which `operation`, which changes something at an address, gets as
/// far as looking for what is there.
fn valid_body(operation: &str, user: Uuid) -> Value {
    let color = "#336699";
    match operation {
        "createBoard" => json!({ "name": "x", "kind": "kanban" }),
        "createIssueType" => json!({ "name": "x", "icon": "bug", "color": color }),
        "createStatus" => json!({ "name": "x", "category": "todo", "color": color }),
        "createIssue" => json!({ "summary": "x" }),
        "bulkUpdateIssues" => json!({ "issues": ["DOC-1"], "changes": { "priority": "low" } }),
        "createPage" => json!({ "title": "x" }),
        "updatePage" => json!({ "version": 1, "title": "x" }),
        "movePage" => json!({ "parent_id": null }),
        "updateProject" | "updateIssueType" | "updateStatus" => json!({ "name": "x" }),
        "addProjectMember" => json!({ "user_id": user, "role": "viewer" }),
        "updateProjectMember" => json!({ "role": "viewer" }),
        "openSpaceAsAdmin" => json!({ "reason": "Someone asked for it" }),
        "reassignSpace" => json!({ "user_id": user }),
        "setWorkflowTransitions" => json!({ "restricted": false, "transitions": [] }),
        "reorderStatuses" => json!({ "status_ids": [user] }),
        _ => json!({}),
    }
}

/// Every operation of the API, with the token of an administrator who has access
/// to spaces in person: reading shows no trace of one, and an address of
/// something in a space gives the answer of one of nothing. A query that forgets
/// the reach shows up here, and a new operation that is not declared.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn no_operation_forgets_the_reach(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let t = traces(&app, &w).await;
    // In person they also have a space of their own, shared ones and notices.
    let path = format!("/projects/{}/members", text(&w.spaces[1], "id"));
    let member = json!({ "user_id": t.person.id, "role": "member" });
    post(&app, &w.bob, &path, member).await.assert_status(201);
    let body = json!({ "title": format!("{WORD} own"), "body": "@root" });
    let own = made(&app, &t.person, "/me/space", json!({ "name": "zqxden" })).await;
    for (by, space) in [(&t.person, &own), (&w.bob, &w.spaces[1])] {
        let path = format!("/projects/{}/pages", text(space, "id"));
        made(&app, by, &path, body.clone()).await;
    }
    run_jobs(&app).await;

    let mut sentinels = vec![WORD.to_owned(), "zqxden".into()];
    for (thing, fields) in [(&w.spaces, vec!["id"]), (&w.pages, vec!["id", "short_id"])] {
        for one in thing {
            sentinels.extend(fields.iter().map(|f| text(one, f).to_owned()));
        }
    }
    sentinels.push(text(&own, "id").to_owned());
    sentinels.push(text(&t.moved, "short_id").to_owned());
    let short = text(&w.pages[1], "short_id");
    let query = |path: &str| match path {
        "/search" | "/search/pages" => format!("?q={WORD}&kinds=issues,projects,pages"),
        "/search/issues" | "/search/facets" | "/search/validate" => "?oql=".to_owned(),
        "/search/suggest" => "?q=project%20%3D%20&cursor=10".to_owned(),
        "/references" => format!("?pages={short}"),
        "/pages/resolve" => format!("?path={}", text(&w.pages[1], "path")),
        "/me/space/name" => "?name=bob".to_owned(),
        "/admin/audit" | "/notifications" | "/admin/jobs" => "?limit=200".to_owned(),
        "/spaces" => "?own=true".to_owned(),
        _ => String::new(),
    };
    let space = text(&w.spaces[1], "id");
    let page = text(&w.pages[1], "id");
    let nothing = Uuid::now_v7().to_string();
    // Of something in a space, or of nothing.
    let address = |path: &str, real: bool| {
        let of = |id: &str| if real { id.to_owned() } else { nothing.clone() };
        let id = if path.starts_with("/admin/spaces/") {
            of(space)
        } else if path.starts_with("/users/") || path.starts_with("/admin/users/") {
            w.bob.id.to_string()
        } else {
            nothing.clone()
        };
        let path = path
            .replace("{key}", &of(space))
            .replace("{page}", &of(page))
            .replace("{name}", if real { "bob" } else { "nobody" })
            .replace("{version}", "1")
            .replace("{user_id}", &w.ada.id.to_string())
            .replace("{id}", &id);
        common::fill_path(&path)
    };
    let shows = |res: &TestResponse| {
        // A search repeats what was asked for.
        let all = res.text().replace(&format!("\"query\":\"{WORD}\""), "");
        sentinels.iter().find(|s| all.contains(s.as_str())).cloned()
    };

    let without: Vec<&str> = WITHOUT_SPACES.split_whitespace().collect();
    let mut undeclared = Vec::new();
    let mut leaks = Vec::new();
    let (mut told, mut compared) = (Vec::new(), 0);
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    for (template, item) in spec["paths"].as_object().unwrap() {
        let template = template.strip_prefix("/api/v1").unwrap_or(template);
        for (method, op) in item.as_object().unwrap() {
            let Ok(method) = method.to_uppercase().parse::<Method>() else {
                continue;
            };
            let name = op["operationId"].as_str().unwrap();
            let in_place = ["{key}", "{page}", "{name}", "/admin/spaces/"]
                .iter()
                .any(|p| template.contains(p));
            let reads = method == Method::GET;
            let body = if reads || method == Method::DELETE {
                Value::Null
            } else {
                valid_body(name, w.ada.id)
            };
            // It does not end; `notifications_about_spaces_need_the_grant`.
            if name == "streamEvents" {
                continue;
            }
            if in_place {
                let ask = async |real: bool| {
                    let path = format!("{}{}", address(template, real), query(template));
                    send(&app, &t.plain, method.clone(), &path, body.clone()).await
                };
                let (hidden, missing) = (ask(true).await, ask(false).await);
                if (hidden.status, hidden.text()) != (missing.status, missing.text()) {
                    leaks.push(format!("{name}: {} {}", hidden.status, hidden.text()));
                }
                // Access must be what refused it, not the body: a new operation
                // needs one in `valid_body`.
                if !matches!(missing.status.as_u16(), 403 | 404) && !reads {
                    leaks.push(format!("{name} did not look for it: {}", missing.text()));
                }
                compared += 1;
            } else if !reads {
                if without.contains(&name) == ABOUT_SPACES.contains(&name) {
                    undeclared.push(name.to_owned());
                }
                continue;
            }
            if reads {
                let path = format!("{}{}", address(template, true), query(template));
                let res = send(&app, &t.plain, Method::GET, &path, Value::Null).await;
                if let Some(trace) = shows(&res) {
                    leaks.push(format!("{name} shows {trace}: {}", res.text()));
                }
                let res = send(&app, &t.person, Method::GET, &path, Value::Null).await;
                if shows(&res).is_some() {
                    told.push(name.to_owned());
                }
            }
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    assert!(undeclared.is_empty(), "not declared: {undeclared:?}");
    assert!(compared > 40, "only {compared} addresses compared");
    // That there was something to see, for the same person signed on.
    for name in [
        "listAuditLog",
        "exportAuditLog",
        "listAllSpaces",
        "listSpaces",
        "getMySpace",
        "getSpace",
        "getPage",
        "listPages",
        "listTopPages",
        "listPageVersions",
        "resolvePage",
        "resolveReferences",
        "searchPages",
        "quickSearch",
        "listNotifications",
    ] {
        assert!(told.iter().any(|t| t == name), "{name}: {told:?}");
    }
}

/// Many mentions by one person share an entry, one for each project: for a token
/// there is none about a space, and those of projects are as they were.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn shared_entries_about_spaces_need_the_grant(pool: PgPool) {
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let plain = app.key_with(&w.ada, &["read"], &[]).await;
    let full = app.key_with(&w.ada, &["read"], &INCLUDED).await;
    let mention = async |project: &str| {
        let path = format!("/projects/{project}/pages");
        made(&app, &w.bob, &path, json!({ "title": "m", "body": "@ada" })).await;
        run_jobs(&app).await;
    };
    // One more than are shown alone, then in turn.
    for _ in 0..=MAX_UNREAD {
        mention("DOC").await;
    }
    let space = text(&w.spaces[1], "id");
    for project in [space, "DOC", space, "DOC", space] {
        mention(project).await;
    }
    let inbox = async |by: &TestUser| -> Vec<Value> {
        let res = get(&app, by, "/notifications?limit=100").await;
        res.json["items"].as_array().unwrap().clone()
    };
    let is_shared = |entry: &Value| entry["more_pages_count"].as_i64().unwrap() > 0;
    let all = inbox(&full).await;
    let shared: Vec<Value> = all.iter().filter(|e| is_shared(e)).cloned().collect();
    assert_eq!(shared.len(), 2, "one for each project: {shared:?}");
    let spaced = |e: &Value| {
        let e = e.to_string();
        w.spaces.iter().any(|s| e.contains(text(s, "id")))
    };
    assert_eq!(shared.iter().filter(|e| spaced(e)).count(), 1);
    let limited = inbox(&plain).await;
    assert!(!limited.iter().any(spaced));
    let expected: Vec<Value> = all.into_iter().filter(|e| !spaced(e)).collect();
    let ids = |list: &[Value]| list.iter().map(|e| e["id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids(&limited), ids(&expected));
    let one = |list: &[Value]| list.iter().find(|e| is_shared(e)).cloned();
    assert_eq!(one(&limited), one(&expected));
}
