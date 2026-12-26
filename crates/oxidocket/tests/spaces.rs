// SPDX-License-Identifier: MPL-2.0

//! Personal spaces: names, roles, sharing, what administrators can do, and
//! that nothing about them shows where it should not.
#![allow(clippy::unwrap_used)]

mod common;
mod log_support;
mod portability_support;
mod work_support;

use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, fill_path, own_pool};
use log_support::Logs;
use oxidocket::pages::trash;
use portability_support::{apply_import, drop_instance, export, fresh_instance, run_jobs, upload};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{SseReader, add_member, assert_invalid, create_project, listen, open};

const SENTINEL: &str = "zqxsentinel";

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

async fn patch(app: &TestApp, by: &TestUser, path: &str, body: Value) -> TestResponse {
    send(app, by, Method::PATCH, path, body).await
}

fn text<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or_else(|| panic!("{field}: {v}"))
}

fn id(v: &Value) -> &str {
    text(v, "id")
}

#[track_caller]
fn assert_code(res: &TestResponse, status: u16, code: &str) {
    res.assert_status(status);
    assert_eq!(res.json["type"], code, "{}", res.text());
}

async fn space(app: &TestApp, by: &TestUser, body: Value) -> Value {
    let res = post(app, by, "/me/space", body).await;
    res.assert_status(201);
    res.json.clone()
}

async fn share(app: &TestApp, by: &TestUser, s: &Value, with: &TestUser, role: &str) {
    add_member(app, id(s), by, with, role).await;
}

async fn page(app: &TestApp, by: &TestUser, project: &str, title: &str) -> Value {
    let path = format!("/projects/{project}/pages");
    let res = post(app, by, &path, json!({ "title": title })).await;
    res.assert_status(201);
    res.json.clone()
}

async fn switch(app: &TestApp, root: &TestUser, on: bool) {
    let body = json!({ "personal_spaces_enabled": on });
    patch(app, root, "/admin/settings", body)
        .await
        .assert_status(200);
}

async fn set_active(app: &TestApp, root: &TestUser, who: &TestUser, on: bool) {
    let body = json!({ "is_active": on });
    patch(app, root, &format!("/users/{}", who.id), body)
        .await
        .assert_status(200);
}

async fn ask(app: &TestApp, admin: &TestUser, s: &Value) -> TestResponse {
    let path = format!("/admin/spaces/{}/access", id(s));
    post(app, admin, &path, json!({ "reason": "ticket 7" })).await
}

async fn end_access(app: &TestApp) {
    sqlx::query("UPDATE space_access SET expires_at = now() - interval '1 second'")
        .execute(app.db())
        .await
        .unwrap();
}

/// As if the account had been deactivated `days` ago.
async fn gone_for(app: &TestApp, who: &TestUser, days: f64) {
    let changed = sqlx::query(
        "UPDATE users SET deactivated_at = now() - make_interval(secs => $2 * 86400)
          WHERE id = $1 AND NOT is_active",
    )
    .bind(who.id)
    .bind(days)
    .execute(app.db())
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}

async fn give(app: &TestApp, admin: &TestUser, s: &Value, to: &TestUser) -> TestResponse {
    let path = format!("/admin/spaces/{}/owner", id(s));
    post(app, admin, &path, json!({ "user_id": to.id })).await
}

async fn role(app: &TestApp, who: &TestUser, s: &Value) -> Option<String> {
    sqlx::query_scalar("SELECT project_role_of($1, $2, 'in_person')")
        .bind(who.id)
        .bind(id(s).parse::<Uuid>().unwrap())
        .fetch_one(app.db())
        .await
        .unwrap()
}

/// Everything a client can compare, but for the id of the request.
fn fingerprint(res: &TestResponse) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut headers: Vec<(String, String)> = res
        .headers
        .iter()
        .filter(|(name, _)| *name != "x-request-id")
        .map(|(name, value)| (name.to_string(), format!("{value:?}")))
        .collect();
    headers.sort();
    (res.status.as_u16(), headers, res.bytes.clone())
}

/// Ada's private space, shared with a member and a viewer.
struct World {
    ada: TestUser,
    mem: TestUser,
    vic: TestUser,
    out: TestUser,
    root: TestUser,
    space: Value,
}

async fn world(app: &TestApp) -> World {
    let ada = app.user("ada").await;
    let mem = app.user("mem").await;
    let vic = app.user("vic").await;
    let out = app.user("out").await;
    let root = app.admin("root1").await;
    // By a session, as an administrator can open a space only in person.
    let root = app.in_person(&root).await;
    let s = space(app, &ada, json!({})).await;
    share(app, &ada, &s, &mem, "member").await;
    share(app, &ada, &s, &vic, "viewer").await;
    World {
        ada,
        mem,
        vic,
        out,
        root,
        space: s,
    }
}

// --------------------------------------------------------------------- roles

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn roles_in_a_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let s = &w.space;
    let roles = async || {
        let mut out = Vec::new();
        for who in [&w.ada, &w.mem, &w.vic, &w.out, &w.root] {
            out.push(role(&app, who, s).await.unwrap_or_else(|| "-".into()));
        }
        out.join(" ")
    };
    assert_eq!(roles().await, "admin member viewer - -");
    // Administrators: an hour, to read.
    ask(&app, &w.root, s).await.assert_status(201);
    assert_eq!(roles().await, "admin member viewer - viewer");
    // Not once they are none.
    let admin = async |on: bool| {
        sqlx::query("UPDATE users SET is_admin = $2 WHERE id = $1")
            .bind(w.root.id)
            .bind(on)
            .execute(app.db())
            .await
            .unwrap();
    };
    admin(false).await;
    assert_eq!(roles().await, "admin member viewer - -");
    admin(true).await;
    // Everyone who is signed on.
    let open = json!({ "visibility": "internal" });
    patch(&app, &w.ada, "/me/space", open)
        .await
        .assert_status(200);
    end_access(&app).await;
    assert_eq!(roles().await, "admin member viewer viewer viewer");
    // Without an active owner it can only be read.
    set_active(&app, &w.root, &w.ada, false).await;
    assert_eq!(roles().await, "- viewer viewer viewer viewer");
    set_active(&app, &w.root, &w.ada, true).await;
    assert_eq!(roles().await, "admin member viewer viewer viewer");
    switch(&app, &w.root, false).await;
    assert_eq!(roles().await, "viewer - - - -");
    // A stored value that is no boolean means the default, as in the application.
    sqlx::query(
        "UPDATE instance_settings SET settings = settings || '{\"personal_spaces_enabled\": 0}'",
    )
    .execute(app.db())
    .await
    .unwrap();
    assert_eq!(roles().await, "admin member viewer viewer viewer");
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(w.ada.id)
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(roles().await, "- viewer viewer viewer viewer");
}

/// The rule for team projects is the one of migration 0301.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn roles_in_a_team_project_are_as_before(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = work_support::team(&app, "SEC").await;
    let root = app.admin("root1").await;
    let gone = app.admin("gone").await;
    let open = create_project(&app, &t.admin, "OPN").await;
    patch(
        &app,
        &t.admin,
        "/projects/OPN",
        json!({ "visibility": "internal" }),
    )
    .await
    .assert_status(200);
    set_active(&app, &root, &gone, false).await;
    for on in [true, false] {
        switch(&app, &root, on).await;
        for (who, sec, opn) in [
            (&t.admin, Some("admin"), Some("admin")),
            (&t.member, Some("member"), Some("viewer")),
            (&t.viewer, Some("viewer"), Some("viewer")),
            (&t.outsider, None, Some("viewer")),
            (&root, Some("admin"), Some("admin")),
            (&gone, None, None),
        ] {
            assert_eq!(role(&app, who, &t.project).await.as_deref(), sec);
            assert_eq!(role(&app, who, &open).await.as_deref(), opn);
        }
    }
}

// ----------------------------------------------------------------- the spaces

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_starts_private_and_named_after_its_owner(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("Ada").await;
    let bob = app.user("bob").await;
    assert_code(&get(&app, &ada, "/me/space").await, 404, "no_space");
    let change = patch(&app, &ada, "/me/space", json!({ "name": "x1" })).await;
    assert_code(&change, 404, "no_space");
    let s = space(&app, &ada, json!({})).await;
    assert_eq!(
        (
            text(&s, "name"),
            text(&s, "visibility"),
            text(&s, "my_role")
        ),
        ("Ada", "private", "admin")
    );
    assert_eq!(s["owner"]["username"], "Ada");
    assert_eq!(s["read_only"], Value::Null);
    assert_eq!(get(&app, &ada, "/me/space").await.json, s);
    assert_eq!(get(&app, &ada, "/spaces/ADA").await.json, s);
    let again = post(&app, &ada, "/me/space", json!({ "name": "other" })).await;
    assert_code(&again, 409, "space_exists");
    // The failed one took no name.
    let other = space(
        &app,
        &bob,
        json!({ "name": "other", "visibility": "internal" }),
    )
    .await;
    assert_eq!(text(&other, "visibility"), "internal");
    // Its pages are found by its name.
    let p = page(&app, &ada, id(&s), "Diary").await;
    assert_eq!(p["project"]["key"], Value::Null);
    assert_eq!(p["project"]["kind"], "personal");
    assert_eq!(p["project"]["name"], "Personal space");
    assert_eq!(p["space"], json!({ "name": "Ada" }));
    let path = format!("/u/Ada/diary-{}", text(&p, "short_id"));
    assert_eq!(text(&p, "path"), path);
    for link in [path.as_str(), "/u/ada/diary"] {
        let found = get(&app, &ada, &format!("/pages/resolve?path={link}")).await;
        assert_eq!(found.json["id"], p["id"], "{link}");
        let hidden = get(&app, &bob, &format!("/pages/resolve?path={link}")).await;
        hidden.assert_status(404);
    }
    // Links with the old name work for the id at their end.
    patch(&app, &ada, "/me/space", json!({ "name": "lovelace" }))
        .await
        .assert_status(200);
    let old = get(&app, &ada, &format!("/pages/resolve?path={path}")).await;
    assert_eq!(
        text(&old.json, "path"),
        format!("/u/lovelace/diary-{}", text(&p, "short_id"))
    );
}

