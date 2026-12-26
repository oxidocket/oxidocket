// SPDX-License-Identifier: MPL-2.0

//! Pages: access, the tree, editing, versions, moves, the trash and what
//! leaves the server about them.
#![allow(clippy::unwrap_used)]

mod common;
mod log_support;
mod portability_support;
mod work_support;

use std::collections::HashSet;

use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, own_pool};
use log_support::Logs;
use oxidocket::pages::{MAX_DEPTH, MAX_PAGES, MAX_TEXT, MAX_VERSIONS, trash};
use portability_support::run_jobs;
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{add_member, assert_invalid, caught_up, create_project, listen, open, team};

/// Written in the title, slug and body of pages that must stay hidden.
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

async fn patch(app: &TestApp, by: &TestUser, page: &Value, body: Value) -> TestResponse {
    send(
        app,
        by,
        Method::PATCH,
        &format!("/pages/{}", id(page)),
        body,
    )
    .await
}

async fn delete(app: &TestApp, by: &TestUser, page: &Value) -> TestResponse {
    let path = format!("/pages/{}", id(page));
    send(app, by, Method::DELETE, &path, Value::Null).await
}

async fn delete_forever(app: &TestApp, by: &TestUser, page: &Value) -> TestResponse {
    let path = format!("/pages/{}?permanent=true", id(page));
    send(app, by, Method::DELETE, &path, Value::Null).await
}

async fn restore(app: &TestApp, by: &TestUser, page: &Value) -> TestResponse {
    post(
        app,
        by,
        &format!("/pages/{}/restore", id(page)),
        Value::Null,
    )
    .await
}

async fn move_to(app: &TestApp, by: &TestUser, page: &Value, body: Value) -> TestResponse {
    post(app, by, &format!("/pages/{}/move", id(page)), body).await
}

fn id(page: &Value) -> &str {
    page["id"].as_str().expect("id")
}

fn text<'a>(page: &'a Value, field: &str) -> &'a str {
    page[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field}: {page}"))
}

async fn create(app: &TestApp, by: &TestUser, key: &str, body: Value) -> Value {
    let res = post(app, by, &format!("/projects/{key}/pages"), body).await;
    res.assert_status(201);
    res.json.clone()
}

/// A page called `title`, below `parent` if given.
async fn page(
    app: &TestApp,
    by: &TestUser,
    key: &str,
    title: &str,
    parent: Option<&Value>,
) -> Value {
    let body = json!({ "title": title, "parent_id": parent.map(id) });
    create(app, by, key, body).await
}

/// The live tree from the top down, as `title` or `parent/title`.
async fn titles(app: &TestApp, by: &TestUser, key: &str) -> Vec<String> {
    fn walk(nodes: &[Value], parent: Option<&Value>, out: &mut Vec<String>) {
        let above = parent.map_or(&Value::Null, |p| &p["id"]);
        for n in nodes.iter().filter(|n| n["parent_id"] == *above) {
            let prefix = parent.map_or(String::new(), |p| format!("{}/", text(p, "title")));
            out.push(prefix + text(n, "title"));
            walk(nodes, Some(n), out);
        }
    }
    let res = get(app, by, &format!("/projects/{key}/pages")).await;
    res.assert_status(200);
    let mut out = Vec::new();
    walk(res.json.as_array().unwrap(), None, &mut out);
    out
}

async fn trashed(app: &TestApp, by: &TestUser, key: &str) -> Vec<(String, i64)> {
    let res = get(app, by, &format!("/projects/{key}/pages/trash")).await;
    res.assert_status(200);
    let items = res.json["items"].as_array().unwrap();
    items
        .iter()
        .map(|t| (text(t, "title").to_owned(), t["pages"].as_i64().unwrap()))
        .collect()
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

async fn archive(app: &TestApp, by: &TestUser, on: bool) {
    let body = json!({ "is_archived": on });
    let res = send(app, by, Method::PATCH, "/projects/SEC", body).await;
    res.assert_status(200);
}

/// What the tree must always be, whatever happened to it.
async fn assert_sound(pool: &PgPool) {
    let broken: Vec<String> = sqlx::query_scalar(
        "WITH RECURSIVE down AS (
             SELECT id, 1 AS n FROM pages WHERE parent_id IS NULL
             UNION ALL SELECT p.id, down.n + 1 FROM down JOIN pages p ON p.parent_id = down.id)
         SELECT 'cut off: ' || id FROM pages WHERE id NOT IN (SELECT id FROM down)
         UNION ALL SELECT 'too deep: ' || id FROM down WHERE n > $1
         UNION ALL SELECT 'live below trash: ' || c.id FROM pages c JOIN pages p ON p.id = c.parent_id
                    WHERE c.deleted_at IS NULL AND p.deleted_at IS NOT NULL
         UNION ALL SELECT 'root in another state: ' || c.id FROM pages c JOIN pages r ON r.id = c.trash_root_id
                    WHERE r.trash_root_id IS DISTINCT FROM r.id
         UNION ALL SELECT 'rank: ' || id FROM pages WHERE rank !~ '^[0-9a-z]{12}$'
         UNION ALL SELECT 'version: ' || p.id FROM pages p LEFT JOIN page_versions v
                      ON v.page_id = p.id AND v.version = p.version WHERE v.id IS NULL
         UNION ALL SELECT 'usage: ' || p.id FROM projects p LEFT JOIN page_text_usage u ON u.project_id = p.id
                    WHERE COALESCE(u.bytes, 0) <>
                          (SELECT COALESCE(sum(octet_length(title) + octet_length(body)), 0)
                             FROM pages WHERE project_id = p.id)
                        + (SELECT COALESCE(sum(octet_length(v.title) + octet_length(v.body)), 0)
                             FROM page_versions v JOIN pages g ON g.id = v.page_id WHERE g.project_id = p.id)
         UNION ALL SELECT 'value elsewhere: ' || v.id FROM pi_values v
                     JOIN pages p ON v.owner_table = 'pages' AND v.owner_id = p.id::text
                    WHERE v.project_id <> p.project_id
         UNION ALL SELECT 'version value elsewhere: ' || v.id FROM pi_values v
                     JOIN page_versions g ON v.owner_table = 'page_versions' AND v.owner_id = g.id::text
                     JOIN pages p ON p.id = g.page_id WHERE v.project_id <> p.project_id
         UNION ALL SELECT 'orphan value: ' || v.id FROM pi_values v
                    WHERE (v.owner_table = 'pages' AND v.owner_id NOT IN (SELECT id::text FROM pages))
                       OR (v.owner_table = 'page_versions' AND v.owner_id NOT IN (SELECT id::text FROM page_versions))",
    )
    .bind(i32::try_from(MAX_DEPTH).unwrap())
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(broken, Vec::<String>::new());
}

// -------------------------------------------------------------------- access

/// Every operation on pages with a body that is valid, and who may do it.
fn operations(p: &Value) -> Vec<(Method, String, Value, &'static str)> {
    let at = |rest: &str| format!("/pages/{}{rest}", id(p));
    // By its key; a space has only an id.
    let project = &p["project"];
    let project = project["key"].as_str().or(project["id"].as_str());
    let of_project = |rest: &str| format!("/projects/{}/pages{rest}", project.unwrap_or("SEC"));
    vec![
        (Method::GET, of_project(""), Value::Null, "viewer"),
        (Method::GET, at(""), Value::Null, "viewer"),
        (Method::GET, at("/versions"), Value::Null, "viewer"),
        (Method::GET, at("/versions/1"), Value::Null, "viewer"),
        (Method::GET, at("/backlinks"), Value::Null, "viewer"),
        (
            Method::GET,
            format!("/pages/resolve?path=/p/{}", text(p, "short_id")),
            Value::Null,
            "viewer",
        ),
        (
            Method::POST,
            of_project(""),
            json!({ "title": "n" }),
            "member",
        ),
        (
            Method::PATCH,
            at(""),
            json!({ "version": 1, "slug": "x" }),
            "member",
        ),
        (
            Method::POST,
            at("/move"),
            json!({ "parent_id": null }),
            "member",
        ),
        (
            Method::POST,
            at("/versions/1/restore"),
            Value::Null,
            "member",
        ),
        (Method::GET, of_project("/trash"), Value::Null, "member"),
        (Method::DELETE, at(""), Value::Null, "member"),
        (Method::POST, at("/restore"), Value::Null, "member"),
        (Method::DELETE, at("?permanent=true"), Value::Null, "admin"),
    ]
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_operation_checks_the_role(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", SENTINEL, None).await;
    let ops = operations(&p);

    // The table is complete.
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let documented = spec["paths"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|ops| ops.as_object().unwrap().values())
        .filter(|op| op["tags"] == json!(["pages"]))
        .count();
    // `DELETE` is in the table twice.
    assert_eq!(documented, ops.len() - 1);

    check_roles(&app, &p, &[&t.outsider], &[&t.viewer], &t.member, &t.admin).await;
}

/// Each operation on the page `p` in turn, by everyone who may not and then by
/// the least who may. `outsiders` must not learn that there is anything.
async fn check_roles(
    app: &TestApp,
    p: &Value,
    outsiders: &[&TestUser],
    viewers: &[&TestUser],
    member: &TestUser,
    admin: &TestUser,
) {
    for (method, path, body, min) in operations(p) {
        let run = |by| send(app, by, method.clone(), &path, body.clone());
        let anonymous = app
            .request(method.clone(), &format!("/api/v1{path}"))
            .send()
            .await;
        anonymous.assert_status(401);
        for by in outsiders {
            let res = run(by).await;
            res.assert_status(404);
            assert!(!res.text().contains(SENTINEL));
        }
        if min == "viewer" {
            for by in viewers {
                run(by).await.assert_status(200);
            }
            continue;
        }
        for by in viewers {
            let res = run(by).await;
            let status = res.status.as_u16();
            assert!([403, 404].contains(&status), "{path}: {}", res.text());
            assert!(!res.text().contains(SENTINEL));
        }
        let by = if min == "admin" {
            run(member).await.assert_status(403);
            delete(app, member, p).await.assert_status(204);
            admin
        } else {
            member
        };
        let res = run(by).await;
        assert!(res.status.is_success(), "{method} {path}: {}", res.text());
    }
}

/// An administrator is an outsider in someone's space, and a viewer for the
/// hour that they asked for.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_operation_checks_the_role_in_a_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let root = app.admin("root1").await;
    let visitor = app.admin("root2").await;
    let space = post(&app, &t.admin, "/me/space", json!({})).await.json;
    let space = id(&space);
    add_member(&app, space, &t.admin, &t.member, "member").await;
    add_member(&app, space, &t.admin, &t.viewer, "viewer").await;
    let p = page(&app, &t.member, space, SENTINEL, None).await;
    let access = format!("/admin/spaces/{space}/access");
    post(&app, &visitor, &access, json!({ "reason": "r" }))
        .await
        .assert_status(201);
    // Hidden, the page and the space look like none at all.
    let none = json!({
        "id": uuid::Uuid::now_v7(), "short_id": "zzzzzzz9",
        "project": { "key": null, "id": uuid::Uuid::now_v7() }
    });
    let logs = Logs::default();
    let _guard = logs.capture();
    let counted = async |by: &TestUser, method: &Method, path: &str, body: &Value| {
        let before = logs.statements();
        let res = send(&app, by, method.clone(), path, body.clone()).await;
        let statements = logs.statements() - before;
        assert!(statements > 0);
        (res, statements)
    };
    for by in [&t.outsider, &root] {
        // What a token does the first time it is used.
        get(&app, by, "/me").await;
        for (hidden, missing) in operations(&p).into_iter().zip(operations(&none)) {
            let (method, path, body, _) = hidden;
            let (a, work) = counted(by, &method, &path, &body).await;
            let (b, same_work) = counted(by, &method, &missing.1, &body).await;
            b.assert_status(404);
            assert_eq!(fingerprint(&a), fingerprint(&b), "{path}: {}", a.text());
            assert_eq!(work, same_work, "{method} {path}: statements");
        }
    }
    let outsiders = [&t.outsider, &root];
    let viewers = [&t.viewer, &visitor];
    check_roles(&app, &p, &outsiders, &viewers, &t.member, &t.admin).await;
}

