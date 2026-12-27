// SPDX-License-Identifier: MPL-2.0

//! What texts mention: the lists of links back, and looking up many links at
//! once. And finding pages: quick search and recent pages.
#![allow(clippy::unwrap_used)]

mod common;
mod portability_support;
mod work_support;

use common::{TestApp, TestUser};
use oxidocket::auth::Viewer;
use portability_support::{apply_import, drop_instance, export, fresh_instance, upload};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{Team, add_member, assert_invalid, create_issue, create_project, issue, team};

async fn get(app: &TestApp, by: &TestUser, path: &str) -> Value {
    let res = app.get(&format!("/api/v1{path}")).token(by).send().await;
    res.assert_status(200);
    res.json.clone()
}

async fn post(app: &TestApp, by: &TestUser, path: &str, body: Value) -> Value {
    let req = app.post(&format!("/api/v1{path}")).token(by).json(body);
    let res = req.send().await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
    res.json.clone()
}

async fn patch(app: &TestApp, by: &TestUser, path: &str, body: Value) -> Value {
    let req = app.patch(&format!("/api/v1{path}")).token(by).json(body);
    let res = req.send().await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
    res.json.clone()
}

async fn delete(app: &TestApp, by: &TestUser, path: &str) {
    let res = app.delete(&format!("/api/v1{path}")).token(by).send().await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
}

fn s<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or_else(|| panic!("{field}: {v}"))
}

async fn page(app: &TestApp, by: &TestUser, project: &str, title: &str, body: &str) -> Value {
    let new = json!({ "title": title, "body": body });
    post(app, by, &format!("/projects/{project}/pages"), new).await
}

async fn edit(app: &TestApp, by: &TestUser, p: &Value, body: &str) -> Value {
    let now = get(app, by, &format!("/pages/{}", s(p, "id"))).await;
    let new = json!({ "body": body, "version": now["version"] });
    patch(app, by, &format!("/pages/{}", s(p, "id")), new).await
}

async fn space(app: &TestApp, by: &TestUser) -> String {
    s(&post(app, by, "/me/space", json!({})).await, "id").to_owned()
}

fn link(p: &Value) -> String {
    format!("see [it](/p/{})", s(p, "short_id"))
}

/// Titles and keys of what mentions `p`, sorted.
async fn backlinks(app: &TestApp, by: &TestUser, p: &Value) -> Vec<String> {
    let found = get(app, by, &format!("/pages/{}/backlinks", s(p, "id"))).await;
    let mut out: Vec<String> = found["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| match s(l, "kind") {
            "page" => s(&l["page"], "title").to_owned(),
            _ => s(&l["ticket"], "key").to_owned(),
        })
        .collect();
    out.sort();
    out
}

/// Titles of the pages that mention a ticket, sorted.
async fn issue_pages(app: &TestApp, by: &TestUser, key: &str) -> Vec<String> {
    let found = get(app, by, &format!("/issues/{key}/pages")).await;
    titles(&found["items"])
}

fn titles(pages: &Value) -> Vec<String> {
    let pages = pages.as_array().unwrap().iter();
    let mut out: Vec<String> = pages.map(|p| s(p, "title").to_owned()).collect();
    out.sort();
    out
}

async fn links(app: &TestApp) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT CASE WHEN page_id IS NOT NULL THEN 'page' WHEN issue_id IS NOT NULL THEN 'issue' ELSE 'comment' END,
                COALESCE(to_page, to_key || '-' || to_number) FROM text_links ORDER BY 1, 2",
    )
    .fetch_all(app.db())
    .await
    .unwrap()
}

// --------------------------------------------------------------------- links

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_text_keeps_its_links(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LNK").await;
    let target = page(&app, &t.member, "LNK", "Target", "").await;
    let source = page(
        &app,
        &t.member,
        "LNK",
        "Source",
        &format!("{} LNK-1", link(&target)),
    )
    .await;
    let new = json!({ "summary": "One", "description": link(&target) });
    create_issue(&app, &t.member, "LNK", new).await;
    let c = json!({ "body": link(&target) });
    issue(&app, &t.member, "LNK", "Two").await;
    let c = post(&app, &t.member, "/issues/LNK-2/comments", c).await;
    // A ticket once, however many of its texts mention the page.
    post(
        &app,
        &t.member,
        "/issues/LNK-1/comments",
        json!({ "body": link(&target) }),
    )
    .await;

    let v = &t.viewer;
    assert_eq!(
        backlinks(&app, v, &target).await,
        ["LNK-1", "LNK-2", "Source"]
    );
    // A key works before the ticket exists: LNK-1 came after the page.
    assert_eq!(issue_pages(&app, v, "LNK-1").await, ["Source"]);

    // Edits.
    edit(&app, &t.member, &source, "LNK-2 only").await;
    patch(
        &app,
        &t.member,
        &format!("/issues/LNK-2/comments/{}", s(&c, "id")),
        json!({ "body": "no" }),
    )
    .await;
    assert_eq!(backlinks(&app, v, &target).await, ["LNK-1"]);
    assert_eq!(issue_pages(&app, v, "LNK-1").await, Vec::<String>::new());
    assert_eq!(issue_pages(&app, v, "LNK-2").await, ["Source"]);
    patch(
        &app,
        &t.member,
        "/issues/LNK-1",
        json!({ "description": "" }),
    )
    .await;
    assert_eq!(
        links(&app).await.len(),
        2,
        "the comment on LNK-1, and Source"
    );

    // An older version brings its links back.
    let path = format!("/pages/{}/versions/1/restore", s(&source, "id"));
    let now = get(&app, v, &format!("/pages/{}", s(&source, "id"))).await;
    post(&app, &t.member, &path, json!({ "version": now["version"] })).await;
    assert_eq!(backlinks(&app, v, &target).await, ["LNK-1", "Source"]);

    // A page does not list itself.
    edit(&app, &t.member, &target, &link(&target)).await;
    assert_eq!(backlinks(&app, v, &target).await, ["LNK-1", "Source"]);
}