/// Every operation on spaces, on Ada's, with who may do it: `me` works on the
/// caller's own, `seen` for whoever can open it, `admin` for administrators.
fn operations(s: &Value) -> Vec<(Method, String, Value, &'static str)> {
    let at = |rest: &str| format!("/admin/spaces/{}/{rest}", id(s));
    vec![
        (
            Method::GET,
            "/me/space/name?name=ada-2".into(),
            Value::Null,
            "all",
        ),
        (Method::GET, "/me/space".into(), Value::Null, "me"),
        (Method::PATCH, "/me/space".into(), json!({}), "me"),
        (Method::POST, "/me/space".into(), json!({}), "me"),
        (Method::GET, "/spaces".into(), Value::Null, "all"),
        (Method::GET, "/spaces/ada".into(), Value::Null, "seen"),
        (Method::GET, "/admin/spaces".into(), Value::Null, "admin"),
        (
            Method::POST,
            at("access"),
            json!({ "reason": "r" }),
            "admin",
        ),
        (
            Method::POST,
            at("owner"),
            json!({ "user_id": Uuid::now_v7() }),
            "admin",
        ),
    ]
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_operation_checks_who_asks(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let ops = operations(&w.space);
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let documented = spec["paths"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|ops| ops.as_object().unwrap().values())
        .filter(|op| op["tags"] == json!(["spaces"]))
        .count();
    assert_eq!(documented, ops.len(), "the table is complete");
    let people = [
        (&w.ada, "ada"),
        (&w.mem, "mem"),
        (&w.vic, "vic"),
        (&w.out, "out"),
        (&w.root, "root"),
    ];
    for (method, path, body, min) in ops {
        let anonymous = app
            .request(method.clone(), &format!("/api/v1{path}"))
            .send()
            .await;
        anonymous.assert_status(401);
        for (who, name) in people {
            let status = send(&app, who, method.clone(), &path, body.clone())
                .await
                .status
                .as_u16();
            let expected: &[u16] = match (min, name, method.as_str()) {
                ("me", "ada", "POST") => &[409],
                ("me", "ada", _) | ("all", ..) | ("seen", "ada" | "mem" | "vic", _) => &[200],
                ("me", _, "POST") => &[201],
                ("me" | "seen", ..) => &[404],
                // Its owner is active, so it cannot be given away.
                ("admin", "root", "POST") => &[201, 409],
                ("admin", "root", _) => &[200],
                _ => &[403],
            };
            assert!(
                expected.contains(&status),
                "{name}: {method} {path}: {status}"
            );
        }
    }
}

/// What each person can do with the pages and the people of a space.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_is_shared_with_people(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let (s, base) = (&w.space, format!("/projects/{}", id(&w.space)));
    let p = page(&app, &w.ada, id(s), "Top").await;
    let one = format!("/pages/{}", id(&p));
    let members = format!("{base}/members");
    let status = async |by: &TestUser, method: Method, path: &str, body: Value| {
        send(&app, by, method, path, body).await.status.as_u16()
    };
    ask(&app, &w.root, s).await.assert_status(201);
    for (who, read, write, manage) in [
        (&w.ada, 200, 201, 200),
        (&w.mem, 200, 201, 403),
        (&w.vic, 200, 403, 403),
        (&w.root, 200, 403, 403),
        (&w.out, 404, 404, 404),
    ] {
        let name = &who.username;
        assert_eq!(
            status(who, Method::GET, &members, Value::Null).await,
            manage,
            "{name}: who it is shared with"
        );
        for path in [&one, &format!("{base}/pages")] {
            assert_eq!(
                status(who, Method::GET, path, Value::Null).await,
                read,
                "{name} {path}"
            );
        }
        let new = json!({ "title": "n" });
        let created = status(who, Method::POST, &format!("{base}/pages"), new).await;
        assert_eq!(created, write, "{name}");
        let change = json!({ "role": "member" });
        let person = format!("{members}/{}", w.mem.id);
        assert_eq!(
            status(who, Method::PATCH, &person, change).await,
            manage,
            "{name}"
        );
    }
    // The owner is not among the members, and stays the only admin.
    let people = get(&app, &w.ada, &members).await.json;
    assert_eq!(people.as_array().unwrap().len(), 2);
    let add = async |who: &TestUser, role: &str| {
        let body = json!({ "user_id": who.id, "role": role });
        post(&app, &w.ada, &members, body).await
    };
    assert_invalid(&add(&w.out, "admin").await, "role");
    assert_invalid(&add(&w.ada, "viewer").await, "user_id");
    let up = json!({ "role": "admin" });
    let res = patch(&app, &w.ada, &format!("{members}/{}", w.mem.id), up).await;
    assert_invalid(&res, "role");
    // An administrator it is shared with has that role, not a visitor's.
    add(&w.root, "member").await.assert_status(201);
    assert_eq!(role(&app, &w.root, s).await.as_deref(), Some("member"));
    // People can leave.
    let me = format!("{members}/{}", w.vic.id);
    assert_eq!(status(&w.vic, Method::DELETE, &me, Value::Null).await, 204);
    assert_eq!(status(&w.vic, Method::GET, &one, Value::Null).await, 404);
}

/// The pages of a space have files like all others, for the people in it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_has_files(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let files = format!("/projects/{}/attachments", id(&w.space));
    let up = async |who: &TestUser| {
        app.post(&format!("/api/v1{files}?name=a"))
            .token(who)
            .body("", b"a file".to_vec())
            .send()
            .await
    };
    up(&w.out).await.assert_status(404);
    up(&w.root).await.assert_status(404);
    up(&w.vic).await.assert_status(403);
    let file = up(&w.mem).await;
    file.assert_status(201);
    let content = file.json["content_url"].as_str().unwrap();
    let reads = async |who: &TestUser| app.get(content).token(who).send().await.status.as_u16();
    assert_eq!((reads(&w.mem).await, reads(&w.ada).await), (200, 404));
    for (who, status) in [(&w.ada, 200), (&w.vic, 200), (&w.out, 404), (&w.root, 404)] {
        for list in ["usage", "unused"] {
            get(&app, who, &format!("{files}/{list}"))
                .await
                .assert_status(status);
        }
    }

    let body = json!({ "title": "Files", "body": format!("![x]({content})") });
    post(
        &app,
        &w.mem,
        &format!("/projects/{}/pages", id(&w.space)),
        body,
    )
    .await
    .assert_status(201);
    assert_eq!((reads(&w.ada).await, reads(&w.vic).await), (200, 200));
    assert_eq!((reads(&w.out).await, reads(&w.root).await), (404, 404));

    // Deleted by the owner. That is nothing for administrators to read about.
    let file = format!("/attachments/{}", id(&file.json));
    let res = send(&app, &w.ada, Method::DELETE, &file, Value::Null).await;
    res.assert_status(204);
    let logged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action LIKE 'attachment%'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(logged, 0);

    // While spaces are off, the owner can only read.
    switch(&app, &w.root, false).await;
    let res = up(&w.ada).await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "personal_spaces_off");
    up(&w.mem).await.assert_status(404);
}