/// A private page, one in the trash (for viewers), one of a project whose
/// pages are off (for others) and none at all: the same bytes and headers.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hidden_and_missing_pages_look_the_same(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let private = page(&app, &t.member, "SEC", SENTINEL, None).await;
    let gone = page(&app, &t.member, "SEC", &format!("{SENTINEL} gone"), None).await;
    delete(&app, &t.member, &gone).await.assert_status(204);
    let none = json!({ "id": uuid::Uuid::now_v7(), "short_id": "zzzzzzz9", "path": "/projects/NOPE/pages/a-zzzzzzz9" });

    let same = async |by: &TestUser, hidden: &Value| {
        let pairs = operations(hidden).into_iter().zip(operations(&none));
        let mut compared = 0;
        for ((method, path, body, _), (_, missing, _, _)) in pairs {
            if path == missing {
                continue; // about the project, not the page
            }
            let a = send(&app, by, method.clone(), &path, body.clone()).await;
            let b = send(&app, by, method.clone(), &missing, body).await;
            assert_eq!(b.status.as_u16(), 404, "{missing}");
            assert_eq!(
                fingerprint(&a),
                fingerprint(&b),
                "{method} {path}: {}",
                a.text()
            );
            compared += 1;
        }
        assert_eq!(compared, 11);
        // By path: with the id, without it, and by the short id.
        let path = text(hidden, "path");
        for p in [path, &path[..path.len() - 9], text(hidden, "short_id")] {
            let a = get(&app, by, &format!("/pages/resolve?path={p}")).await;
            let b = get(&app, by, "/pages/resolve?path=/projects/NOPE/pages/a").await;
            assert_eq!(fingerprint(&a), fingerprint(&b), "{p}");
        }
    };
    same(&t.outsider, &private).await;
    same(&t.outsider, &gone).await;
    same(&t.viewer, &gone).await;

    // The same for a project: with pages on, off, and without the project.
    let project = |key: &'static str| get(&app, &t.outsider, key);
    let missing = fingerprint(&project("/projects/NOPE/pages").await);
    assert_eq!(fingerprint(&project("/projects/SEC/pages").await), missing);
    let off = json!({ "pages_enabled": false });
    send(&app, &t.admin, Method::PATCH, "/projects/SEC", off)
        .await
        .assert_status(200);
    assert_eq!(fingerprint(&project("/projects/SEC/pages").await), missing);
    same(&t.outsider, &private).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_that_are_off_are_hidden_from_everyone_and_kept(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", SENTINEL, None).await;
    let switch = async |on: bool| {
        let body = json!({ "pages_enabled": on });
        send(&app, &t.admin, Method::PATCH, "/projects/SEC", body)
            .await
            .assert_status(200);
    };
    switch(false).await;
    for (method, path, body, _) in operations(&p) {
        let res = send(&app, &t.admin, method.clone(), &path, body).await;
        assert_eq!(res.status.as_u16(), 404, "{method} {path}");
        assert_eq!(res.json["type"], "pages_disabled", "{method} {path}");
        assert!(!res.text().contains(SENTINEL));
    }
    let by_name = format!("/pages/resolve?path=/projects/SEC/pages/{SENTINEL}");
    assert_eq!(
        get(&app, &t.admin, &by_name).await.json["type"],
        "pages_disabled"
    );
    // Moving a page there fails too, without saying more than the switch does.
    create_project(&app, &t.member, "OWN").await;
    let own = page(&app, &t.member, "OWN", "own", None).await;
    let res = move_to(
        &app,
        &t.member,
        &own,
        json!({ "project": "SEC", "parent_id": null }),
    )
    .await;
    assert_invalid(&res, "project");
    switch(true).await;
    assert_eq!(titles(&app, &t.viewer, "SEC").await, [SENTINEL]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn archived_projects_and_maintenance_stop_writes(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", "kept", None).await;
    let writes = || {
        let ops = operations(&p).into_iter();
        ops.filter(|(method, ..)| *method != Method::GET)
    };

    let root = app.admin("root").await;
    let maintenance = async |on: bool| {
        let body = json!({ "maintenance": { "enabled": on } });
        send(&app, &root, Method::PATCH, "/admin/settings", body)
            .await
            .assert_status(200);
    };
    maintenance(true).await;
    for (method, path, body, _) in writes() {
        send(&app, &t.admin, method, &path, body)
            .await
            .assert_status(503);
    }
    get(&app, &t.viewer, &format!("/pages/{}", id(&p)))
        .await
        .assert_status(200);
    maintenance(false).await;

    archive(&app, &t.admin, true).await;
    for (method, path, body, _) in writes() {
        let res = send(&app, &t.admin, method.clone(), &path, body).await;
        assert_eq!(res.status.as_u16(), 409, "{method} {path}: {}", res.text());
    }
    get(&app, &t.viewer, &format!("/pages/{}", id(&p)))
        .await
        .assert_status(200);
    create_project(&app, &t.member, "OWN").await;
    let own = page(&app, &t.member, "OWN", "own", None).await;
    move_to(
        &app,
        &t.member,
        &own,
        json!({ "project": "SEC", "parent_id": null }),
    )
    .await
    .assert_status(409);
}

// -------------------------------------------------------- creating, reading

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_has_everything_the_contract_names(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let top = page(&app, &t.member, "SEC", "Guides", None).await;
    let body =
        json!({ "title": "  Install on Kubernetes  ", "body": " raw\n", "parent_id": id(&top) });
    let p = create(&app, &t.member, t.id(), body).await;
    let keys: Vec<&String> = p.as_object().unwrap().keys().collect();
    let mut expected = [
        "id",
        "short_id",
        "project",
        "space",
        "parent_id",
        "ancestors",
        "title",
        "slug",
        "body",
        "version",
        "path",
        "created_by",
        "updated_by",
        "created_at",
        "updated_at",
        "deleted_at",
        "my_role",
    ];
    expected.sort_unstable();
    assert_eq!(keys, expected);
    let short = text(&p, "short_id");
    assert_eq!(
        p["project"],
        json!({ "id": t.id(), "key": "SEC", "name": "Project SEC", "kind": "team" })
    );
    assert_eq!(p["space"], Value::Null);
    assert_eq!(
        p["ancestors"],
        json!([{ "id": id(&top), "short_id": top["short_id"], "title": "Guides", "slug": "guides" }])
    );
    assert_eq!(p["title"], "Install on Kubernetes");
    assert_eq!(p["body"], " raw\n", "kept as it was sent");
    assert_eq!(
        p["path"],
        format!("/projects/SEC/pages/guides/install-on-kubernetes-{short}")
    );
    assert_eq!(
        (&p["version"], &p["my_role"]),
        (&json!(1), &json!("member"))
    );
    assert_eq!(p["created_by"]["id"], json!(t.member.id));

    for ident in [id(&p), short] {
        let res = get(&app, &t.viewer, &format!("/pages/{ident}")).await;
        assert_eq!(
            (&res.json["id"], &res.json["my_role"]),
            (&p["id"], &json!("viewer"))
        );
    }
    let tree = get(&app, &t.viewer, "/projects/sec/pages").await;
    let keys: Vec<&String> = tree.json[0].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "id",
            "parent_id",
            "rank",
            "short_id",
            "slug",
            "title",
            "updated_at"
        ]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn what_a_page_may_hold(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let try_new = |body| post(&app, &t.member, "/projects/SEC/pages", body);
    for (body, field) in [
        (json!({ "title": "  " }), "title"),
        (json!({ "title": "x".repeat(256) }), "title"),
        (json!({ "title": "a\0b" }), "title"),
        (json!({ "title": "a", "body": "a\0b" }), "body"),
        (json!({ "title": "a", "body": "x".repeat(200_001) }), "body"),
    ] {
        assert_invalid(&try_new(body).await, field);
    }
    // The longest body fits, however it is encoded.
    let longest = "\u{1F600}".repeat(200_000);
    let escaped = format!(
        r#"{{"title":"a","body":"{}"}}"#,
        r"\ud83d\ude00".repeat(200_000)
    );
    let req = app.post("/api/v1/projects/SEC/pages").token(&t.member);
    let res = req.body("application/json", escaped).send().await;
    res.assert_status(201);
    assert_eq!(res.json["body"], longest);
    let res = try_new(json!({ "title": "a", "body": "x".repeat(4_000_000) })).await;
    res.assert_status(413);
}

/// Naming a page or project that is hidden, elsewhere or in the trash reads
/// like naming one that does not exist.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn wrong_places_say_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let hidden = page(&app, &t.member, "SEC", SENTINEL, None).await;
    create_project(&app, &t.outsider, "OWN").await;
    let own = page(&app, &t.outsider, "OWN", "own", None).await;
    let gone = page(&app, &t.outsider, "OWN", "gone", None).await;
    delete(&app, &t.outsider, &gone).await.assert_status(204);
    let missing = json!(uuid::Uuid::now_v7());

    for field in ["parent_id", "after_id"] {
        let new = async |v: &Value| {
            let res = post(
                &app,
                &t.outsider,
                "/projects/OWN/pages",
                json!({ "title": "n", field: v }),
            )
            .await;
            assert_invalid(&res, field);
            fingerprint(&res)
        };
        let expected = new(&missing).await;
        assert_eq!(new(&hidden["id"]).await, expected);
        assert_eq!(new(&gone["id"]).await, expected);
    }
    for field in ["parent_id", "before_id", "after_id"] {
        let to = async |v: &Value| {
            let mut body = json!({ "parent_id": null });
            body[field] = v.clone();
            let res = move_to(&app, &t.outsider, &own, body).await;
            assert_invalid(&res, field);
            fingerprint(&res)
        };
        assert_eq!(to(&hidden["id"]).await, to(&missing).await);
    }
    let into = async |project: &str| {
        let res = move_to(
            &app,
            &t.outsider,
            &own,
            json!({ "project": project, "parent_id": null }),
        )
        .await;
        assert_invalid(&res, "project");
        fingerprint(&res)
    };
    assert_eq!(into("SEC").await, into("NOPE").await);
    // A viewer of the target sees it, but may not write there.
    let by_viewer = page(&app, &t.member, "SEC", "x", None).await;
    move_to(&app, &t.viewer, &by_viewer, json!({ "parent_id": null }))
        .await
        .assert_status(403);
    add_member(&app, "SEC", &t.admin, &t.outsider, "viewer").await;
    move_to(
        &app,
        &t.outsider,
        &own,
        json!({ "project": "SEC", "parent_id": null }),
    )
    .await
    .assert_status(403);
}

// ----------------------------------------------------------- slugs and paths

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn slugs_follow_the_title_until_someone_chooses_one(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let first = page(&app, &t.member, "SEC", "Install", None).await;
    let p = page(&app, &t.member, "SEC", "install!", None).await;
    assert_eq!(
        (text(&first, "slug"), text(&p, "slug")),
        ("install", "install-2")
    );
    let edit = async |version: i32, mut body: Value| {
        body["version"] = json!(version);
        let res = patch(&app, &t.member, &p, body).await;
        res.assert_status(200);
        (
            text(&res.json, "slug").to_owned(),
            res.json["version"].as_i64().unwrap(),
        )
    };
    // The same words: the address stays.
    assert_eq!(
        edit(1, json!({ "title": "INSTALL" })).await,
        ("install-2".into(), 2)
    );
    assert_eq!(
        edit(2, json!({ "title": "Set up" })).await,
        ("set-up".into(), 3)
    );
    // Chosen: written like any slug, no new version, and then it stays.
    assert_eq!(
        edit(3, json!({ "slug": "  My Place/ " })).await,
        ("my-place".into(), 3)
    );
    assert_eq!(
        edit(3, json!({ "title": "Other" })).await,
        ("my-place".into(), 4)
    );
    assert_eq!(
        edit(4, json!({ "slug": "install" })).await,
        ("install-2".into(), 4)
    );
    // Back to the title.
    assert_eq!(edit(4, json!({ "slug": null })).await, ("other".into(), 4));
    assert_eq!(
        edit(4, json!({ "title": "Again" })).await,
        ("again".into(), 5)
    );
    let res = patch(&app, &t.member, &p, json!({ "version": 5, "slug": "🚀" })).await;
    assert_invalid(&res, "slug");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn paths_lead_to_pages(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let top = page(&app, &t.member, "SEC", "Café & bar", None).await;
    let p = page(&app, &t.member, "SEC", "Install", Some(&top)).await;
    let find = async |path: &str| {
        let query = oxidocket::percent::encode_segment(path);
        let res = get(&app, &t.viewer, &format!("/pages/resolve?path={query}")).await;
        res.json["id"].as_str().map(str::to_owned)
    };
    let (short, full) = (text(&p, "short_id"), text(&p, "path"));
    let expected = Some(id(&p).to_owned());
    for path in [
        full.to_owned(),
        format!("{full}/"),
        format!("/p/{short}"),
        // The id decides, whatever the names are.
        format!("/projects/SEC/pages/old/names-{short}"),
        format!("/projects/OTHER/pages/x-{short}"),
        "/projects/SEC/pages/caf%C3%A9-bar/install".into(),
        "/projects/sec/pages/café-bar/install".into(),
        // An id that is gone: the names do.
        "/projects/SEC/pages/café-bar/install-zzzzzzz9".into(),
    ] {
        assert_eq!(find(&path).await, expected, "{path}");
    }
    for path in [
        "/projects/SEC/pages/install",
        "/projects/SEC/pages/café-bar/install/more",
        "/u/ada/install",
        "/p/zzzzzzz9",
        "nonsense",
    ] {
        assert_eq!(find(path).await, None, "{path}");
    }
    // A slug that ends like an id is found by its own name.
    let odd = page(&app, &t.member, "SEC", "Release 23456789", None).await;
    assert_eq!(
        find("/projects/SEC/pages/release-23456789").await,
        Some(id(&odd).to_owned())
    );
}

// ------------------------------------------------------ editing and versions

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_stale_edit_shows_the_current_page(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", "Plan", None).await;
    let edit = |body: &str, version: i32| {
        let body = json!({ "version": version, "body": body });
        async { patch(&app, &t.member, &p, body).await }
    };
    // Two edits of the same version at once: one is saved.
    let (a, b) = tokio::join!(edit("mine", 1), edit("yours", 1));
    let (saved, stale) = if a.status == 200 { (a, b) } else { (b, a) };
    saved.assert_status(200);
    stale.assert_status(409);
    assert_eq!(
        stale.header("content-type"),
        Some("application/problem+json")
    );
    assert_eq!(
        (&stale.json["type"], &stale.json["status"]),
        (&json!("conflict"), &json!(409))
    );
    assert_eq!(stale.json["current"], saved.json);
    // Nothing of it was kept.
    let versions = get(&app, &t.viewer, &format!("/pages/{}/versions", id(&p))).await;
    assert_eq!(versions.json["items"].as_array().unwrap().len(), 2);
    // Saving what is there makes no version.
    let same = patch(
        &app,
        &t.member,
        &p,
        json!({ "version": 2, "body": saved.json["body"] }),
    )
    .await;
    assert_eq!(same.json, saved.json);
    // `null` clears the body.
    let cleared = patch(&app, &t.member, &p, json!({ "version": 2, "body": null })).await;
    assert_eq!(
        (&cleared.json["body"], &cleared.json["version"]),
        (&json!(""), &json!(3))
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn versions_are_listed_read_and_restored(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let body =
        json!({ "title": "Ask ada@example.com", "body": "or ada@example.com and bob@example.com" });
    let p = create(&app, &t.member, "SEC", body).await;
    assert_eq!(p["slug"], "ask-email");
    for n in 2..=5 {
        let body = json!({ "version": n - 1, "title": "Later", "body": format!("text {n}") });
        patch(&app, &t.admin, &p, body).await.assert_status(200);
    }
    let versions = format!("/pages/{}/versions", id(&p));
    // Two at a time.
    let (mut seen, mut cursor) = (Vec::new(), String::new());
    loop {
        let res = get(&app, &t.viewer, &format!("{versions}?limit=2{cursor}")).await;
        res.assert_status(200);
        for v in res.json["items"].as_array().unwrap() {
            assert!(v.get("body").is_none(), "a list has no bodies");
            seen.push(v["version"].as_i64().unwrap());
        }
        match res.json["next_cursor"].as_str() {
            Some(c) => cursor = format!("&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(seen, [5, 4, 3, 2, 1]);
    let first = get(&app, &t.viewer, &format!("{versions}/1")).await;
    assert_eq!(first.json["title"], "Ask ada@example.com");
    assert_eq!(first.json["author"]["id"], json!(t.member.id));
    for missing in ["0", "6", "-1"] {
        get(&app, &t.viewer, &format!("{versions}/{missing}"))
            .await
            .assert_status(404);
    }

    let res = post(
        &app,
        &t.admin,
        &format!("{versions}/1/restore"),
        Value::Null,
    )
    .await;
    res.assert_status(200);
    assert_eq!(
        (&res.json["version"], &res.json["slug"]),
        (&json!(6), &json!("ask-email"))
    );
    assert_eq!(res.json["body"], "or ada@example.com and bob@example.com");
    // Its addresses are its own: they stay when the old version goes.
    sqlx::query("DELETE FROM page_versions WHERE version < 6")
        .execute(&pool)
        .await
        .unwrap();
    let again = get(&app, &t.viewer, &format!("/pages/{}", id(&p))).await;
    assert_eq!(again.json["body"], "or ada@example.com and bob@example.com");
    let sixth = get(&app, &t.viewer, &format!("{versions}/6")).await;
    assert_eq!(sixth.json["body"], again.json["body"]);
    // Restoring what is there already changes nothing.
    let same = post(
        &app,
        &t.admin,
        &format!("{versions}/6/restore"),
        Value::Null,
    )
    .await;
    assert_eq!(same.json["version"], 6);
    assert_sound(&pool).await;
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT title || body || slug FROM pages UNION ALL SELECT title || body FROM page_versions",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        stored.iter().all(|s| !s.contains("example.com")),
        "{stored:?}"
    );
}

/// Quick saves cannot push out a page's history: a version goes only when it
/// is beyond the newest 1,000 and older than 30 days.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_old_versions_beyond_the_newest_go(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", "p", None).await;
    let age = async |up_to: i32, days: i32| {
        sqlx::query(
            "UPDATE page_versions SET created_at = now() - make_interval(days => $2)
              WHERE version <= $1",
        )
        .bind(up_to)
        .bind(days)
        .execute(&pool)
        .await
        .unwrap();
    };
    let kept = async || -> (i32, i32, i64) {
        sqlx::query_as("SELECT min(version), max(version), count(*) FROM page_versions")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let save = async |version: i32| {
        let body = json!({ "version": version, "body": format!("b{version}") });
        let (n, res) = statements(&pool, patch(&app, &t.member, &p, body)).await;
        res.assert_status(200);
        assert_sound(&pool).await;
        n
    };
    let few = save(1).await;

    // 200 more than the newest 1,000, all saved just now.
    let last = MAX_VERSIONS + 200;
    sqlx::query(
        "INSERT INTO page_versions (id, page_id, version, title, body)
         SELECT gen_random_uuid(), $1::uuid, n, 'p', 'text' FROM generate_series(3, $2) n",
    )
    .bind(id(&p))
    .bind(last)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE pages SET version = $1")
        .bind(last)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(save(last).await, few);
    assert_eq!(kept().await, (1, last + 1, i64::from(last) + 1));

    // Of those beyond, the ones older than 30 days go.
    age(150, 29).await;
    age(100, 31).await;
    assert_eq!(save(last + 1).await, few, "however many go");
    assert_eq!(kept().await, (101, last + 2, i64::from(last) - 98));

    // However old, the newest 1,000 stay.
    age(last + 2, 400).await;
    // A save looks at the 100 oldest only, so the next one does the rest.
    assert_eq!(save(last + 2).await, few);
    assert_eq!(kept().await.0, 201);
    save(last + 3).await;
    let newest = (last + 5 - MAX_VERSIONS, last + 4, i64::from(MAX_VERSIONS));
    assert_eq!(kept().await, newest);
}

// --------------------------------------------------------------------- moves

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn siblings_have_an_order(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let a = page(&app, &t.member, "SEC", "a", None).await;
    let b = page(&app, &t.member, "SEC", "b", None).await;
    let c = create(
        &app,
        &t.member,
        "SEC",
        json!({ "title": "c", "after_id": id(&a) }),
    )
    .await;
    assert_eq!(titles(&app, &t.viewer, "SEC").await, ["a", "c", "b"]);
    let to = |page, body| move_to(&app, &t.member, page, body);
    to(&b, json!({ "parent_id": null, "before_id": id(&a) }))
        .await
        .assert_status(200);
    assert_eq!(titles(&app, &t.viewer, "SEC").await, ["b", "a", "c"]);
    to(&b, json!({ "parent_id": null, "after_id": id(&a) }))
        .await
        .assert_status(200);
    assert_eq!(titles(&app, &t.viewer, "SEC").await, ["a", "b", "c"]);
    to(&a, json!({ "parent_id": null }))
        .await
        .assert_status(200);
    assert_eq!(titles(&app, &t.viewer, "SEC").await, ["b", "c", "a"]);
    let res = to(&a, json!({ "parent_id": id(&b) })).await;
    assert_eq!(
        (&res.json["parent_id"], &res.json["version"]),
        (&b["id"], &json!(1))
    );
    assert_eq!(titles(&app, &t.viewer, "SEC").await, ["b", "b/a", "c"]);

    // `parent_id` must be given, one neighbor at most, not itself, and a
    // neighbor is a child of the new parent.
    to(&c, json!({})).await.assert_status(422);
    let both = json!({ "parent_id": null, "before_id": id(&b), "after_id": id(&b) });
    assert_invalid(&to(&c, both).await, "after_id");
    assert_invalid(
        &to(&c, json!({ "parent_id": null, "after_id": id(&c) })).await,
        "after_id",
    );
    assert_invalid(
        &to(&c, json!({ "parent_id": null, "after_id": id(&a) })).await,
        "after_id",
    );
    assert_invalid(&to(&b, json!({ "parent_id": id(&b) })).await, "parent_id");
    assert_invalid(&to(&b, json!({ "parent_id": id(&a) })).await, "parent_id");
    assert_sound(&pool).await;
}

/// Always into the same gap, so that ranks run out and neighbors move.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn crowded_ranks_are_spread_while_others_write(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    let first = page(&app, &t.member, "SEC", "first", None).await;
    let hidden = page(&app, &t.member, "SEC", &format!("{SENTINEL} trashed"), None).await;
    delete(&app, &t.member, &hidden).await.assert_status(204);
    let last = page(&app, &t.member, "SEC", "last", None).await;
    // Three ranks in a row: no room between them.
    for (p, rank) in [
        (&first, "i00000000000"),
        (&hidden, "i00000000001"),
        (&last, "i00000000002"),
    ] {
        sqlx::query("UPDATE pages SET rank = $2 WHERE id = $1::uuid")
            .bind(id(p))
            .bind(rank)
            .execute(&pool)
            .await
            .unwrap();
    }
    listen(&app).await;
    let topic = format!("project:{}", t.id());
    let (_, mut project, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(project.next().await.0, "ready");
    let new = |n: i32| {
        let body = json!({ "title": format!("n{n}"), "after_id": id(&first) });
        create(&app, &t.member, "SEC", body)
    };
    tokio::join!(new(1), new(2), new(3), new(4));
    let order = titles(&app, &t.viewer, "SEC").await;
    assert_eq!((order[0].as_str(), order[5].as_str()), ("first", "last"));
    assert_sound(&pool).await;
    // Followers learn the new ranks, but not of the page in the trash.
    let mut reranked = 0;
    let mut created = 0;
    while created < 4 {
        let (kind, event) = project.next().await;
        created += i32::from(kind == "page.created");
        reranked += i32::from(kind == "page.reranked");
        assert!(!event.to_string().contains(id(&hidden)), "{event}");
    }
    assert!(reranked > 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn trees_have_a_greatest_depth(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let mut line = vec![page(&app, &t.member, "SEC", "p1", None).await];
    for n in 2..=MAX_DEPTH {
        line.push(page(&app, &t.member, "SEC", &format!("p{n}"), line.last()).await);
    }
    let body = json!({ "title": "deeper", "parent_id": id(line.last().unwrap()) });
    assert_invalid(
        &post(&app, &t.member, "/projects/SEC/pages", body).await,
        "parent_id",
    );
    // Two levels, of which the lower one is in the trash: it would come back.
    let two = page(&app, &t.member, "SEC", "two", None).await;
    let below = page(&app, &t.member, "SEC", "below", Some(&two)).await;
    delete(&app, &t.member, &below).await.assert_status(204);
    let under = |n: usize| json!({ "parent_id": id(&line[n - 1]) });
    assert_invalid(
        &move_to(&app, &t.member, &two, under(MAX_DEPTH - 1)).await,
        "parent_id",
    );
    move_to(&app, &t.member, &two, under(MAX_DEPTH - 2))
        .await
        .assert_status(200);
    restore(&app, &t.member, &below).await.assert_status(200);
    assert_sound(&pool).await;
}

/// Each move alone is fine; both would make a circle.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn moves_at_once_cannot_make_a_circle(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    for n in 0..8 {
        let a = page(&app, &t.member, "SEC", &format!("a{n}"), None).await;
        let b = page(&app, &t.member, "SEC", &format!("b{n}"), None).await;
        let (x, y) = tokio::join!(
            move_to(&app, &t.member, &a, json!({ "parent_id": id(&b) })),
            move_to(&app, &t.admin, &b, json!({ "parent_id": id(&a) })),
        );
        let mut statuses = [x.status.as_u16(), y.status.as_u16()];
        statuses.sort_unstable();
        assert_eq!(statuses, [200, 422], "{} {}", x.text(), y.text());
    }
    assert_sound(&pool).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_moves_to_another_project_with_everything(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    create_project(&app, &t.admin, "OWN").await;
    add_member(&app, "OWN", &t.admin, &t.member, "member").await;
    let taken = page(&app, &t.member, "OWN", "Guide", None).await;
    let address = |n: i32| json!({ "title": format!("t{n}@example.com"), "body": format!("b{n}@example.com") });
    let top = page(&app, &t.member, "SEC", "Guide", None).await;
    let mut child = address(1);
    child["parent_id"] = top["id"].clone();
    let child = create(&app, &t.member, "SEC", child).await;
    let mut gone = address(2);
    gone["parent_id"] = child["id"].clone();
    let gone = create(&app, &t.member, "SEC", gone).await;
    patch(
        &app,
        &t.member,
        &child,
        json!({ "version": 1, "body": "c@example.com" }),
    )
    .await
    .assert_status(200);
    delete(&app, &t.member, &gone).await.assert_status(204);

    // A member may not take it away, also not one of both.
    let away = json!({ "project": "OWN", "parent_id": null });
    let refused = move_to(&app, &t.member, &top, away).await;
    refused.assert_status(403);
    assert!(
        refused.text().contains("project admin"),
        "{}",
        refused.text()
    );
    let res = move_to(
        &app,
        &t.admin,
        &top,
        json!({ "project": "OWN", "parent_id": null }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(
        (&res.json["slug"], &res.json["project"]["key"]),
        (&json!("guide-2"), &json!("OWN"))
    );
    assert_sound(&pool).await;
    assert_eq!(titles(&app, &t.member, "SEC").await, Vec::<String>::new());
    assert_eq!(
        titles(&app, &t.member, "OWN").await,
        ["Guide", "Guide", "Guide/t1@example.com"]
    );
    // What was deleted before stays, with the people who can restore it.
    assert_eq!(
        trashed(&app, &t.member, "SEC").await,
        [("t2@example.com".into(), 1)]
    );
    assert_eq!(trashed(&app, &t.member, "OWN").await, []);
    // Texts still open, also of versions and of what stayed.
    let old = get(
        &app,
        &t.member,
        &format!("/pages/{}/versions/1", id(&child)),
    )
    .await;
    assert_eq!(old.json["body"], "b1@example.com");
    let back = restore(&app, &t.member, &gone).await;
    assert_eq!(
        (&back.json["body"], &back.json["parent_id"]),
        (&json!("b2@example.com"), &Value::Null)
    );
    // The old project's people have lost it, and its old link says no more
    // than any other.
    get(&app, &t.viewer, &format!("/pages/{}", id(&child)))
        .await
        .assert_status(404);
    // The log of each project tells its half.
    let logged: Vec<(String, bool, Value)> = sqlx::query_as(
        "SELECT action, project_id = $1::uuid, data FROM audit_log WHERE action LIKE 'page.move%' ORDER BY id",
    )
    .bind(t.id()).fetch_all(&pool).await.unwrap();
    let pages = json!({ "pages": 2 });
    assert_eq!(
        logged,
        [
            ("page.move_out".into(), true, pages.clone()),
            ("page.move_in".into(), false, pages)
        ]
    );
    // Below a page there, next to its child.
    let sib = page(&app, &t.member, "OWN", "sib", Some(&taken)).await;
    let other = page(&app, &t.member, "SEC", "other", None).await;
    let to = json!({ "project": "OWN", "parent_id": id(&taken), "before_id": id(&sib) });
    move_to(&app, &t.admin, &other, to).await.assert_status(200);
    let order = titles(&app, &t.member, "OWN").await;
    let at = |t: &str| order.iter().position(|o| o == t).unwrap();
    assert!(at("Guide/other") < at("Guide/sib"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn moves_that_cross_do_not_deadlock(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "AAA").await;
    create_project(&app, &t.admin, "BBB").await;
    let mut a = page(&app, &t.admin, "AAA", "a", None).await;
    let mut b = page(&app, &t.admin, "BBB", "b", None).await;
    for n in 0..10 {
        let (there, back) = if n % 2 == 0 {
            ("BBB", "AAA")
        } else {
            ("AAA", "BBB")
        };
        let to = |project: &str| json!({ "project": project, "parent_id": null });
        let (x, y, z) = tokio::join!(
            move_to(&app, &t.admin, &a, to(there)),
            move_to(&app, &t.admin, &b, to(back)),
            // Someone edits meanwhile, with the lock of the wrong project.
            patch(
                &app,
                &t.admin,
                &a,
                json!({ "version": n + 1, "body": format!("n{n}") })
            ),
        );
        for res in [&x, &y, &z] {
            assert_eq!(res.status.as_u16(), 200, "{}", res.text());
        }
        (a, b) = (x.json.clone(), y.json.clone());
    }
    assert_sound(&pool).await;
}

/// Access is checked again under the lock: someone who lost it while their
/// request waited writes nothing.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_write_that_waited_checks_again(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", "kept", None).await;
    let mut admin = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM projects WHERE id = $1::uuid FOR NO KEY UPDATE")
        .bind(t.id())
        .execute(&mut *admin)
        .await
        .unwrap();
    sqlx::query("DELETE FROM project_members WHERE user_id = $1")
        .bind(t.member.id)
        .execute(&mut *admin)
        .await
        .unwrap();
    let (new, edited, moved, trashed, ()) = tokio::join!(
        post(
            &app,
            &t.member,
            "/projects/SEC/pages",
            json!({ "title": "late" })
        ),
        patch(&app, &t.member, &p, json!({ "version": 1, "body": "late" })),
        move_to(&app, &t.member, &p, json!({ "parent_id": null })),
        delete(&app, &t.member, &p),
        async {
            app.waiting_for_a_lock(4).await;
            admin.commit().await.unwrap();
        }
    );
    for res in [new, edited, moved, trashed] {
        res.assert_status(404);
    }
    let kept = get(&app, &t.admin, &format!("/pages/{}", id(&p))).await;
    assert_eq!(
        (&kept.json["body"], &kept.json["deleted_at"]),
        (&json!(""), &Value::Null)
    );
}

// --------------------------------------------------------------------- trash

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_subtree_goes_to_the_trash_and_comes_back(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let a = page(&app, &t.member, "SEC", "a", None).await;
    page(&app, &t.member, "SEC", "z", None).await;
    let b = page(&app, &t.member, "SEC", "b", Some(&a)).await;
    let c = page(&app, &t.member, "SEC", "c", Some(&b)).await;
    let d = page(&app, &t.member, "SEC", "d", Some(&b)).await;
    // `c` was deleted before the rest: it stays when the rest comes back.
    delete(&app, &t.member, &c).await.assert_status(204);
    delete(&app, &t.member, &a).await.assert_status(204);
    delete(&app, &t.member, &a).await.assert_status(204);
    assert_eq!(titles(&app, &t.member, "SEC").await, ["z"]);
    assert_eq!(
        trashed(&app, &t.member, "SEC").await,
        [("a".into(), 3), ("c".into(), 1)]
    );
    assert_sound(&pool).await;

    // Members read it, nobody changes it.
    let seen = get(&app, &t.member, &format!("/pages/{}", id(&d))).await;
    assert!(seen.json["deleted_at"].is_string());
    patch(&app, &t.member, &d, json!({ "version": 1, "body": "x" }))
        .await
        .assert_status(409);
    move_to(&app, &t.member, &d, json!({ "parent_id": null }))
        .await
        .assert_status(409);
    post(
        &app,
        &t.member,
        &format!("/pages/{}/versions/1/restore", id(&d)),
        Value::Null,
    )
    .await
    .assert_status(409);
    let below = json!({ "title": "n", "parent_id": id(&d) });
    assert_invalid(
        &post(&app, &t.member, "/projects/SEC/pages", below).await,
        "parent_id",
    );

    let back = restore(&app, &t.member, &a).await;
    back.assert_status(200);
    assert_eq!(
        titles(&app, &t.member, "SEC").await,
        ["a", "a/b", "b/d", "z"],
        "where it was"
    );
    assert_eq!(trashed(&app, &t.member, "SEC").await, [("c".into(), 1)]);
    restore(&app, &t.member, &a).await.assert_status(409);
    restore(&app, &t.member, &c).await.assert_status(200);
    assert_eq!(
        titles(&app, &t.member, "SEC").await,
        ["a", "a/b", "b/c", "b/d", "z"]
    );
    assert_sound(&pool).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_whose_parent_is_gone_finds_a_place(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let a = page(&app, &t.member, "SEC", "a", None).await;
    let b = page(&app, &t.member, "SEC", "b", Some(&a)).await;
    let c = page(&app, &t.member, "SEC", "c", Some(&b)).await;
    let d = page(&app, &t.member, "SEC", "d", Some(&c)).await;
    page(&app, &t.member, "SEC", "c", Some(&a)).await;
    // One page out of a batch: to the nearest live page, with what is below,
    // and with a slug that is free there.
    delete(&app, &t.member, &b).await.assert_status(204);
    let back = restore(&app, &t.member, &c).await;
    assert_eq!(
        (&back.json["parent_id"], &back.json["slug"]),
        (&a["id"], &json!("c-2"))
    );
    assert_eq!(
        titles(&app, &t.member, "SEC").await,
        ["a", "a/c", "a/c", "c/d"]
    );
    assert_eq!(trashed(&app, &t.member, "SEC").await, [("b".into(), 1)]);
    // Everything above is in the trash: the top level.
    delete(&app, &t.member, &a).await.assert_status(204);
    let back = restore(&app, &t.member, &d).await;
    assert_eq!(back.json["parent_id"], Value::Null);
    assert_eq!(titles(&app, &t.member, "SEC").await, ["d"]);
    assert_sound(&pool).await;

    // Its slug was taken meanwhile.
    delete(&app, &t.member, &d).await.assert_status(204);
    page(&app, &t.member, "SEC", "d", None).await;
    assert_eq!(restore(&app, &t.member, &d).await.json["slug"], "d-2");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn permanent_is_permanent_but_only_for_what_was_deleted(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let a = create(
        &app,
        &t.member,
        "SEC",
        json!({ "title": "a", "body": "ada@example.com" }),
    )
    .await;
    let b = page(&app, &t.member, "SEC", "b", Some(&a)).await;
    let c = page(&app, &t.member, "SEC", "c", Some(&b)).await;
    delete_forever(&app, &t.admin, &a).await.assert_status(409);
    delete(&app, &t.member, &c).await.assert_status(204);
    delete(&app, &t.member, &a).await.assert_status(204);
    delete_forever(&app, &t.member, &a).await.assert_status(403);
    delete_forever(&app, &t.admin, &a).await.assert_status(204);
    assert_sound(&pool).await;
    for gone in [&a, &b] {
        get(&app, &t.admin, &format!("/pages/{}", id(gone)))
            .await
            .assert_status(404);
    }
    let left: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM page_versions), (SELECT count(*) FROM pi_values)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (1, 0));
    // `c` was deleted on its own, and can still come back.
    assert_eq!(trashed(&app, &t.member, "SEC").await, [("c".into(), 1)]);
    assert_eq!(
        restore(&app, &t.member, &c).await.json["parent_id"],
        Value::Null
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_trash_is_listed_in_parts(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    for n in 0..5 {
        let p = page(&app, &t.member, "SEC", &format!("p{n}"), None).await;
        delete(&app, &t.member, &p).await.assert_status(204);
    }
    let first = get(&app, &t.member, "/projects/SEC/pages/trash?limit=3").await;
    let cursor = text(&first.json, "next_cursor");
    let rest = get(
        &app,
        &t.member,
        &format!("/projects/SEC/pages/trash?limit=3&cursor={cursor}"),
    )
    .await;
    let items = |r: &TestResponse| r.json["items"].as_array().unwrap().clone();
    let all: Vec<Value> = items(&first).into_iter().chain(items(&rest)).collect();
    let names: Vec<&str> = all.iter().map(|t| text(t, "title")).collect();
    assert_eq!(names, ["p4", "p3", "p2", "p1", "p0"]);
    assert_eq!(all[0]["deleted_by"]["id"], json!(t.member.id));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn old_trash_is_purged(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let queue = async || {
        let mut conn = pool.acquire().await.unwrap();
        trash::queue_due(&mut conn).await.unwrap()
    };
    let old = page(&app, &t.member, "SEC", "old", None).await;
    page(&app, &t.member, "SEC", "below", Some(&old)).await;
    let recent = page(&app, &t.member, "SEC", "recent", None).await;
    page(&app, &t.member, "SEC", "live", None).await;
    for p in [&old, &recent] {
        delete(&app, &t.member, p).await.assert_status(204);
    }
    assert!(!queue().await, "nothing is due");
    let age = async |p: &Value, days: i32| {
        sqlx::query("UPDATE pages SET deleted_at = now() - make_interval(days => $2) WHERE trash_root_id = $1::uuid")
            .bind(id(p)).bind(days).execute(&pool).await.unwrap();
    };
    age(&old, 31).await;
    age(&recent, 29).await;
    // Not while the project is archived, or its pages are off.
    for on in [false, true] {
        let body = json!({ "pages_enabled": on });
        send(&app, &t.admin, Method::PATCH, "/projects/SEC", body)
            .await
            .assert_status(200);
        if !on {
            assert!(!queue().await);
        }
    }
    archive(&app, &t.admin, true).await;
    assert!(!queue().await);
    archive(&app, &t.admin, false).await;
    assert!(queue().await);
    assert!(!queue().await, "one job is enough");
    run_jobs(&app).await;
    assert_eq!(
        trashed(&app, &t.member, "SEC").await,
        [("recent".into(), 1)]
    );
    assert_eq!(titles(&app, &t.member, "SEC").await, ["live"]);
    let (actor, data): (Option<uuid::Uuid>, Value) =
        sqlx::query_as("SELECT actor_id, data FROM audit_log WHERE action = 'page.purge'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (actor, data),
        (None, json!({ "short_id": old["short_id"], "pages": 2 }))
    );
}

// ------------------------------------------------- events, log, erasure, all

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn events_say_what_changed_but_no_titles(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "SEC").await;
    listen(&app).await;
    let (_, mut project, _) = open(&app, Some(&t.member), &format!("project:{}", t.id())).await;
    assert_eq!(project.next().await.0, "ready");
    let p = page(&app, &t.member, "SEC", SENTINEL, None).await;
    let topic = format!("page:{}", id(&p));
    caught_up(&app).await;
    let (_, mut own, _) = open(&app, Some(&t.member), &topic).await;
    assert_eq!(own.next().await.0, "ready");
    patch(
        &app,
        &t.member,
        &p,
        json!({ "version": 1, "title": format!("{SENTINEL} 2") }),
    )
    .await
    .assert_status(200);
    move_to(&app, &t.member, &p, json!({ "parent_id": null }))
        .await
        .assert_status(200);
    delete(&app, &t.member, &p).await.assert_status(204);
    restore(&app, &t.member, &p).await.assert_status(200);

    let mut ids = HashSet::new();
    for kind in [
        "page.created",
        "page.updated",
        "page.moved",
        "page.deleted",
        "page.restored",
    ] {
        let (got, event) = project.next().await;
        assert_eq!(got, kind);
        assert!(!event.to_string().contains(SENTINEL), "{event}");
        let data = &event["data"];
        assert_eq!(
            (&data["page_id"], &data["project_id"]),
            (&p["id"], &json!(t.id()))
        );
        assert_eq!(data["actor_id"], json!(t.member.id));
        ids.insert(event["id"].to_string());
        if kind == "page.updated" {
            assert_eq!(
                (&data["version"], &data["fields"]),
                (&json!(2), &json!(["title", "slug"]))
            );
        }
        if kind != "page.created" {
            // The same change, for those who follow both.
            let (_, same) = own.next().await;
            assert_eq!(same["id"], event["id"]);
        }
    }
    assert_eq!(ids.len(), 5);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn following_a_page_ends_with_access_to_it(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "SEC").await;
    create_project(&app, &t.admin, "OWN").await;
    listen(&app).await;
    let follow = async |by: &TestUser, p: &Value| {
        caught_up(&app).await;
        let (status, mut stream, _) = open(&app, Some(by), &format!("page:{}", id(p))).await;
        if status == 200 {
            assert_eq!(stream.next().await.0, "ready");
        }
        (status, stream)
    };
    let top = page(&app, &t.member, "SEC", "top", None).await;
    let p = page(&app, &t.member, "SEC", "p", Some(&top)).await;
    assert_eq!(follow(&t.outsider, &p).await.0, 404);
    // The page above goes to the trash: viewers lose this one.
    let (_, mut viewer) = follow(&t.viewer, &p).await;
    let (_, mut member) = follow(&t.member, &top).await;
    delete(&app, &t.member, &top).await.assert_status(204);
    assert_eq!(viewer.next().await.0, "revoked");
    assert_eq!(member.next().await.0, "page.deleted");
    assert_eq!(follow(&t.viewer, &p).await.0, 404);
    restore(&app, &t.member, &top).await.assert_status(200);
    // It leaves with the page above for a project the viewer cannot see.
    let (_, mut viewer) = follow(&t.viewer, &p).await;
    let (_, mut project, _) = open(&app, Some(&t.viewer), &format!("project:{}", t.id())).await;
    assert_eq!(project.next().await.0, "ready");
    move_to(
        &app,
        &t.admin,
        &top,
        json!({ "project": "OWN", "parent_id": null }),
    )
    .await
    .assert_status(200);
    assert_eq!(viewer.next().await.0, "revoked");
    let (kind, event) = project.next().await;
    assert_eq!(
        (kind.as_str(), &event["data"]["fields"]),
        ("page.moved", &json!(["project"]))
    );
    let keys: Vec<&String> = event["data"].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["actor_id", "fields", "page_id", "project_id"],
        "not where it went"
    );
}

/// Administrators of the instance learn which page it is, and no more.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_log_and_the_address_search_name_pages_by_id(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let t = team(&app, "SEC").await;
    let body = json!({ "title": SENTINEL, "body": "ask ada@example.com" });
    let p = create(&app, &t.member, "SEC", body).await;
    patch(
        &app,
        &t.member,
        &p,
        json!({ "version": 1, "body": "ask ada@example.com now" }),
    )
    .await
    .assert_status(200);
    let find = post(
        &app,
        &root,
        "/admin/pi/find",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    find.assert_status(200);
    let places: Vec<(&str, &Value, &Value, &Value)> = find.json["owners"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            (
                text(o, "owner_table"),
                &o["project_key"],
                &o["page_short_id"],
                &o["page_version"],
            )
        })
        .collect();
    let (key, short) = (json!("SEC"), &p["short_id"]);
    assert_eq!(places.len(), 3);
    assert_eq!(places[0], ("page_versions", &key, short, places[0].3));
    assert_eq!(places[2], ("pages", &key, short, &Value::Null));
    let mut versions = [places[0].3.as_i64(), places[1].3.as_i64()];
    versions.sort_unstable();
    assert_eq!(versions, [Some(1), Some(2)]);
    assert!(!find.text().contains(SENTINEL));

    let erase = post(
        &app,
        &root,
        "/admin/pi/erase",
        json!({ "email": "ada@example.com" }),
    )
    .await;
    erase.assert_status(200);
    let read = get(&app, &t.viewer, &format!("/pages/{}", id(&p))).await;
    assert_eq!(read.json["body"], "ask [removed] now");
    let old = get(&app, &t.viewer, &format!("/pages/{}/versions/1", id(&p))).await;
    assert_eq!(old.json["body"], "ask [removed]");

    delete(&app, &t.member, &p).await.assert_status(204);
    restore(&app, &t.member, &p).await.assert_status(200);
    delete(&app, &t.member, &p).await.assert_status(204);
    delete_forever(&app, &t.admin, &p).await.assert_status(204);
    let log = get(&app, &root, "/admin/audit").await;
    assert!(!log.text().contains(SENTINEL));
    let short = text(&p, "short_id");
    let gone = format!("permanently deleted the page “{short}” from SEC");
    assert!(log.text().contains(&gone), "{}", log.text());
}

/// A page that left for another project while a request waited: the request
/// starts over with the lock of the project the page is in now.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_write_follows_the_page_to_its_new_project(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    let own = create_project(&app, &t.member, "OWN").await;
    let p = page(&app, &t.member, "SEC", "p", None).await;
    let lock = async |project: &str| {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM projects WHERE id = $1::uuid FOR NO KEY UPDATE")
            .bind(project)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx
    };
    let (mut old, new) = (lock(t.id()).await, lock(id(&own)).await);
    let edit = patch(&app, &t.member, &p, json!({ "version": 1, "body": "x" }));
    let ((), res) = tokio::join!(
        async {
            app.waiting_for_a_lock(1).await;
            sqlx::query("UPDATE pages SET project_id = $1::uuid")
                .bind(id(&own))
                .execute(&mut *old)
                .await
                .unwrap();
            old.commit().await.unwrap();
            // Free to go, but for the other project.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            app.waiting_for_a_lock(1).await;
            new.commit().await.unwrap();
        },
        edit
    );
    res.assert_status(200);
    assert_eq!(res.json["project"]["key"], "OWN");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_has_a_greatest_number_of_pages(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    create_project(&app, &t.member, "OWN").await;
    let own = page(&app, &t.member, "OWN", "own", None).await;
    page(&app, &t.member, "OWN", "below", Some(&own)).await;
    fill(&pool, t.id(), i32::try_from(MAX_PAGES).unwrap() - 1).await;
    let to = json!({ "project": "SEC", "parent_id": null });
    move_to(&app, &t.member, &own, to).await.assert_status(409);
    page(&app, &t.member, "SEC", "the last one", None).await;
    post(
        &app,
        &t.member,
        "/projects/SEC/pages",
        json!({ "title": "n" }),
    )
    .await
    .assert_status(409);
}

/// `n` pages at the top level, with ranks next to each other. Their short ids
/// are of the digits 2 to 9.
async fn fill(pool: &PgPool, project: &str, n: i32) {
    sqlx::query(
        "INSERT INTO pages (id, short_id, project_id, title, slug, body, rank)
         SELECT gen_random_uuid(), translate(lpad(to_oct(n), 8, '0'), '01234567', '23456789'),
                $1::uuid, 'n', 'n' || n, '', lpad(n::text, 12, '0')
           FROM generate_series(1, $2) n",
    )
    .bind(project)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// How many statements `work` sends to the database.
async fn statements<T>(pool: &PgPool, work: impl Future<Output = T>) -> (usize, T) {
    // What is logged at all is decided for the process: one at a time, and
    // other tests may just have switched it off.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    for _ in 0..100 {
        let logs = Logs::default();
        let guard = logs.capture();
        let count = || logs.text().matches("sqlx::query: ").count();
        sqlx::query("SELECT 1").execute(pool).await.unwrap();
        if count() == 0 {
            continue;
        }
        let before = count();
        let out = work.await;
        let n = count() - before;
        drop(guard);
        assert!(n > 3, "statements are logged");
        return (n, out);
    }
    panic!("statements are not logged");
}

/// Everyone who writes in the project waits for these: they may not take one
/// round trip per page.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn large_trees_take_no_more_statements_than_small_ones(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    create_project(&app, &t.admin, "OWN").await;
    page(&app, &t.admin, "OWN", "there", None).await;
    let mut counts = Vec::new();
    for size in [2, 12] {
        // Live children, and as many that were deleted on their own.
        let top = page(&app, &t.member, "SEC", "top", None).await;
        for n in 0..size * 2 {
            let child = page(&app, &t.member, "SEC", &format!("c{n}"), Some(&top)).await;
            if n % 2 == 0 {
                delete(&app, &t.member, &child).await.assert_status(204);
            }
        }
        let (trash, res) = statements(&pool, delete(&app, &t.admin, &top)).await;
        res.assert_status(204);
        let (back, res) = statements(&pool, restore(&app, &t.admin, &top)).await;
        res.assert_status(200);
        delete(&app, &t.admin, &top).await.assert_status(204);
        let (purge, res) = statements(&pool, delete_forever(&app, &t.admin, &top)).await;
        res.assert_status(204);
        // The same tree, moved out.
        let top = page(&app, &t.member, "SEC", "top", None).await;
        for n in 0..size * 2 {
            let child = page(&app, &t.member, "SEC", &format!("c{n}"), Some(&top)).await;
            if n % 2 == 0 {
                delete(&app, &t.member, &child).await.assert_status(204);
            }
        }
        let to = json!({ "project": "OWN", "parent_id": null });
        let (out, res) = statements(&pool, move_to(&app, &t.admin, &top, to)).await;
        res.assert_status(200);
        counts.push([trash, back, purge, out]);
        assert_sound(&pool).await;
    }
    assert_eq!(counts[0], counts[1]);
    assert_eq!(trashed(&app, &t.admin, "SEC").await.len(), 28);
}

/// Making room between crowded siblings looks at a window that doubles.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn respacing_a_long_list_takes_few_statements(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    let mut counts = Vec::new();
    for size in [50, 3200] {
        sqlx::query("DELETE FROM pages")
            .execute(&pool)
            .await
            .unwrap();
        fill(&pool, t.id(), size).await;
        let middle: Value = sqlx::query_scalar("SELECT to_jsonb(id) FROM pages WHERE slug = $1")
            .bind(format!("n{}", size / 2))
            .fetch_one(&pool)
            .await
            .unwrap();
        let body = json!({ "title": "new", "after_id": middle });
        let (n, res) = statements(&pool, post(&app, &t.member, "/projects/SEC/pages", body)).await;
        res.assert_status(201);
        counts.push(n);
    }
    assert!(counts[1] <= counts[0] + 16, "{counts:?}");
}

/// The list that trashed pages move up to is full at its end.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_left_behind_find_room_in_a_full_list(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    page(&app, &t.member, "SEC", "first", None).await;
    let top = page(&app, &t.member, "SEC", "top", None).await;
    for n in 0..3 {
        let child = page(&app, &t.member, "SEC", &format!("c{n}"), Some(&top)).await;
        delete(&app, &t.member, &child).await.assert_status(204);
    }
    let last = page(&app, &t.member, "SEC", "last", None).await;
    sqlx::query("UPDATE pages SET rank = 'zzzzzzzzzzzz' WHERE id = $1::uuid")
        .bind(id(&last))
        .execute(&pool)
        .await
        .unwrap();
    delete(&app, &t.member, &top).await.assert_status(204);
    listen(&app).await;
    let (_, mut stream, _) = open(&app, Some(&t.viewer), &format!("project:{}", t.id())).await;
    assert_eq!(stream.next().await.0, "ready");
    delete_forever(&app, &t.admin, &top)
        .await
        .assert_status(204);
    assert_sound(&pool).await;
    // Open trees hear of the new ranks of the live pages.
    let (kind, event) = stream.next().await;
    assert_eq!(kind, "page.reranked");
    let ranks: Value = sqlx::query_scalar(
        "SELECT jsonb_agg(jsonb_build_object('id', id, 'rank', rank) ORDER BY rank)
           FROM pages WHERE deleted_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ranks.as_array().unwrap().len(), 2);
    assert_eq!(event["data"]["ranks"], ranks);
    for title in ["c0", "c1", "c2"] {
        let found: Value = sqlx::query_scalar("SELECT to_jsonb(p) FROM pages p WHERE slug = $1")
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap();
        restore(&app, &t.member, &found).await.assert_status(200);
    }
    let order = titles(&app, &t.member, "SEC").await;
    assert_eq!(order, ["first", "last", "c0", "c1", "c2"]);
}

/// They stay in their part of the tree: below the old parent of the page that
/// went away.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_left_behind_go_below_the_old_parent(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    create_project(&app, &t.admin, "OWN").await;
    let a = page(&app, &t.member, "SEC", "a", None).await;
    for (title, moves) in [("purged", false), ("moved", true)] {
        let top = page(&app, &t.member, "SEC", "top", Some(&a)).await;
        let child = page(&app, &t.member, "SEC", title, Some(&top)).await;
        delete(&app, &t.member, &child).await.assert_status(204);
        if moves {
            let to = json!({ "project": "OWN", "parent_id": null });
            move_to(&app, &t.admin, &top, to).await.assert_status(200);
        } else {
            delete(&app, &t.member, &top).await.assert_status(204);
            delete_forever(&app, &t.admin, &top)
                .await
                .assert_status(204);
        }
        restore(&app, &t.member, &child).await.assert_status(200);
    }
    let order = titles(&app, &t.member, "SEC").await;
    assert_eq!(order, ["a", "a/purged", "a/moved"]);
    assert_sound(&pool).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_texts_of_a_project_have_a_limit(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "SEC").await;
    create_project(&app, &t.member, "OWN").await;
    let p = page(&app, &t.member, "SEC", "p", None).await;
    let own = page(&app, &t.member, "OWN", "own", None).await;
    let used = async |bytes: i64| {
        sqlx::query("UPDATE page_text_usage SET bytes = $2 WHERE project_id = $1::uuid")
            .bind(t.id())
            .bind(bytes)
            .execute(&pool)
            .await
            .unwrap();
    };
    // A title of one byte, twice: in the page and in its version.
    let new = || {
        post(
            &app,
            &t.member,
            "/projects/SEC/pages",
            json!({ "title": "x" }),
        )
    };
    used(MAX_TEXT - 1).await;
    let edit = patch(&app, &t.member, &p, json!({ "version": 1, "body": "xy" })).await;
    let moved = move_to(
        &app,
        &t.member,
        &own,
        json!({ "project": "SEC", "parent_id": null }),
    )
    .await;
    for res in [new().await, edit, moved] {
        res.assert_status(409);
        assert_eq!(res.json["type"], "page_text_quota_exceeded");
        // How to recover without losing anything.
        assert!(res.text().contains("move pages to another project"));
    }
    assert_eq!(
        titles(&app, &t.viewer, "SEC").await,
        ["p"],
        "nothing was kept"
    );
    // The last bytes can be used. What takes no space still works, and
    // deleting makes room.
    used(MAX_TEXT - 2).await;
    new().await.assert_status(201);
    new().await.assert_status(409);
    patch(&app, &t.member, &p, json!({ "version": 1, "slug": "q" }))
        .await
        .assert_status(200);
    delete(&app, &t.member, &p).await.assert_status(204);
    new().await.assert_status(409);
    delete_forever(&app, &t.admin, &p).await.assert_status(204);
    new().await.assert_status(201);
}

/// Run `request` until it waits for the lock of `project`, change something
/// with `sql` meanwhile (`$1` is the project), and return the answer.
async fn meanwhile<T>(
    app: &TestApp,
    project: &str,
    sql: &'static str,
    request: impl Future<Output = T>,
) -> T {
    let mut tx = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM projects WHERE id = $1::uuid FOR NO KEY UPDATE")
        .bind(project)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(sql)
        .bind(project)
        .execute(&mut *tx)
        .await
        .unwrap();
    let change = async {
        app.waiting_for_a_lock(1).await;
        tx.commit().await.unwrap();
    };
    tokio::join!(request, change).0
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_archived_meanwhile_is_left_alone(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", "kept", None).await;
    let gone = page(&app, &t.member, "SEC", "gone", None).await;
    delete(&app, &t.member, &gone).await.assert_status(204);
    let writes = operations(&p).into_iter().filter(|(method, path, ..)| {
        *method != Method::GET && !path.ends_with("/restore") && !path.contains("permanent")
    });
    let mut requests: Vec<_> = writes.map(|(m, path, body, _)| (m, path, body)).collect();
    requests.push((
        Method::POST,
        format!("/pages/{}/restore", id(&gone)),
        Value::Null,
    ));
    let forever = format!("/pages/{}?permanent=true", id(&gone));
    requests.push((Method::DELETE, forever, Value::Null));
    for (method, path, body) in requests {
        let request = send(&app, &t.admin, method.clone(), &path, body);
        let sql = "UPDATE projects SET is_archived = true WHERE id = $1::uuid";
        let res = meanwhile(&app, t.id(), sql, request).await;
        assert_eq!(res.status.as_u16(), 409, "{method} {path}: {}", res.text());
        archive(&app, &t.admin, false).await;
    }
    assert_eq!(titles(&app, &t.member, "SEC").await, ["kept"]);
    assert_eq!(trashed(&app, &t.member, "SEC").await, [("gone".into(), 1)]);
}

/// What a move checked about the project it goes to may change while it waits.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_checks_its_target_again(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    create_project(&app, &t.member, "OWN").await;
    let own = page(&app, &t.member, "OWN", "own", None).await;
    for (sql, undo, status) in [
        (
            "UPDATE project_members SET role = 'viewer' WHERE project_id = $1::uuid AND role = 'member'",
            "UPDATE project_members SET role = 'member' WHERE project_id = $1::uuid AND user_id = $2",
            403,
        ),
        (
            "UPDATE projects SET is_archived = true WHERE id = $1::uuid",
            "UPDATE projects SET is_archived = false WHERE id = $1::uuid AND $2::uuid IS NOT NULL",
            409,
        ),
        (
            "UPDATE projects SET pages_enabled = false WHERE id = $1::uuid",
            "UPDATE projects SET pages_enabled = true WHERE id = $1::uuid AND $2::uuid IS NOT NULL",
            422,
        ),
        (
            "DELETE FROM project_members WHERE project_id = $1::uuid AND role = 'member'",
            "SELECT 1 FROM projects WHERE id = $1::uuid AND $2::uuid IS NOT NULL",
            422,
        ),
    ] {
        let to = json!({ "project": "SEC", "parent_id": null });
        let request = move_to(&app, &t.member, &own, to);
        let res = meanwhile(&app, t.id(), sql, request).await;
        assert_eq!(res.status.as_u16(), status, "{sql}: {}", res.text());
        sqlx::query(undo)
            .bind(uuid::Uuid::parse_str(t.id()).unwrap())
            .bind(t.member.id)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert_eq!(titles(&app, &t.member, "OWN").await, ["own"]);
}

/// Restored at the last moment: the purge has found the page already, and
/// waits for the project.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_restored_meanwhile_is_not_purged(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    let p = page(&app, &t.member, "SEC", "saved", None).await;
    delete(&app, &t.member, &p).await.assert_status(204);
    sqlx::query("UPDATE pages SET deleted_at = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    assert!(trash::queue_due(&mut conn).await.unwrap());
    let sql =
        "UPDATE pages SET deleted_at = NULL, trash_root_id = NULL WHERE project_id = $1::uuid";
    meanwhile(&app, t.id(), sql, run_jobs(&app)).await;
    assert_eq!(titles(&app, &t.member, "SEC").await, ["saved"]);
}

/// A stream goes along with the page: what happens to the new project counts
/// at once, for the page and for those below it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_stream_follows_a_page_to_its_new_project(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "SEC").await;
    listen(&app).await;
    for (n, what) in ["removed", "off", "back and off"].into_iter().enumerate() {
        let key = format!("NEW{n}");
        create_project(&app, &t.admin, &key).await;
        add_member(&app, &key, &t.admin, &t.viewer, "viewer").await;
        let top = page(&app, &t.member, "SEC", "top", None).await;
        let below = page(&app, &t.member, "SEC", "below", Some(&top)).await;
        let topic = format!("page:{}", id(&below));
        caught_up(&app).await;
        let (_, mut stream, _) = open(&app, Some(&t.viewer), &topic).await;
        assert_eq!(stream.next().await.0, "ready");
        let to = |key: &str| {
            move_to(
                &app,
                &t.admin,
                &top,
                json!({ "project": key, "parent_id": null }),
            )
        };
        to(&key).await.assert_status(200);
        // Still there: they can read it in the new project too.
        let edit = json!({ "version": 1, "body": "x" });
        patch(&app, &t.admin, &below, edit).await.assert_status(200);
        assert_eq!(stream.next().await.0, "page.updated");
        let off = json!({ "pages_enabled": false });
        let ended = match what {
            "removed" => {
                let member = format!("/projects/{key}/members/{}", t.viewer.id);
                send(&app, &t.admin, Method::DELETE, &member, Value::Null).await
            }
            "off" => {
                send(
                    &app,
                    &t.admin,
                    Method::PATCH,
                    &format!("/projects/{key}"),
                    off,
                )
                .await
            }
            _ => {
                to("SEC").await.assert_status(200);
                // The project it left is no matter any more.
                send(
                    &app,
                    &t.admin,
                    Method::PATCH,
                    &format!("/projects/{key}"),
                    off.clone(),
                )
                .await
                .assert_status(200);
                send(&app, &t.admin, Method::PATCH, "/projects/SEC", off).await
            }
        };
        assert!(ended.status.is_success(), "{}", ended.text());
        assert_eq!(stream.next().await.0, "revoked", "{what}");
    }
}

/// Page writes change the usage of their project several times, and a project
/// edit locks the project against all of them: neither may wait for the other
/// in a circle.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn page_writes_and_project_edits_do_not_deadlock(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "AAA").await;
    create_project(&app, &t.admin, "BBB").await;
    let mut a = page(&app, &t.admin, "AAA", "a", None).await;
    let b = page(&app, &t.admin, "AAA", "b", None).await;
    for n in 0..15 {
        let there = if n % 2 == 0 { "BBB" } else { "AAA" };
        let gone = page(&app, &t.admin, there, "gone", None).await;
        delete(&app, &t.admin, &gone).await.assert_status(204);
        let edit = async |key: &str| {
            let body = json!({ "name": format!("{key} {n}") });
            send(
                &app,
                &t.admin,
                Method::PATCH,
                &format!("/projects/{key}"),
                body,
            )
            .await
        };
        let text = json!({ "version": n + 1, "body": "x".repeat(n * 100 + 1) });
        let to = json!({ "project": there, "parent_id": null });
        let new = json!({ "title": "new", "body": "text" });
        let (moved, saved, made, purged, one, two) = tokio::join!(
            move_to(&app, &t.admin, &a, to),
            patch(&app, &t.admin, &b, text),
            post(&app, &t.admin, "/projects/AAA/pages", new),
            delete_forever(&app, &t.admin, &gone),
            edit("AAA"),
            edit("BBB"),
        );
        for res in [&moved, &saved, &made, &purged, &one, &two] {
            assert!(res.status.is_success(), "{}: {}", res.status, res.text());
        }
        a = moved.json.clone();
    }
    assert_sound(&pool).await;
}

/// Deleting a user changes pages without the locks of their projects. It must
/// not wait for the usage, which someone who holds such a lock may have.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn changes_without_text_leave_the_usage_alone(pool: PgPool) {
    let app = TestApp::new(own_pool(pool.clone()).await);
    let t = team(&app, "SEC").await;
    page(&app, &t.member, "SEC", "p", None).await;
    let mut writer = pool.begin().await.unwrap();
    sqlx::query("UPDATE page_text_usage SET bytes = bytes")
        .execute(&mut *writer)
        .await
        .unwrap();
    let mut other = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *other)
        .await
        .unwrap();
    let changed = sqlx::query("UPDATE pages SET created_by = NULL, updated_by = NULL")
        .execute(&mut *other)
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}
