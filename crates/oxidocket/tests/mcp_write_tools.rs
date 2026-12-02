//! The MCP tools that change issues: create and update (names instead of ids,
//! workflow rules, comments, assignees by name or email).
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::match_same_arms)]

mod common;
mod mcp_support;
mod work_support;

use common::{TestApp, TestUser};
use mcp_support::{ALL_GRANTS, call};
use serde_json::json;
use sqlx::PgPool;
use work_support::{create_issue, issue, status_id, team};

async fn key(app: &TestApp, user: &TestUser) -> TestUser {
    app.mcp_key(user, &ALL_GRANTS).await
}

async fn count(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(app.db())
        .await
        .unwrap()
}

// ------------------------------------------------------------------ create

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn create_an_issue_with_names_instead_of_ids(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    let epic = work_support::type_id(&app, &t.admin, "OXI", "Epic").await;
    create_issue(
        &app,
        &t.member,
        "OXI",
        json!({ "summary": "The epic", "type_id": epic }),
    )
    .await;
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({
            "project": "oxi",
            "summary": "  Add a thing  ",
            "description": "## Why\nBecause.",
            "type": "story",
            "status": "in progress",
            "priority": "high",
            "assignee": "oxi_admin",
            "labels": ["a", "b"],
            "due_date": "2030-01-02",
            "estimate": 2.5,
            "parent": "oxi-1"
        }),
    )
    .await;
    let i = &r.ok()["issue"];
    assert_eq!(i["key"], "OXI-2");
    assert_eq!(i["summary"], "Add a thing");
    assert_eq!(i["type"]["name"], "Story");
    assert_eq!(i["status"]["name"], "In Progress");
    assert_eq!(i["priority"], "high");
    assert_eq!(i["assignee"]["id"], json!(t.admin.id));
    assert_eq!(
        i["reporter"]["id"],
        json!(t.member.id),
        "the key's owner is the reporter"
    );
    assert_eq!(i["labels"], json!(["a", "b"]));
    assert_eq!(i["due_date"], "2030-01-02");
    assert_eq!(i["parent"]["key"], "OXI-1");
    // The same call over REST shows the same issue.
    let rest = app
        .get("/api/v1/issues/OXI-2")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(rest.json["id"], i["id"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn create_reports_problems_in_the_agents_words(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI", "summary": "x", "type": "Epicc" }),
    )
    .await;
    let msg = r.err();
    assert!(msg.contains("unknown issue type \"Epicc\""), "{msg}");
    assert!(msg.contains("Bug"), "the valid ones are listed: {msg}");
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI", "summary": "x", "status": "Limbo" }),
    )
    .await;
    assert!(r.err().contains("unknown status"), "{}", r.text);
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI", "summary": "   " }),
    )
    .await;
    assert!(r.err().contains("summary"), "{}", r.text);
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI", "summary": "x", "priority": "urgent" }),
    )
    .await;
    assert!(r.err().contains("priority"), "{}", r.text);
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI", "summary": "x", "assignee": "nobody-here" }),
    )
    .await;
    assert!(
        r.err().contains("assignee"),
        "the field is named as the tool names it: {}",
        r.text
    );
    let r = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI/../x", "summary": "x" }),
    )
    .await;
    assert!(r.err().contains("not a project key"), "{}", r.text);
    let r = call(&app, &k, "create_issue", json!({ "summary": "x" })).await;
    assert!(r.err().contains("project"), "{}", r.text);
    // Nothing was created by any of them.
    assert_eq!(count(&app, "SELECT count(*) FROM issues").await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn assignees_by_name_fragment_and_email(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let root = app.admin("root").await;
    let vera = app.user("vera_v").await;
    work_support::add_member(&app, "OXI", &t.admin, &vera, "member").await;
    sqlx::query("UPDATE users SET display_name = 'Vera Viewer' WHERE id = $1")
        .bind(vera.id)
        .execute(app.db())
        .await
        .unwrap();
    app.set_email(vera.id, Some("vera@corp.example")).await;

    // As an administrator (a sysadmin acts as a project admin everywhere).
    let admin_key = key(&app, &root).await;
    let r = call(
        &app,
        &admin_key,
        "create_issue",
        json!({ "project": "OXI", "summary": "by email fragment", "assignee": "vera@corp" }),
    )
    .await;
    assert_eq!(r.ok()["issue"]["assignee"]["id"], json!(vera.id));
    let r = call(
        &app,
        &admin_key,
        "create_issue",
        json!({ "project": "OXI", "summary": "by name", "assignee": "Vera" }),
    )
    .await;
    assert_eq!(r.ok()["issue"]["assignee"]["id"], json!(vera.id));
    // A key owner who is not an administrator may use the name, and the full
    // address, but not a fragment of an address.
    let member_key = key(&app, &t.member).await;
    let r = call(
        &app,
        &member_key,
        "create_issue",
        json!({ "project": "OXI", "summary": "by name", "assignee": "vera v" }),
    )
    .await;
    assert_eq!(r.ok()["issue"]["assignee"]["id"], json!(vera.id));
    let r = call(
        &app,
        &member_key,
        "create_issue",
        json!({ "project": "OXI", "summary": "exact email", "assignee": "Vera@Corp.Example" }),
    )
    .await;
    assert_eq!(r.ok()["issue"]["assignee"]["id"], json!(vera.id));
    let r = call(
        &app,
        &member_key,
        "create_issue",
        json!({ "project": "OXI", "summary": "fragment", "assignee": "vera@corp" }),
    )
    .await;
    assert!(r.err().contains("no active user"), "{}", r.text);
    // A key without users.find names people by id or username only.
    let narrow = app
        .mcp_key(&t.member, &["issues.create", "issues.update"])
        .await;
    let r = call(
        &app,
        &narrow,
        "create_issue",
        json!({ "project": "OXI", "summary": "n", "assignee": "vera_v" }),
    )
    .await;
    assert_eq!(r.ok()["issue"]["assignee"]["id"], json!(vera.id));
    for reference in ["Vera", "Vera Viewer", "vera@corp.example", "vera_vv"] {
        let r = call(
            &app,
            &narrow,
            "create_issue",
            json!({ "project": "OXI", "summary": "n", "assignee": reference }),
        )
        .await;
        assert!(r.err().contains("assignee"), "{reference}: {}", r.text);
    }
    // Ambiguity lists candidates (never addresses).
    let r = call(
        &app,
        &member_key,
        "create_issue",
        json!({ "project": "OXI", "summary": "n", "assignee": "oxi_" }),
    )
    .await;
    let msg = r.err();
    assert!(
        msg.contains("matches several users") && msg.contains("oxi_admin") && !msg.contains('@'),
        "{msg}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn create_in_a_project_one_cannot_write_to(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    // A viewer: forbidden. An outsider: the project is "not found", like REST.
    let r = call(
        &app,
        &key(&app, &t.viewer).await,
        "create_issue",
        json!({ "project": "OXI", "summary": "x" }),
    )
    .await;
    assert!(r.err().contains("Member"), "{}", r.text);
    let r = call(
        &app,
        &key(&app, &t.outsider).await,
        "create_issue",
        json!({ "project": "OXI", "summary": "x" }),
    )
    .await;
    assert_eq!(r.err(), "project not found");
    let r = call(
        &app,
        &key(&app, &t.outsider).await,
        "create_issue",
        json!({ "project": "NOPE", "summary": "x" }),
    )
    .await;
    assert_eq!(
        r.err(),
        "project not found",
        "no way to tell a private project from a missing one"
    );
    assert_eq!(count(&app, "SELECT count(*) FROM issues").await, 0);
}

// ------------------------------------------------------------------ update

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn update_fields_status_assignee_and_comment(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    issue(&app, &t.member, "OXI", "Old title").await;
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({
            "issue": "OXI-1", "summary": "New title", "description": "Details", "status": "In Progress",
            "priority": "highest", "assignee": "oxi_admin", "labels": ["x"], "add_labels": ["y"],
            "due_date": "2031-05-06", "estimate": 4, "comment": "Started **now**."
        }),
    )
    .await;
    let i = &r.ok()["issue"];
    assert_eq!(i["summary"], "New title");
    assert_eq!(i["status"]["name"], "In Progress");
    assert_eq!(i["assignee"]["id"], json!(t.admin.id));
    assert_eq!(i["labels"], json!(["x", "y"]));
    assert_eq!(r.data["comment"]["body"], "Started **now**.");
    assert_eq!(r.data["comment"]["author"]["id"], json!(t.member.id));
    // Clearing with null.
    let r = call(&app, &k, "update_issue", json!({ "issue": "OXI-1", "assignee": null, "due_date": null, "description": null, "estimate": null })).await;
    let i = &r.ok()["issue"];
    assert!(i["assignee"].is_null() && i["due_date"].is_null() && i["estimate"].is_null());
    // A comment alone is an update too.
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "comment": "Just a note" }),
    )
    .await;
    assert!(r.ok()["issue"].is_null());
    assert_eq!(r.data["comment"]["body"], "Just a note");
    // By id, with a status that needs the project looked up.
    let id = app
        .get("/api/v1/issues/OXI-1")
        .token(&t.member)
        .send()
        .await
        .json["id"]
        .clone();
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": id, "status": "done" }),
    )
    .await;
    assert_eq!(r.ok()["issue"]["status"]["name"], "Done");
    // The history shows who did it.
    let activity = app
        .get("/api/v1/issues/OXI-1/activity")
        .token(&t.member)
        .send()
        .await;
    assert!(activity.text().contains("New title"), "{}", activity.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn update_obeys_the_workflow_and_stale_checks(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    let todo = status_id(&app, &t.admin, "OXI", "To Do").await;
    let doing = status_id(&app, &t.admin, "OXI", "In Progress").await;
    app.put("/api/v1/projects/OXI/workflow/transitions")
        .token(&t.admin)
        .json(json!({ "restricted": true, "transitions": [{ "from_status_id": todo, "to_status_id": doing }] }))
        .send()
        .await
        .assert_status(200);
    let created = issue(&app, &t.member, "OXI", "Flow").await;
    // To Do -> Done is not allowed by this workflow: the reason reaches the agent.
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "status": "Done" }),
    )
    .await;
    let msg = r.err().to_owned();
    assert!(
        msg.contains("does not allow moving from To Do to Done"),
        "{msg}"
    );
    call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "status": "In Progress" }),
    )
    .await
    .ok();
    // A stale edit is refused, with the issue as it is now.
    let r = call(&app, &k, "update_issue", json!({ "issue": "OXI-1", "summary": "Mine", "expected_updated_at": created["updated_at"] })).await;
    assert!(r.err().contains("changed since"), "{}", r.text);
    assert_eq!(r.data["current"]["summary"], "Flow");
    // Nothing to do is an error, not a silent success.
    let r = call(&app, &k, "update_issue", json!({ "issue": "OXI-1" })).await;
    assert!(r.err().contains("nothing to do"), "{}", r.text);
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "expected_updated_at": created["updated_at"] }),
    )
    .await;
    assert!(r.err().contains("nothing to do"), "{}", r.text);
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "status": "Limbo" }),
    )
    .await;
    assert!(
        r.err().contains("unknown status") && r.text.contains("To Do"),
        "{}",
        r.text
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_comment_after_saved_changes_says_so(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    issue(&app, &t.member, "OXI", "Partial").await;
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "summary": "Saved", "comment": "x".repeat(50_001) }),
    )
    .await;
    let msg = r.err().to_owned();
    assert!(
        msg.contains("changes were saved, but adding the comment failed"),
        "{msg}"
    );
    assert_eq!(r.data["issue"]["summary"], "Saved");
    let now = app
        .get("/api/v1/issues/OXI-1")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(now.json["summary"], "Saved");
}