/// A space is no project, not even for its owner.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_is_not_a_project(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    create_project(&app, &w.ada, "SEC").await;
    let at = |rest: &str| format!("/projects/{}{rest}", id(&w.space));
    for (method, path, body) in [
        (Method::GET, at(""), Value::Null),
        (Method::PATCH, at(""), json!({ "tickets_enabled": true })),
        (Method::DELETE, at(""), Value::Null),
        (Method::POST, at("/export"), Value::Null),
        (
            Method::POST,
            "/projects/export".into(),
            json!({ "projects": [id(&w.space)] }),
        ),
        (Method::GET, at("/issue-types"), Value::Null),
        (Method::POST, at("/issues"), json!({ "summary": "x" })),
        (Method::GET, at("/boards"), Value::Null),
    ] {
        for who in [&w.ada, &w.mem, &w.root, &w.out] {
            send(&app, who, method.clone(), &path, body.clone())
                .await
                .assert_status(404);
        }
    }
    // Lists and searches of projects.
    for (path, items) in [
        ("/projects?archived=true", "items"),
        ("/search?q=personal", "projects"),
    ] {
        let res = get(&app, &w.ada, path).await;
        res.assert_status(200);
        assert!(!res.text().contains("Personal"), "{}", res.text());
        assert!(res.json[items].is_array(), "{}", res.text());
    }
    let of_mem = get(
        &app,
        &w.root,
        &format!("/admin/users/{}/projects", w.mem.id),
    )
    .await;
    assert_eq!(of_mem.json["items"], json!([]));
    // Somebody's private space does not make an administrator's search a
    // restricted one.
    let scope = async |who: &TestUser| {
        let mut tx = app.db().begin().await.unwrap();
        oxidocket::search::guard::scope(&mut tx, who.id)
            .await
            .unwrap()
    };
    assert!(!scope(&w.root).await.restricted);
    assert_eq!(scope(&w.root).await.all_projects.len(), 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn shared_spaces_are_listed(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let zoe = app.user("zoe").await;
    space(
        &app,
        &zoe,
        json!({ "name": "Zen", "visibility": "internal" }),
    )
    .await;
    space(&app, &w.mem, json!({})).await;
    let names = async |by: &TestUser, query: &str| {
        let res = get(&app, by, &format!("/spaces{query}")).await;
        res.assert_status(200);
        let items = res.json["items"].as_array().unwrap().clone();
        let names: Vec<String> = items.iter().map(|s| text(s, "name").to_owned()).collect();
        (names.join(" "), res.json["next_cursor"].clone())
    };
    assert_eq!(names(&w.mem, "").await.0, "Zen ada", "newest first");
    assert_eq!(names(&w.mem, "?shared_with=me").await.0, "ada");
    assert_eq!(names(&w.out, "").await.0, "Zen");
    assert_eq!(names(&w.mem, "?q=ZO").await.0, "Zen", "by its owner");
    let (first, cursor) = names(&w.mem, "?limit=1").await;
    assert_eq!(first, "Zen");
    let next = format!("?limit=1&cursor={}", cursor.as_str().unwrap());
    assert_eq!(names(&w.mem, &next).await, ("ada".into(), Value::Null));
    // A search goes on where the page before ended, over any number of names.
    sqlx::query(
        "WITH new AS (INSERT INTO projects (id, kind, key, name, visibility, tickets_enabled)
                      SELECT gen_random_uuid(), 'personal', '~' || md5(n::text), 'Personal space', 'internal', false
                        FROM generate_series(1, 1200) n RETURNING id)
         INSERT INTO space_names (name_bidx, name_ct, project_id)
         SELECT decode(md5(id::text), 'hex'), '\\x00', id FROM new",
    )
    .execute(app.db())
    .await
    .unwrap();
    let mut found = Vec::new();
    let mut query = "?q=a&limit=1&shared_with=me".to_owned();
    loop {
        let (name, cursor) = names(&w.mem, &query).await;
        found.push(name);
        let Some(cursor) = cursor.as_str() else { break };
        query = format!("?q=a&limit=1&shared_with=me&cursor={cursor}");
    }
    assert_eq!(found, ["ada"]);
    assert_eq!(names(&w.mem, "?q=ZO&limit=1").await.0, "Zen");
    let all = get(&app, &w.root, "/admin/spaces?q=zen&limit=1").await;
    assert_eq!(all.json["items"][0]["name"], "Zen");
    let first = get(&app, &w.root, "/admin/spaces?limit=1").await;
    assert_eq!(first.json["items"].as_array().unwrap().len(), 1);
    assert!(first.json["next_cursor"].is_string());
    switch(&app, &w.root, false).await;
    assert_eq!(names(&w.mem, "").await.0, "");
}

// --------------------------------------------------------------------- names

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn usernames_and_spaces_share_their_names(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let bob = app.user("bob").await;
    let root = app.admin("root1").await;
    let admin = app.user("Admin").await;
    let create = async |by: &TestUser, name: &str| {
        post(&app, by, "/me/space", json!({ "name": name })).await
    };
    let account = async |name: &str| {
        let body = json!({ "username": name, "password": "password123!" });
        post(&app, &root, "/users", body).await
    };
    // The same words, whatever has the name.
    let taken = create(&ada, "BOB").await;
    assert_invalid(&taken, "name");
    create(&bob, "bobs-place").await.assert_status(201);
    let used = create(&ada, "Bobs-Place").await;
    assert_eq!(used.json, taken.json);
    patch(&app, &bob, "/me/space", json!({ "name": "bob" }))
        .await
        .assert_status(200);
    let held = create(&ada, "bobs-place").await;
    assert_eq!(held.json, taken.json);
    // Nor for an account.
    assert_invalid(&account("bobs-place").await, "username");
    // Reserved for spaces only: an account may be called admin.
    let reserved = post(&app, &admin, "/me/space", json!({})).await;
    assert_invalid(&reserved, "name");
    assert!(reserved.text().contains("reserved"));
    assert_invalid(&create(&ada, "no way").await, "name");
    // Its owner takes the held name back, and so gives up nothing new.
    patch(&app, &bob, "/me/space", json!({ "name": "BOBS-place" }))
        .await
        .assert_status(200);
    assert_eq!(create(&ada, "bobs-place").await.json, taken.json);
    // After 90 days it is free.
    patch(&app, &bob, "/me/space", json!({ "name": "bob" }))
        .await
        .assert_status(200);
    let later = async |days: i32| {
        sqlx::query(
            "UPDATE space_names SET released_at = now() - make_interval(days => $1)
              WHERE released_at IS NOT NULL",
        )
        .bind(days)
        .execute(app.db())
        .await
        .unwrap();
    };
    later(89).await;
    assert_invalid(&account("bobs-place").await, "username");
    later(90).await;
    create(&ada, "bobs-place").await.assert_status(201);
}

/// A form can ask about a name before it sends it, and learns only yes or no.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_name_can_be_checked_first(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let check = async |by: &TestUser, name: &str| {
        let res = get(&app, by, &format!("/me/space/name?name={name}")).await;
        res.assert_status(200);
        res.json
    };
    let [yes, no] = [true, false].map(|a| json!({ "available": a }));
    // Someone's username, someone's space, a reserved name.
    patch(&app, &w.ada, "/me/space", json!({ "name": "den" }))
        .await
        .assert_status(200);
    for name in ["mem", "DEN", "admin"] {
        assert_eq!(check(&w.out, name).await, no, "{name}");
    }
    // On hold for someone else, and for oneself.
    patch(&app, &w.ada, "/me/space", json!({ "name": "attic" }))
        .await
        .assert_status(200);
    assert_eq!(check(&w.out, "den").await, no);
    for (by, name) in [(&w.ada, "den"), (&w.ada, "attic"), (&w.ada, "ada")] {
        assert_eq!(check(by, name).await, yes, "{name}");
    }
    assert_eq!(check(&w.out, "out").await, yes);
    assert_eq!(check(&w.out, "free").await, yes);
    let wrong = get(&app, &w.out, "/me/space/name?name=a%20b").await;
    assert_invalid(&wrong, "name");
}

/// One request for all that a sidebar shows, also when there is no space yet.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_list_can_include_the_own_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let own = space(&app, &w.mem, json!({})).await;
    let ids = async |by: &TestUser, query: &str| -> Vec<String> {
        let list = get(&app, by, &format!("/spaces?{query}")).await;
        list.assert_status(200);
        let items = list.json["items"].as_array().unwrap();
        items.iter().map(|s| id(s).to_owned()).collect()
    };
    let mine = "shared_with=me&own=true";
    assert_eq!(ids(&w.mem, mine).await, [id(&own), id(&w.space)]);
    assert_eq!(ids(&w.mem, "shared_with=me").await, [id(&w.space)]);
    assert_eq!(ids(&w.ada, mine).await, [id(&w.space)]);
    assert_eq!(ids(&w.out, mine).await, [""; 0]);
    // Switched off, one can still read one's own.
    switch(&app, &w.root, false).await;
    assert_eq!(ids(&w.mem, mine).await, [id(&own)]);
}

/// What a person may do in a space takes a query of its own to find out. Lists
/// ask it only about what may be theirs, not about every space or person there
/// is: PostgreSQL does not check conditions in the order they are written.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn lists_do_not_ask_about_what_is_hidden(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    sqlx::raw_sql(
        "CREATE SEQUENCE asked;
         ALTER FUNCTION project_role_of(uuid, uuid, text) RENAME TO real_role_of;
         CREATE FUNCTION project_role_of(p_user uuid, p_project uuid, p_reach text) RETURNS text
         LANGUAGE plpgsql STABLE AS $$
         BEGIN
             PERFORM nextval('asked');
             RETURN real_role_of(p_user, p_project, p_reach);
         END
         $$;",
    )
    .execute(app.db())
    .await
    .unwrap();
    let asked = async || -> i64 {
        sqlx::query_scalar("SELECT nextval('asked')")
            .fetch_one(app.db())
            .await
            .unwrap()
    };
    let mentionable = format!("/projects/{}/mentionable?limit=50", id(&w.space));
    let count = async || {
        let mut counts = Vec::new();
        for (by, path) in [
            (&w.out, "/spaces"),
            (&w.out, "/spaces?limit=1"),
            (&w.out, "/spaces?q=ada"),
            (&w.out, "/spaces?shared_with=me&own=true"),
            (&w.mem, "/spaces?shared_with=me"),
            (&w.vic, &mentionable),
        ] {
            let before = asked().await;
            get(&app, by, path).await.assert_status(200);
            counts.push((path.to_owned(), asked().await - before - 1));
        }
        let before = asked().await;
        sqlx::query("SELECT spaces_seen_by($1, 'in_person')")
            .bind(w.mem.id)
            .execute(app.db())
            .await
            .unwrap();
        counts.push(("spaces_seen_by".into(), asked().await - before - 1));
        counts
    };
    let few = count().await;
    assert_eq!(few[0].1, 0, "nothing can be hers");
    assert!(few[4].1 > 0, "the calls are counted");
    for n in 0..12 {
        let other = app.user(&format!("other{n}")).await;
        space(&app, &other, json!({})).await;
    }
    assert_eq!(count().await, few);
}

