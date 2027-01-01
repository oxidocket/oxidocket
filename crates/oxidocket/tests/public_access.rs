// SPDX-License-Identifier: MPL-2.0

//! What people see who are not signed on: the issues or pages of a project that its
//! admin made public, as long as an administrator allows that. Never who wrote
//! something, an email address, or anything else.

mod attachment_support;
mod common;
mod work_support;

use attachment_support::{comment, done, edit, id, link, page, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, fill_path};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{Team, create_issue, create_project, issue, team};

async fn look(app: &TestApp, path: &str) -> TestResponse {
    app.get(&format!("/api/v1/public{path}")).send().await
}

async fn allow(app: &TestApp, root: &TestUser, on: bool) {
    let change = json!({ "public_access_enabled": on });
    done(app, root, Method::PATCH, "/admin/settings", change).await;
}

async fn set(app: &TestApp, by: &TestUser, key: &str, change: Value) {
    done(app, by, Method::PATCH, &format!("/projects/{key}"), change).await;
}

/// Files of these bytes are told apart by them.
const FILES: [&str; 6] = [
    "in the issue",
    "in the comment",
    "in the page",
    "in an old version",
    "in the trash",
    "in no text",
];

struct World {
    root: TestUser,
    t: Team,
    files: Vec<uuid::Uuid>,
    page: Value,
    trashed: Value,
}

/// `PUB` has issues and pages with things in them that nobody else may see, and
/// `SEC` is private.
async fn world(app: &TestApp) -> World {
    let root = app.admin("root").await;
    let t = team(app, "PUB").await;
    app.set_names(t.member.id, "zqxusername", "Zqxdisplay Name")
        .await;
    app.set_email(t.member.id, Some("zqxown@example.com")).await;
    sqlx::query("UPDATE projects SET lead_id = $1 WHERE key = 'PUB'")
        .bind(t.member.id)
        .execute(app.db())
        .await
        .expect("a lead");
    let mut files = Vec::new();
    for bytes in FILES {
        files.push(upload_bytes(app, &t.member, "PUB", bytes.into()).await);
    }
    create_project(app, &t.member, "SEC").await;
    issue(app, &t.member, "SEC", "zqxsecretissue").await;
    let secret = page(app, &t.member, "SEC", &Value::Null, "zqxsecretbody").await;
    let mail = "write to zqxtyped@example.com";
    create_issue(
        app,
        &t.member,
        "PUB",
        json!({ "summary": format!("An issue, {mail}"), "assignee_id": t.member.id, "labels": ["red"],
                "description": format!("Text {mail} SEC-1 {}", link(files[0])) }),
    )
    .await;
    let first = json!({ "key": "PUB-1" });
    comment(
        app,
        &t.member,
        &first,
        &format!("A comment, {mail} {}", link(files[1])),
    )
    .await;
    let old = format!("zqxoldtext {}", link(files[3]));
    let written = page(app, &t.member, "PUB", &Value::Null, &old).await;
    let secret = secret["short_id"].as_str().expect("an id");
    let now = format!("A page, {mail} [x](/p/{secret}) {}", link(files[2]));
    let written = edit(app, &t.member, &written, &now).await;
    let below = page(app, &t.member, "PUB", &written, "Below").await;
    let trashed = page(app, &t.member, "PUB", &Value::Null, &link(files[4])).await;
    let path = format!("/pages/{}", id(&trashed));
    done(app, &t.member, Method::DELETE, &path, Value::Null).await;
    World {
        root,
        t,
        files,
        page: below,
        trashed,
    }
}

impl World {
    fn above(&self) -> &str {
        self.page["ancestors"][0]["short_id"].as_str().expect("id")
    }

    fn below(&self) -> &str {
        self.page["short_id"].as_str().expect("id")
    }

    /// Everything there is of the issues, and of the pages.
    fn paths(&self) -> (Vec<String>, Vec<String>) {
        let file = |n: usize| format!("/attachments/{}/content", self.files[n]);
        (
            vec![
                "/projects/PUB/issues".into(),
                "/issues/PUB-1".into(),
                "/issues/PUB-1/comments".into(),
                file(0),
                file(1),
                format!("/attachments/{}/preview", self.files[0]),
            ],
            vec![
                "/projects/PUB/pages".into(),
                format!("/pages/{}", self.above()),
                format!("/pages/{}", self.below()),
                format!("/pages/resolve?path=/p/{}", self.below()),
                "/pages/resolve?path=/projects/PUB/pages/t/t".into(),
                file(2),
            ],
        )
    }