/// "Copy permanent link" gives a full address. It is that of a page here only
/// with the address that this server has.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn full_addresses_of_this_server_are_links(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LNK").await;
    let target = page(&app, &t.member, "LNK", "Target", "").await;
    let id = s(&target, "short_id");
    let own = &app.state.config.public_url;
    for (title, address) in [
        ("Bare", format!("{own}/p/{id}")),
        ("Link", format!("[it]({}/p/{id}#x)", own.to_uppercase())),
        ("Long", format!("{own}/projects/LNK/pages/old/name-{id}")),
        ("Path", format!("[it](/u/somebody/name-{id}?view=x)")),
        ("Port", format!("{}/p/{id}", own.replace("8080", "8081"))),
        (
            "Host",
            format!("[it](https://localhost.evil.example/p/{id})"),
        ),
        (
            "User",
            format!("[it]({}/p/{id})", own.replace("//", "//a:b@")),
        ),
    ] {
        page(&app, &t.member, "LNK", title, &address).await;
    }
    let ours = ["Bare", "Link", "Long", "Path"];
    assert_eq!(backlinks(&app, &t.viewer, &target).await, ours, "{own}");

    // A copy beside it has links to its own pages, and the same ones to others.
    let archive = export(&app, &t.admin, "/api/v1/projects/LNK/export").await;
    let root = app.admin("root").await;
    let import = upload(&app, &root, "/api/v1/projects/import", archive).await;
    let options = json!({ "project_key": "LNK2" });
    apply_import(&app, &root, s(&import.json, "id"), options).await;
    let (copy,): (String,) = sqlx::query_as(
        "SELECT short_id FROM pages g JOIN projects p ON p.id = g.project_id
          WHERE p.key = 'LNK2' AND g.title = 'Target'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    let copied = json!({ "short_id": copy, "id": copy });
    assert_eq!(backlinks(&app, &root, &copied).await, ours);
    assert_eq!(backlinks(&app, &t.viewer, &target).await, ours);
    // The address in the copy of "Long" still names the old project: the id leads.
    let path = format!("/pages/resolve?path=/projects/LNK/pages/old/name-{copy}");
    assert_eq!(s(&get(&app, &root, &path).await, "short_id"), copy);
    let foreign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM text_links WHERE to_page LIKE '%://%/p/' || $1")
            .bind(id)
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(foreign, 3 + 2 * 2, "ours here, others in both projects");
}

/// The address of an issue says the same as its key, also after an import that
/// gives the project another one.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn addresses_of_issues_are_links(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LNK").await;
    create_issue(&app, &t.member, "LNK", json!({ "summary": "One" })).await;
    let own = &app.state.config.public_url;
    let address = format!("{own}/issues/LNK-1");
    for (title, text) in [
        ("Full", &*address),
        ("Key", "LNK-1"),
        ("Other", "https://other.example/issues/LNK-1"),
        ("Path", "[it](/issues/LNK-1#x)"),
        (
            "User",
            &format!("[it]({})", address.replace("//", "//a:b@")),
        ),
    ] {
        page(&app, &t.member, "LNK", title, text).await;
    }
    let ours = ["Full", "Key", "Path"];
    assert_eq!(issue_pages(&app, &t.viewer, "LNK-1").await, ours);

    let archive = export(&app, &t.admin, "/api/v1/projects/LNK/export").await;
    let root = app.admin("root").await;
    let import = upload(&app, &root, "/api/v1/projects/import", archive).await;
    let options = json!({ "project_key": "NEW" });
    apply_import(&app, &root, s(&import.json, "id"), options).await;
    assert_eq!(issue_pages(&app, &root, "NEW-1").await, ours);
    assert_eq!(issue_pages(&app, &t.viewer, "LNK-1").await, ours);
}