/// A page that leaves a project for a space is in the log of the project only.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_log_of_a_project_does_not_name_the_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let project = post(
        &app,
        &w.ada,
        "/projects",
        json!({ "key": "DOC", "name": "Doc" }),
    )
    .await;
    project.assert_status(201);
    let page = post(
        &app,
        &w.ada,
        "/projects/DOC/pages",
        json!({ "title": "Plan" }),
    )
    .await;
    let to = |target: &str| json!({ "project": target, "parent_id": null });
    let one = format!("/pages/{}/move", id(&page.json));
    for target in [id(&w.space), "DOC"] {
        post(&app, &w.ada, &one, to(target))
            .await
            .assert_status(200);
    }
    let logged: Vec<(String, Option<String>, Value)> = sqlx::query_as(
        "SELECT action, project_id::text, data FROM audit_log WHERE action LIKE 'page.%' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    let doc = Some(id(&project.json).to_owned());
    let pages =
        json!({ "pages": 1, "files": 0, "files_copied": 0, "other_side": "a personal space" });
    let moved = |way: &str| (format!("page.{way}"), doc.clone(), pages.clone());
    assert_eq!(logged, [moved("move_out"), moved("move_in")]);
    let read = get(&app, &w.root, "/admin/audit").await.text();
    for told in [
        "out of DOC to a personal space",
        "into DOC from a personal space",
    ] {
        assert!(read.contains(told), "{read}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn names_follow_accounts(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let bob = app.user("bob").await;
    let s = space(&app, &ada, json!({})).await;
    let index = |name: &str| {
        oxidocket::users::name::username_index(&app.state.config.secret_key, name).to_vec()
    };
    let state = async |name: &str| -> Option<(bool, bool, bool)> {
        sqlx::query_as(
            "SELECT user_id IS NOT NULL, project_id IS NOT NULL, released_at IS NOT NULL
               FROM space_names WHERE name_bidx = $1",
        )
        .bind(index(name))
        .fetch_optional(app.db())
        .await
        .unwrap()
    };
    assert_eq!(state("ada").await, Some((true, true, false)));
    // Renamed: the space keeps its name.
    app.set_username(ada.id, "countess").await;
    assert_eq!(state("ada").await, Some((false, true, false)));
    assert_eq!(state("countess").await, Some((true, false, false)));
    assert_eq!(
        text(&get(&app, &ada, "/me/space").await.json, "name"),
        "ada"
    );
    // And back, which only the owner of the space can.
    app.set_username(ada.id, "ada").await;
    assert_eq!(state("ada").await, Some((true, true, false)));
    assert_eq!(state("countess").await, Some((true, false, true)));
    // Deleted: the username is held for nobody, the space keeps its name.
    app.set_username(ada.id, "countess").await;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(ada.id)
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(state("countess").await, Some((false, false, true)));
    assert_eq!(state("ada").await, Some((false, true, false)));
    let taken = post(&app, &bob, "/me/space", json!({ "name": "countess" })).await;
    assert_invalid(&taken, "name");
    // A deleted space gives its name up as well.
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id(&s).parse::<Uuid>().unwrap())
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(state("ada").await, Some((false, false, true)));
    // Housekeeping forgets what is no longer held.
    sqlx::query("UPDATE space_names SET released_at = released_at - interval '91 days'")
        .execute(app.db())
        .await
        .unwrap();
    oxidocket::spaces::prune(app.db()).await.unwrap();
    assert_eq!(state("ada").await, None);
    assert_eq!(state("bob").await, Some((true, false, false)));
}

/// Renaming again and again does not block names for everybody.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn few_names_are_held_for_one_person(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    space(&app, &ada, json!({ "name": "n0" })).await;
    let rename = async |name: &str| patch(&app, &ada, "/me/space", json!({ "name": name })).await;
    for n in 1..=5 {
        rename(&format!("n{n}")).await.assert_status(200);
    }
    assert_code(&rename("n6").await, 409, "too_many_names");
    assert_eq!(text(&get(&app, &ada, "/me/space").await.json, "name"), "n5");
    rename("n0").await.assert_status(200);
}

/// Two who want the same name at the same time, as a space and as a username.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_name_goes_to_one_of_two(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root1").await;
    let mut people = Vec::new();
    for n in 0..6 {
        people.push(app.user(&format!("u{n}")).await);
    }
    for (n, pair) in people.chunks(2).enumerate() {
        let name = format!("wanted{n}");
        let body = json!({ "name": name });
        let account = json!({ "username": name, "password": "password123!" });
        let (a, b, c) = tokio::join!(
            post(&app, &pair[0], "/me/space", body.clone()),
            post(&app, &pair[1], "/me/space", body),
            post(&app, &root, "/users", account),
        );
        let mut results = [&a, &b, &c].map(|r| r.status.as_u16());
        results.sort_unstable();
        assert_eq!(results, [201, 422, 422]);
    }
    // Two requests of one person make one space.
    let zoe = app.user("zoe").await;
    let (a, b) = tokio::join!(
        post(&app, &zoe, "/me/space", json!({ "name": "z1" })),
        post(&app, &zoe, "/me/space", json!({ "name": "z2" })),
    );
    let mut results = [a.status.as_u16(), b.status.as_u16()];
    results.sort_unstable();
    assert_eq!(results, [201, 409]);
}

/// Signing up and the command line. (Invitations and single sign-on: in their
/// own suites.)
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn new_accounts_cannot_have_the_name_of_a_space(pool: PgPool) {
    let mut config = oxidocket::config::Config::for_tests("postgres://unused");
    config.allow_signup = true;
    let app = TestApp::with_config(pool, config);
    let ada = app.user("ada").await;
    space(&app, &ada, json!({ "name": "notes" })).await;
    let sign_up = async |name: &str| {
        app.post("/api/v1/auth/signup")
            .header(oxidocket::auth::CSRF_HEADER, oxidocket::auth::CSRF_VALUE)
            .json(json!({ "username": name, "password": "password123!" }))
            .send()
            .await
    };
    let (space_has_it, account_has_it) = (sign_up("Notes").await, sign_up("ADA").await);
    assert_invalid(&space_has_it, "username");
    assert_eq!(space_has_it.json, account_has_it.json);
    let key = &app.state.config.secret_key;
    let create = |name| oxidocket::bootstrap::create_admin(app.db(), key, name, "password123!");
    let refused = create("notes").await.unwrap_err();
    assert!(refused.to_string().contains("validation"), "{refused}");
    create("notes2").await.unwrap();
    // The one who has the name of a space by being its owner can be called so.
    app.set_username(ada.id, "notes").await;
}

/// People who arrive with an archive get another username if a space has theirs,
/// and spaces are not in archives of projects, nor open in those of instances.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn imported_people_get_free_names(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root1").await;
    let t = work_support::team(&a, "SEC").await;
    let s = space(&a, &t.member, json!({ "visibility": "internal" })).await;
    share(&a, &t.member, &s, &t.viewer, "member").await;
    let p = page(&a, &t.member, id(&s), "ask ada@example.com").await;
    patch(
        &a,
        &t.member,
        &format!("/pages/{}", id(&p)),
        json!({ "version": 1, "body": SENTINEL }),
    )
    .await
    .assert_status(200);
    // Private, with an administrator who looked in, so that there is a
    // notification about no issue.
    patch(
        &a,
        &t.member,
        "/me/space",
        json!({ "visibility": "private" }),
    )
    .await
    .assert_status(200);
    ask(&a, &a.in_person(&root).await, &s)
        .await
        .assert_status(201);
    let whole = export(&a, &root, "/api/v1/admin/export").await;
    let archived = portability_support::unpack(&whole);
    let projects = archived
        .iter()
        .find(|(name, _)| name == "projects.ndjson")
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&projects.1).lines().count(), 1);
    for (name, data) in &archived {
        let data = String::from_utf8_lossy(data);
        for hidden in [id(&s), id(&p), SENTINEL, "ada@example.com", "ticket 7"] {
            // Which spaces there are is on the administrators' list.
            let known = hidden == id(&s) && name == "sealed_spaces.ndjson";
            assert!(known || !data.contains(hidden), "{hidden} in {name}");
        }
    }
    let (c, name) = fresh_instance(&pool).await;
    let importer = c.admin("importer").await;
    let plan = upload(&c, &importer, "/api/v1/admin/import", whole).await;
    plan.assert_status(201);
    apply_import(&c, &importer, id(&plan.json), json!({})).await;
    // The people came along, and so did their hold on their names.
    let new = space(&c, &importer, json!({})).await;
    assert_eq!(text(&new, "name"), "importer");
    let taken = json!({ "name": "sec_member" });
    assert_invalid(&patch(&c, &importer, "/me/space", taken).await, "name");
    drop_instance(&pool, c, &name).await;

    let bytes = export(&a, &root, "/api/v1/projects/SEC/export").await;
    let (b, name) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    space(&b, &importer, json!({ "name": "sec_member" })).await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", bytes).await;
    plan.assert_status(201);
    let people = plan.json["users"].as_array().unwrap();
    let member = people.iter().find(|u| u["username"] == "sec_member");
    assert_eq!(member.unwrap()["local_username"], "sec_member-imported");
    apply_import(&b, &importer, id(&plan.json), json!({})).await;
    b.id_of("sec_member-imported").await;
    drop_instance(&pool, b, &name).await;
}