    async fn publish(&self, app: &TestApp) {
        allow(app, &self.root, true).await;
        let both = json!({ "tickets_public": true, "pages_public": true });
        set(app, &self.t.admin, "PUB", both).await;
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn each_switch_hides_what_it_is_for(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let (issues, pages) = w.paths();
    let check = async |shown: [bool; 2], why: &str| {
        for (paths, shown) in [&issues, &pages].into_iter().zip(shown) {
            for path in paths {
                let res = look(&app, path).await;
                let expected = if shown { 200 } else { 404 };
                assert_eq!(
                    res.status.as_u16(),
                    expected,
                    "{why}: {path} {}",
                    res.text()
                );
            }
        }
        let project = look(&app, "/projects/PUB").await;
        let any = shown.contains(&true);
        assert_eq!(project.status.as_u16() == 200, any, "{why}");
        if any {
            let areas = [&project.json["issues"], &project.json["pages"]];
            assert_eq!(areas, [&json!(shown[0]), &json!(shown[1])], "{why}");
        }
    };
    let project = async |change: Value| set(&app, &w.t.admin, "PUB", change).await;

    check([false, false], "nothing is public at first").await;
    w.publish(&app).await;
    check([true, true], "both").await;
    project(json!({ "tickets_public": false })).await;
    check([false, true], "pages").await;
    project(json!({ "tickets_public": true, "pages_public": false })).await;
    check([true, false], "issues").await;
    project(json!({ "pages_public": true, "tickets_enabled": false })).await;
    check([false, true], "issues are off").await;
    project(json!({ "tickets_enabled": true, "pages_enabled": false })).await;
    check([true, false], "pages are off").await;
    project(json!({ "pages_enabled": true, "is_archived": true })).await;
    check([true, true], "archived").await;
    allow(&app, &w.root, false).await;
    check([false, false], "the administrator said no").await;
    allow(&app, &w.root, true).await;
    check([true, true], "and yes again").await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nobody_learns_who_wrote_it_or_what_else_there_is(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    w.publish(&app).await;
    let (issues, pages) = w.paths();
    let member = w.t.member.id.to_string();
    let hidden = ["zqx", "Zqx", "example.com", &member];
    let mut seen = String::new();
    // Addresses also where they are not in the text itself.
    let named = "zqxnamed@example.com";
    let member_ = &w.t.member;
    let change =
        json!({ "name": format!("Name {named}"), "description": format!("About {named}") });
    set(&app, &w.t.admin, "PUB", change).await;
    let new = json!({ "title": format!("Title {named}"), "body": "b", "parent_id": null });
    let titled = done(&app, member_, Method::POST, "/projects/PUB/pages", new).await;
    let below_it = page(&app, member_, "PUB", &titled.json, "Below it").await;
    let upload = app
        .post(&format!("/api/v1/projects/PUB/attachments?name={named}"))
        .token(member_)
        .body("", b"named".to_vec())
        .send()
        .await;
    upload.assert_status(201);
    let named_file = attachment_support::id(&upload.json);
    let epic = work_support::type_id(&app, member_, "PUB", "Epic").await;
    done(
        &app,
        member_,
        Method::PATCH,
        "/issues/PUB-1",
        json!({ "type_id": epic }),
    )
    .await;
    let task = work_support::type_id(&app, member_, "PUB", "Task").await;
    let child = json!({ "summary": "A child", "type_id": task, "parent": "PUB-1", "description": link(named_file) });
    let child = create_issue(&app, member_, "PUB", child).await;
    assert_eq!(child["parent"]["key"], "PUB-1");
    for update in [
        "UPDATE statuses SET name = name || ' ' || $1",
        "UPDATE issue_types SET name = name || ' ' || $1",
    ] {
        let named = sqlx::query(update).bind(named).execute(app.db()).await;
        named.expect("names");
    }
    let more = [
        "/projects/PUB".to_owned(),
        format!("/issues/{}", child["key"].as_str().expect("key")),
        format!("/pages/{}", below_it["short_id"].as_str().expect("id")),
        format!("/attachments/{named_file}/content"),
    ];
    for path in issues.iter().chain(&pages).chain(&more) {
        let res = look(&app, path).await;
        let all = format!("{:?} {}", res.headers, res.text());
        for secret in hidden {
            assert!(!all.contains(secret), "{path} has {secret}: {all}");
        }
        for word in [
            "author",
            "assignee",
            "reporter",
            "created_by",
            "lead",
            "uploaded",
        ] {
            assert!(!all.contains(word), "{path} speaks of {word}: {all}");
        }
        let cache = res.header("cache-control").unwrap_or_default();
        assert!(
            cache.contains("no-store") || cache == "private, no-cache",
            "{path}: {cache}"
        );
        seen += &all;
    }
    for text in [
        "An issue, write to [email]",
        "A comment, write",
        "A page, write",
        "red",
        "Name [email]",
        "About [email]",
        "Title [email]",
    ] {
        assert!(seen.contains(text), "{text}");
    }
    // Only the files of what is there now.
    for (n, bytes) in FILES.into_iter().enumerate() {
        let res = look(&app, &format!("/attachments/{}/content", w.files[n])).await;
        assert_eq!(
            res.status.as_u16(),
            if n < 3 { 200 } else { 404 },
            "{bytes}"
        );
    }
    let one = look(&app, "/issues/PUB-1").await;
    assert_eq!(
        one.json["attachments"][0]["content_url"],
        format!("/api/v1/public/attachments/{}/content", w.files[0])
    );
    // A page that is there, with those above it.
    let below = look(&app, &format!("/pages/{}", w.below())).await;
    assert_eq!(below.json["ancestors"][0]["short_id"], w.above());
    assert_eq!(below.json["path"], w.page["path"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn what_is_hidden_answers_like_what_is_not_there(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    w.publish(&app).await;
    let trashed = w.trashed["short_id"].as_str().expect("id");
    let old = w.files[3];
    let none = uuid::Uuid::now_v7();
    for (hidden, missing) in [
        ("/projects/SEC".to_owned(), "/projects/NOPE".to_owned()),
        (
            "/projects/SEC/issues".into(),
            "/projects/NOPE/issues".into(),
        ),
        ("/projects/SEC/pages".into(), "/projects/NOPE/pages".into()),
        ("/issues/SEC-1".into(), "/issues/SEC-99".into()),
        (
            "/issues/SEC-1/comments".into(),
            "/issues/NOPE-1/comments".into(),
        ),
        (format!("/pages/{trashed}"), "/pages/k7m2qx9a".into()),
        (
            format!("/pages/resolve?path=/p/{trashed}"),
            "/pages/resolve?path=/p/k7m2qx9a".into(),
        ),
        (
            "/pages/resolve?path=/projects/SEC/pages/t".into(),
            "/pages/resolve?path=/projects/NOPE/pages/t".into(),
        ),
        (
            "/pages/resolve?path=/u/zqxusername/t".into(),
            "/pages/resolve?path=/u/nobody/t".into(),
        ),
        (
            format!("/attachments/{old}/content"),
            format!("/attachments/{none}/content"),
        ),
        (
            format!("/attachments/{old}/preview"),
            format!("/attachments/{none}/preview"),
        ),
    ] {
        let (a, b) = (look(&app, &hidden).await, look(&app, &missing).await);
        a.assert_status(404);
        assert_eq!((a.status, a.text()), (b.status, b.text()), "{hidden}");
    }
}

/// What was open before anything could be public.
const OPEN: [&str; 19] = [
    "acceptInvitation",
    "cancelSsoLogin",
    "completeSsoLogin",
    "confirmSsoLogin",
    "getInstance",
    "getMeta",
    "getSession",
    "getSetupStatus",
    "getSignupSettings",
    "ldapLogin",
    "listLoginProviders",
    "login",
    "lookUpInvitation",
    "oidcCallback",
    "oidcLogin",
    "samlAcs",
    "samlLogin",
    "samlMetadata",
    "signup",
];

/// Whatever is not in here says 401 to someone who is not signed on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nothing_else_is_open(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    w.publish(&app).await;
    let spec = serde_json::to_value(oxidocket::api::openapi()).expect("the document");
    let (mut public, mut closed) = (0, 0);
    let (mut elsewhere, mut wrong) = (Vec::new(), Vec::new());
    for (path, item) in spec["paths"].as_object().expect("paths") {
        for (method, op) in item.as_object().expect("operations") {
            let Some(name) = op["operationId"].as_str() else {
                continue;
            };
            if op["security"] == json!([{}]) {
                if path.starts_with("/api/v1/public/") {
                    assert_eq!(method, "get", "{name}: the public only reads");
                    public += 1;
                } else {
                    elsewhere.push(name.to_owned());
                }
                continue;
            }
            assert!(!path.contains("/public/"), "{name} is marked as closed");
            let method: Method = method.to_uppercase().parse().expect("a method");
            let real = path
                .replace("{key}", "PUB")
                .replace("{issue_key}", "PUB-1")
                .replace("{page}", w.below());
            let mut req = app.request(method.clone(), &fill_path(&real));
            if method != Method::GET {
                req = req.json(json!({}));
            }
            let res = req.send().await;
            // Signing out does nothing without a session, and wants its header first.
            let refused = if name == "logout" { 403 } else { 401 };
            if res.status.as_u16() != refused {
                wrong.push(format!("{name}: {} {}", res.status, res.text()));
            }
            closed += 1;
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        public == 10 && closed > 150,
        "{public} public, {closed} closed"
    );
    // Signing on, and what the UI asks before that. A new one belongs here only if
    // it says nothing about anyone.
    elsewhere.sort();
    assert_eq!(elsewhere, OPEN);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_admin_decides_if_the_administrator_allows_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let patch = async |who: &TestUser, change: Value| {
        app.patch("/api/v1/projects/PUB")
            .token(who)
            .json(change)
            .send()
            .await
    };
    let on = json!({ "pages_public": true });
    let refused = patch(&w.t.admin, on.clone()).await;
    refused.assert_status(409);
    assert_eq!(refused.json["type"], "public_access_off");
    allow(&app, &w.root, true).await;
    patch(&w.t.member, on.clone()).await.assert_status(403);
    patch(&w.t.outsider, on.clone()).await.assert_status(404);
    let done = patch(&w.t.admin, on.clone()).await;
    done.assert_status(200);
    assert_eq!(done.json["pages_public"], true);
    assert_eq!(done.json["tickets_public"], false);
    let logged: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'project.update' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .expect("an entry");
    assert_eq!(logged["fields"], json!(["pages_public"]));
    assert_eq!(logged["public"], json!({ "issues": false, "pages": true }));
    let setting: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'instance.settings_update' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .expect("an entry");
    assert!(
        setting.to_string().contains("public_access_enabled"),
        "{setting}"
    );
    // Other changes, and switching it off, work without the permission.
    allow(&app, &w.root, false).await;
    let same = json!({ "name": "New", "pages_public": true });
    patch(&w.t.admin, same).await.assert_status(200);
    let off = json!({ "pages_public": false });
    patch(&w.t.admin, off).await.assert_status(200);
    patch(&w.t.admin, on).await.assert_status(409);
    // Nor is there a way for a personal project.
    let space = "UPDATE projects SET kind = 'personal', key = '~' || repeat('a', 32), tickets_enabled = false,
                        pages_public = true WHERE key = 'SEC'";
    let refused = sqlx::query(space).execute(app.db()).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("projects_a_space_is_not_public"),
        "{refused}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn issues_come_newest_first_and_can_be_only_the_open_ones(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    for n in 2..=5 {
        issue(&app, &w.t.member, "PUB", &format!("Issue {n}")).await;
    }
    sqlx::query("UPDATE issues SET resolved_at = now() WHERE summary = 'Issue 4'")
        .execute(app.db())
        .await
        .expect("resolved");
    w.publish(&app).await;
    let mut found = Vec::new();
    let mut cursor = String::new();
    loop {
        let path = format!("/projects/PUB/issues?limit=2&open=true{cursor}");
        let res = look(&app, &path).await;
        res.assert_status(200);
        for i in res.json["items"].as_array().expect("items") {
            assert!(i.get("description").is_none());
            found.push(i["key"].as_str().expect("key").to_owned());
        }
        let Some(next) = res.json["next_cursor"].as_str() else {
            break;
        };
        cursor = format!("&cursor={next}");
    }
    assert_eq!(found, ["PUB-5", "PUB-3", "PUB-2", "PUB-1"]);
    let all = look(&app, "/projects/pub/issues").await;
    assert_eq!(all.json["items"].as_array().map(Vec::len), Some(5));
}

/// A long text needs room, which visitors have only among themselves.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn long_texts_arrive(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    w.publish(&app).await;
    let text = "word ".repeat(20_000);
    let long = page(&app, &w.t.member, "PUB", &Value::Null, &text).await;
    let path = format!("/pages/{}", long["short_id"].as_str().expect("id"));
    let res = look(&app, &path).await;
    res.assert_status(200);
    assert_eq!(res.json["body"].as_str().map(str::len), Some(text.len()));
}

/// Visitors have places of their own: when those are taken, others work on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn visitors_take_nothing_from_those_who_are_signed_on(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    w.publish(&app).await;
    let mut held = Vec::new();
    while let Some(place) = app.state.visitors.take(uuid::Uuid::now_v7()).await {
        held.push(place);
        assert!(held.len() < 100, "there is an end");
    }
    let res = look(&app, "/issues/PUB-1").await;
    res.assert_status(429);
    let path = "/api/v1/issues/PUB-1";
    app.get(path)
        .token(&w.t.viewer)
        .send()
        .await
        .assert_status(200);
    held.pop();
    look(&app, "/issues/PUB-1").await.assert_status(200);
}