/// A key or a link in an address is part of the address: it would be personal
/// data, kept in the open.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nothing_of_an_address_is_kept(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LNK").await;
    let text = "Ask ABC-12@example.com or ada@ABC-13.example.com about LNK-7";
    page(&app, &t.member, "LNK", "P", text).await;
    let new = json!({ "summary": "One", "description": text });
    create_issue(&app, &t.member, "LNK", new).await;
    post(
        &app,
        &t.member,
        "/issues/LNK-1/comments",
        json!({ "body": text }),
    )
    .await;
    let expected = ["comment", "issue", "page"].map(|k| (k.to_owned(), "LNK-7".to_owned()));
    assert_eq!(links(&app).await, expected);

    let archive = export(&app, &t.admin, "/api/v1/projects/LNK/export").await;
    let (b, name) = fresh_instance(app.db()).await;
    let root = b.admin("root").await;
    let import = upload(&b, &root, "/api/v1/projects/import", archive).await;
    apply_import(&b, &root, s(&import.json, "id"), json!({})).await;
    assert_eq!(links(&b).await, expected, "an import finds the same");
    drop_instance(app.db(), b, &name).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn links_show_only_what_the_reader_can_open(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OPN").await;
    let hidden = team(&app, "HID").await;
    add_member(&app, "OPN", &t.admin, &hidden.admin, "member").await;
    let target = page(&app, &t.admin, "OPN", "Target", "").await;
    issue(&app, &t.admin, "OPN", "Ticket").await;
    let text = format!("{} OPN-1", link(&target));
    let own = space(&app, &hidden.admin).await;
    page(&app, &hidden.admin, "HID", "Hidden page", &text).await;
    page(&app, &hidden.admin, &own, "Private page", &text).await;
    create_issue(
        &app,
        &hidden.admin,
        "HID",
        json!({ "summary": "x", "description": text }),
    )
    .await;
    let shown = page(&app, &t.member, "OPN", "Shown", &text).await;

    let path = format!("/pages/{}/backlinks", s(&target, "id"));
    let all = ["HID-1", "Hidden page", "Private page", "Shown"];
    assert_eq!(backlinks(&app, &hidden.admin, &target).await, all);
    assert_eq!(backlinks(&app, &t.member, &target).await, ["Shown"]);
    assert_eq!(issue_pages(&app, &t.member, "OPN-1").await, ["Shown"]);
    let answer = get(&app, &t.member, &path).await;
    assert_eq!(answer["next_cursor"], Value::Null);
    assert_eq!(answer.as_object().unwrap().len(), 2, "no count: {answer}");

    // The trash, and back.
    let shown_path = format!("/pages/{}", s(&shown, "id"));
    delete(&app, &t.admin, &shown_path).await;
    assert_eq!(
        backlinks(&app, &t.member, &target).await,
        Vec::<String>::new()
    );
    post(
        &app,
        &t.admin,
        &format!("{shown_path}/restore"),
        Value::Null,
    )
    .await;
    assert_eq!(backlinks(&app, &t.member, &target).await, ["Shown"]);

    // Areas that are off.
    patch(
        &app,
        &hidden.admin,
        "/projects/HID",
        json!({ "tickets_enabled": false }),
    )
    .await;
    assert_eq!(backlinks(&app, &hidden.admin, &target).await, all[1..]);
    patch(
        &app,
        &hidden.admin,
        "/projects/HID",
        json!({ "tickets_enabled": true, "pages_enabled": false }),
    )
    .await;
    assert_eq!(
        backlinks(&app, &hidden.admin, &target).await,
        ["HID-1", "Private page", "Shown"]
    );

    // Who cannot see the target gets what a missing one gives.
    for path in [
        path.as_str(),
        "/issues/OPN-1/pages",
        "/pages/zzzzzzzz/backlinks",
    ] {
        let res = app
            .get(&format!("/api/v1{path}"))
            .token(&t.outsider)
            .send()
            .await;
        res.assert_status(404);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn links_follow_pages_that_move_and_go(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "AAA").await;
    let other = create_project(&app, &t.admin, "BBB").await;
    let target = page(&app, &t.admin, "AAA", "Target", "").await;
    let source = page(&app, &t.admin, "AAA", "Source", &link(&target)).await;
    let below = json!({ "title": "Below", "body": link(&target), "parent_id": source["id"] });
    post(&app, &t.admin, "/projects/AAA/pages", below).await;
    let to = json!({ "project": other["key"], "parent_id": null });
    let path = format!("/pages/{}", s(&source, "id"));
    post(&app, &t.admin, &format!("{path}/move"), to.clone()).await;
    assert_eq!(
        backlinks(&app, &t.admin, &target).await,
        ["Below", "Source"]
    );
    assert_eq!(
        backlinks(&app, &t.member, &target).await,
        Vec::<String>::new()
    );
    // The target moves: its links lead there still.
    post(
        &app,
        &t.admin,
        &format!("/pages/{}/move", s(&target, "id")),
        to,
    )
    .await;
    assert_eq!(
        backlinks(&app, &t.admin, &target).await,
        ["Below", "Source"]
    );
    // Someone who only sees the new project finds them too.
    add_member(&app, "BBB", &t.admin, &t.outsider, "viewer").await;
    assert_eq!(
        backlinks(&app, &t.outsider, &target).await,
        ["Below", "Source"]
    );
    delete(&app, &t.admin, &path).await;
    delete(&app, &t.admin, &format!("{path}?permanent=true")).await;
    assert_eq!(links(&app).await, []);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn lists_of_links_come_in_pages(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "PAG").await;
    let target = page(&app, &t.member, "PAG", "Target", "").await;
    for n in 0..5 {
        page(
            &app,
            &t.member,
            "PAG",
            &format!("P{n}"),
            &format!("{} PAG-1", link(&target)),
        )
        .await;
    }
    issue(&app, &t.member, "PAG", "One").await;
    for path in [
        format!("/pages/{}/backlinks", s(&target, "id")),
        "/issues/PAG-1/pages".into(),
    ] {
        let (mut seen, mut cursor) = (Vec::new(), String::new());
        loop {
            let found = get(&app, &t.viewer, &format!("{path}?limit=2{cursor}")).await;
            for item in found["items"].as_array().unwrap() {
                let page = if item["kind"] == "page" {
                    &item["page"]
                } else {
                    item
                };
                seen.push(s(page, "title").to_owned());
            }
            let Some(next) = found["next_cursor"].as_str() else {
                break;
            };
            cursor = format!("&cursor={next}");
        }
        assert_eq!(seen, ["P4", "P3", "P2", "P1", "P0"], "{path}");
    }
}

/// A text of thousands of keys costs a bounded number of rows and no error.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_text_of_thousands_of_keys(pool: PgPool) {
    use std::fmt::Write as _;
    let app = TestApp::new(pool);
    let t = team(&app, "KEY").await;
    let mut text = String::new();
    for n in 1..15_000 {
        write!(text, "KEY-{n} ").unwrap();
    }
    let p = page(&app, &t.member, "KEY", "Many", &text).await;
    edit(&app, &t.member, &p, &format!("{text}!")).await;
    assert_eq!(links(&app).await.len(), oxidocket::text_links::MAX_LINKS);
}