// ------------------------------------------------------------ administrators

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_administrator_reads_a_space_for_an_hour(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let s = &w.space;
    let p = page(&app, &w.ada, id(s), SENTINEL).await;
    let one = format!("/pages/{}", id(&p));
    // They know that it is there, and no more.
    let listed = get(&app, &w.root, "/admin/spaces?q=ADA").await;
    assert_eq!(listed.json["items"].as_array().unwrap().len(), 1);
    let item = &listed.json["items"][0];
    assert_eq!((id(item), &item["my_role"]), (id(s), &Value::Null));
    assert!(item.get("visibility").is_none());
    get(&app, &w.root, &one).await.assert_status(404);

    listen(&app).await;
    let (_, mut bell, _) = open(&app, Some(&w.ada), &format!("user:{}", w.ada.id)).await;
    assert_eq!(bell.next().await.0, "ready");
    let path = format!("/admin/spaces/{}/access", id(s));
    for bad in [
        json!({ "reason": " " }),
        json!({ "reason": "x".repeat(501) }),
        // Nothing is left of these once the addresses are erased.
        json!({ "reason": "ada@example.com" }),
        json!({ "reason": "<ada@example.com>, eve@example.com." }),
    ] {
        assert_invalid(&post(&app, &w.root, &path, bad).await, "reason");
    }
    let reason = "asked by ada@example.com";
    let opened = post(&app, &w.root, &path, json!({ "reason": reason })).await;
    opened.assert_status(201);
    assert_eq!(text(&opened.json, "my_role"), "viewer");
    let until: chrono::DateTime<chrono::Utc> =
        text(&opened.json, "access_expires_at").parse().unwrap();
    let minutes = (until - chrono::Utc::now()).num_minutes();
    assert!((58..=60).contains(&minutes), "{minutes}");
    assert_code(&ask(&app, &w.root, s).await, 409, "space_open");
    get(&app, &w.root, &one).await.assert_status(200);

    // The owner is told, by whom and why.
    let (kind, event) = bell.next().await;
    assert_eq!(kind, "notification.created");
    assert_eq!(event["data"]["space_id"], s["id"]);
    let inbox = get(&app, &w.ada, "/notifications").await.json;
    let n = &inbox["items"][0];
    assert_eq!(n["reasons"], json!(["space_opened"]));
    assert_eq!(
        (&n["issue"], &n["actor"]["username"]),
        (&Value::Null, &json!("root1"))
    );
    assert_eq!(
        (id(&n["space"]), text(&n["space"], "reason")),
        (id(s), reason)
    );
    let read = json!({ "ids": [n["id"]] });
    let read = post(&app, &w.ada, "/notifications/read", read).await;
    assert_eq!(read.json, json!({ "marked": 1, "unread": 0 }));
    // So is the log; the database holds the address nowhere in the clear.
    let log = get(&app, &w.root, "/admin/audit?action=space.open")
        .await
        .json;
    let entry = &log["items"][0];
    assert_eq!(
        text(entry, "summary"),
        "root1 opened ada's personal space for an hour"
    );
    assert_eq!(entry["data"]["reason"], "asked by [email]");
    let stored: String = sqlx::query_scalar(
        "SELECT (SELECT string_agg(data::text, ' ') FROM audit_log) || (SELECT string_agg(reason, ' ') FROM space_access)",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert!(!stored.contains("ada@example.com"));

    end_access(&app).await;
    get(&app, &w.root, &one).await.assert_status(404);
    ask(&app, &w.root, s).await.assert_status(201);
}

/// Their own space needs no permission, and the master key opens none.
/// An import holds the names of its new accounts until it ends. Whoever wants
/// one is told soon to try again, and cleaning up passes over them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nobody_waits_long_for_a_name(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let key = &app.state.config.secret_key;
    let claim = async |conn: &mut sqlx::PgConnection, name: &str| {
        sqlx::query("SELECT claim_name($1, $2, NULL, NULL)")
            .bind(oxidocket::users::name::username_index(key, name).as_slice())
            .bind(w.root.id)
            .execute(conn)
            .await
            .unwrap();
    };
    let mut held = app.db().begin().await.unwrap();
    claim(&mut held, "old").await;
    sqlx::query(
        "UPDATE space_names SET released_at = now() - interval '1 year', user_id = NULL
          WHERE name_bidx = $1",
    )
    .bind(oxidocket::users::name::username_index(key, "old").as_slice())
    .execute(&mut *held)
    .await
    .unwrap();
    held.commit().await.unwrap();

    let mut import = app.db().begin().await.unwrap();
    claim(&mut import, "old").await;
    claim(&mut import, "newcomer").await;
    let soon = std::time::Duration::from_secs(5);
    let named = json!({ "name": "newcomer", "visibility": "internal" });
    let made = tokio::time::timeout(soon, post(&app, &w.mem, "/me/space", named.clone())).await;
    assert_code(&made.expect("a new space waited"), 409, "name_busy");
    let changed = tokio::time::timeout(soon, patch(&app, &w.ada, "/me/space", named.clone())).await;
    assert_code(&changed.expect("a change waited"), 409, "name_busy");
    let pruned = tokio::time::timeout(soon, oxidocket::spaces::prune(app.db())).await;
    pruned.expect("cleaning up waited").unwrap();
    import.rollback().await.unwrap();

    post(&app, &w.mem, "/me/space", named)
        .await
        .assert_status(201);
    oxidocket::spaces::prune(app.db()).await.unwrap();
    let old: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM space_names WHERE released_at < now() - interval '90 days'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(old, 0);
    app.db().close().await;
}

/// Twice at the same time: the second request sees the access of the first, and
/// the owner is told once.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_administrator_opens_a_space_once(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let s = &w.space;
    let mut held = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM projects WHERE id = $1::uuid FOR UPDATE")
        .bind(id(s))
        .execute(&mut *held)
        .await
        .unwrap();
    let (one, two, ()) = tokio::join!(ask(&app, &w.root, s), ask(&app, &w.root, s), async {
        app.waiting_for_a_lock(2).await;
        held.rollback().await.unwrap();
    });
    let (first, second) = if one.status == 201 {
        (one, two)
    } else {
        (two, one)
    };
    first.assert_status(201);
    assert_code(&second, 409, "space_open");
    let inbox = get(&app, &w.ada, "/notifications").await.json;
    assert_eq!(inbox["items"].as_array().unwrap().len(), 1, "{inbox}");
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_administrator_has_a_space_too(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root1").await;
    let other = app.in_person(&app.admin("root2").await).await;
    let mine = space(&app, &root, json!({})).await;
    assert_eq!(text(&mine, "my_role"), "admin");
    let root = app.in_person(&root).await;
    assert_code(&ask(&app, &root, &mine).await, 409, "space_open");
    get(&app, &other, "/spaces/root1").await.assert_status(404);
    let missing = json!({ "id": Uuid::now_v7() });
    ask(&app, &other, &missing).await.assert_status(404);
    // The id of a project is not one of a space.
    let team = create_project(&app, &root, "SEC").await;
    ask(&app, &other, &team).await.assert_status(404);
    give(&app, &other, &team, &root).await.assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_without_its_owner_goes_to_someone_else(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let s = &w.space;
    let p = page(&app, &w.ada, id(s), "Diary").await;
    let one = format!("/pages/{}", id(&p));
    let edit = json!({ "version": 1, "body": "b" });
    assert_code(
        &give(&app, &w.root, s, &w.mem).await,
        409,
        "owner_recently_active",
    );
    set_active(&app, &w.root, &w.ada, false).await;
    gone_for(&app, &w.ada, 8.0).await;
    // Meanwhile it can be read.
    patch(&app, &w.mem, &one, edit.clone())
        .await
        .assert_status(403);
    let seen = get(&app, &w.mem, "/spaces/ada").await.json;
    assert_eq!(text(&seen, "read_only"), "no_owner");
    assert_invalid(&give(&app, &w.root, s, &w.ada).await, "user_id");
    let nobody = TestUser {
        id: Uuid::now_v7(),
        username: String::new(),
        token: String::new(),
    };
    assert_invalid(&give(&app, &w.root, s, &nobody).await, "user_id");
    space(&app, &w.out, json!({})).await;
    assert_invalid(&give(&app, &w.root, s, &w.out).await, "user_id");
    // Called like its former owner, whose name that stays.
    ask(&app, &w.root, s).await.assert_status(201);
    let given = give(&app, &w.root, s, &w.mem).await;
    given.assert_status(200);
    assert_eq!(text(&given.json, "name"), "mem");
    assert_eq!(given.json["owner"]["username"], "mem");
    assert_eq!(role(&app, &w.root, s).await, None, "the hour is over");
    assert_eq!(
        text(&get(&app, &w.mem, "/me/space").await.json, "my_role"),
        "admin"
    );
    patch(&app, &w.mem, &one, edit).await.assert_status(200);
    // Still shared with whom it was, without its owner.
    let members = get(&app, &w.mem, &format!("/projects/{}/members", id(s))).await;
    let members = members.json.as_array().unwrap().clone();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["user"]["username"], "vic");
    let log = get(&app, &w.root, "/admin/audit?action=space.reassign")
        .await
        .json;
    assert_eq!(
        text(&log["items"][0], "summary"),
        "root1 gave ada's personal space to mem"
    );
    // Back again, the former owner starts anew (their token was revoked).
    set_active(&app, &w.root, &w.ada, true).await;
    let ada = app.key_with(&w.ada, &[], &["spaces.include"]).await;
    assert_code(&get(&app, &ada, "/me/space").await, 404, "no_space");
    get(&app, &ada, &one).await.assert_status(404);
    space(&app, &ada, json!({})).await;
}

