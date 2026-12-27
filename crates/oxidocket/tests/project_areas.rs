// SPDX-License-Identifier: MPL-2.0

//! The Tickets and Pages switches of a project: an area that is off is
//! hidden everywhere and kept. The tests for tickets go through every
//! operation of the API, so a new endpoint cannot forget the switch.

mod common;
mod mcp_support;
mod portability_support;
mod work_support;

use std::collections::BTreeSet;

use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, fill_path};
use portability_support::{export, run_jobs, unpack};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{
    Team, add_member, assert_invalid, create_issue, create_project, issue, listen, open, team,
};

/// Written in every kind of ticket content of the project under test.
const SENTINEL: &str = "zqxsentinel";

async fn set_areas(app: &TestApp, by: &TestUser, key: &str, areas: Value) -> TestResponse {
    app.patch(&format!("/api/v1/projects/{key}"))
        .token(by)
        .json(areas)
        .send()
        .await
}

async fn switch_tickets(app: &TestApp, by: &TestUser, key: &str, on: bool) {
    set_areas(app, by, key, json!({ "tickets_enabled": on }))
        .await
        .assert_status(200);
}

fn str_of<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().expect("a string field")
}

async fn created(app: &TestApp, by: &TestUser, path: &str, body: Value) -> Value {
    let res = app.post(path).token(by).json(body).send().await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
    res.json.clone()
}

/// A project `SEC` full of sentinels, and `OPN`, whose issue is linked to it.
struct World {
    t: Team,
    issue: Value,
    comment: Value,
    link: Value,
    board: Value,
    sprint: Value,
    filter: Value,
    status: Value,
    issue_type: Value,
}

async fn world(app: &TestApp) -> World {
    let t = team(app, "SEC").await;
    let text = |what: &str| format!("{SENTINEL} {what}");
    let issue_type = created(
        app,
        &t.admin,
        "/api/v1/projects/SEC/issue-types",
        json!({ "name": text("type"), "icon": "bug", "color": "#22c55e", "level": 0 }),
    )
    .await;
    let status = created(
        app,
        &t.admin,
        "/api/v1/projects/SEC/statuses",
        json!({ "name": text("status"), "category": "todo", "color": "#22c55e" }),
    )
    .await;
    let parent = create_issue(
        app,
        &t.member,
        "SEC",
        json!({ "summary": text("summary"), "description": text("description"),
                "labels": [SENTINEL], "assignee_id": t.member.id,
                "status_id": status["id"], "type_id": issue_type["id"] }),
    )
    .await;
    let comment = created(
        app,
        &t.admin,
        "/api/v1/issues/SEC-1/comments",
        json!({ "body": format!("{} @sec_member", text("comment")) }),
    )
    .await;
    created(
        app,
        &t.member,
        "/api/v1/search/recent",
        json!({ "issue": "SEC-1" }),
    )
    .await;
    // A visible issue elsewhere that points at the hidden one.
    create_project(app, &t.member, "OPN").await;
    issue(app, &t.member, "OPN", "in the open").await;
    let link = created(
        app,
        &t.member,
        "/api/v1/issues/OPN-1/links",
        json!({ "kind": "blocks", "issue": "SEC-1" }),
    )
    .await;
    let board = created(
        app,
        &t.admin,
        "/api/v1/projects/SEC/boards",
        json!({ "name": text("board"), "kind": "scrum" }),
    )
    .await;
    let sprint = created(
        app,
        &t.member,
        &format!("/api/v1/boards/{}/sprints", str_of(&board, "id")),
        json!({ "name": text("sprint"), "goal": text("goal") }),
    )
    .await;
    let filter = created(
        app,
        &t.admin,
        "/api/v1/filters",
        json!({ "name": text("filter"), "oql": "project = SEC",
                "visibility": "project", "project": "SEC" }),
    )
    .await;
    run_jobs(app).await;
    World {
        t,
        issue: parent,
        comment,
        link,
        board,
        sprint,
        filter,
        status,
        issue_type,
    }
}