// ----------------------------------------------------------------- resolving

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn many_references_are_looked_up_at_once(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "REF").await;
    let hidden = team(&app, "HID").await;
    issue(&app, &t.member, "REF", "Mail ada@example.com").await;
    issue(&app, &hidden.member, "HID", "Secret").await;
    let own = space(&app, &hidden.admin).await;
    let parent = page(&app, &t.member, "REF", "Parent", "").await;
    let child = json!({ "title": "Child", "parent_id": parent["id"] });
    let child = post(&app, &t.member, "/projects/REF/pages", child).await;
    let trashed = page(&app, &t.member, "REF", "Trashed", "").await;
    delete(&app, &t.member, &format!("/pages/{}", s(&trashed, "id"))).await;
    let secret = page(&app, &hidden.member, "HID", "Secret", "").await;
    let private = page(&app, &hidden.admin, &own, "Private", "").await;

    let ids = [&child, &trashed, &secret, &private]
        .map(|p| s(p, "short_id"))
        .join(",");
    let path = format!("/references?issues=ref-1,HID-1,REF-99,NOPE-1,bad&pages={ids},zzzzzzzz,!");
    let found = get(&app, &t.viewer, &path).await;
    let issues = found["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{found}");
    assert_eq!(issues[0]["key"], "REF-1");
    assert_eq!(issues[0]["summary"], "Mail ada@example.com");
    assert_eq!(issues[0]["status"]["category"], "todo");
    assert_eq!(titles(&found["pages"]), ["Child"]);
    let card = &found["pages"][0];
    assert_eq!(card["path"], child["path"]);
    assert_eq!(card["ancestors"][0]["title"], "Parent");
    assert_eq!(card["project"]["key"], "REF");
    // Hidden and missing: the same bytes.
    let one = async |q: String| {
        app.get(&format!("/api/v1/references?{q}"))
            .token(&t.viewer)
            .send()
            .await
    };
    for p in [&trashed, &secret, &private] {
        let hidden = one(format!("pages={}", s(p, "short_id"))).await;
        assert_eq!(hidden.bytes, one("pages=zzzzzzzz".into()).await.bytes);
    }
    assert_eq!(
        one("issues=HID-1".into()).await.bytes,
        one("issues=NOPE-1".into()).await.bytes
    );
    // Switched off.
    patch(
        &app,
        &t.admin,
        "/projects/REF",
        json!({ "tickets_enabled": false }),
    )
    .await;
    let found = get(&app, &t.viewer, &path).await;
    assert_eq!(
        (
            found["issues"].as_array().unwrap().len(),
            titles(&found["pages"]).len()
        ),
        (0, 1)
    );
    let many = (0..101)
        .map(|n| format!("A-{n}"))
        .collect::<Vec<_>>()
        .join(",");
    assert_invalid(&one(format!("issues={many}")).await, "issues");
}

// ------------------------------------------------------------------- finding

/// `(title, matched)` of the pages found, best first.
async fn find(app: &TestApp, by: &TestUser, q: &str) -> Vec<(String, String)> {
    let q = q.replace('@', "%40").replace(' ', "%20");
    let found = get(app, by, &format!("/search?kinds=pages&q={q}")).await;
    assert_eq!(found["pages_incomplete"], false);
    let hits = found["pages"].as_array().unwrap().iter();
    hits.map(|h| {
        (
            s(&h["page"], "title").to_owned(),
            s(h, "matched").to_owned(),
        )
    })
    .collect()
}