/// An administrator cannot take over the space of someone who is still around by
/// deactivating them for a moment, and cannot hide what they did.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_is_not_taken_over_unnoticed(pool: PgPool) {
    let (app, key) = common::app_with_key(pool);
    let w = world(&app).await;
    let s = &w.space;
    ask(&app, &w.root, s).await.assert_status(201);
    let master = async |to: &TestUser| {
        app.post(&format!("/api/v1/admin/spaces/{}/owner", id(s)))
            .bearer(&key)
            .json(json!({ "user_id": to.id }))
            .send()
            .await
    };
    let refused = async || {
        for res in [give(&app, &w.root, s, &w.root).await, master(&w.out).await] {
            assert_code(&res, 409, "owner_recently_active");
        }
        let listed = get(&app, &w.root, "/admin/spaces").await.json;
        assert_eq!(listed["items"][0]["can_reassign"], false);
    };
    refused().await;
    set_active(&app, &w.root, &w.ada, false).await;
    refused().await;
    gone_for(&app, &w.ada, 6.99).await;
    refused().await;
    // Being active for a moment starts the time again; deactivating someone who
    // is deactivated does not.
    gone_for(&app, &w.ada, 30.0).await;
    set_active(&app, &w.root, &w.ada, true).await;
    set_active(&app, &w.root, &w.ada, false).await;
    refused().await;
    gone_for(&app, &w.ada, 7.01).await;
    set_active(&app, &w.root, &w.ada, false).await;
    // Opened once more, just before: the owner is told, though deactivated.
    end_access(&app).await;
    ask(&app, &w.root, s).await.assert_status(201);
    give(&app, &w.root, s, &w.root).await.assert_status(200);

    // The new owner is an accomplice: they leave, and it goes on to the next.
    let other = app.admin("root2").await;
    assert_code(
        &give(&app, &other, s, &w.out).await,
        409,
        "owner_recently_active",
    );
    set_active(&app, &other, &w.root, false).await;
    gone_for(&app, &w.root, 8.0).await;
    master(&w.out).await.assert_status(200);
    switch(&app, &other, false).await;

    // Whatever happened since, it is all there when the first owner is back.
    set_active(&app, &other, &w.ada, true).await;
    let ada = app.key_with(&w.ada, &[], &["spaces.include"]).await;
    let inbox = get(&app, &ada, "/notifications").await.json;
    let told: Vec<(&str, &str, &Value)> = inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            assert_eq!((&n["issue"], id(&n["space"])), (&Value::Null, id(s)));
            let reason = n["reasons"][0].as_str().unwrap();
            (reason, text(&n["actor"], "username"), &n["space"]["reason"])
        })
        .collect();
    let why = json!("ticket 7");
    assert_eq!(
        told,
        [
            ("space_reassigned", "root1", &Value::Null),
            ("space_opened", "root1", &why),
            ("space_opened", "root1", &why),
        ]
    );
    let unread = async |who: &TestUser| {
        get(&app, who, "/notifications/unread-count").await.json["unread"].clone()
    };
    assert_eq!(unread(&ada).await, 3);
    // So was the second owner, by the master key, which is nobody.
    let told: Option<Uuid> = sqlx::query_scalar(
        "SELECT actor_id FROM notifications WHERE user_id = $1 AND reasons = '{space_reassigned}'",
    )
    .bind(w.root.id)
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(told, None);
    // Nor do they go when nobody wants to be notified of anything, or with the
    // account of the administrator.
    let none = json!({ "mentioned": false, "assigned": false, "commented": false,
                       "updated": false, "resolved": false });
    send(&app, &ada, Method::PUT, "/notifications/settings", none)
        .await
        .assert_status(200);
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(w.root.id)
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(unread(&ada).await, 3);
    // The log says whose space it was each time.
    let log = get(&app, &other, "/admin/audit?action=space.").await.json;
    let said: Vec<&str> = log["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| text(e, "summary"))
        .collect();
    assert_eq!(
        said,
        [
            "The master admin API key gave the personal space of a deleted account to out",
            "Someone gave ada's personal space to an unknown account",
            "Someone opened ada's personal space for an hour",
            "Someone opened ada's personal space for an hour",
            "ada created their personal space",
        ]
    );
    let of_ada = json!(w.ada.id);
    assert_eq!(log["items"][1]["space_owner_id"], of_ada);
    assert_eq!(log["items"][1]["space_owner"]["username"], "ada");
    let export = get(&app, &other, "/admin/audit/export?action=space.open").await;
    let line: Value = serde_json::from_str(export.text().lines().next().unwrap()).unwrap();
    assert_eq!(line["space_owner_id"], of_ada);
}

/// What the inbox can hold: a mention in a ticket and one in a page, and both
/// notices about a space, also when it is someone else's by now.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_kind_of_notification_in_one_inbox(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    create_project(&app, &w.mem, "SEC").await;
    add_member(&app, "SEC", &w.mem, &w.ada, "viewer").await;
    let ticket = json!({ "summary": "t", "description": "@ada" });
    post(&app, &w.mem, "/projects/SEC/issues", ticket)
        .await
        .assert_status(201);
    let page = json!({ "title": "p", "body": "@ada" });
    post(&app, &w.mem, "/projects/SEC/pages", page)
        .await
        .assert_status(201);
    run_jobs(&app).await;
    ask(&app, &w.root, &w.space).await.assert_status(201);
    set_active(&app, &w.root, &w.ada, false).await;
    gone_for(&app, &w.ada, 8.0).await;
    give(&app, &w.root, &w.space, &w.out)
        .await
        .assert_status(200);
    set_active(&app, &w.root, &w.ada, true).await;

    let ada = app.key_with(&w.ada, &[], &["spaces.include"]).await;
    let inbox = get(&app, &ada, "/notifications").await.json;
    let mut kinds: Vec<(&str, [bool; 3])> = inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            let about = ["issue", "page", "space"].map(|k| !n[k].is_null());
            (n["reasons"][0].as_str().unwrap(), about)
        })
        .collect();
    kinds.sort_unstable();
    assert_eq!(
        kinds,
        [
            ("mentioned", [false, true, false]),
            ("mentioned", [true, false, false]),
            ("space_opened", [false, false, true]),
            ("space_reassigned", [false, false, true]),
        ]
    );
    let unread = get(&app, &ada, "/notifications/unread-count").await;
    assert_eq!(unread.json["unread"], 4);
    let read = post(&app, &ada, "/notifications/read", json!({ "all": true })).await;
    assert_eq!(read.json["unread"], 0);
}

/// Two administrators: the first opened the space before the second shared it.
/// What sharing checks before it takes the lock is checked again under it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_the_owner_shares_also_under_the_lock(pool: PgPool) {
    use oxidocket::{
        auth::{Viewer, authz::ProjectRole},
        error::ApiError,
        spaces,
    };
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let space: Uuid = id(&w.space).parse().unwrap();
    for (by, status) in [(&w.mem, 403), (&w.vic, 403), (&w.out, 404), (&w.ada, 200)] {
        let mut tx = app.db().begin().await.unwrap();
        let mut writer = spaces::Writer {
            conn: &mut tx,
            events: &app.state.events,
            secret: &app.state.config.secret_key,
        };
        let role = Some(ProjectRole::Viewer);
        let shared =
            spaces::store::share(&mut writer, space, Viewer::in_person(by.id), w.out.id, role)
                .await;
        let got = match shared {
            Ok(()) => 200,
            Err(ApiError::Forbidden(_)) => 403,
            Err(ApiError::NotFound(_)) => 404,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(got, status, "{}", by.username);
    }
    // An administrator with a role and an hour has what comes first: the hour.
    // (Sharing ends it, so this takes a hand in the database.)
    share(&app, &w.ada, &w.space, &w.root, "member").await;
    assert_eq!(
        role(&app, &w.root, &w.space).await.as_deref(),
        Some("member")
    );
    sqlx::query(
        "INSERT INTO space_access (id, project_id, user_id, reason, expires_at)
         VALUES (gen_random_uuid(), $1, $2, 'r', now() + interval '1 hour')",
    )
    .bind(space)
    .bind(w.root.id)
    .execute(app.db())
    .await
    .unwrap();
    assert_eq!(
        role(&app, &w.root, &w.space).await.as_deref(),
        Some("viewer")
    );
}

/// Who a space is shared with is for its owner: not in the list, not among the
/// people to mention, not in an event.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_the_owner_sees_who_it_is_shared_with(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    listen(&app).await;
    let base = format!("/projects/{}", id(&w.space));
    let mentionable = async |who: &TestUser, query: &str| {
        let path = format!("{base}/mentionable{query}");
        let res = get(&app, who, &path).await;
        res.assert_status(200);
        let people = res.json.as_array().unwrap().clone();
        let mut names: Vec<String> = people.iter().map(|u| text(u, "username").into()).collect();
        names.sort();
        names.join(" ")
    };
    let asked = "?usernames=ada,mem,vic,out";
    for query in ["", asked] {
        assert_eq!(mentionable(&w.ada, query).await, "ada mem vic");
        assert_eq!(mentionable(&w.vic, query).await, "ada vic");
    }
    let project = format!("project:{}", id(&w.space));
    let mut vic = follow(&app, &w.vic, &project).await;
    share(&app, &w.ada, &w.space, &w.out, "viewer").await;
    let (kind, event) = vic.next().await;
    assert_eq!(kind, "project.updated");
    assert_eq!(
        event["data"],
        json!({ "id": id(&w.space), "fields": ["members"] })
    );
    // Everyone can read it now, so everyone can be mentioned; the list is still
    // the owner's, also while spaces are off.
    patch(
        &app,
        &w.ada,
        "/me/space",
        json!({ "visibility": "internal" }),
    )
    .await
    .assert_status(200);
    assert_eq!(mentionable(&w.vic, asked).await, "ada mem out vic");
    let members = format!("{base}/members");
    get(&app, &w.vic, &members).await.assert_status(403);
    switch(&app, &w.root, false).await;
    get(&app, &w.ada, &members).await.assert_status(200);
}