impl World {
    /// The path of an operation with this project's real ids.
    fn path(&self, template: &str) -> String {
        let user = self.t.member.id.to_string();
        let column = str_of(&self.board["columns"][0], "id").to_owned();
        let id = if template.contains("/boards/") {
            &self.board
        } else if template.contains("/sprints/") {
            &self.sprint
        } else {
            &self.filter
        };
        let mut path = template.to_owned();
        for (name, value) in [
            ("{key}", "SEC"),
            ("{issue_key}", str_of(&self.issue, "key")),
            ("{comment_id}", str_of(&self.comment, "id")),
            ("{link_id}", str_of(&self.link, "id")),
            ("{user_id}", &user),
            ("{type_id}", str_of(&self.issue_type, "id")),
            ("{status_id}", str_of(&self.status, "id")),
            ("{column_id}", &column),
            ("{id}", str_of(id, "id")),
        ] {
            path = path.replace(name, value);
        }
        assert!(!path.contains('{'), "fill in {path}");
        path
    }
}

/// Every operation of the API: method, path, tag, operation id.
fn operations() -> Vec<(Method, String, String, String)> {
    let spec = serde_json::to_value(oxidocket::api::openapi()).expect("the document");
    let mut out = Vec::new();
    for (path, item) in spec["paths"].as_object().expect("paths") {
        for (method, op) in item.as_object().expect("operations") {
            let Some(id) = op["operationId"].as_str() else {
                continue;
            };
            out.push((
                method.to_uppercase().parse().expect("a method"),
                path.clone(),
                op["tags"][0].as_str().expect("a tag").to_owned(),
                id.to_owned(),
            ));
        }
    }
    out
}

/// The tags whose every operation is about one project's tickets.
const TICKET_TAGS: [&str; 9] = [
    "issues",
    "comments",
    "links",
    "watchers",
    "boards",
    "sprints",
    "reports",
    "issue-types",
    "workflows",
];

/// Tags with nothing of one project's tickets in the path. Together with
/// [`TICKET_TAGS`] every tag is listed: a new one must be placed.
fn is_other_tag(tag: &str) -> bool {
    tag.starts_with("admin")
        || tag.starts_with("auth")
        || tag.starts_with("sso")
        || [
            // They belong to a project with either area; see tests/attachments.rs.
            "attachments",
            "events",
            "filters",
            "instance",
            "invitations",
            "jobs",
            "me",
            "meta",
            "notifications",
            "pages",
            "portability",
            "projects",
            "search",
            "spaces",
            "users",
        ]
        .contains(&tag)
}

/// A body each write accepts as far as its shape goes.
fn body(operation: &str, w: &World) -> Option<Value> {
    let me = w.t.member.id;
    Some(match operation {
        "createIssue" | "updateIssue" => json!({ "summary": "x" }),
        "bulkUpdateIssues" => json!({ "issues": ["SEC-1"], "changes": { "labels": [] } }),
        "rankIssue" => json!({ "before": "SEC-1" }),
        "createComment" | "updateComment" => json!({ "body": "x" }),
        "createIssueLink" => json!({ "kind": "blocks", "issue": "OPN-1" }),
        "addWatcher" => json!({ "user_id": me }),
        "createBoard" => json!({ "name": "x", "kind": "kanban" }),
        "updateBoard" | "updateSprint" | "updateIssueType" | "updateStatus" => {
            json!({ "name": "x" })
        }
        "setBoardColumns" => json!({ "columns": [] }),
        "moveCard" => json!({ "issue": "SEC-1", "to_column": w.board["columns"][0]["id"] }),
        "createSprint" | "startSprint" => json!({}),
        "completeSprint" => json!({ "move_incomplete_to": "backlog" }),
        "rankCards" | "addSprintIssues" | "removeSprintIssues" => json!({ "issues": ["SEC-1"] }),
        "createIssueType" => json!({ "name": "x", "icon": "bug", "color": "#22c55e", "level": 0 }),
        "createStatus" => json!({ "name": "x", "category": "todo", "color": "#22c55e" }),
        "reorderStatuses" => json!({ "status_ids": [] }),
        "setWorkflowTransitions" => json!({ "restricted": false, "transitions": [] }),
        _ => return None,
    })
}

