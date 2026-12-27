// SPDX-License-Identifier: MPL-2.0

//! Issues: keys, CRUD, validation, history, filters, ranking, bulk updates, hierarchy.

mod common;
mod work_support;

use axum::http::Method;
use common::{TestApp, TestResponse, TestUser};
use futures_util::future::join_all;
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{assert_invalid, create_issue, issue, keys, status_id, team, type_id};

async fn list_keys(app: &TestApp, user: &TestUser, project: &str) -> Vec<String> {
    keys(
        &app.get(&format!("/api/v1/projects/{project}/issues"))
            .token(user)
            .send()
            .await
            .json,
    )
}

async fn post_json(app: &TestApp, user: &TestUser, path: String, body: Value) -> TestResponse {
    app.post(&path).token(user).json(body).send().await
}

async fn patch_json(app: &TestApp, user: &TestUser, path: String, body: Value) -> TestResponse {
    app.patch(&path).token(user).json(body).send().await
}

fn key(i: &Value) -> &str {
    i["key"].as_str().expect("issue key")
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn create_and_get_an_issue(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let story = type_id(&app, &t.admin, "OXI", "Story").await;
    let res = app
        .post("/api/v1/projects/OXI/issues")
        .token(&t.member)
        .json(json!({
            "summary": "  Make boards fast  ",
            "description": "# Why\nBecause.",
            "type_id": story,
            "priority": "high",
            "assignee_id": t.member.id,
            "labels": ["perf", "ui", "perf"],
            "due_date": "2026-12-24",
            "estimate": 3.5
        }))
        .send()
        .await;
    res.assert_status(201);
    let i = &res.json;
    assert_eq!(i["key"], "OXI-1");
    assert_eq!(i["number"], 1);
    assert_eq!(i["summary"], "Make boards fast");
    assert_eq!(i["type"]["name"], "Story");
    assert_eq!(i["status"]["name"], "To Do");
    assert_eq!(i["status"]["category"], "todo");
    assert_eq!(i["priority"], "high");
    assert_eq!(i["assignee"]["username"], "oxi_member");
    assert_eq!(i["reporter"]["username"], "oxi_member");
    assert_eq!(i["labels"], json!(["perf", "ui"]));
    assert_eq!(i["due_date"], "2026-12-24");
    assert_eq!(i["estimate"], 3.5);
    assert!(i["parent"].is_null());
    assert!(i["resolved_at"].is_null());
    assert!(i["rank"].is_string());

    // Defaults: the first standard type (Story), To Do, medium.
    let d = issue(&app, &t.admin, "OXI", "Second").await;
    assert_eq!(d["key"], "OXI-2");
    assert_eq!(d["type"]["name"], "Story");
    assert_eq!(d["priority"], "medium");

    // Get by key (any case) and by id.
    for path in ["/api/v1/issues/OXI-1", "/api/v1/issues/oxi-1"] {
        let res = app.get(path).token(&t.viewer).send().await;
        res.assert_status(200);
        assert_eq!(res.json["summary"], "Make boards fast");
    }
    app.get(&format!("/api/v1/issues/{}", i["id"].as_str().unwrap()))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);

    // Reporter and assignee watch automatically.
    let w = app
        .get("/api/v1/issues/OXI-1/watchers")
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(w.json.as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn issue_permissions_do_not_leak(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let i = issue(&app, &t.member, "SEC", "secret").await;
    let id = i["id"].as_str().unwrap();

    // Outsiders: an existing issue looks exactly like a missing one.
    let existing = app
        .get("/api/v1/issues/SEC-1")
        .token(&t.outsider)
        .send()
        .await;
    let missing = app
        .get("/api/v1/issues/SEC-999")
        .token(&t.outsider)
        .send()
        .await;
    let bogus = app
        .get("/api/v1/issues/not-a-key")
        .token(&t.outsider)
        .send()
        .await;
    existing.assert_status(404);
    assert_eq!(existing.json, missing.json);
    assert_eq!(existing.json, bogus.json);
    app.get(&format!("/api/v1/issues/{id}"))
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);
    app.patch("/api/v1/issues/SEC-1")
        .token(&t.outsider)
        .json(json!({ "summary": "x" }))
        .send()
        .await
        .assert_status(404);
    app.get("/api/v1/projects/SEC/issues")
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);
    app.get("/api/v1/issues/SEC-1")
        .send()
        .await
        .assert_status(401);

    // Viewers read but cannot write.
    app.get("/api/v1/projects/SEC/issues")
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);
    app.post("/api/v1/projects/SEC/issues")
        .token(&t.viewer)
        .json(json!({ "summary": "x" }))
        .send()
        .await
        .assert_status(403);
    app.patch("/api/v1/issues/SEC-1")
        .token(&t.viewer)
        .json(json!({ "summary": "x" }))
        .send()
        .await
        .assert_status(403);
    app.delete("/api/v1/issues/SEC-1")
        .token(&t.viewer)
        .send()
        .await
        .assert_status(403);

    // System admins see everything.
    let root = app.admin("root").await;
    app.get("/api/v1/issues/SEC-1")
        .token(&root)
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_creates_allocate_unique_sequential_keys(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RACE").await;
    let n = 25;
    let responses = join_all((0..n).map(|i| {
        app.post("/api/v1/projects/RACE/issues")
            .token(&t.member)
            .json(json!({ "summary": format!("issue {i}") }))
            .send()
    }))
    .await;
    let mut numbers: Vec<i64> = responses
        .iter()
        .map(|r| {
            r.assert_status(201);
            r.json["number"].as_i64().unwrap()
        })
        .collect();
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=n).collect::<Vec<i64>>());

    // Ranks are unique too, and the list is in creation order.
    let list = app
        .get("/api/v1/projects/RACE/issues?limit=200")
        .token(&t.member)
        .send()
        .await;
    let ranks: std::collections::HashSet<_> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["rank"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ranks.len(), usize::try_from(n).unwrap());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn issue_validation(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "VAL").await;
    let other = team(&app, "OTH").await;
    let foreign_status = status_id(&app, &other.admin, "OTH", "Done").await;
    let foreign_type = type_id(&app, &other.admin, "OTH", "Bug").await;
    let post = |body: Value| {
        app.post("/api/v1/projects/VAL/issues")
            .token(&t.member)
            .json(body)
            .send()
    };

    assert_invalid(&post(json!({ "summary": " " })).await, "summary");
    assert_invalid(
        &post(json!({ "summary": "x".repeat(256) })).await,
        "summary",
    );
    assert_invalid(&post(json!({})).await, "summary");
    assert_invalid(
        &post(json!({ "summary": "x", "priority": "urgent" })).await,
        "priority",
    );
    assert_invalid(
        &post(json!({ "summary": "x", "labels": ["two words"] })).await,
        "labels",
    );
    assert_invalid(
        &post(json!({ "summary": "x", "estimate": -1 })).await,
        "estimate",
    );
    assert_invalid(
        &post(json!({ "summary": "x", "due_date": "tomorrow" })).await,
        "due_date",
    );
    // References must belong to this project.
    assert_invalid(
        &post(json!({ "summary": "x", "status_id": foreign_status })).await,
        "status_id",
    );
    assert_invalid(
        &post(json!({ "summary": "x", "type_id": foreign_type })).await,
        "type_id",
    );
    // Assignees must be members (not viewers or outsiders).
    assert_invalid(
        &post(json!({ "summary": "x", "assignee_id": t.outsider.id })).await,
        "assignee_id",
    );
    assert_invalid(
        &post(json!({ "summary": "x", "assignee_id": t.viewer.id })).await,
        "assignee_id",
    );
    // Parents must exist in this project.
    let foreign = issue(&app, &other.admin, "OTH", "elsewhere").await;
    assert_invalid(
        &post(json!({ "summary": "x", "parent": key(&foreign) })).await,
        "parent",
    );
    assert_invalid(
        &post(json!({ "summary": "x", "parent": "VAL-99" })).await,
        "parent",
    );

    // Failed creates do not burn issue numbers.
    let ok = issue(&app, &t.member, "VAL", "fine").await;
    assert_eq!(ok["key"], "VAL-1");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn patch_records_history_and_activity(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HIS").await;
    let i = issue(&app, &t.admin, "HIS", "Original").await;
    let path = format!("/api/v1/issues/{}", key(&i));
    let doing = status_id(&app, &t.admin, "HIS", "In Progress").await;
    let done = status_id(&app, &t.admin, "HIS", "Done").await;

    let res = app
        .patch(&path)
        .token(&t.member)
        .json(json!({ "summary": "Renamed", "status_id": doing, "assignee_id": t.member.id, "labels": ["a"], "estimate": 2 }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["summary"], "Renamed");
    assert_eq!(res.json["status"]["name"], "In Progress");
    assert_eq!(res.json["assignee"]["id"], t.member.id.to_string());

    // A comment sits between changes in the activity feed.
    app.post(&format!("{path}/comments"))
        .token(&t.member)
        .json(json!({ "body": "on it" }))
        .send()
        .await
        .assert_status(201);

    let res = app.patch(&path).token(&t.member).json(json!({ "status_id": done, "assignee_id": null, "add_labels": ["b"], "remove_labels": ["a"], "estimate": null, "due_date": "2027-01-01" })).send().await;
    res.assert_status(200);
    assert!(res.json["resolved_at"].is_string());
    assert!(res.json["assignee"].is_null());
    assert_eq!(res.json["labels"], json!(["b"]));
    assert!(res.json["estimate"].is_null());

    // A no-op PATCH records nothing and keeps updated_at.
    let before = res.json["updated_at"].clone();
    let res = app
        .patch(&path)
        .token(&t.member)
        .json(json!({ "summary": "Renamed" }))
        .send()
        .await;
    assert_eq!(res.json["updated_at"], before);

    let activity = app
        .get(&format!("{path}/activity"))
        .token(&t.viewer)
        .send()
        .await;
    activity.assert_status(200);
    let items = activity.json["items"].as_array().unwrap();
    let fields: Vec<&str> = items
        .iter()
        .map(|a| {
            a["field"].as_str().unwrap_or(if a["kind"] == "created" {
                "<created>"
            } else {
                "<comment>"
            })
        })
        .collect();
    assert_eq!(
        fields,
        [
            "<created>",
            "summary",
            "status",
            "priority",
            "assignee",
            "labels",
            "estimate",
            "<comment>",
            "status",
            "assignee",
            "labels",
            "due_date",
            "estimate"
        ]
        .into_iter()
        .filter(|f| *f != "priority")
        .collect::<Vec<_>>()
    );
    assert_eq!(items[0]["kind"], "created");
    assert_eq!(items[0]["actor"]["username"], "his_admin");
    let summary = &items[1];
    assert_eq!(summary["kind"], "change");
    assert_eq!(summary["old"], "Original");
    assert_eq!(summary["new"], "Renamed");
    assert_eq!(summary["actor"]["username"], "his_member");
    let status = &items[2];
    assert_eq!(status["old"]["name"], "To Do");
    assert_eq!(status["new"]["name"], "In Progress");
    let comment = &items[6];
    assert_eq!(comment["kind"], "comment");
    assert_eq!(comment["body"], "on it");

    // Paging through activity.
    let page = app
        .get(&format!("{path}/activity?limit=4"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(page.json["items"].as_array().unwrap().len(), 4);
    let cursor = page.json["next_cursor"].as_str().unwrap();
    let rest = app
        .get(&format!("{path}/activity?limit=50&cursor={cursor}"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(
        rest.json["items"].as_array().unwrap().len(),
        items.len() - 4
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn list_filters(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "FIL").await;
    let bug = type_id(&app, &t.admin, "FIL", "Bug").await;
    let done = status_id(&app, &t.admin, "FIL", "Done").await;
    create_issue(&app, &t.member, "FIL", json!({ "summary": "Login crashes", "type_id": bug, "assignee_id": t.member.id, "labels": ["auth"] })).await;
    create_issue(&app, &t.member, "FIL", json!({ "summary": "Dark theme", "description": "100% contrast", "labels": ["ui", "auth"], "status_id": done })).await;
    create_issue(
        &app,
        &t.admin,
        "FIL",
        json!({ "summary": "Write docs", "assignee_id": t.admin.id }),
    )
    .await;

    let get = |q: &str| {
        app.get(&format!("/api/v1/projects/FIL/issues?{q}"))
            .token(&t.member)
            .send()
    };
    assert_eq!(keys(&get("").await.json), ["FIL-1", "FIL-2", "FIL-3"]);
    assert_eq!(keys(&get("assignee=me").await.json), ["FIL-1"]);
    assert_eq!(keys(&get("assignee=unassigned").await.json), ["FIL-2"]);
    assert_eq!(
        keys(&get("assignee=me,unassigned").await.json),
        ["FIL-1", "FIL-2"]
    );
    assert_eq!(
        keys(&get(&format!("assignee={}", t.admin.id)).await.json),
        ["FIL-3"]
    );
    assert_eq!(keys(&get("assignee=fil_admin").await.json), ["FIL-3"]);
    assert_eq!(keys(&get("status=done").await.json), ["FIL-2"]);
    assert_eq!(keys(&get(&format!("status={done}")).await.json), ["FIL-2"]);
    assert_eq!(keys(&get("status=To%20Do").await.json), ["FIL-1", "FIL-3"]);
    assert_eq!(
        keys(&get("category=todo,in_progress").await.json),
        ["FIL-1", "FIL-3"]
    );
    assert_eq!(keys(&get("type=bug").await.json), ["FIL-1"]);
    assert_eq!(keys(&get("label=auth").await.json), ["FIL-1", "FIL-2"]);
    assert_eq!(keys(&get("label=ui,nothing").await.json), ["FIL-2"]);
    assert_eq!(keys(&get("q=crash").await.json), ["FIL-1"]);
    assert_eq!(keys(&get("q=100%25").await.json), ["FIL-2"]);
    assert_eq!(keys(&get("q=%25").await.json), ["FIL-2"]);
    assert_eq!(keys(&get("q=FIL-3").await.json), ["FIL-3"]);
    assert_eq!(
        keys(&get("q=docs&assignee=me").await.json),
        Vec::<String>::new()
    );
    assert_eq!(
        keys(&get("order=created").await.json),
        ["FIL-3", "FIL-2", "FIL-1"]
    );
    assert_invalid(&get("status=nope").await, "status");
    assert_invalid(&get("category=nope").await, "category");
    assert_invalid(&get("cursor=garbage").await, "cursor");
    assert_invalid(&get("order=sideways").await, "order");
    assert_invalid(&get("limit=lots").await, "limit");

    // Keyset pagination in every order.
    for order in ["rank", "created", "updated"] {
        let first = get(&format!("order={order}&limit=2")).await;
        let cursor = first.json["next_cursor"].as_str().unwrap().to_owned();
        let second = get(&format!("order={order}&limit=2&cursor={cursor}")).await;
        let mut all = keys(&first.json);
        all.extend(keys(&second.json));
        all.sort();
        assert_eq!(all, ["FIL-1", "FIL-2", "FIL-3"], "order={order}");
        assert!(second.json["next_cursor"].is_null());
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ranking_moves_issues_before_and_after_others(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RNK").await;
    for s in ["a", "b", "c", "d"] {
        issue(&app, &t.member, "RNK", s).await;
    }
    let order = || list_keys(&app, &t.member, "RNK");
    let rank =
        |k: &str, body: Value| post_json(&app, &t.member, format!("/api/v1/issues/{k}/rank"), body);

    rank("RNK-4", json!({ "before": "RNK-1" }))
        .await
        .assert_status(200);
    assert_eq!(order().await, ["RNK-4", "RNK-1", "RNK-2", "RNK-3"]);
    rank("RNK-4", json!({ "after": "RNK-3" }))
        .await
        .assert_status(200);
    assert_eq!(order().await, ["RNK-1", "RNK-2", "RNK-3", "RNK-4"]);
    rank("RNK-1", json!({ "after": "RNK-2" }))
        .await
        .assert_status(200);
    assert_eq!(order().await, ["RNK-2", "RNK-1", "RNK-3", "RNK-4"]);

    // Repeatedly inserting into the same gap keeps working (exact decimals).
    for _ in 0..30 {
        rank("RNK-4", json!({ "after": "RNK-2" }))
            .await
            .assert_status(200);
        rank("RNK-3", json!({ "after": "RNK-2" }))
            .await
            .assert_status(200);
    }
    assert_eq!(order().await, ["RNK-2", "RNK-3", "RNK-4", "RNK-1"]);

    assert_invalid(&rank("RNK-1", json!({})).await, "before");
    assert_invalid(
        &rank("RNK-1", json!({ "before": "RNK-2", "after": "RNK-3" })).await,
        "before",
    );
    assert_invalid(&rank("RNK-1", json!({ "before": "RNK-1" })).await, "before");
    assert_invalid(&rank("RNK-1", json!({ "after": "RNK-99" })).await, "after");
    let other = team(&app, "OTH").await;
    issue(&app, &other.admin, "OTH", "x").await;
    assert_invalid(&rank("RNK-1", json!({ "after": "OTH-1" })).await, "after");
    app.post("/api/v1/issues/RNK-1/rank")
        .token(&t.viewer)
        .json(json!({ "before": "RNK-2" }))
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn bulk_update_is_atomic(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BLK").await;
    for s in ["a", "b", "c"] {
        issue(&app, &t.member, "BLK", s).await;
    }
    let doing = status_id(&app, &t.admin, "BLK", "In Progress").await;
    let path = "/api/v1/projects/BLK/issues/bulk-update";

    let res = app
        .post(path)
        .token(&t.member)
        .json(json!({ "issues": ["BLK-1", "BLK-2"], "changes": { "status_id": doing, "assignee_id": t.member.id, "add_labels": ["sprint"], "priority": "high" } }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json.as_array().unwrap().len(), 2);
    let list = app
        .get("/api/v1/projects/BLK/issues?label=sprint")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(keys(&list.json), ["BLK-1", "BLK-2"]);

    // One bad issue rejects the whole batch.
    let res = app
        .post(path)
        .token(&t.member)
        .json(json!({ "issues": ["BLK-3", "BLK-99"], "changes": { "priority": "low" } }))
        .send()
        .await;
    assert_invalid(&res, "issues");
    let three = app
        .get("/api/v1/issues/BLK-3")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(three.json["priority"], "medium");

    // Validation failures name the issue.
    let res = app
        .post(path)
        .token(&t.member)
        .json(json!({ "issues": ["BLK-3"], "changes": { "assignee_id": t.outsider.id } }))
        .send()
        .await;
    assert_invalid(&res, "assignee_id");
    assert!(res.text().contains("BLK-3"));

    assert_invalid(
        &app.post(path)
            .token(&t.member)
            .json(json!({ "issues": [], "changes": {} }))
            .send()
            .await,
        "issues",
    );
    app.post(path)
        .token(&t.viewer)
        .json(json!({ "issues": ["BLK-1"], "changes": { "priority": "low" } }))
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_issues(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "DEL").await;
    let mine = issue(&app, &t.member, "DEL", "mine").await;
    let theirs = issue(&app, &t.admin, "DEL", "theirs").await;
    let child = create_issue(&app, &t.member, "DEL", json!({ "summary": "sub", "type_id": type_id(&app, &t.admin, "DEL", "Sub-task").await, "parent": key(&mine) })).await;

    // Members delete what they reported; admins delete anything.
    app.delete(&format!("/api/v1/issues/{}", key(&theirs)))
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("/api/v1/issues/{}", key(&mine)))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    app.get(&format!("/api/v1/issues/{}", key(&mine)))
        .token(&t.member)
        .send()
        .await
        .assert_status(404);
    app.delete(&format!("/api/v1/issues/{}", key(&theirs)))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);

    // Children survive, detached.
    let c = app
        .get(&format!("/api/v1/issues/{}", key(&child)))
        .token(&t.member)
        .send()
        .await;
    assert!(c.json["parent"].is_null());

    // Numbers are never reused.
    assert_eq!(issue(&app, &t.member, "DEL", "next").await["key"], "DEL-4");
    let audit: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'issue.delete'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(audit, 2);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hierarchy_rules(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HIE").await;
    let epic_t = type_id(&app, &t.admin, "HIE", "Epic").await;
    let sub_t = type_id(&app, &t.admin, "HIE", "Sub-task").await;
    let epic = create_issue(
        &app,
        &t.member,
        "HIE",
        json!({ "summary": "Epic", "type_id": epic_t }),
    )
    .await;
    let story = create_issue(
        &app,
        &t.member,
        "HIE",
        json!({ "summary": "Story", "parent": key(&epic) }),
    )
    .await;
    assert_eq!(story["parent"]["key"], key(&epic));
    assert_eq!(story["parent"]["summary"], "Epic");
    let sub = create_issue(
        &app,
        &t.member,
        "HIE",
        json!({ "summary": "Sub", "type_id": sub_t, "parent": story["id"] }),
    )
    .await;
    assert_eq!(sub["parent"]["key"], key(&story));

    let patch =
        |k: &str, body: Value| patch_json(&app, &t.member, format!("/api/v1/issues/{k}"), body);
    // Same or lower level cannot be a parent; an issue cannot parent itself or an ancestor.
    assert_invalid(
        &patch(key(&epic), json!({ "parent": key(&story) })).await,
        "parent",
    );
    assert_invalid(
        &patch(key(&story), json!({ "parent": key(&sub) })).await,
        "parent",
    );
    assert_invalid(
        &patch(key(&story), json!({ "parent": key(&story) })).await,
        "parent",
    );
    // Turning the story into a sub-task would put its sub-task child at the same level.
    assert_invalid(
        &patch(key(&story), json!({ "type_id": sub_t })).await,
        "type_id",
    );
    // Changing a type level that breaks existing pairs is refused.
    let res = app
        .patch(&format!("/api/v1/projects/HIE/issue-types/{sub_t}"))
        .token(&t.admin)
        .json(json!({ "level": 0 }))
        .send()
        .await;
    assert_invalid(&res, "level");

    // Detach and re-attach.
    let res = patch(key(&sub), json!({ "parent": null })).await;
    res.assert_status(200);
    assert!(res.json["parent"].is_null());
    let res = patch(key(&sub), json!({ "parent": key(&story) })).await;
    assert_eq!(res.json["parent"]["key"], key(&story));

    // Children filter.
    let list = app
        .get(&format!(
            "/api/v1/projects/HIE/issues?parent={}",
            key(&epic)
        ))
        .token(&t.member)
        .send()
        .await;
    assert_eq!(keys(&list.json), [key(&story)]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_hierarchy_rank_and_bulk_changes_do_not_deadlock(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LOCK").await;
    let epic_t = type_id(&app, &t.admin, "LOCK", "Epic").await;
    let task_t = type_id(&app, &t.admin, "LOCK", "Task").await;
    let story_t = type_id(&app, &t.admin, "LOCK", "Story").await;
    create_issue(
        &app,
        &t.member,
        "LOCK",
        json!({ "summary": "epic", "type_id": epic_t }),
    )
    .await;
    for s in ["a", "b", "c"] {
        issue(&app, &t.member, "LOCK", s).await;
    }
    let mut requests = Vec::new();
    for n in 0..8 {
        let parent = if n % 2 == 0 {
            json!("LOCK-1")
        } else {
            Value::Null
        };
        let kind = if n % 2 == 0 { &task_t } else { &story_t };
        let bulk = json!({ "issues": ["LOCK-4", "LOCK-2"], "changes": { "add_labels": [format!("l{n}")] } });
        for (patch, path, body) in [
            (true, "/api/v1/issues/LOCK-2", json!({ "parent": parent })),
            (
                false,
                "/api/v1/issues/LOCK-2/rank",
                json!({ "after": "LOCK-3" }),
            ),
            (
                false,
                "/api/v1/issues/LOCK-3/rank",
                json!({ "after": "LOCK-2" }),
            ),
            (
                true,
                "/api/v1/issues/LOCK-2",
                json!({ "type_id": kind, "summary": format!("a{n}") }),
            ),
            (false, "/api/v1/projects/LOCK/issues/bulk-update", bulk),
        ] {
            let method = if patch { Method::PATCH } else { Method::POST };
            let (app, member) = (&app, &t.member);
            requests.push(async move {
                loop {
                    let request = app.request(method.clone(), path).token(member);
                    let res = request.json(body.clone()).send().await;
                    // Bulk updates give up after 5 seconds, which can pass here.
                    if res.status != 429 {
                        return res;
                    }
                }
            });
        }
    }
    // Every request must succeed: no deadlocks (500) and no spurious 404s.
    for res in join_all(requests).await {
        res.assert_status(200);
    }
}

/// Run `request` while another transaction holds an uncommitted change to the
/// same rows (via `sql`), committing it after a short delay.
async fn with_concurrent_change(
    app: &TestApp,
    sql: &str,
    request: impl std::future::Future<Output = TestResponse>,
) -> TestResponse {
    let mut tx = app.db().begin().await.expect("begin");
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&mut *tx)
        .await
        .expect("concurrent change");
    let commit = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        tx.commit().await.expect("commit");
    };
    let (res, ()) = tokio::join!(request, commit);
    res
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn edits_racing_a_concurrent_status_change_do_not_404(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "EPQ").await;
    let i = issue(&app, &t.member, "EPQ", "race").await;
    let doing = status_id(&app, &t.admin, "EPQ", "In Progress").await;
    let id = i["id"].as_str().unwrap();
    let sql = format!("UPDATE issues SET status_id = '{doing}' WHERE id = '{id}'");
    let res = with_concurrent_change(
        &app,
        &sql,
        app.patch("/api/v1/issues/EPQ-1")
            .token(&t.member)
            .json(json!({ "priority": "lowest" }))
            .send(),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["priority"], "lowest");
    assert_eq!(res.json["status"]["name"], "In Progress");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_a_status_waits_for_moves_into_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SDR").await;
    let i = issue(&app, &t.member, "SDR", "race").await;
    let review = status_id(&app, &t.admin, "SDR", "In Review").await;
    let todo = status_id(&app, &t.admin, "SDR", "To Do").await;
    // A move into "In Review" is in flight while the admin deletes it: the
    // delete waits, then moves the issue to the replacement.
    let id = i["id"].as_str().unwrap();
    let sql = format!("UPDATE issues SET status_id = '{review}' WHERE id = '{id}'");
    let res = with_concurrent_change(
        &app,
        &sql,
        app.delete(&format!(
            "/api/v1/projects/SDR/statuses/{review}?replacement={todo}"
        ))
        .token(&t.admin)
        .send(),
    )
    .await;
    res.assert_status(204);
    let got = app
        .get("/api/v1/issues/SDR-1")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(got.json["status"]["name"], "To Do");

    // The other order: a delete is in flight while a member moves an issue
    // into the doomed status. The move fails cleanly as a field error.
    let doing = status_id(&app, &t.admin, "SDR", "In Progress").await;
    let sql = format!(
        "SELECT 1 FROM statuses WHERE id = '{doing}' FOR UPDATE; DELETE FROM statuses WHERE id = '{doing}'"
    );
    let mut tx = app.db().begin().await.unwrap();
    for stmt in sql.split("; ") {
        sqlx::query(sqlx::AssertSqlSafe(stmt.to_owned()))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let move_in = app
        .patch("/api/v1/issues/SDR-1")
        .token(&t.member)
        .json(json!({ "status_id": doing }))
        .send();
    let commit = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        tx.commit().await.unwrap();
    };
    let (res, ()) = tokio::join!(move_in, commit);
    assert_invalid(&res, "status_id");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn text_with_nul_is_a_field_error(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "NUL").await;
    let post = |body: Value| {
        app.post("/api/v1/projects/NUL/issues")
            .token(&t.member)
            .json(body)
            .send()
    };
    assert_invalid(&post(json!({ "summary": "a\0b" })).await, "summary");
    assert_invalid(
        &post(json!({ "summary": "ok", "description": "x\0" })).await,
        "description",
    );
    assert_invalid(
        &post(json!({ "summary": "ok", "labels": ["a\0"] })).await,
        "labels",
    );
    issue(&app, &t.member, "NUL", "fine").await;
    let res = app
        .post("/api/v1/issues/NUL-1/comments")
        .token(&t.member)
        .json(json!({ "body": "\0" }))
        .send()
        .await;
    assert_invalid(&res, "body");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn request_shapes_are_strict(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "STR").await;
    issue(&app, &t.member, "STR", "x").await;
    // Unknown fields are rejected rather than silently ignored.
    let res = app
        .patch("/api/v1/issues/STR-1")
        .token(&t.member)
        .json(json!({ "summery": "typo" }))
        .send()
        .await;
    res.assert_status(422);
    assert!(res.text().contains("summery"), "{}", res.text());
    // Null is only allowed for clearable fields.
    for field in ["summary", "status_id", "priority", "labels"] {
        let res = app
            .patch("/api/v1/issues/STR-1")
            .token(&t.member)
            .json(json!({ field: null }))
            .send()
            .await;
        assert_invalid(&res, field);
    }
    app.patch("/api/v1/issues/STR-1")
        .token(&t.member)
        .json(json!({ "assignee_id": null, "due_date": null }))
        .send()
        .await
        .assert_status(200);
    // Nested paths are named.
    let res = app
        .post("/api/v1/projects/STR/issues/bulk-update")
        .token(&t.member)
        .json(json!({ "issues": ["STR-1"], "changes": { "priority": "urgent" } }))
        .send()
        .await;
    assert_invalid(&res, "changes.priority");
    // Non-422 rejections keep their status (rendered as problem+json).
    let res = app
        .patch("/api/v1/issues/STR-1")
        .token(&t.member)
        .body("text/plain", "summary=x")
        .send()
        .await;
    res.assert_status(415);
    assert_eq!(res.header("content-type"), Some("application/problem+json"));
    let res = app
        .patch("/api/v1/issues/STR-1")
        .token(&t.member)
        .body("application/json", "{\"summary\": ")
        .send()
        .await;
    res.assert_status(400);
    assert!(!res.text().contains("line 1"), "{}", res.text());
    // Unknown assignees are an error, like unknown statuses.
    let res = app
        .get("/api/v1/projects/STR/issues?assignee=nobody")
        .token(&t.member)
        .send()
        .await;
    assert_invalid(&res, "assignee");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn lists_leave_out_descriptions_unless_asked(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SLM").await;
    create_issue(
        &app,
        &t.member,
        "SLM",
        json!({ "summary": "x", "description": "long text" }),
    )
    .await;
    let slim = app
        .get("/api/v1/projects/SLM/issues")
        .token(&t.member)
        .send()
        .await;
    assert!(slim.json["items"][0].get("description").is_none());
    let full = app
        .get("/api/v1/projects/SLM/issues?include=description")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(full.json["items"][0]["description"], "long text");
    let one = app
        .get("/api/v1/issues/SLM-1")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(one.json["description"], "long text");
    let res = app
        .get("/api/v1/projects/SLM/issues?include=description,comments")
        .token(&t.member)
        .send()
        .await;
    assert_invalid(&res, "include");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn bulk_updates_and_status_deletion_do_not_deadlock(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BSD").await;
    let gone = app
        .post("/api/v1/projects/BSD/statuses")
        .token(&t.admin)
        .json(json!({ "name": "Gone", "category": "todo", "color": "#123456" }))
        .send()
        .await
        .json["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let todo = status_id(&app, &t.admin, "BSD", "To Do").await;
    for n in 0..20 {
        create_issue(
            &app,
            &t.admin,
            "BSD",
            json!({ "summary": format!("i{n}"), "status_id": gone }),
        )
        .await;
    }
    // Force the interleaving that used to deadlock: hold BSD-10 so the bulk
    // update (descending order) stops there holding BSD-20..11, start the
    // deletion (ascending scan, takes BSD-1..9), then release BSD-10.
    let mut hold = app.db().begin().await.expect("begin");
    sqlx::query("SELECT 1 FROM issues WHERE number = 10 FOR UPDATE")
        .execute(&mut *hold)
        .await
        .expect("hold");
    let order: Vec<String> = (1..=20).rev().map(|n| format!("BSD-{n}")).collect();
    let bulk = app
        .post("/api/v1/projects/BSD/issues/bulk-update")
        .token(&t.admin)
        .json(json!({ "issues": order, "changes": { "priority": "high" } }))
        .send();
    let delete = async {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        app.delete(&format!(
            "/api/v1/projects/BSD/statuses/{gone}?replacement={todo}"
        ))
        .token(&t.admin)
        .send()
        .await
    };
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        hold.commit().await.expect("commit");
    };
    let (bulk, delete, ()) = tokio::join!(bulk, delete, release);
    bulk.assert_status(200);
    delete.assert_status(204);
    let list = app
        .get("/api/v1/projects/BSD/issues?status=To%20Do")
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(keys(&list.json).len(), 20);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn stale_edits_are_refused_with_the_current_issue(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "PRE").await;
    let created = issue(&app, &t.member, "PRE", "first").await;
    let loaded_at = created["updated_at"].as_str().unwrap().to_owned();

    // Someone else edits the description first.
    patch_json(
        &app,
        &t.admin,
        "/api/v1/issues/PRE-1".into(),
        json!({ "description": "theirs" }),
    )
    .await
    .assert_status(200);

    // My save, based on what I loaded, is refused; the reply carries their version.
    let stale = patch_json(
        &app,
        &t.member,
        "/api/v1/issues/PRE-1".into(),
        json!({ "description": "mine", "expected_updated_at": loaded_at }),
    )
    .await;
    stale.assert_status(409);
    assert_eq!(stale.json["type"], "conflict");
    assert_eq!(stale.json["current"]["description"], "theirs");
    let current_at = stale.json["current"]["updated_at"]
        .as_str()
        .unwrap()
        .to_owned();

    // "Keep mine": save again against the version I have now seen.
    let ok = patch_json(
        &app,
        &t.member,
        "/api/v1/issues/PRE-1".into(),
        json!({ "description": "mine", "expected_updated_at": current_at }),
    )
    .await;
    ok.assert_status(200);
    assert_eq!(ok.json["description"], "mine");

    // Bulk updates have no single version to check against.
    let bulk = post_json(
        &app,
        &t.member,
        "/api/v1/projects/PRE/issues/bulk-update".into(),
        json!({ "issues": ["PRE-1"], "changes": { "priority": "high", "expected_updated_at": current_at } }),
    )
    .await;
    assert_invalid(&bulk, "changes.expected_updated_at");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_stale_edit_body_is_documented(pool: PgPool) {
    let app = TestApp::new(pool);
    let doc = app.get("/api/v1/openapi.json").send().await.json;
    let conflict = &doc["paths"]["/api/v1/issues/{issue_key}"]["patch"]["responses"]["409"];
    let schema = conflict["content"]["application/json"]["schema"]["$ref"]
        .as_str()
        .unwrap_or_default();
    assert!(schema.ends_with("/IssueConflict"), "409 schema: {conflict}");
    let current = &doc["components"]["schemas"]["IssueConflict"];
    assert!(
        current.to_string().contains("\"current\""),
        "IssueConflict has `current`: {current}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn due_dates_must_be_plausible(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "DUE").await;
    let res = post_json(
        &app,
        &t.member,
        "/api/v1/projects/DUE/issues".into(),
        json!({ "summary": "x", "due_date": "0002-12-04" }),
    )
    .await;
    assert_invalid(&res, "due_date");
    issue(&app, &t.member, "DUE", "ok").await;
    let res = patch_json(
        &app,
        &t.member,
        "/api/v1/issues/DUE-1".into(),
        json!({ "due_date": "1969-12-31" }),
    )
    .await;
    assert_invalid(&res, "due_date");
    patch_json(
        &app,
        &t.member,
        "/api/v1/issues/DUE-1".into(),
        json!({ "due_date": "2026-12-04" }),
    )
    .await
    .assert_status(200);
}

/// All entries of a list and how many came on each page, as a client reads it
/// that only looks at `next_cursor`.
async fn read_all(app: &TestApp, user: &TestUser, path: &str) -> (Vec<Value>, Vec<usize>) {
    let (mut items, mut pages, mut cursor) = (Vec::new(), Vec::new(), String::new());
    loop {
        let res = app
            .get(&format!("/api/v1{path}{cursor}"))
            .token(user)
            .send()
            .await;
        res.assert_status(200);
        // The longest entry that people can make has 800 KB.
        assert!(res.text().len() < 1_100_000, "{path}: {}", res.text().len());
        let found = res.json["items"].as_array().expect("a list of items");
        assert!(!found.is_empty(), "{path}");
        pages.push(found.len());
        items.extend(found.iter().cloned());
        match res.json["next_cursor"].as_str() {
            Some(next) => cursor = format!("&cursor={next}"),
            None => return (items, pages),
        }
    }
}

/// A list ends early when its texts get long. Whoever follows the cursor gets
/// every entry once, also one that is longer than the limit on its own.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn long_lists_end_early_and_lose_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LNG").await;
    // In KB. The limit is 512, which nobody can reach with one description.
    let sizes: [i32; 10] = [200, 200, 200, 1, 600, 1, 1, 511, 1, 1];
    for (n, size) in sizes.iter().enumerate() {
        let new = json!({ "summary": format!("Long {n}"), "labels": ["long"] });
        let issue = create_issue(&app, &t.member, "LNG", new).await;
        sqlx::query("UPDATE issues SET description = repeat('x', $2) WHERE id = $1::uuid")
            .bind(issue["id"].as_str())
            .bind(size * 1024)
            .execute(app.db())
            .await
            .unwrap();
    }
    let filter = json!({ "name": "Long", "oql": "project = LNG ORDER BY key" });
    let filter = post_json(&app, &t.member, "/api/v1/filters".into(), filter).await;
    filter.assert_status(201);
    let filter = filter.json["id"].as_str().unwrap().to_owned();
    let pages = [2, 2, 1, 2, 2, 1];
    for path in [
        "/projects/LNG/issues?order=rank&include=description".to_owned(),
        "/search/issues?oql=project%20%3D%20LNG%20ORDER%20BY%20key&include=description".into(),
        format!("/filters/{filter}/issues?include=description"),
    ] {
        let (items, seen) = read_all(&app, &t.member, &path).await;
        let found: Vec<i32> = items
            .iter()
            .map(|i| i32::try_from(i["description"].as_str().unwrap().len() / 1024).unwrap())
            .collect();
        assert_eq!(found, sizes, "{path}");
        assert_eq!(seen, pages, "{path}");
        // A smaller page of one's own choice still counts.
        let (items, seen) = read_all(&app, &t.member, &format!("{path}&limit=1")).await;
        assert_eq!((items.len(), seen.len()), (10, 10), "{path}");
        // Without the texts there is nothing to cut.
        let short = path.replace("include=description", "include=");
        let short = short.trim_end_matches("include=").to_owned() + "limit=200";
        let (items, seen) = read_all(&app, &t.member, &short).await;
        assert_eq!(seen, [10], "{short}");
        assert!(items.iter().all(|i| i.get("description").is_none()));
    }

    // A list without a cursor has no texts. (A change is refused for a description
    // longer than people can make.)
    sqlx::query("UPDATE issues SET description = left(description, 100000)")
        .execute(app.db())
        .await
        .unwrap();
    let all: Vec<String> = (1..=10).map(|n| format!("LNG-{n}")).collect();
    let changes = json!({ "issues": all, "changes": { "priority": "high" } });
    let path = "/api/v1/projects/LNG/issues/bulk-update".to_owned();
    let res = post_json(&app, &t.member, path, changes).await;
    res.assert_status(200);
    let updated = res.json.as_array().unwrap();
    assert_eq!(updated.len(), 10);
    assert!(updated.iter().all(|i| i.get("description").is_none()));

    // The longest comments, and descriptions whose old and new text together
    // are longer than the limit.
    let one = issue(&app, &t.member, "LNG", "Talk").await;
    let (path, comments) = (format!("/issues/{}", key(&one)), 6);
    for n in 0..comments {
        let body = json!({ "body": n.to_string() + &"😀".repeat(49_999) });
        post_json(&app, &t.member, format!("/api/v1{path}/comments"), body)
            .await
            .assert_status(201);
    }
    for text in ["😀", "🎉", "😀"] {
        let body = json!({ "description": text.repeat(100_000) });
        patch_json(&app, &t.member, format!("/api/v1{path}"), body)
            .await
            .assert_status(200);
    }
    let (items, seen) = read_all(&app, &t.member, &format!("{path}/comments?limit=200")).await;
    let numbers: Vec<&str> = items
        .iter()
        .map(|c| &c["body"].as_str().unwrap()[..1])
        .collect();
    assert_eq!(numbers, ["0", "1", "2", "3", "4", "5"]);
    assert_eq!(seen, [2, 2, 2]);
    let (items, seen) = read_all(&app, &t.member, &format!("{path}/activity?limit=200")).await;
    let ids: std::collections::HashSet<&str> =
        items.iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!((items.len(), ids.len()), (1 + comments + 3, items.len()));
    // Created with two comments, two, two with nothing to spare, then the first
    // change (from nothing), and two of twice the length.
    assert_eq!(seen, [3, 2, 2, 1, 1, 1]);
    for (change, n) in items.iter().rev().zip([800_000, 800_000, 400_000]) {
        let len = |side: &str| change[side].as_str().unwrap().len();
        assert_eq!(len("old") + len("new"), n);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_long_list_of_projects_ends_early(pool: PgPool) {
    let app = TestApp::new(pool);
    let user = app.user("ada").await;
    let keys: Vec<String> = (10..40).map(|n| format!("P{n}")).collect();
    for key in &keys {
        let new = json!({ "key": key, "name": key, "description": "😀".repeat(10_000) });
        post_json(&app, &user, "/api/v1/projects".into(), new)
            .await
            .assert_status(201);
    }
    let (items, seen) = read_all(&app, &user, "/projects?limit=200").await;
    let found: Vec<&str> = items.iter().map(|p| p["key"].as_str().unwrap()).collect();
    assert_eq!(found, keys);
    assert_eq!(seen, [13, 13, 4]);
}