/// A name that was only the space's stays with it, also when its owner is
/// deleted.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_space_of_a_deleted_person_keeps_its_name(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let admin = app.admin("admin").await;
    let s = space(&app, &ada, json!({ "name": "notes" })).await;
    let named = space(&app, &app.user("bob").await, json!({})).await;
    sqlx::query("DELETE FROM users WHERE is_admin = false")
        .execute(app.db())
        .await
        .unwrap();
    let listed = get(&app, &admin, "/admin/spaces").await.json;
    assert_eq!(listed["items"][0]["owner"], Value::Null);
    assert_eq!(listed["items"][0]["owner_is_active"], false);
    assert_eq!(listed["items"][0]["can_reassign"], true);
    let given = give(&app, &admin, &s, &admin).await;
    given.assert_status(200);
    assert_eq!(text(&given.json, "name"), "notes");
    let zoe = app.user("zoe").await;
    let given = give(&app, &admin, &named, &zoe).await;
    assert_eq!(text(&given.json, "name"), "bob", "nobody else's any more");
}

/// The new owner's username can be reserved.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_reassigned_space_gets_a_name_it_can_have(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let admin = app.admin("admin").await;
    let s = space(&app, &ada, json!({})).await;
    set_active(&app, &admin, &ada, false).await;
    gone_for(&app, &ada, 8.0).await;
    let given = give(&app, &admin, &s, &admin).await;
    assert_eq!(text(&given.json, "name"), "admin-2");
}

// --------------------------------------------------------------- switched off

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn switched_off_the_owner_can_still_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let s = &w.space;
    let p = page(&app, &w.ada, id(s), "Diary").await;
    let one = format!("/pages/{}", id(&p));
    ask(&app, &w.root, s).await.assert_status(201);
    let instance =
        async || get(&app, &w.ada, "/instance").await.json["personal_spaces_enabled"].clone();
    assert_eq!(instance().await, true);
    switch(&app, &w.root, false).await;
    assert_eq!(instance().await, false);

    let mine = get(&app, &w.ada, "/me/space").await;
    mine.assert_status(200);
    assert_eq!(text(&mine.json, "read_only"), "switched_off");
    for path in [
        &one,
        &format!("/projects/{}/pages", id(s)),
        &format!("{one}/versions"),
    ] {
        get(&app, &w.ada, path).await.assert_status(200);
        for who in [&w.mem, &w.vic, &w.root, &w.out] {
            get(&app, who, path).await.assert_status(404);
        }
    }
    let edit = json!({ "version": 1, "body": "b" });
    let off = "personal_spaces_off";
    // Not that it takes another role: she is the owner.
    assert_code(&patch(&app, &w.ada, &one, edit).await, 409, off);
    for (what, body) in [
        ("pages", json!({ "title": "t" })),
        ("members", json!({ "user_id": w.out.id, "role": "viewer" })),
    ] {
        let path = format!("/projects/{}/{what}", id(s));
        assert_code(&post(&app, &w.ada, &path, body).await, 409, off);
    }
    let name = json!({ "name": "other" });
    assert_code(&patch(&app, &w.ada, "/me/space", name).await, 409, off);
    assert_code(&post(&app, &w.out, "/me/space", json!({})).await, 409, off);
    assert_code(&ask(&app, &w.root, s).await, 409, off);
    assert_code(&give(&app, &w.root, s, &w.out).await, 409, off);
    switch(&app, &w.root, true).await;
    get(&app, &w.mem, &one).await.assert_status(200);
}

/// The trash waits for whoever could restore it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_trash_of_a_space_is_kept_while_nobody_can_restore(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let p = page(&app, &w.ada, id(&w.space), "Diary").await;
    send(
        &app,
        &w.ada,
        Method::DELETE,
        &format!("/pages/{}", id(&p)),
        Value::Null,
    )
    .await
    .assert_status(204);
    sqlx::query("UPDATE pages SET deleted_at = now() - interval '31 days'")
        .execute(app.db())
        .await
        .unwrap();
    let due = async || {
        trash::queue_due(&mut app.db().acquire().await.unwrap())
            .await
            .unwrap()
    };
    switch(&app, &w.root, false).await;
    assert!(!due().await);
    switch(&app, &w.root, true).await;
    set_active(&app, &w.root, &w.ada, false).await;
    assert!(!due().await);
    set_active(&app, &w.root, &w.ada, true).await;
    assert!(due().await);
    run_jobs(&app).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM pages")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, 0);
}

// -------------------------------------------------------------------- moving

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_move_between_a_project_and_a_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let space = id(&w.space);
    create_project(&app, &w.ada, "SEC").await;
    add_member(&app, "SEC", &w.ada, &w.mem, "member").await;
    let go = async |by: &TestUser, p: &Value, to: &str| {
        let body = json!({ "project": to, "parent_id": null });
        post(&app, by, &format!("/pages/{}/move", id(p)), body).await
    };
    let p = page(&app, &w.ada, "SEC", "Plan").await;
    go(&w.mem, &p, space).await.assert_status(403);
    let moved = go(&w.ada, &p, space).await;
    moved.assert_status(200);
    assert_eq!(moved.json["space"]["name"], "ada");
    // Out of the space only its owner, whatever they are over there.
    go(&w.mem, &p, "SEC").await.assert_status(403);
    let back = go(&w.ada, &p, "SEC").await;
    assert_eq!(back.json["project"]["key"], "SEC");
    assert_eq!(back.json["space"], Value::Null);
    // A space the caller cannot see is no target, one they can only read neither.
    let q = page(&app, &w.root, "SEC", "Other").await;
    let hidden = go(&w.root, &q, space).await;
    assert_invalid(&hidden, "project");
    let missing = go(&w.root, &q, &Uuid::now_v7().to_string()).await;
    assert_eq!(fingerprint(&hidden), fingerprint(&missing));
    ask(&app, &w.root, &w.space).await.assert_status(201);
    go(&w.root, &q, space).await.assert_status(403);
}

// ------------------------------------------------------------------- streams

async fn follow(app: &TestApp, by: &TestUser, topics: &str) -> SseReader {
    let (status, mut stream, _) = open(app, Some(by), topics).await;
    assert_eq!(status, 200);
    assert_eq!(stream.next().await.0, "ready");
    stream
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn open_streams_end_with_access(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let s = &w.space;
    listen(&app).await;
    let p = page(&app, &w.ada, id(s), "Diary").await;
    let (project, one) = (format!("project:{}", id(s)), format!("page:{}", id(&p)));
    assert_eq!(open(&app, Some(&w.out), &project).await.0, 404);
    let visible = async |v: &str| {
        patch(&app, &w.ada, "/me/space", json!({ "visibility": v }))
            .await
            .assert_status(200);
    };
    visible("internal").await;
    let mut out = follow(&app, &w.out, &one).await;
    let mut vic = follow(&app, &w.vic, &one).await;
    visible("private").await;
    assert_eq!(out.next().await.0, "revoked");
    // No longer shared.
    let path = format!("/projects/{}/members/{}", id(s), w.vic.id);
    send(&app, &w.ada, Method::DELETE, &path, Value::Null)
        .await
        .assert_status(204);
    assert_eq!(vic.next().await.0, "revoked");
    // An administrator's time runs out, with nothing said about it.
    ask(&app, &w.root, s).await.assert_status(201);
    sqlx::query("UPDATE space_access SET expires_at = now() + interval '2 seconds'")
        .execute(app.db())
        .await
        .unwrap();
    let mut root = follow(&app, &w.root, &one).await;
    assert_eq!(root.next().await.0, "revoked");
    // Switched off: only the owner goes on.
    let mut mem = follow(&app, &w.mem, &project).await;
    let mut ada = follow(&app, &w.ada, &project).await;
    switch(&app, &w.root, false).await;
    assert_eq!(mem.next().await.0, "revoked");
    switch(&app, &w.root, true).await;
    page(&app, &w.ada, id(s), "Next").await;
    assert_eq!(ada.next().await.0, "page.created");
}

/// Whoever has a space in their list hears of what changes in it, on their own
/// topic, as the name is in every link. Nobody else learns that there is one.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn everyone_it_is_shared_with_hears_of_a_change(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let s = &w.space;
    listen(&app).await;
    let own = async |who: &TestUser| follow(&app, who, &format!("user:{}", who.id)).await;
    let (mut ada, mut mem, mut vic) = (own(&w.ada).await, own(&w.mem).await, own(&w.vic).await);
    let (mut out, mut root) = (own(&w.out).await, own(&w.root).await);
    // Which space, and nothing else: no name, and not who else is told.
    let told = async |reader: &mut SseReader, what: &str| {
        let (kind, event) = reader.next().await;
        assert_eq!(kind, "space.updated", "{what}");
        assert_eq!(event["data"], json!({ "space_id": s["id"] }), "{what}");
    };

    for change in [
        json!({ "name": "countess" }),
        json!({ "visibility": "internal" }),
        json!({ "visibility": "private" }),
    ] {
        patch(&app, &w.ada, "/me/space", change.clone())
            .await
            .assert_status(200);
        for reader in [&mut ada, &mut mem, &mut vic] {
            told(reader, &change.to_string()).await;
        }
    }
    let member = |who: &TestUser| format!("/projects/{}/members/{}", id(s), who.id);
    patch(&app, &w.ada, &member(&w.vic), json!({ "role": "member" }))
        .await
        .assert_status(200);
    told(&mut vic, "another role").await;
    // While its owner is away nobody can change it.
    for on in [false, true] {
        set_active(&app, &w.root, &w.ada, on).await;
        for reader in [&mut mem, &mut vic] {
            told(reader, "the account of its owner").await;
        }
    }
    send(&app, &w.mem, Method::DELETE, &member(&w.mem), Value::Null)
        .await
        .assert_status(204);
    told(&mut mem, "left").await;
    set_active(&app, &w.root, &w.ada, false).await;
    told(&mut vic, "its owner went").await;
    gone_for(&app, &w.ada, 8.0).await;
    give(&app, &w.root, s, &w.mem).await.assert_status(200);
    told(&mut mem, "the new owner").await;
    told(&mut vic, "given away").await;
    send(&app, &w.mem, Method::DELETE, &member(&w.vic), Value::Null)
        .await
        .assert_status(204);
    told(&mut vic, "no longer shared").await;

    // The first that the others hear of is a space of their own.
    for (who, reader) in [(&w.out, &mut out), (&w.root, &mut root)] {
        let mine = space(&app, who, json!({})).await;
        let (_, event) = reader.next().await;
        assert_eq!(event["data"], json!({ "space_id": mine["id"] }));
    }
}