async fn send(
    app: &TestApp,
    who: &TestUser,
    m: &Method,
    path: &str,
    b: Option<Value>,
) -> TestResponse {
    let mut req = app.request(m.clone(), path).token(who);
    if let Some(b) = b {
        req = req.json(b);
    }
    req.send().await
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_ticket_operation_answers_that_tickets_are_off(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    switch_tickets(&app, &w.t.admin, "SEC", false).await;
    let mut seen = 0;
    for (method, template, tag, id) in operations() {
        if !TICKET_TAGS.contains(&tag.as_str()) {
            assert!(is_other_tag(&tag), "{id}: is `{tag}` about tickets?");
            continue;
        }
        seen += 1;
        let path = w.path(&template);
        let b = body(&id, &w);
        // The project admin and a viewer hear why, whatever they may do.
        for who in [&w.t.admin, &w.t.viewer] {
            let res = send(&app, who, &method, &path, b.clone()).await;
            assert_eq!(res.status.as_u16(), 404, "{id}: {}", res.text());
            assert_eq!(res.json["type"], "tickets_disabled", "{id}");
            assert_eq!(
                res.json["detail"], "issues are turned off in this project",
                "{id}"
            );
        }
        // Someone outside learns nothing: exactly the answer they had before.
        let off = send(&app, &w.t.outsider, &method, &path, b.clone()).await;
        assert_eq!(off.status.as_u16(), 404, "{id}: {}", off.text());
        assert_eq!(off.json["type"], "not_found", "{id}");
        switch_tickets(&app, &w.t.admin, "SEC", true).await;
        let on = send(&app, &w.t.outsider, &method, &path, b).await;
        assert_eq!(off.text(), on.text(), "{id}");
        switch_tickets(&app, &w.t.admin, "SEC", false).await;
    }
    assert!(seen > 45, "only {seen} ticket operations found");
}

/// Everything `who` can read, plus searches for the sentinel, in one string
/// per answer.
async fn read_everything(app: &TestApp, w: &World, who: &TestUser) -> Vec<(String, String)> {
    let mut paths: BTreeSet<String> = operations()
        .into_iter()
        .filter(|(m, path, tag, _)| {
            *m == Method::GET
                && !tag.starts_with("admin")
                && !path.contains("/events/stream")
                && !path.contains("/sso/")
        })
        .map(|(_, path, tag, _)| {
            let known = TICKET_TAGS.contains(&tag.as_str())
                || ["filters", "projects", "notifications"].contains(&tag.as_str());
            if known {
                w.path(&path)
            } else {
                fill_path(&path)
            }
        })
        .collect();
    let oql = [
        format!("text ~ {SENTINEL}"),
        format!("labels = {SENTINEL}"),
        "project = SEC".to_owned(),
        "key = SEC-1".to_owned(),
        "assignee = me()".to_owned(),
        String::new(),
    ];
    for q in &oql {
        let q = q.replace(' ', "%20").replace('=', "%3D");
        for path in ["issues", "facets", "validate"] {
            paths.insert(format!("/api/v1/search/{path}?oql={q}"));
        }
    }
    for field in [
        "labels", "status", "type", "sprint", "key", "parent", "project",
    ] {
        for prefix in ["", "z", "SEC"] {
            paths.insert(format!(
                "/api/v1/search/suggest?oql={field}%20%3D%20{prefix}"
            ));
        }
    }
    for q in [SENTINEL, "SEC-1", "SEC"] {
        paths.insert(format!("/api/v1/search?q={q}"));
        paths.insert(format!("/api/v1/filters?q={q}"));
    }
    paths.insert("/api/v1/issues/OPN-1/links".to_owned());
    paths.insert("/api/v1/issues/OPN-1/activity".to_owned());
    paths.insert("/api/v1/issues/OPN-1".to_owned());
    let mut out = Vec::new();
    for path in paths {
        let res = app.get(&path).token(who).send().await;
        out.push((path, res.text()));
    }
    for q in oql {
        let res = app
            .post("/api/v1/search/issues")
            .token(who)
            .json(json!({ "oql": q }))
            .send()
            .await;
        // The answer to a query may repeat the query itself, not more.
        out.push((format!("POST search {q}"), res.json["items"].to_string()));
    }
    out
}

fn leaks(answers: &[(String, String)]) -> Vec<&(String, String)> {
    answers
        .iter()
        .filter(|(path, text)| {
            // Searches echo what was asked for: only stored text has a space
            // and another word after the sentinel, or the key as a value.
            text.contains(&format!("{SENTINEL} "))
                || text.contains(&format!("[\"{SENTINEL}\"]"))
                || text.contains(&format!("\"label\":\"{SENTINEL}\""))
                || text.contains("\"key\":\"SEC-1\"")
                || text.contains("\"label\":\"SEC-1\"")
                || path.contains("OPN-1") && text.contains("SEC-1")
        })
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ticket_content_is_hidden_everywhere_and_comes_back(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let before = read_everything(&app, &w, &w.t.member).await;
    // The sweep is worth something: it finds the content while it is there.
    let shown: Vec<&str> = leaks(&before).iter().map(|(p, _)| p.as_str()).collect();
    for part in [
        "/api/v1/projects/SEC/issues",
        "/api/v1/projects/SEC/boards",
        "/api/v1/projects/SEC/statuses",
        "/api/v1/projects/SEC/issue-types",
        "/api/v1/notifications",
        "/api/v1/filters",
        "/api/v1/search/recent",
        "/api/v1/search?q=zqxsentinel",
        "/api/v1/search/suggest?oql=labels%20%3D%20z",
        "/api/v1/search/suggest?oql=status%20%3D%20z",
        "/api/v1/search/suggest?oql=type%20%3D%20z",
        "/api/v1/search/suggest?oql=sprint%20%3D%20z",
        "/api/v1/issues/OPN-1/links",
        "/api/v1/issues/OPN-1/activity",
        "POST search project = SEC",
    ] {
        assert!(shown.contains(&part), "{part} shows nothing before");
    }

    switch_tickets(&app, &w.t.admin, "SEC", false).await;
    for who in [&w.t.member, &w.t.viewer] {
        let hidden = read_everything(&app, &w, who).await;
        let found = leaks(&hidden);
        assert!(
            found.is_empty(),
            "still shown to {}: {found:#?}",
            who.username
        );
    }
    let unread = |res: TestResponse| res.json["unread"].as_i64();
    let count = "/api/v1/notifications/unread-count";
    assert_eq!(
        unread(app.get(count).token(&w.t.member).send().await),
        Some(0)
    );
    // Marking all read does not touch what is hidden.
    app.post("/api/v1/notifications/read")
        .token(&w.t.member)
        .json(json!({ "all": true }))
        .send()
        .await;

    // An export still has it all.
    let archive = export(&app, &w.t.admin, "/api/v1/projects/SEC/export").await;
    let text: String = unpack(&archive)
        .iter()
        .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
        .collect();
    for what in ["summary", "description", "comment", "board", "goal"] {
        assert!(text.contains(&format!("{SENTINEL} {what}")), "{what}");
    }

    // Nothing was lost.
    switch_tickets(&app, &w.t.admin, "SEC", true).await;
    let after = read_everything(&app, &w, &w.t.member).await;
    assert_eq!(
        leaks(&after).iter().map(|(p, _)| p).collect::<Vec<_>>(),
        leaks(&before).iter().map(|(p, _)| p).collect::<Vec<_>>()
    );
    assert_eq!(
        unread(app.get(count).token(&w.t.member).send().await),
        Some(1)
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_project_itself_stays_visible_and_findable(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    switch_tickets(&app, &t.admin, "SEC", false).await;
    for path in [
        "/api/v1/projects/SEC",
        "/api/v1/projects/SEC/members",
        "/api/v1/projects/SEC/mentionable",
    ] {
        app.get(path)
            .token(&t.viewer)
            .send()
            .await
            .assert_status(200);
    }
    // It is the only project of these people: quick search still finds it.
    let res = app
        .get("/api/v1/search?q=sec")
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(res.json["projects"][0]["key"], "SEC");
    assert_eq!(res.json["issues"], json!([]));
    // A query naming it is not told that there is no such project.
    let res = app
        .get("/api/v1/search/validate?oql=project%20%3D%20SEC")
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    assert!(!res.text().contains("no project named"), "{}", res.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_keeps_at_least_one_area(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ARE").await;
    let get = async || {
        let p = app
            .get("/api/v1/projects/ARE")
            .token(&t.viewer)
            .send()
            .await;
        (
            p.json["tickets_enabled"].clone(),
            p.json["pages_enabled"].clone(),
        )
    };
    assert_eq!(get().await, (json!(true), json!(true)), "both by default");

    let both = json!({ "tickets_enabled": false, "pages_enabled": false });
    let res = set_areas(&app, &t.admin, "ARE", both.clone()).await;
    assert_invalid(&res, "tickets_enabled");
    assert_invalid(&res, "pages_enabled");
    assert_eq!(
        res.json["errors"]["pages_enabled"],
        json!(["a project needs issues or pages: leave one of them on"])
    );
    assert_eq!(get().await, (json!(true), json!(true)));

    switch_tickets(&app, &t.admin, "ARE", false).await;
    let res = set_areas(&app, &t.admin, "ARE", json!({ "pages_enabled": false })).await;
    assert_invalid(&res, "pages_enabled");
    assert!(res.json["errors"].get("tickets_enabled").is_none());
    assert_eq!(get().await, (json!(false), json!(true)));
    // Swapping them in one request is fine; null is not a value.
    set_areas(
        &app,
        &t.admin,
        "ARE",
        json!({ "tickets_enabled": true, "pages_enabled": false }),
    )
    .await
    .assert_status(200);
    set_areas(&app, &t.admin, "ARE", json!({ "pages_enabled": null }))
        .await
        .assert_status(422);
    // Only project admins decide.
    set_areas(&app, &t.member, "ARE", json!({ "pages_enabled": true }))
        .await
        .assert_status(403);

    let create = |key: &str, areas: Value| {
        let mut b = json!({ "key": key, "name": key });
        b.as_object_mut()
            .expect("object")
            .extend(areas.as_object().expect("object").clone());
        app.post("/api/v1/projects").token(&t.admin).json(b).send()
    };
    assert_invalid(&create("NON", both).await, "tickets_enabled");
    let res = create("WIK", json!({ "tickets_enabled": false })).await;
    res.assert_status(201);
    assert_eq!(res.json["tickets_enabled"], false);
    assert_eq!(res.json["pages_enabled"], true);

    // The switch is in the audit log like every other setting.
    let fields: Vec<Value> = sqlx::query_scalar(
        "SELECT data->'fields' FROM audit_log WHERE action = 'project.update' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .expect("audit");
    assert_eq!(fields[0], json!(["tickets_enabled"]));
}

/// Two admins who each switch off one area at the same moment.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn switching_off_both_areas_at_once_is_a_validation_error(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "RAC").await;
    let (a, b) = tokio::join!(
        set_areas(&app, &t.admin, "RAC", json!({ "tickets_enabled": false })),
        set_areas(&app, &t.admin, "RAC", json!({ "pages_enabled": false })),
    );
    let mut statuses = [a.status.as_u16(), b.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 422], "{} {}", a.text(), b.text());
}

/// A notification queued before the switch is not delivered after it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_queued_notification_is_dropped(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "QUE").await;
    issue(&app, &t.member, "QUE", "talk").await;
    run_jobs(&app).await;
    created(
        &app,
        &t.admin,
        "/api/v1/issues/QUE-1/comments",
        json!({ "body": "@que_viewer look" }),
    )
    .await;
    switch_tickets(&app, &t.admin, "QUE", false).await;
    run_jobs(&app).await;
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications")
        .fetch_one(app.db())
        .await
        .expect("count");
    assert_eq!(stored, 0);
}

/// The badge of a new notification does not count the hidden ones.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_live_badge_leaves_out_hidden_notifications(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let w = world(&app).await;
    switch_tickets(&app, &w.t.admin, "SEC", false).await;
    add_member(&app, "OPN", &w.t.member, &w.t.admin, "member").await;
    listen(&app).await;
    let topic = format!("user:{}", w.t.member.id);
    let (_, mut stream, _) = open(&app, Some(&w.t.member), &topic).await;
    assert_eq!(stream.next().await.0, "ready");
    created(
        &app,
        &w.t.admin,
        "/api/v1/issues/OPN-1/comments",
        json!({ "body": "@sec_member look" }),
    )
    .await;
    run_jobs(&app).await;
    let (kind, event) = stream.next().await;
    assert_eq!(kind, "notification.created");
    let badge = app.get("/api/v1/notifications/unread-count");
    let badge = badge.token(&w.t.member).send().await.json;
    assert_eq!(badge["unread"], 1, "{event}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_open_issue_stream_ends_and_the_project_stream_goes_on(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "SSE").await;
    let i = issue(&app, &t.member, "SSE", "live").await;
    listen(&app).await;
    let topic = format!("issue:{}", str_of(&i, "id"));
    let (status, mut on_issue, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(status, 200);
    let project = format!("project:{}", t.id());
    let (_, mut on_project, _) = open(&app, Some(&t.viewer), &project).await;
    assert_eq!(on_issue.next().await.0, "ready");
    assert_eq!(on_project.next().await.0, "ready");
    switch_tickets(&app, &t.admin, "SSE", false).await;
    assert_eq!(on_issue.next().await.0, "revoked");
    let (kind, data) = on_project.next().await;
    assert_eq!(kind, "project.updated");
    assert_eq!(data["data"]["fields"], json!(["tickets_enabled"]));
    let (status, _, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(status, 404);
}

/// Linking to an issue whose project has no tickets reads like linking to an
/// issue that does not exist.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hidden_issues_cannot_be_linked(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HID").await;
    issue(&app, &t.member, "HID", "hidden").await;
    create_project(&app, &t.member, "OPN").await;
    issue(&app, &t.member, "OPN", "open").await;
    switch_tickets(&app, &t.admin, "HID", false).await;
    let link = |to: &str| {
        app.post("/api/v1/issues/OPN-1/links")
            .token(&t.member)
            .json(json!({ "kind": "blocks", "issue": to }))
            .send()
    };
    let (hidden, missing) = (link("HID-1").await, link("HID-99").await);
    assert_invalid(&hidden, "issue");
    assert_eq!(hidden.text(), missing.text());
}

/// A filter shared with the project is the owner's alone meanwhile.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_filter_shared_with_the_project_becomes_private(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let path = format!("/api/v1/filters/{}", str_of(&w.filter, "id"));
    switch_tickets(&app, &w.t.admin, "SEC", false).await;
    let mine = app.get(&path).token(&w.t.admin).send().await;
    mine.assert_status(200);
    assert_eq!(mine.json["visibility"], "private");
    app.get(&path)
        .token(&w.t.member)
        .send()
        .await
        .assert_status(404);
    let res = app
        .post("/api/v1/filters")
        .token(&w.t.member)
        .json(json!({ "name": "x", "oql": "", "visibility": "project", "project": "SEC" }))
        .send()
        .await;
    assert_invalid(&res, "project");
    let rename = app
        .patch(&path)
        .token(&w.t.admin)
        .json(json!({ "name": "renamed" }))
        .send()
        .await;
    assert_invalid(&rename, "project");
    switch_tickets(&app, &w.t.admin, "SEC", true).await;
    app.get(&path)
        .token(&w.t.member)
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mcp_tools_do_not_reach_hidden_tickets(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let key = app.mcp_key(&w.t.member, &mcp_support::ALL_GRANTS).await;
    let get = json!({ "issue": "SEC-1" });
    let search = json!({ "oql": "project = SEC" });
    mcp_support::call(&app, &key, "get_issue", get.clone())
        .await
        .ok();
    switch_tickets(&app, &w.t.admin, "SEC", false).await;
    let reply = mcp_support::call(&app, &key, "get_issue", get).await;
    assert!(reply.err().contains("turned off"), "{}", reply.text);
    let reply = mcp_support::call(&app, &key, "search_issues", search).await;
    assert!(!reply.text.contains(SENTINEL), "{}", reply.text);
}

/// A second person joining a project without tickets sees no trace of them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn new_members_and_administrators_get_the_same_answer(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    switch_tickets(&app, &w.t.admin, "SEC", false).await;
    let late = app.user("late").await;
    add_member(&app, "SEC", &w.t.admin, &late, "member").await;
    let root = app.admin("root").await;
    for who in [&late, &root] {
        let res = app.get("/api/v1/issues/SEC-1").token(who).send().await;
        res.assert_status(404);
        assert_eq!(res.json["type"], "tickets_disabled");
        assert_eq!(leaks(&read_everything(&app, &w, who).await).len(), 0);
    }
}