fn hit(title: &str, matched: &str) -> (String, String) {
    (title.to_owned(), matched.to_owned())
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_are_found_by_title_text_and_id(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "FND").await;
    let long = format!(
        "{} The turbine\n\nneeds *oil* {}",
        "lorem ".repeat(200),
        "ipsum ".repeat(200)
    );
    let body = page(&app, &t.member, "FND", "Manual", &long).await;
    page(&app, &t.member, "FND", "Turbine hall", "Nothing").await;
    issue(&app, &t.member, "FND", "Turbine is loud").await;

    let v = &t.viewer;
    assert_eq!(
        find(&app, v, "turbine").await,
        [hit("Turbine hall", "title"), hit("Manual", "body")]
    );
    // Words may be in both.
    assert_eq!(find(&app, v, "manual oil").await, [hit("Manual", "body")]);
    assert_eq!(
        find(&app, v, s(&body, "short_id")).await,
        [hit("Manual", "id")]
    );
    assert_eq!(find(&app, v, "100%").await, []);
    let found = get(&app, v, "/search?kinds=issues,pages&q=TURBINE").await;
    assert_eq!(found["issues"][0]["issue"]["key"], "FND-1");
    let snippet = s(&found["pages"][1], "snippet");
    assert!(snippet.contains("The turbine needs oil"), "{snippet}");
    assert!(snippet.chars().count() < 250 && snippet.starts_with('…') && snippet.ends_with('…'));
    assert_eq!(found["pages"][0]["snippet"], Value::Null);

    // Only some kinds.
    let only = get(&app, v, "/search?q=turbine&kinds=pages").await;
    assert_eq!(
        (
            only["issues"].as_array().unwrap().len(),
            only["pages"].as_array().unwrap().len()
        ),
        (0, 2)
    );
    let only = get(&app, v, "/search?q=turbine&kinds=issues,projects").await;
    assert_eq!(
        (
            only["issues"].as_array().unwrap().len(),
            only["pages"].as_array().unwrap().len()
        ),
        (1, 0)
    );
    let bad = app
        .get("/api/v1/search?q=x&kinds=users")
        .token(v)
        .send()
        .await;
    assert_invalid(&bad, "kinds");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_are_found_by_a_whole_address(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ADR").await;
    page(
        &app,
        &t.member,
        "ADR",
        "Contacts",
        "Write to Ada@Example.com about oil",
    )
    .await;
    page(&app, &t.member, "ADR", "For ada@example.com", "").await;
    page(&app, &t.member, "ADR", "Other", "bob@example.com oil").await;
    let own = space(&app, &t.outsider).await;
    page(&app, &t.outsider, &own, "Diary", "ada@example.com").await;

    let both = [hit("For ada@example.com", "title"), hit("Contacts", "body")];
    assert_eq!(find(&app, &t.viewer, "ada@example.com").await, both);
    assert_eq!(
        find(&app, &t.viewer, "ada@example.com oil").await,
        [hit("Contacts", "body")]
    );
    assert_eq!(
        find(&app, &t.outsider, "ada@example.com").await,
        [hit("Diary", "body")]
    );
    assert_eq!(find(&app, &t.viewer, "ada@example").await, []);
    let found = get(&app, &t.viewer, "/search?kinds=pages&q=oil").await;
    let snippets = found["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| s(h, "snippet"));
    assert!(
        snippets
            .into_iter()
            .any(|t| t == "Write to Ada@Example.com about oil"),
        "{found}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_visible_pages_are_found_or_recent(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "VIS").await;
    let own = space(&app, &t.member).await;
    let here = page(&app, &t.member, "VIS", "Needle here", "").await;
    let mine = page(&app, &t.member, &own, "Needle mine", "").await;
    let gone = page(&app, &t.member, "VIS", "Needle gone", "").await;
    for p in [&here, &mine, &gone] {
        post(
            &app,
            &t.member,
            "/search/recent",
            json!({ "page": p["short_id"] }),
        )
        .await;
    }
    issue(&app, &t.member, "VIS", "Needle ticket").await;
    post(
        &app,
        &t.member,
        "/search/recent",
        json!({ "issue": "VIS-1" }),
    )
    .await;
    delete(&app, &t.member, &format!("/pages/{}", s(&gone, "id"))).await;

    let found = async |by: &TestUser| {
        let mut titles: Vec<String> = find(&app, by, "needle")
            .await
            .into_iter()
            .map(|h| h.0)
            .collect();
        titles.sort();
        titles
    };
    assert_eq!(found(&t.member).await, ["Needle here", "Needle mine"]);
    assert_eq!(found(&t.viewer).await, ["Needle here"]);
    assert_eq!(found(&t.outsider).await, Vec::<String>::new());
    let recent = get(&app, &t.member, "/search/recent").await;
    assert_eq!(titles(&recent["pages"]), ["Needle here", "Needle mine"]);
    assert_eq!(recent["items"].as_array().unwrap().len(), 1);
    let order = [&recent["items"][0]["id"], &mine["id"], &here["id"]].map(Clone::clone);
    assert_eq!(recent["order"], json!(order));

    // Someone else's page, no page, and both at once.
    let view = async |by: &TestUser, body: Value| {
        app.post("/api/v1/search/recent")
            .token(by)
            .json(body)
            .send()
            .await
    };
    view(&t.viewer, json!({ "page": mine["id"] }))
        .await
        .assert_status(404);
    view(&t.viewer, json!({ "page": "zzzzzzzz" }))
        .await
        .assert_status(404);
    assert_invalid(
        &view(&t.viewer, json!({ "page": here["id"], "issue": "VIS-1" })).await,
        "issue",
    );
    assert_invalid(&view(&t.viewer, json!({})).await, "issue");

    patch(
        &app,
        &t.admin,
        "/projects/VIS",
        json!({ "pages_enabled": false }),
    )
    .await;
    assert_eq!(found(&t.member).await, ["Needle mine"]);
    let recent = get(&app, &t.member, "/search/recent").await;
    assert_eq!(titles(&recent["pages"]), ["Needle mine"]);
}

/// However much was written since: nothing pushes a page out of the search.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn old_pages_are_found_however_much_is_newer(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OLD").await;
    page(&app, &t.member, "OLD", "Minutes", "The turbine is loud").await;
    sqlx::query("UPDATE pages SET updated_at = now() - interval '1 year'")
        .execute(app.db())
        .await
        .unwrap();
    let project = [t.id().parse().unwrap()];
    seed_pages(&app, &project, 1_200, &sample_texts(true)).await;
    assert_eq!(
        find(&app, &t.viewer, "turbine loud").await,
        [hit("Minutes", "body")]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn titles_and_ids_are_found_when_the_texts_take_too_long(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SLO").await;
    let p = page(&app, &t.member, "SLO", "Turbine hall", "").await;
    page(&app, &t.member, "SLO", "Manual", "turbine").await;
    issue(&app, &t.member, "SLO", "Turbine").await;
    // The statement for the texts waits here until its time is up.
    let mut slow = app.db().begin().await.unwrap();
    sqlx::query("LOCK TABLE page_words")
        .execute(&mut *slow)
        .await
        .unwrap();
    for q in ["turbine", s(&p, "short_id")] {
        let path = format!("/search?kinds=issues,pages&q={q}");
        let found = get(&app, &t.viewer, &path).await;
        assert_eq!(found["pages_incomplete"], true);
        assert_eq!(found["pages"].as_array().unwrap().len(), 1, "{found}");
        assert_eq!(found["pages"][0]["page"]["id"], p["id"]);
        let issues = found["issues"].as_array().unwrap().len();
        assert_eq!(issues, usize::from(q == "turbine"));
    }
    // Nothing to look for in the texts once there are enough.
    let found = get(&app, &t.viewer, "/search?kinds=pages&limit=1&q=turbine").await;
    assert_eq!(found["pages_incomplete"], false);
    slow.rollback().await.unwrap();
    let both = [hit("Turbine hall", "title"), hit("Manual", "body")];
    assert_eq!(find(&app, &t.viewer, "turbine").await, both);
}

/// Who does not show pages does not wait for them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_are_searched_only_if_asked_for(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ASK").await;
    page(&app, &t.member, "ASK", "Turbine", "").await;
    issue(&app, &t.member, "ASK", "Turbine").await;
    let mut held = app.db().begin().await.unwrap();
    sqlx::query("LOCK TABLE pages, page_words")
        .execute(&mut *held)
        .await
        .unwrap();
    let found = get(&app, &t.viewer, "/search?q=turbine").await;
    assert_eq!(found["issues"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&found["pages"], &found["pages_incomplete"]),
        (&json!([]), &json!(false))
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn words_follow_the_text(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WRD").await;
    let other = create_project(&app, &t.admin, "NEW").await;
    let by = &t.admin;
    let text = "See OXI-42 in src/search/pages.rs. 東京都の天気 for ada@example.com";
    let p = page(&app, by, "WRD", "Café", text).await;
    let path = format!("/pages/{}", s(&p, "id"));
    let found = async |q: &str| {
        let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
        let found = get(&app, by, &format!("/search?kinds=pages&q={q}")).await;
        found["pages"].as_array().unwrap().len()
    };
    for q in ["OXI-42", "pages.rs", "京都", "cafe", "ada@example.com 天気"] {
        assert_eq!(found(q).await, 1, "{q}");
    }
    for q in ["OXI-43", "example", "ada", "arch"] {
        assert_eq!(found(q).await, 0, "{q}");
    }
    edit(&app, by, &p, "nothing").await;
    assert_eq!((found("OXI-42").await, found("nothing").await), (0, 1));
    let title = json!({ "title": "Tea", "version": 2 });
    patch(&app, by, &path, title).await;
    assert_eq!((found("cafe").await, found("tea nothing").await), (0, 1));
    post(
        &app,
        by,
        &format!("{path}/versions/1/restore"),
        json!({ "version": 3 }),
    )
    .await;
    assert_eq!((found("OXI-42").await, found("nothing").await), (1, 0));
    let to = json!({ "project": other["key"], "parent_id": null });
    post(&app, by, &format!("{path}/move"), to).await;
    assert_eq!(found("OXI-42").await, 1);
    delete(&app, by, &path).await;
    assert_eq!(found("OXI-42").await, 0);
    assert_eq!(found("ada@example.com").await, 0);
    post(&app, by, &format!("{path}/restore"), Value::Null).await;
    assert_eq!(found("OXI-42").await, 1);
    delete(&app, by, &path).await;
    delete(&app, by, &format!("{path}?permanent=true")).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM page_words")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// 200,000 characters of which nearly every two are a word of their own: more
/// than one `tsvector` can hold.
fn worst_text() -> String {
    let char = |n: u32| char::from_u32(0x20000 + n % 40_000).unwrap();
    let pairs = (0..99_000_u32).flat_map(|n| [char(n), char(n * 7 + n / 40_000)]);
    pairs.chain(" needle".chars()).collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn any_text_can_be_saved_and_found(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BIG").await;
    let worst = worst_text();
    let end: String = worst.chars().skip(197_990).take(8).collect();
    let p = page(&app, &t.member, "BIG", "Worst", &worst).await;
    page(&app, &t.member, "BIG", "One word", &"x".repeat(200_000)).await;
    let more: i32 = sqlx::query_scalar("SELECT max(cardinality(more)) FROM page_words")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert!(more > 0);
    let begin: String = worst.chars().take(4).collect();
    for q in ["needle".to_owned(), begin, format!("{end} needle")] {
        let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
        assert_eq!(find(&app, &t.viewer, &q).await, [hit("Worst", "body")]);
    }
    assert_eq!(find(&app, &t.viewer, "needles").await, []);
    edit(&app, &t.member, &p, "short").await;
    let left: i32 = sqlx::query_scalar("SELECT max(cardinality(more)) FROM page_words")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(
        find(&app, &t.viewer, &"x".repeat(150)).await,
        [hit("One word", "body")]
    );
}

/// Snippets are cut from a bounded amount of text, best pages first.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hits_in_very_long_texts_may_have_no_snippet(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SNP").await;
    let long = format!("needle {}", "lorem ".repeat(33_000));
    for n in 0..12 {
        page(&app, &t.member, "SNP", &format!("P{n}"), &long).await;
    }
    let found = get(&app, &t.viewer, "/search?kinds=pages&limit=20&q=needle").await;
    let with: Vec<bool> = found["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["snippet"].is_string())
        .collect();
    assert_eq!(with, (0..12).map(|n| n < 10).collect::<Vec<_>>());
}

/// The lists of areas that the search reads from agree with the functions
/// that every other endpoint asks.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_guard_agrees_with_the_roles(pool: PgPool) {
    let app = TestApp::new(pool);
    let a: Team = team(&app, "AAA").await;
    let b = team(&app, "BBB").await;
    create_project(&app, &a.admin, "CCC").await;
    add_member(&app, "BBB", &b.admin, &a.member, "viewer").await;
    let own = space(&app, &b.member).await;
    add_member(&app, &own, &b.member, &a.member, "viewer").await;
    space(&app, &a.member).await;
    patch(
        &app,
        &a.admin,
        "/projects/AAA",
        json!({ "tickets_enabled": false }),
    )
    .await;
    patch(
        &app,
        &b.admin,
        "/projects/BBB",
        json!({ "pages_enabled": false }),
    )
    .await;
    let root = app.admin("root").await;
    let mut conn = app.db().acquire().await.unwrap();
    for u in [&a.admin, &a.member, &a.outsider, &b.member, &b.admin, &root] {
        let mut found = oxidocket::search::guard::readable(&mut conn, Viewer::in_person(u.id))
            .await
            .unwrap();
        found.tickets.sort();
        found.pages.sort();
        let (tickets, pages, hidden): (Vec<uuid::Uuid>, Vec<uuid::Uuid>, bool) = sqlx::query_as(
            "SELECT ARRAY(SELECT id FROM projects WHERE ticket_role_of($1, id) IS NOT NULL ORDER BY id),
                    ARRAY(SELECT id FROM projects WHERE page_role_of($1, id, 'in_person') IS NOT NULL ORDER BY id),
                    EXISTS (SELECT 1 FROM projects WHERE project_role_of($1, id, 'in_person') IS NULL)",
        )
        .bind(u.id)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(
            (found.tickets, found.pages, found.restricted),
            (tickets, pages, hidden)
        );
    }
}

// --------------------------------------------------------------------- cost

/// 200 texts of about 20 KB: lines of our own documents, mixed (`prose`), or
/// words that are nearly all different, which is the most there is to keep.
fn sample_texts(prose: bool) -> Vec<String> {
    let docs = [
        include_str!("../../../docs/ARCHITECTURE.md"),
        include_str!("../../../docs/operations.md"),
        include_str!("../../../docs/oql.md"),
        include_str!("../../../docs/deploy.md"),
        include_str!("../../../docs/export-format.md"),
        include_str!("../../../docs/sso.md"),
    ]
    .concat();
    let lines: Vec<&str> = docs.lines().filter(|l| l.len() > 20).collect();
    let mut n = 1_usize;
    let mut next = move || {
        n = n * 48_271 % 0x7fff_ffff;
        n
    };
    let mut text = |_| {
        let mut text = String::new();
        while text.len() < 20_000 {
            if prose {
                text.extend([lines[next() % lines.len()], "\n"]);
            } else {
                let word = format!("{:08x} ", next());
                text += &word[next() % 6..];
            }
        }
        text
    };
    (0..200).map(&mut text).collect()
}

/// `pages` pages with these texts in each of the projects.
async fn seed_pages(app: &TestApp, projects: &[uuid::Uuid], pages: i32, texts: &[String]) {
    let mut conn = app.db().acquire().await.unwrap();
    sqlx::raw_sql(
        "SET session_replication_role = replica;
         CREATE TEMP TABLE texts (t serial, body text, words tsvector)",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    for body in texts {
        sqlx::query("INSERT INTO texts (body, words) VALUES ($1, array_to_tsvector($2))")
            .bind(body)
            .bind(&oxidocket::search::words::of(&["Title", body])[0])
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    sqlx::query(
        "WITH g AS (
             INSERT INTO pages (id, project_id, short_id, title, slug, body, rank, updated_at)
             SELECT gen_random_uuid(), p.id, translate(substr(md5(p.id::text || n), 1, 8), '01', 'xy'),
                    'Title ' || md5(n::text), 's' || n, t.body, lpad(n::text, 12, '0'),
                    now() - n * interval '1 minute'
               FROM unnest($1::uuid[]) p(id), generate_series(1, $2) n JOIN texts t ON t.t = 1 + n % 200
             RETURNING id, body)
         INSERT INTO page_words (page_id, words) SELECT g.id, t.words FROM g JOIN texts t USING (body)",
    )
    .bind(projects)
    .bind(pages)
    .execute(&mut *conn)
    .await
    .unwrap();
    for sql in [
        "RESET session_replication_role",
        "DROP TABLE texts",
        "VACUUM ANALYZE pages",
        "VACUUM ANALYZE page_words",
    ] {
        sqlx::raw_sql(sql).execute(&mut *conn).await.unwrap();
    }
}

async fn page_plan(app: &TestApp, user: &TestUser, q: &str, how: &str) -> (bool, String) {
    use oxidocket::search::{guard, issues::bind_all, oql::compile::Sql, pages};
    let key = &app.state.config.secret_key;
    let mut tx = app.db().begin().await.unwrap();
    let scope = guard::page_scope(&mut tx, Viewer::in_person(user.id), None)
        .await
        .unwrap();
    let mut sql = Sql::new(user.id).with_key(key);
    let text = pages::texts(&mut sql, key, &scope, q, Vec::new(), 10).unwrap();
    let query = format!("{how} {}", scope.sql(&text));
    let rows: Vec<(String,)> = bind_all(sqlx::query(sqlx::AssertSqlSafe(query)), &sql.params)
        .try_map(|r| sqlx::FromRow::from_row(&r))
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    (
        scope.restricted,
        rows.into_iter().map(|r| r.0).collect::<Vec<_>>().join("\n"),
    )
}

/// Text is compared on visible pages only: the visible project is checked
/// first, or the page comes from the window of visible ones.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hidden_text_is_never_compared(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "VIS").await;
    let hidden = create_project(&app, &t.outsider, "HID").await;
    let ids = [&t.project, &hidden].map(|p| s(p, "id").parse().unwrap());
    seed_pages(&app, &ids, 500, &sample_texts(true)).await;
    for q in ["needle", "two words", "ada@example.com needle"] {
        let (restricted, plan) = page_plan(&app, &t.member, q, "EXPLAIN").await;
        assert!(restricted);
        assert!(!plan.contains("Bitmap"), "{q}: {plan}");
        // The first form of the match; the second is inside the same `CASE`.
        let matches: Vec<&str> = plan.lines().filter(|l| l.contains("words @@ '")).collect();
        assert_eq!(matches.len(), 1, "{q}: {plan}");
        let case = matches[0].find("CASE WHEN ((g.project_id = ANY");
        assert!(
            case.is_some_and(|at| at < matches[0].find("@@").unwrap()),
            "{q}: {plan}"
        );
    }
}

/// What a save costs, with the words and without. For real figures, let
/// `DATABASE_URL` name a server with its data on a disk.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
#[ignore = "a measurement"]
async fn measure_saves(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SAV").await;
    let long = sample_texts(true).concat();
    let random = sample_texts(false).concat();
    for (what, text) in [
        ("prose, 20 KB", &long[..20_000]),
        ("prose, 200 KB", &long[..199_000]),
        ("random words, 200 KB", &random[..199_000]),
        ("worst", &worst_text()),
    ] {
        let p = page(&app, &t.member, "SAV", what, "").await;
        let id: uuid::Uuid = s(&p, "id").parse().unwrap();
        let (mut saves, mut words) = (Vec::new(), Vec::new());
        for n in 0..15 {
            let start = std::time::Instant::now();
            edit(&app, &t.member, &p, &format!("{n}{text}")).await;
            saves.push(start.elapsed());
            let start = std::time::Instant::now();
            let mut tx = app.db().begin().await.unwrap();
            oxidocket::search::pages::keep_words(&mut tx, id, what, &format!("{n}x{text}"))
                .await
                .unwrap();
            tx.commit().await.unwrap();
            words.push(start.elapsed());
        }
        saves.sort();
        words.sort();
        println!(
            "{what:22} a read and a save {:?}, words alone {:?}",
            saves[7], words[7]
        );
    }
}

/// Run with `--ignored --nocapture` for the figures in `search::pages`.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
#[ignore = "a measurement"]
async fn measure_prose(pool: PgPool) {
    measure(pool, sample_texts(true)).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
#[ignore = "a measurement"]
async fn measure_random_words(pool: PgPool) {
    measure(pool, sample_texts(false)).await;
}

async fn measure(pool: PgPool, texts: Vec<String>) {
    let app = TestApp::new(pool);
    let t = team(&app, "VIS").await;
    let mut ids: Vec<uuid::Uuid> = vec![t.id().parse().unwrap()];
    for n in 0..9 {
        let p = create_project(&app, &t.admin, &format!("V{n}")).await;
        add_member(&app, s(&p, "key"), &t.admin, &t.member, "viewer").await;
        ids.push(s(&p, "id").parse().unwrap());
    }
    seed_pages(&app, &ids, 1_000, &texts).await;
    let sizes: (i64, i64) = sqlx::query_as(
        "SELECT sum(octet_length(body))::bigint, pg_total_relation_size('page_words') FROM pages",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    println!("bytes of text, and of its words: {sizes:?}");
    let queries = [
        "zzqx",
        "zzqx yyqw xxqp wwqo vvqn uuqm ttql ssqk",
        "the project",
        "the project page role search job token zzqx",
        "title",
        "ada@example.com",
    ];
    let run = async |what: &str| {
        for q in queries {
            let mut times = Vec::new();
            for _ in 0..7 {
                let start = std::time::Instant::now();
                let path = format!(
                    "/search?kinds=pages&q={}",
                    q.replace(' ', "%20").replace('@', "%40")
                );
                let found = get(&app, &t.member, &path).await;
                assert_eq!(found["pages_incomplete"], false);
                times.push(start.elapsed());
            }
            times.sort();
            println!("{what}: {q:45} {:?}", times[3]);
        }
    };
    run("10,000 visible pages, unrestricted").await;
    let target = page(&app, &t.admin, "VIS", "Target", "").await;
    let backlinks = async |what: &str| {
        // As if every page mentioned it.
        sqlx::query(
            "INSERT INTO text_links (project_id, page_id, to_page) SELECT project_id, id, $1 FROM pages
             ON CONFLICT DO NOTHING",
        )
        .bind(s(&target, "short_id"))
        .execute(app.db())
        .await
        .unwrap();
        sqlx::raw_sql("ANALYZE text_links")
            .execute(app.db())
            .await
            .unwrap();
        let start = std::time::Instant::now();
        for _ in 0..10 {
            let path = format!("/pages/{}/backlinks", s(&target, "id"));
            get(&app, &t.member, &path).await;
        }
        println!("{what}: backlinks {:?}", start.elapsed() / 10);
    };
    backlinks("10,000 visible mentions").await;
    let hidden = create_project(&app, &t.outsider, "HID").await;
    run("restricted").await;
    seed_pages(&app, &[s(&hidden, "id").parse().unwrap()], 10_000, &texts).await;
    run("and 10,000 hidden pages").await;
    backlinks("and 10,000 hidden ones").await;
    println!(
        "{}",
        page_plan(&app, &t.member, "zzqx yyqw", "EXPLAIN (ANALYZE, BUFFERS)")
            .await
            .1
    );
}