// ------------------------------------------------------------------- secrecy

/// A private space, one that is switched off for others, and none at all.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hidden_and_missing_spaces_look_the_same(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let p = page(&app, &w.ada, id(&w.space), SENTINEL).await;
    let missing = Uuid::now_v7().to_string();
    let logs = Logs::default();
    let _guard = logs.capture();
    let counted = async |by: &TestUser, path: &str| {
        let before = logs.statements();
        let res = get(&app, by, &path.replace(' ', "%20")).await;
        let work = logs.statements() - before;
        // The answer about a topic repeats the topic.
        let (status, headers, body) = fingerprint(&res);
        let mut body = String::from_utf8(body).unwrap();
        for id in [id(&w.space), id(&p), missing.as_str()] {
            body = body.replace(id, "<id>");
        }
        ((status, headers, body), work)
    };
    let topics = |kind: &str, id: &str| format!("/events/stream?topics={kind}:{id}");
    let same = async |by: &TestUser| {
        // What a token does the first time it is used.
        get(&app, by, "/me").await;
        for (hidden, none) in [
            ("/spaces/ada".to_owned(), "/spaces/nobody".to_owned()),
            ("/spaces/ada".into(), "/spaces/not a name".into()),
            (
                format!("/projects/{}", id(&w.space)),
                format!("/projects/{missing}"),
            ),
            (
                format!("/projects/{}/pages", id(&w.space)),
                format!("/projects/{missing}/pages"),
            ),
            (
                "/projects/~ada/pages".into(),
                "/projects/~nobody/pages".into(),
            ),
            (
                "/projects/~ada/pages/top".into(),
                "/projects/~not a name/pages/top".into(),
            ),
            (
                format!("/projects/{}/members", id(&w.space)),
                format!("/projects/{missing}/members"),
            ),
            (
                format!("/projects/{}/mentionable", id(&w.space)),
                format!("/projects/{missing}/mentionable"),
            ),
            (format!("/pages/{}", id(&p)), format!("/pages/{missing}")),
            (topics("project", id(&w.space)), topics("project", &missing)),
            (topics("page", id(&p)), topics("page", &missing)),
            (
                format!("/pages/resolve?path={}", text(&p, "path")),
                "/pages/resolve?path=/u/nobody/x-zzzzzzz9".into(),
            ),
            (
                format!("/pages/resolve?path=/u/ada/{SENTINEL}"),
                "/pages/resolve?path=/u/nobody/x".into(),
            ),
        ] {
            let (a, work) = counted(by, &hidden).await;
            let (b, same_work) = counted(by, &none).await;
            assert_eq!(b.0, 404);
            assert!(work > 0, "{hidden}");
            assert_eq!(work, same_work, "{hidden}: statements");
            assert_eq!(a, b, "{hidden}");
        }
    };
    same(&w.out).await;
    same(&w.root).await;
    // For a token without `spaces.include`, also those of its owner.
    let plain = app.key_with(&w.ada, &["read"], &[]).await;
    same(&plain).await;
    let member = app.key_with(&w.mem, &["read"], &[]).await;
    same(&member).await;
    switch(&app, &w.root, false).await;
    same(&w.mem).await;
}

/// The internal key is in no answer, event, log or job, whoever asks.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_internal_key_shows_nowhere(pool: PgPool) {
    let logs = Logs::default();
    let _guard = logs.capture();
    let app = TestApp::new(own_pool(pool).await);
    let w = world(&app).await;
    let s = &w.space;
    let key: String = sqlx::query_scalar("SELECT key FROM projects WHERE id = $1")
        .bind(id(s).parse::<Uuid>().unwrap())
        .fetch_one(app.db())
        .await
        .unwrap();
    assert!(key.starts_with('~') && key.len() == 33);
    listen(&app).await;
    let mut events = app.state.events.subscribe();
    let title = json!({ "title": "ask ada@example.com" });
    let p = post(&app, &w.ada, &format!("/projects/{}/pages", id(s)), title).await;
    let one = format!("/pages/{}", id(&p.json));
    patch(
        &app,
        &w.ada,
        "/me/space",
        json!({ "name": "lovelace", "visibility": "internal" }),
    )
    .await
    .assert_status(200);
    send(&app, &w.ada, Method::DELETE, &one, Value::Null)
        .await
        .assert_status(204);
    post(&app, &w.ada, &format!("{one}/restore"), Value::Null)
        .await
        .assert_status(200);
    // The one entry that would have named a page is of a deletion for good.
    let second = page(&app, &w.ada, id(s), "Gone").await;
    let gone = format!("/pages/{}", id(&second));
    for path in [gone.clone(), format!("{gone}?permanent=true")] {
        send(&app, &w.ada, Method::DELETE, &path, Value::Null)
            .await
            .assert_status(204);
    }
    ask(&app, &w.root, s).await;
    // A job that names the space, as an export will.
    let payload = json!({ "scope": "project", "project_ids": [id(s)] });
    oxidocket::coord::jobs::enqueue(app.db(), "portability.export", payload, Some(w.ada.id))
        .await
        .unwrap();
    let find = json!({ "email": "ada@example.com" });
    let found = post(&app, &w.root, "/admin/pi/find", find).await;
    found.assert_status(200);
    assert_eq!(found.json["owners"][0]["project_key"], Value::Null);
    assert!(!found.text().contains(&key));

    // The address of a page, as a browser opens it and as the UI looks it up.
    app.get("/u/lovelace/x").send().await;
    get(&app, &w.ada, "/pages/resolve?path=/u/lovelace/x").await;

    // Every GET there is, with the space and its page where they fit.
    let doc = app.get("/api/v1/openapi.json").send().await.json;
    let mut read = 0;
    for (path, item) in doc["paths"].as_object().unwrap() {
        if item.get("get").is_none() || path.ends_with("/events/stream") {
            continue;
        }
        let with_space = path
            .replace("{key}", id(s))
            .replace("{page}", id(&p.json))
            .replace("{name}", "lovelace")
            .replace("{version}", "1");
        let path = fill_path(&with_space);
        for who in [&w.ada, &w.mem, &w.out, &w.root] {
            let cookie = app.session(who).await;
            let res = app
                .request(Method::GET, &path)
                .session(&cookie)
                .send()
                .await;
            assert!(!res.text().contains(&key), "{path}: {}", res.text());
            read += usize::from(res.status.is_success());
        }
    }
    assert!(read > 100, "{read}");
    let audit = get(&app, &w.root, "/admin/audit").await;
    let audit = audit.text();
    assert!(audit.contains("ada renamed their personal space and let everyone read it"));
    // What happens to the pages of a space is not for administrators, and
    // nothing in the log leads to one, whose id `pi/find` gives.
    let of_pages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action LIKE 'page.%'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(of_pages, 0);
    let pages = [&p.json, &second];
    for page in pages.map(|p| [id(p), text(p, "short_id")]).concat() {
        assert!(!audit.contains(page), "{audit}");
    }
    let mut seen = 0;
    while let Ok(Ok(ev)) =
        tokio::time::timeout(std::time::Duration::from_millis(500), events.recv()).await
    {
        let ev = serde_json::to_string(&ev).unwrap();
        assert!(!ev.contains(&key) && !ev.contains("lovelace"), "{ev}");
        seen += 1;
    }
    assert!(seen > 5, "{seen}");
    let logged = logs.text();
    assert!(
        !logged.contains(&key) && !logged.contains("lovelace"),
        "{logged}"
    );
}
