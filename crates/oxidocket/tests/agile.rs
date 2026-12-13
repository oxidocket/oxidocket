// SPDX-License-Identifier: MPL-2.0

//! Agile: boards, card moves, WIP limits, per-board ranks, sprints and reports.

mod common;
mod work_support;

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use common::{TestApp, TestResponse, TestUser};
use futures_util::future::join_all;
use oxidocket::{
    agile::{filter, sprints},
    coord::events::Event,
    work::rank,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::broadcast;
use uuid::Uuid;
use work_support::{Team, assert_invalid, create_issue, issue, listen, status_id, team, type_id};

// ------------------------------------------------------------------ helpers

async fn create_board(app: &TestApp, user: &TestUser, key: &str, body: Value) -> Value {
    let res = app
        .post(&format!("/api/v1/projects/{key}/boards"))
        .token(user)
        .json(body)
        .send()
        .await;
    res.assert_status(201);
    res.json.clone()
}

async fn kanban(app: &TestApp, t: &Team) -> Value {
    create_board(
        app,
        &t.admin,
        t.key(),
        json!({ "name": "Flow", "kind": "kanban" }),
    )
    .await
}

async fn scrum(app: &TestApp, t: &Team) -> Value {
    create_board(
        app,
        &t.admin,
        t.key(),
        json!({ "name": "Team", "kind": "scrum" }),
    )
    .await
}

fn id(v: &Value) -> String {
    v["id"].as_str().expect("id").to_owned()
}

/// Column id by name.
fn col(board: &Value, name: &str) -> String {
    board["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no column {name}"))["id"]
        .as_str()
        .expect("id")
        .to_owned()
}

async fn view(app: &TestApp, user: &TestUser, board: &Value) -> Value {
    let res = app
        .get(&format!("/api/v1/boards/{}/view", id(board)))
        .token(user)
        .send()
        .await;
    res.assert_status(200);
    res.json.clone()
}

/// The view `ETag` for `user`.
async fn current_etag(app: &TestApp, user: &TestUser, path: &str) -> String {
    app.get(path)
        .token(user)
        .send()
        .await
        .header("etag")
        .expect("etag")
        .to_owned()
}

/// Card keys of a view column (all lanes, in order).
fn keys_in(view: &Value, column: &str) -> Vec<String> {
    let c = view["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .find(|c| c["name"] == column)
        .expect("column");
    c["lanes"]
        .as_array()
        .expect("lanes")
        .iter()
        .flat_map(|l| l["cards"].as_array().expect("cards").clone())
        .map(|c| c["key"].as_str().expect("key").to_owned())
        .collect()
}

fn column_view<'a>(view: &'a Value, column: &str) -> &'a Value {
    view["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .find(|c| c["name"] == column)
        .expect("column")
}

async fn mv(app: &TestApp, user: &TestUser, board: &Value, body: Value) -> TestResponse {
    app.post(&format!("/api/v1/boards/{}/move", id(board)))
        .token(user)
        .json(body)
        .send()
        .await
}

async fn get_issue(app: &TestApp, user: &TestUser, key: &str) -> Value {
    let res = app
        .get(&format!("/api/v1/issues/{key}"))
        .token(user)
        .send()
        .await;
    res.assert_status(200);
    res.json.clone()
}

async fn set_columns(
    app: &TestApp,
    user: &TestUser,
    board: &Value,
    columns: Value,
) -> TestResponse {
    app.put(&format!("/api/v1/boards/{}/columns", id(board)))
        .token(user)
        .json(json!({ "columns": columns }))
        .send()
        .await
}

/// Give the named column a WIP maximum, keeping the rest of the layout.
async fn limit(app: &TestApp, t: &Team, board: &Value, name: &str, max: i64) -> Value {
    limit_with(app, t, board, name, max, "soft").await
}

/// Give the named column a WIP maximum with the given enforcement.
async fn limit_with(
    app: &TestApp,
    t: &Team,
    board: &Value,
    name: &str,
    max: i64,
    enforce: &str,
) -> Value {
    let columns: Vec<Value> = board["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .map(|c| {
            let max_wip = if c["name"] == name {
                json!(max)
            } else {
                Value::Null
            };
            json!({ "id": c["id"], "name": c["name"], "status_ids": c["status_ids"],
                    "max_wip": max_wip, "enforce": enforce })
        })
        .collect();
    let res = set_columns(app, &t.admin, board, json!(columns)).await;
    res.assert_status(200);
    res.json.clone()
}

/// Events on `topic` published until things go quiet.
async fn drain(app: &TestApp, rx: &mut broadcast::Receiver<Event>, topic: &str) -> Vec<Event> {
    // Notifications arrive in commit order: once a marker published now comes
    // back, every earlier event on the topic has been seen.
    let marker = Event::new(topic, "test.marker", json!({ "n": Uuid::now_v7() }));
    app.state
        .events
        .publish(app.db(), &marker)
        .await
        .expect("marker");
    let mut out = Vec::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("timed out waiting for events")
            .expect("event channel");
        if ev.kind == marker.kind && ev.data == marker.data {
            return out;
        }
        if ev.topic == topic {
            out.push(ev);
        }
    }
}

fn kinds(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.kind.as_str()).collect()
}

async fn sprint(app: &TestApp, user: &TestUser, board: &Value, body: Value) -> TestResponse {
    app.post(&format!("/api/v1/boards/{}/sprints", id(board)))
        .token(user)
        .json(body)
        .send()
        .await
}

async fn add_to_sprint(
    app: &TestApp,
    user: &TestUser,
    sprint: &str,
    issues: &[&str],
) -> TestResponse {
    app.post(&format!("/api/v1/sprints/{sprint}/issues"))
        .token(user)
        .json(json!({ "issues": issues }))
        .send()
        .await
}

async fn sprint_action(
    app: &TestApp,
    user: &TestUser,
    sprint: &str,
    action: &str,
    body: Value,
) -> TestResponse {
    app.post(&format!("/api/v1/sprints/{sprint}/{action}"))
        .token(user)
        .json(body)
        .send()
        .await
}

// ------------------------------------------------------------------- boards

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn role_matrix(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ROLE").await;
    let board_body = json!({ "name": "B", "kind": "scrum" });
    let create = |u: &TestUser| {
        app.post("/api/v1/projects/ROLE/boards")
            .token(u)
            .json(board_body.clone())
            .send()
    };
    app.post("/api/v1/projects/ROLE/boards")
        .json(board_body.clone())
        .send()
        .await
        .assert_status(401);
    create(&t.outsider).await.assert_status(404);
    create(&t.viewer).await.assert_status(403);
    create(&t.member).await.assert_status(403);
    let board = create(&t.admin).await.json.clone();
    let b = id(&board);
    issue(&app, &t.member, "ROLE", "one").await;
    issue(&app, &t.member, "ROLE", "two").await;

    // Reads: viewers yes, outsiders get the same 404 as a missing board.
    for path in [
        "/api/v1/projects/ROLE/boards".to_owned(),
        format!("/api/v1/boards/{b}"),
        format!("/api/v1/boards/{b}/view"),
        format!("/api/v1/boards/{b}/backlog"),
        format!("/api/v1/boards/{b}/sprints"),
        format!("/api/v1/boards/{b}/velocity"),
        format!("/api/v1/boards/{b}/cfd"),
        format!("/api/v1/boards/{b}/cycle-time"),
    ] {
        app.get(&path)
            .token(&t.viewer)
            .send()
            .await
            .assert_status(200);
        let res = app.get(&path).token(&t.outsider).send().await;
        res.assert_status(404);
        app.get(&path).send().await.assert_status(401);
    }
    let missing = app
        .get(&format!("/api/v1/boards/{}", Uuid::now_v7()))
        .token(&t.outsider)
        .send()
        .await;
    missing.assert_status(404);
    let hidden = app
        .get(&format!("/api/v1/boards/{b}"))
        .token(&t.outsider)
        .send()
        .await;
    assert_eq!(
        missing.json["detail"], hidden.json["detail"],
        "no existence leak"
    );

    // Configuration: admins only.
    let patch = |u: &TestUser| {
        app.patch(&format!("/api/v1/boards/{b}"))
            .token(u)
            .json(json!({ "swimlanes": "assignee" }))
            .send()
    };
    patch(&t.viewer).await.assert_status(403);
    patch(&t.member).await.assert_status(403);
    patch(&t.outsider).await.assert_status(404);
    patch(&t.admin).await.assert_status(200);
    let layout = json!([{ "name": "All", "status_ids": board["columns"][0]["status_ids"] }]);
    set_columns(&app, &t.member, &board, layout.clone())
        .await
        .assert_status(403);

    // Members create and edit future sprints and manage scope; starting and
    // completing needs the board's sprint manager role (here: admin);
    // deleting needs a project admin.
    sprint(&app, &t.viewer, &board, json!({}))
        .await
        .assert_status(403);
    let s = sprint(&app, &t.member, &board, json!({})).await;
    s.assert_status(201);
    let s = id(&s.json);
    app.patch(&format!("/api/v1/sprints/{s}"))
        .token(&t.member)
        .json(json!({ "goal": "Ship" }))
        .send()
        .await
        .assert_status(200);
    app.patch(&format!("/api/v1/boards/{b}"))
        .token(&t.admin)
        .json(json!({ "sprint_manager_role": "admin" }))
        .send()
        .await
        .assert_status(200);
    let doomed = id(&sprint(&app, &t.member, &board, json!({})).await.json);
    app.delete(&format!("/api/v1/sprints/{doomed}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("/api/v1/sprints/{doomed}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    add_to_sprint(&app, &t.viewer, &s, &["ROLE-1"])
        .await
        .assert_status(403);
    add_to_sprint(&app, &t.outsider, &s, &["ROLE-1"])
        .await
        .assert_status(404);
    add_to_sprint(&app, &t.member, &s, &["ROLE-1", "ROLE-2"])
        .await
        .assert_status(200);
    let start = json!({ "end_date": "2099-01-14" });
    sprint_action(&app, &t.member, &s, "start", start.clone())
        .await
        .assert_status(403);
    sprint_action(&app, &t.admin, &s, "start", start)
        .await
        .assert_status(200);
    app.get(&format!("/api/v1/sprints/{s}/burndown"))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);
    app.get(&format!("/api/v1/sprints/{s}/burnup"))
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);

    let doing = col(&board, "In Progress");
    let body = json!({ "issue": "ROLE-1", "to_column": doing });
    mv(&app, &t.viewer, &board, body.clone())
        .await
        .assert_status(403);
    mv(&app, &t.outsider, &board, body.clone())
        .await
        .assert_status(404);
    mv(&app, &t.member, &board, body).await.assert_status(200);
    let rank = |u: &TestUser| {
        app.post(&format!("/api/v1/boards/{b}/rank"))
            .token(u)
            .json(json!({ "issues": ["ROLE-2"], "before": "ROLE-1" }))
            .send()
    };
    rank(&t.viewer).await.assert_status(403);
    rank(&t.member).await.assert_status(200);
    sprint_action(&app, &t.member, &s, "complete", json!({}))
        .await
        .assert_status(403);
    sprint_action(&app, &t.admin, &s, "complete", json!({}))
        .await
        .assert_status(200);

    app.delete(&format!("/api/v1/boards/{b}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("/api/v1/boards/{b}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'board.%' OR action LIKE 'sprint.%' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    for a in [
        "board.create",
        "board.update",
        "sprint.create",
        "sprint.start",
        "sprint.complete",
        "board.delete",
    ] {
        assert!(audited.iter().any(|x| x == a), "{a} audited: {audited:?}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn board_configuration_and_validation(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "CFG").await;
    let board = kanban(&app, &t).await;
    assert_eq!(board["kind"], "kanban");
    assert_eq!(board["ordering"], "project");
    assert_eq!(board["hide_done_after_days"], 14, "kanban default");
    assert_eq!(board["sprint_manager_role"], "member");
    assert_eq!(board["version"], 1);
    let names: Vec<&str> = board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["To Do", "In Progress", "In Review", "Done"]);
    assert_eq!(board["unmapped_status_ids"], json!([]));

    let todo = status_id(&app, &t.admin, "CFG", "To Do").await;
    let doing = status_id(&app, &t.admin, "CFG", "In Progress").await;
    let review = status_id(&app, &t.admin, "CFG", "In Review").await;
    let done = status_id(&app, &t.admin, "CFG", "Done").await;
    let keep = col(&board, "In Progress");

    // Reorder, rename, merge two statuses into one column and leave one unmapped.
    let res = set_columns(
        &app,
        &t.admin,
        &board,
        json!([
            { "name": "Backlog", "status_ids": [todo] },
            { "id": keep, "name": "Doing", "status_ids": [doing, review], "min_wip": 1, "max_wip": 4 },
        ]),
    )
    .await;
    res.assert_status(200);
    assert_eq!(
        res.json["columns"][1]["id"], keep,
        "existing column keeps its id"
    );
    assert_eq!(res.json["columns"][1]["status_ids"], json!([doing, review]));
    assert_eq!(res.json["unmapped_status_ids"], json!([done]));

    for (columns, field) in [
        (json!([]), "columns"),
        (json!([{ "name": "", "status_ids": [] }]), "columns[0].name"),
        (
            json!([{ "name": "A", "status_ids": [todo] }, { "name": "B", "status_ids": [todo] }]),
            "columns[1].status_ids",
        ),
        (
            json!([{ "name": "A", "status_ids": [Uuid::now_v7()] }]),
            "columns[0].status_ids",
        ),
        (
            json!([{ "id": Uuid::now_v7(), "name": "A" }]),
            "columns[0].id",
        ),
        (
            json!([{ "name": "A", "min_wip": 5, "max_wip": 2 }]),
            "columns[0].min_wip",
        ),
        (json!([{ "name": "A", "max_wip": 0 }]), "columns[0].max_wip"),
    ] {
        assert_invalid(&set_columns(&app, &t.admin, &board, columns).await, field);
    }
    let b = id(&board);
    let patch = |body: Value| {
        app.patch(&format!("/api/v1/boards/{b}"))
            .token(&t.admin)
            .json(body)
            .send()
    };
    assert_invalid(&patch(json!({ "name": "" })).await, "name");
    assert_invalid(&patch(json!({ "kind": "scrum" })).await, "kind");
    assert_invalid(&patch(json!({ "swimlanes": "planet" })).await, "swimlanes");
    assert_invalid(
        &patch(json!({ "hide_done_after_days": -1 })).await,
        "hide_done_after_days",
    );
    assert_invalid(
        &patch(json!({ "filter": { "type_ids": [Uuid::now_v7()] } })).await,
        "filter.type_ids",
    );
    assert_invalid(
        &patch(json!({ "filter": { "labels": ["x"] }, "filter_oql": "type = Bug" })).await,
        "filter_oql",
    );
    assert_invalid(
        &app.post("/api/v1/projects/CFG/boards")
            .token(&t.admin)
            .json(json!({ "name": "x", "kind": "list" }))
            .send()
            .await,
        "kind",
    );
    // Kanban boards have no sprints or backlog.
    sprint(&app, &t.admin, &board, json!({}))
        .await
        .assert_status(409);
    app.get(&format!("/api/v1/boards/{b}/backlog"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(409);

    // Archived projects are read-only.
    app.delete("/api/v1/projects/CFG")
        .token(&t.admin)
        .send()
        .await;
    patch(json!({ "name": "Renamed" })).await.assert_status(409);
    app.get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn view_groups_columns_lanes_and_wip(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "VIEW").await;
    let doing = status_id(&app, &t.admin, "VIEW", "In Progress").await;
    let bug = type_id(&app, &t.admin, "VIEW", "Bug").await;
    let mk = |summary: &str, extra: Value| {
        let mut body = json!({ "summary": summary });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        create_issue(&app, &t.member, "VIEW", body)
    };
    mk("a", json!({ "assignee_id": t.member.id, "estimate": 3 })).await;
    mk(
        "b",
        json!({ "status_id": doing, "assignee_id": t.admin.id, "estimate": 2 }),
    )
    .await;
    mk(
        "c",
        json!({ "status_id": doing, "type_id": bug, "labels": ["ui"] }),
    )
    .await;
    mk("d", json!({ "assignee_id": t.member.id })).await;
    let board = create_board(
        &app,
        &t.admin,
        "VIEW",
        json!({ "name": "Lanes", "kind": "kanban", "swimlanes": "assignee" }),
    )
    .await;
    let board = limit(&app, &t, &board, "In Progress", 2).await;
    let v = view(&app, &t.viewer, &board).await;
    assert_eq!(v["total"], 4);
    assert_eq!(v["filter_applied"], true);
    assert_eq!(keys_in(&v, "To Do"), ["VIEW-1", "VIEW-4"]);
    assert_eq!(keys_in(&v, "In Progress"), ["VIEW-2", "VIEW-3"]);
    let ip = column_view(&v, "In Progress");
    assert_eq!(ip["count"], 2);
    assert_eq!(ip["points"], 2.0);
    assert_eq!(ip["wip"], "at_limit");
    assert_eq!(column_view(&v, "To Do")["wip"], "ok");
    // Lanes: people by name, unassigned last; each column lists every lane.
    let lanes: Vec<&str> = v["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["label"].as_str().unwrap())
        .collect();
    assert_eq!(lanes, ["VIEW_ADMIN", "VIEW_MEMBER", "Unassigned"]);
    assert_eq!(ip["lanes"].as_array().unwrap().len(), 3);
    let member_lane = &column_view(&v, "To Do")["lanes"][1];
    assert_eq!(member_lane["lane"], t.member.id.to_string());
    assert_eq!(member_lane["cards"].as_array().unwrap().len(), 2);
    // Slim cards; names live in lookups.
    let card = &member_lane["cards"][0];
    assert!(card.get("description").is_none());
    assert_eq!(card["estimate"], 3.0);
    assert_eq!(
        v["lookups"]["users"][t.member.id.to_string()]["username"],
        "view_member"
    );
    assert_eq!(v["lookups"]["types"][bug.as_str()]["name"], "Bug");
    assert_eq!(
        v["lookups"]["statuses"][doing.as_str()]["name"],
        "In Progress"
    );

    // A structured filter narrows the board.
    let res = app
        .patch(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .json(json!({ "filter": { "labels": ["ui"] }, "swimlanes": "type" }))
        .send()
        .await;
    res.assert_status(200);
    let v = view(&app, &t.viewer, &board).await;
    assert_eq!(v["total"], 1);
    assert_eq!(v["lanes"][0]["label"], "Bug");
    let res = app
        .patch(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .json(json!({ "filter": { "assignee_ids": [t.member.id], "unassigned": true }, "swimlanes": "priority" }))
        .send()
        .await;
    res.assert_status(200);
    let v = view(&app, &t.viewer, &board).await;
    assert_eq!(v["total"], 3, "member's issues and unassigned ones");
    assert_eq!(v["lanes"][0]["id"], "medium");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn kanban_boards_can_hide_old_done_issues(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HIDE").await;
    let done = status_id(&app, &t.admin, "HIDE", "Done").await;
    create_issue(
        &app,
        &t.member,
        "HIDE",
        json!({ "summary": "old", "status_id": done }),
    )
    .await;
    create_issue(
        &app,
        &t.member,
        "HIDE",
        json!({ "summary": "new", "status_id": done }),
    )
    .await;
    sqlx::query("UPDATE issues SET resolved_at = now() - interval '30 days' WHERE number = 1")
        .execute(app.db())
        .await
        .expect("age");
    let board = create_board(
        &app,
        &t.admin,
        "HIDE",
        json!({ "name": "All", "kind": "kanban", "hide_done_after_days": null }),
    )
    .await;
    assert_eq!(
        keys_in(&view(&app, &t.viewer, &board).await, "Done").len(),
        2
    );
    app.patch(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .json(json!({ "hide_done_after_days": 14 }))
        .send()
        .await
        .assert_status(200);
    let v = view(&app, &t.viewer, &board).await;
    assert_eq!(keys_in(&v, "Done"), ["HIDE-2"]);
    // Without resolved_at (e.g. imported), the last update decides.
    sqlx::query(
        "UPDATE issues SET resolved_at = NULL, updated_at = now() - interval '30 days'
          WHERE number = 2",
    )
    .execute(app.db())
    .await
    .expect("age");
    let v = view(&app, &t.viewer, &board).await;
    assert_eq!(keys_in(&v, "Done"), Vec::<String>::new());
    assert_eq!(column_view(&v, "Done")["count"], 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oql_scope_is_stored_and_evaluated_through_the_hook(pool: PgPool) {
    struct Summaries;
    impl filter::OqlEvaluator for Summaries {
        fn matching<'a>(
            &'a self,
            db: &'a PgPool,
            _people: filter::People<'a>,
            _user: Uuid,
            project: Uuid,
            oql: &'a str,
        ) -> futures_util::future::BoxFuture<'a, oxidocket::error::ApiResult<Vec<Uuid>>> {
            Box::pin(async move {
                let word = oql.trim_start_matches("summary ~ ").to_owned();
                Ok(sqlx::query_scalar(
                    "SELECT id FROM issues WHERE project_id = $1 AND summary LIKE '%' || $2 || '%'",
                )
                .bind(project)
                .bind(word)
                .fetch_all(db)
                .await?)
            })
        }
    }
    let app = TestApp::new(pool);
    let t = team(&app, "OQL").await;
    issue(&app, &t.member, "OQL", "apple pie").await;
    issue(&app, &t.member, "OQL", "banana").await;
    let board = create_board(
        &app,
        &t.admin,
        "OQL",
        json!({ "name": "Q", "kind": "kanban", "filter_oql": "summary ~ apple" }),
    )
    .await;
    assert_eq!(board["filter_oql"], "summary ~ apple");
    // This is the only test that registers an evaluator.
    let before = view(&app, &t.viewer, &board).await;
    if filter::oql_evaluator().is_none() {
        assert_eq!(before["filter_applied"], false);
        assert_eq!(before["total"], 2, "unfiltered until search is available");
    }
    filter::register_oql_evaluator(std::sync::Arc::new(Summaries));
    let after = view(&app, &t.viewer, &board).await;
    assert_eq!(after["filter_applied"], true);
    assert_eq!(keys_in(&after, "To Do"), ["OQL-1"]);
}

// -------------------------------------------------------------------- moves

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn events_sharing_an_id_are_one_event_re_addressed(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "MVA").await;
    let created = issue(&app, &t.member, "MVA", "a").await;
    let board = kanban(&app, &t).await;
    let project = format!("project:{}", t.id());
    let issue_topic = format!("issue:{}", created["id"].as_str().unwrap());
    let mut rx = app.state.events.subscribe();
    drain(&app, &mut rx, &project).await;

    // A mix of changes that publish on both the issue and project topics.
    app.patch("/api/v1/issues/MVA-1")
        .token(&t.member)
        .json(json!({ "priority": "high" }))
        .send()
        .await
        .assert_status(200);
    app.post("/api/v1/issues/MVA-1/comments")
        .token(&t.member)
        .json(json!({ "body": "hi" }))
        .send()
        .await
        .assert_status(201);
    mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "MVA-1", "to_column": col(&board, "In Progress") }),
    )
    .await
    .assert_status(200);

    // Everything up to a marker on the project topic, on any topic.
    let marker = Event::new(&project, "test.marker", json!({ "n": Uuid::now_v7() }));
    app.state
        .events
        .publish(app.db(), &marker)
        .await
        .expect("marker");
    let mut seen = Vec::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("timed out")
            .expect("channel");
        if ev.kind == marker.kind {
            break;
        }
        seen.push(ev);
    }
    // The invariant: the same id means the same event (kind and data), only
    // addressed to another topic.
    for a in &seen {
        for b in &seen {
            if a.id.is_some() && a.id == b.id {
                assert_eq!(a.kind, b.kind, "{a:?} vs {b:?}");
                assert_eq!(a.data, b.data, "{a:?} vs {b:?}");
            }
        }
    }

    // A board move reaches both topics as board.card_moved, saying who moved it.
    let on_project = seen
        .iter()
        .find(|e| e.topic == project && e.kind == "board.card_moved")
        .expect("board.card_moved on the project topic");
    let on_issue = seen
        .iter()
        .find(|e| e.topic == issue_topic && e.kind == "board.card_moved")
        .expect("board.card_moved on the issue topic");
    assert!(on_project.id.is_some());
    assert_eq!(on_issue.id, on_project.id);
    assert_eq!(on_issue.data["actor_id"], t.member.id.to_string());
    assert_eq!(on_issue.data["fields"], json!(["status"]));
    assert!(
        !seen
            .iter()
            .any(|e| e.kind == "issue.updated" && e.id == on_project.id),
        "no separate issue.updated for the move"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn move_changes_status_and_rank_atomically_with_one_event(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "MOV").await;
    let doing = status_id(&app, &t.admin, "MOV", "In Progress").await;
    issue(&app, &t.member, "MOV", "a").await;
    create_issue(
        &app,
        &t.member,
        "MOV",
        json!({ "summary": "b", "status_id": doing }),
    )
    .await;
    create_issue(
        &app,
        &t.member,
        "MOV",
        json!({ "summary": "c", "status_id": doing }),
    )
    .await;
    let board = kanban(&app, &t).await;
    let topic = format!("project:{}", t.id());
    let mut rx = app.state.events.subscribe();
    drain(&app, &mut rx, &topic).await;

    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "MOV-1", "to_column": col(&board, "In Progress"), "after": "MOV-2" }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["card"]["key"], "MOV-1");
    assert_eq!(res.json["card"]["status_id"], doing);
    assert_eq!(res.json["from_column"], col(&board, "To Do"));
    assert_eq!(res.json["columns"].as_array().unwrap().len(), 2);
    let v = view(&app, &t.member, &board).await;
    assert_eq!(keys_in(&v, "In Progress"), ["MOV-2", "MOV-1", "MOV-3"]);
    assert_eq!(keys_in(&v, "To Do"), Vec::<String>::new());
    let moved = get_issue(&app, &t.member, "MOV-1").await;
    assert_eq!(moved["status"]["name"], "In Progress");

    let events = drain(&app, &mut rx, &topic).await;
    assert_eq!(
        kinds(&events),
        ["board.card_moved"],
        "exactly one project event"
    );
    let data = &events[0].data;
    assert_eq!(data["board_id"], id(&board));
    assert_eq!(data["fields"], json!(["status", "rank"]));
    assert_eq!(data["to_column"], col(&board, "In Progress"));
    assert_eq!(data["rank"], moved["rank"]);
    assert_eq!(data["rank_scope"], "project");
    assert_eq!(data["actor_id"], t.member.id.to_string());
    assert_eq!(data["priority"], "medium");
    assert_eq!(data["assignee_id"], Value::Null);
    assert!(data["type_id"].is_string());
    // Lane stats for the cells the card left and entered.
    let lanes = res.json["lanes"].as_array().unwrap();
    assert_eq!(lanes.len(), 2);
    assert_eq!(lanes[1]["column_id"], col(&board, "In Progress"));
    assert_eq!(lanes[1]["lane"], "all");
    assert_eq!(lanes[1]["count"], 3);
    // History records the status change, so reports see it.
    let changes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM issue_history h JOIN issues i ON i.id = h.issue_id
          WHERE i.number = 1 AND h.field = 'status'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(changes, 1);

    // A move that fails part-way changes nothing and publishes nothing.
    let other = team(&app, "OTH").await;
    issue(&app, &other.member, "OTH", "elsewhere").await;
    let before = get_issue(&app, &t.member, "MOV-3").await;
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "MOV-3", "to_column": col(&board, "Done"), "before": "OTH-1" }),
    )
    .await;
    assert_invalid(&res, "before");
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "MOV-3", "to_column": col(&board, "Done"), "to_lane": "nowhere" }),
    )
    .await;
    assert_invalid(&res, "to_lane");
    let after = get_issue(&app, &t.member, "MOV-3").await;
    assert_eq!(before["status"], after["status"]);
    assert_eq!(before["rank"], after["rank"]);
    assert!(drain(&app, &mut rx, &topic).await.is_empty());

    for (body, field) in [
        (
            json!({ "issue": "OTH-1", "to_column": col(&board, "Done") }),
            "issue",
        ),
        (
            json!({ "issue": "MOV-3", "to_column": Uuid::now_v7() }),
            "to_column",
        ),
        (
            json!({ "issue": "MOV-3", "to_column": col(&board, "Done"), "to_status": doing }),
            "to_status",
        ),
        (
            json!({ "issue": "MOV-3", "to_column": col(&board, "Done"), "before": "MOV-3" }),
            "before",
        ),
        (
            json!({ "issue": "MOV-3", "to_column": col(&board, "Done"), "before": "MOV-1", "after": "MOV-2" }),
            "before",
        ),
        (json!({ "to_column": col(&board, "Done") }), "issue"),
    ] {
        assert_invalid(&mv(&app, &t.member, &board, body).await, field);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn moves_respect_workflow_transitions_and_change_lanes(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WF").await;
    let todo = status_id(&app, &t.admin, "WF", "To Do").await;
    let doing = status_id(&app, &t.admin, "WF", "In Progress").await;
    let review = status_id(&app, &t.admin, "WF", "In Review").await;
    app.put("/api/v1/projects/WF/workflow/transitions")
        .token(&t.admin)
        .json(json!({ "restricted": true, "transitions": [
            { "from_status_id": todo, "to_status_id": review },
        ]}))
        .send()
        .await
        .assert_status(200);
    issue(&app, &t.member, "WF", "a").await;
    let board = create_board(
        &app,
        &t.admin,
        "WF",
        json!({ "name": "B", "kind": "kanban", "swimlanes": "assignee" }),
    )
    .await;
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "WF-1", "to_column": col(&board, "Done") }),
    )
    .await;
    assert_invalid(&res, "to_column");
    // A column with several statuses picks the first one the workflow allows.
    let board = set_columns(
        &app,
        &t.admin,
        &board,
        json!([
            { "name": "Todo", "status_ids": [todo] },
            { "name": "Working", "status_ids": [doing, review] },
        ]),
    )
    .await
    .json
    .clone();
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "WF-1", "to_column": col(&board, "Working"), "to_lane": t.member.id }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["card"]["status_id"], review);
    assert_eq!(res.json["card"]["assignee_id"], t.member.id.to_string());
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "WF-1", "to_column": col(&board, "Working"), "to_lane": "none" }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["card"]["assignee_id"], Value::Null);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn soft_wip_limits_warn_but_do_not_block(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SOFT").await;
    let doing = status_id(&app, &t.admin, "SOFT", "In Progress").await;
    create_issue(
        &app,
        &t.member,
        "SOFT",
        json!({ "summary": "busy", "status_id": doing }),
    )
    .await;
    issue(&app, &t.member, "SOFT", "next").await;
    let board = kanban(&app, &t).await;
    let board = limit(&app, &t, &board, "In Progress", 1).await;
    assert_eq!(board["columns"][1]["enforce"], "soft");
    let to = col(&board, "In Progress");
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "SOFT-2", "to_column": to }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["wip_overridden"], false);
    assert_eq!(res.json["wip_warning"]["column_id"], to);
    assert_eq!(res.json["wip_warning"]["max_wip"], 1);
    assert_eq!(
        res.json["wip_warning"]["count"], 2,
        "the count after the move"
    );
    assert!(
        res.json["warning"]
            .as_str()
            .unwrap()
            .contains("now over its limit")
    );
    let stats = res.json["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == to)
        .unwrap()
        .clone();
    assert_eq!(
        (stats["count"].as_i64(), stats["wip"].as_str()),
        (Some(2), Some("over"))
    );
    assert_eq!(
        column_view(&view(&app, &t.viewer, &board).await, "In Progress")["wip"],
        "over"
    );
    // PATCH is never limited by a soft column.
    issue(&app, &t.member, "SOFT", "third").await;
    app.patch("/api/v1/issues/SOFT-3")
        .token(&t.member)
        .json(json!({ "status_id": doing }))
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_limits_hold_on_every_path_unless_an_admin_overrides(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WIP").await;
    let doing = status_id(&app, &t.admin, "WIP", "In Progress").await;
    let review = status_id(&app, &t.admin, "WIP", "In Review").await;
    create_issue(
        &app,
        &t.member,
        "WIP",
        json!({ "summary": "busy", "status_id": doing }),
    )
    .await;
    for s in ["next", "later", "more"] {
        issue(&app, &t.member, "WIP", s).await;
    }
    create_issue(
        &app,
        &t.member,
        "WIP",
        json!({ "summary": "reviewing", "status_id": review }),
    )
    .await;
    let board = kanban(&app, &t).await;
    let board = limit_with(&app, &t, &board, "In Progress", 1, "hard").await;
    let to = col(&board, "In Progress");

    // Board move: 409 with machine-readable details.
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "WIP-2", "to_column": to }),
    )
    .await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "wip_limit");
    assert!(
        res.json["detail"]
            .as_str()
            .unwrap()
            .contains("hard WIP limit")
    );
    let w = &res.json["wip"];
    assert_eq!(
        (
            w["column_id"].as_str(),
            w["max_wip"].as_i64(),
            w["count"].as_i64()
        ),
        (Some(to.as_str()), Some(1), Some(1))
    );
    assert_eq!(
        (w["enforce"].as_str(), w["can_override"].as_bool()),
        (Some("hard"), Some(false))
    );
    assert_eq!(w["board_id"], id(&board));
    // Creating an issue straight into the column is refused (and nothing is created).
    let res = app
        .post("/api/v1/projects/WIP/issues")
        .token(&t.member)
        .json(json!({ "summary": "sneaky", "status_id": doing }))
        .send()
        .await;
    res.assert_status(409);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM issues WHERE summary = 'sneaky'")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(n, 0);
    // PATCH, bulk update and status deletion with replacement are refused too.
    let res = app
        .patch("/api/v1/issues/WIP-2")
        .token(&t.member)
        .json(json!({ "status_id": doing }))
        .send()
        .await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("In Progress"));
    let res = app
        .post("/api/v1/projects/WIP/issues/bulk-update")
        .token(&t.member)
        .json(json!({ "issues": ["WIP-3"], "changes": { "status_id": doing } }))
        .send()
        .await;
    res.assert_status(409);
    let res = app
        .delete(&format!(
            "/api/v1/projects/WIP/statuses/{review}?replacement={doing}"
        ))
        .token(&t.admin)
        .send()
        .await;
    res.assert_status(409);
    assert_eq!(
        get_issue(&app, &t.member, "WIP-2").await["status"]["name"],
        "To Do"
    );
    // Members cannot override; reordering inside a full column is fine.
    let body = json!({ "issue": "WIP-2", "to_column": to, "override": true });
    mv(&app, &t.member, &board, body.clone())
        .await
        .assert_status(403);
    mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "WIP-1", "to_column": to }),
    )
    .await
    .assert_status(200);
    // Admins may override on a board move; it is audited.
    let res = mv(
        &app,
        &t.admin,
        &board,
        json!({ "issue": "WIP-2", "to_column": to }),
    )
    .await;
    res.assert_status(409);
    assert_eq!(res.json["wip"]["can_override"], true);
    let res = mv(&app, &t.admin, &board, body).await;
    res.assert_status(200);
    assert_eq!(res.json["wip_overridden"], true);
    let audited: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'board.wip_override'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(audited, 1);
    // Another board's hard limit on the same status applies as well: the strictest wins.
    let other = kanban(&app, &t).await;
    limit_with(&app, &t, &other, "Done", 1, "hard").await;
    let done = status_id(&app, &t.admin, "WIP", "Done").await;
    app.patch("/api/v1/issues/WIP-3")
        .token(&t.member)
        .json(json!({ "status_id": done }))
        .send()
        .await
        .assert_status(200);
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "WIP-4", "to_column": col(&board, "Done") }),
    )
    .await;
    res.assert_status(409);
    assert_eq!(res.json["wip"]["board_id"], id(&other));
    assert_eq!(res.json["wip"]["can_override"], false);
    // The override audit names the board, column and limit it exceeded.
    let data: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'board.wip_override' ORDER BY id LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    let exceeded = &data["exceeded"][0];
    assert_eq!(exceeded["board_id"], id(&board));
    assert_eq!(exceeded["column_id"], to);
    assert_eq!(exceeded["column"], "In Progress");
    assert_eq!(exceeded["max_wip"], 1);
    // A project admin may override another board's hard limit too: it is
    // offered (naming that board) and, when used, audited against it.
    let res = mv(
        &app,
        &t.admin,
        &board,
        json!({ "issue": "WIP-4", "to_column": col(&board, "Done") }),
    )
    .await;
    res.assert_status(409);
    assert_eq!(res.json["wip"]["board_id"], id(&other));
    assert_eq!(res.json["wip"]["can_override"], true);
    mv(
        &app,
        &t.admin,
        &board,
        json!({ "issue": "WIP-4", "to_column": col(&board, "Done"), "override": true }),
    )
    .await
    .assert_status(200);
    let data: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'board.wip_override' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(data["exceeded"][0]["board_id"], id(&other));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn guards_are_registered_and_work_does_not_know_agile(pool: PgPool) {
    use oxidocket::work::hooks;
    let app = TestApp::new(pool);
    let installed = hooks::installed().expect("hooks installed by AppState::new");
    assert_eq!(installed.guards.len(), 1, "the hard WIP guard");
    assert_eq!(installed.status_deleted.len(), 1, "the board listener");
    assert!(!oxidocket::agile::install_hooks(), "installed exactly once");
    // The guard (and the project lock) only engage where a hard limit exists.
    let t = team(&app, "ACT").await;
    let project = Uuid::parse_str(t.id()).unwrap();
    let mut conn = app.db().acquire().await.unwrap();
    assert!(!hooks::active(&mut conn, project).await.unwrap());
    let board = kanban(&app, &t).await;
    limit(&app, &t, &board, "In Progress", 1).await;
    assert!(
        !hooks::active(&mut conn, project).await.unwrap(),
        "soft only"
    );
    limit_with(&app, &t, &board, "In Progress", 1, "hard").await;
    assert!(hooks::active(&mut conn, project).await.unwrap());
}

/// The validator's p17/p18: right after a board-ordered board materialises
/// thousands of ranks, statistics must not leave the view slow.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn fresh_board_ranks_do_not_mislead_the_planner(pool: PgPool) {
    const N: usize = 3000;
    let app = TestApp::new(pool);
    let t = team(&app, "STAT").await;
    let project = Uuid::parse_str(t.id()).unwrap();
    let ty = Uuid::parse_str(&type_id(&app, &t.admin, "STAT", "Task").await).unwrap();
    let todo = Uuid::parse_str(&status_id(&app, &t.admin, "STAT", "To Do").await).unwrap();
    let ids: Vec<Uuid> = (0..N).map(|_| Uuid::now_v7()).collect();
    let numbers: Vec<i64> = (1..=i64::try_from(N).unwrap()).collect();
    sqlx::query(
        "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, rank)
         SELECT x.id, $1, x.n, $2, $3, 'stat', x.r
           FROM unnest($4::uuid[], $5::bigint[], $6::text[]) AS x(id, n, r)",
    )
    .bind(project)
    .bind(ty)
    .bind(todo)
    .bind(&ids)
    .bind(&numbers)
    .bind(rank::spread(N))
    .execute(app.db())
    .await
    .unwrap();
    sqlx::query("UPDATE projects SET issue_seq = $2 WHERE id = $1")
        .bind(project)
        .bind(i64::try_from(N).unwrap())
        .execute(app.db())
        .await
        .unwrap();
    for q in [
        "ALTER TABLE board_ranks SET (autovacuum_enabled = false)",
        "ANALYZE board_ranks",
    ] {
        sqlx::query(q).execute(app.db()).await.unwrap();
    }
    let board = create_board(
        &app,
        &t.admin,
        "STAT",
        json!({ "name": "Own", "kind": "kanban", "ordering": "board" }),
    )
    .await;
    // The materialise refreshed the statistics itself.
    let tuples: f32 =
        sqlx::query_scalar("SELECT reltuples FROM pg_class WHERE relname = 'board_ranks'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert!(tuples >= 1000.0, "reltuples {tuples}");
    let start = Instant::now();
    let v = view(&app, &t.member, &board).await;
    let first = start.elapsed();
    assert_eq!(column_view(&v, "To Do")["count"], N);
    println!("first view of a fresh {N}-card board-ordered board: {first:?}");
    assert!(first < Duration::from_secs(3), "{first:?}");
}

/// The validator's p11: changes that bring an issue into a filtered board's
/// scope must respect its hard limits.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_holds_when_a_change_brings_an_issue_into_scope(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HF").await;
    let doing = status_id(&app, &t.admin, "HF", "In Progress").await;
    let bug = type_id(&app, &t.admin, "HF", "Bug").await;
    for n in 0..6 {
        issue(&app, &t.member, "HF", &format!("f{n}")).await;
    }
    let mine = create_board(
        &app,
        &t.admin,
        "HF",
        json!({ "name": "Mine", "kind": "kanban", "filter": { "assignee_ids": [t.member.id] } }),
    )
    .await;
    limit_with(&app, &t, &mine, "In Progress", 1, "hard").await;
    let patch = |key: &str, body: Value| {
        app.patch(&format!("/api/v1/issues/{key}"))
            .token(&t.admin)
            .json(body)
            .send()
    };
    patch(
        "HF-1",
        json!({ "assignee_id": t.member.id, "status_id": doing }),
    )
    .await
    .assert_status(200);
    // In progress but outside the board's filter: fine.
    patch("HF-2", json!({ "status_id": doing }))
        .await
        .assert_status(200);
    // Assigning it brings it into the full hard column: refused.
    let res = patch("HF-2", json!({ "assignee_id": t.member.id })).await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("Mine"));
    // Status and assignee in one change: refused.
    patch(
        "HF-3",
        json!({ "status_id": doing, "assignee_id": t.member.id }),
    )
    .await
    .assert_status(409);
    // Label, type and priority filters too.
    let labelled = create_board(
        &app,
        &t.admin,
        "HF",
        json!({ "name": "UI", "kind": "kanban", "filter": { "labels": ["ui"], "type_ids": [bug] } }),
    )
    .await;
    limit_with(&app, &t, &labelled, "In Progress", 1, "hard").await;
    patch(
        "HF-4",
        json!({ "labels": ["ui"], "type_id": bug, "status_id": doing }),
    )
    .await
    .assert_status(200);
    patch("HF-5", json!({ "status_id": doing, "type_id": bug }))
        .await
        .assert_status(200);
    patch("HF-5", json!({ "add_labels": ["ui"] }))
        .await
        .assert_status(409);
    let v = view(&app, &t.viewer, &mine).await;
    assert_eq!(column_view(&v, "In Progress")["count"], 1);
    let v = view(&app, &t.viewer, &labelled).await;
    assert_eq!(column_view(&v, "In Progress")["count"], 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_applies_when_issues_join_an_active_sprint(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SWP").await;
    let doing = status_id(&app, &t.admin, "SWP", "In Progress").await;
    for n in 0..3 {
        create_issue(
            &app,
            &t.member,
            "SWP",
            json!({ "summary": format!("s{n}"), "status_id": doing }),
        )
        .await;
    }
    let board = scrum(&app, &t).await;
    limit_with(&app, &t, &board, "In Progress", 1, "hard").await;
    let s = id(&sprint(&app, &t.member, &board, json!({})).await.json);
    // A future sprint is not on the board yet: any number may join.
    add_to_sprint(&app, &t.member, &s, &["SWP-1", "SWP-2"])
        .await
        .assert_status(200);
    // Starting it would put both in the hard column at once: refused.
    let res = sprint_action(
        &app,
        &t.member,
        &s,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("In Progress"));
    app.post(&format!("/api/v1/sprints/{s}/issues/remove"))
        .token(&t.member)
        .json(json!({ "issues": ["SWP-2"] }))
        .send()
        .await
        .assert_status(200);
    sprint_action(
        &app,
        &t.member,
        &s,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await
    .assert_status(200);
    // The active sprint's In Progress column is full.
    let res = add_to_sprint(&app, &t.member, &s, &["SWP-2"]).await;
    res.assert_status(409);
    let detail = res.json["detail"].as_str().unwrap();
    assert!(detail.contains("hard WIP limit"));
    assert!(detail.contains("before adding to or starting the sprint"));
    assert!(
        !detail.contains("override"),
        "no override for sprints: {detail}"
    );
    let view_count =
        column_view(&view(&app, &t.viewer, &board).await, "In Progress")["count"].clone();
    assert_eq!(view_count, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_moves_and_patches_never_exceed_a_hard_limit(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RACE").await;
    for n in 0..12 {
        issue(&app, &t.member, "RACE", &format!("i{n}")).await;
    }
    let board = kanban(&app, &t).await;
    let board = limit_with(&app, &t, &board, "In Progress", 3, "hard").await;
    let to = col(&board, "In Progress");
    let doing = status_id(&app, &t.admin, "RACE", "In Progress").await;
    let responses = join_all((1..=12).map(|n| {
        let key = format!("RACE-{n}");
        let move_body = json!({ "issue": key, "to_column": to });
        let patch_body = json!({ "status_id": doing });
        let app = &app;
        let t = &t;
        let board = &board;
        async move {
            if n % 2 == 0 {
                mv(app, &t.member, board, move_body).await
            } else {
                app.patch(&format!("/api/v1/issues/{key}"))
                    .token(&t.member)
                    .json(patch_body)
                    .send()
                    .await
            }
        }
    }))
    .await;
    let codes: Vec<u16> = responses.iter().map(|r| r.status.as_u16()).collect();
    let ok = codes.iter().filter(|c| **c == 200).count();
    let full = codes.iter().filter(|c| **c == 409).count();
    assert_eq!((ok, full), (3, 9), "{codes:?}");
    let v = view(&app, &t.member, &board).await;
    assert_eq!(keys_in(&v, "In Progress").len(), 3);
    assert_eq!(column_view(&v, "In Progress")["wip"], "at_limit");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn boards_can_keep_their_own_card_order(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "ORD").await;
    for s in ["a", "b", "c"] {
        issue(&app, &t.member, "ORD", s).await;
    }
    let own = create_board(
        &app,
        &t.admin,
        "ORD",
        json!({ "name": "Own", "kind": "kanban", "ordering": "board" }),
    )
    .await;
    let shared = kanban(&app, &t).await;
    let topic = format!("project:{}", t.id());
    let mut rx = app.state.events.subscribe();
    drain(&app, &mut rx, &topic).await;
    let res = app
        .post(&format!("/api/v1/boards/{}/rank", id(&own)))
        .token(&t.member)
        .json(json!({ "issues": ["ORD-3", "ORD-2"], "before": "ORD-1" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json.as_array().unwrap().len(), 2);
    assert_eq!(
        keys_in(&view(&app, &t.member, &own).await, "To Do"),
        ["ORD-3", "ORD-2", "ORD-1"]
    );
    // The project order (and other boards) are untouched.
    assert_eq!(
        keys_in(&view(&app, &t.member, &shared).await, "To Do"),
        ["ORD-1", "ORD-2", "ORD-3"]
    );
    let events = drain(&app, &mut rx, &topic).await;
    assert_eq!(kinds(&events), ["board.reranked"]);
    assert_eq!(events[0].data["board_id"], id(&own));

    // A new issue has no board rank yet: it sorts last, and can be an anchor.
    issue(&app, &t.member, "ORD", "d").await;
    drain(&app, &mut rx, &topic).await;
    let v = view(&app, &t.member, &own).await;
    assert_eq!(keys_in(&v, "To Do"), ["ORD-3", "ORD-2", "ORD-1", "ORD-4"]);
    let res = mv(
        &app,
        &t.member,
        &own,
        json!({ "issue": "ORD-3", "to_column": col(&own, "To Do"), "after": "ORD-4" }),
    )
    .await;
    res.assert_status(200);
    assert!(rank::is_valid(res.json["card"]["rank"].as_str().unwrap()));
    assert_eq!(
        keys_in(&view(&app, &t.member, &own).await, "To Do"),
        ["ORD-2", "ORD-1", "ORD-4", "ORD-3"]
    );
    let events = drain(&app, &mut rx, &topic).await;
    assert_eq!(kinds(&events), ["board.card_moved"]);
    assert_eq!(events[0].data["rank_scope"], "board");
    assert_eq!(events[0].data["fields"], json!(["rank"]));

    // Project-ordered boards rank through the project rank.
    let res = app
        .post(&format!("/api/v1/boards/{}/rank", id(&shared)))
        .token(&t.member)
        .json(json!({ "issues": ["ORD-4"], "after": "ORD-1" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        keys_in(&view(&app, &t.member, &shared).await, "To Do"),
        ["ORD-1", "ORD-4", "ORD-2", "ORD-3"]
    );
    assert_eq!(
        kinds(&drain(&app, &mut rx, &topic).await),
        ["issues.reranked"]
    );
    let bad = app
        .post(&format!("/api/v1/boards/{}/rank", id(&shared)))
        .token(&t.member)
        .json(json!({ "issues": ["ORD-4"], "after": "ORD-4" }))
        .send()
        .await;
    assert_invalid(&bad, "issues");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn board_ranks_respace_locally_when_a_gap_is_full(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "GAP").await;
    for s in ["a", "b", "c"] {
        issue(&app, &t.member, "GAP", s).await;
    }
    let own = create_board(
        &app,
        &t.admin,
        "GAP",
        json!({ "name": "Own", "kind": "kanban", "ordering": "board" }),
    )
    .await;
    for (n, r) in [(1, 5u64), (2, 6), (3, 7)] {
        sqlx::query("UPDATE board_ranks SET rank = $1 WHERE issue_id = (SELECT id FROM issues WHERE number = $2 AND project_id = $3)")
            .bind(rank::encode(r))
            .bind(n)
            .bind(Uuid::parse_str(t.id()).unwrap())
            .execute(app.db())
            .await
            .unwrap();
    }
    for _ in 0..20 {
        let res = mv(
            &app,
            &t.member,
            &own,
            json!({ "issue": "GAP-3", "to_column": col(&own, "To Do"), "after": "GAP-1" }),
        )
        .await;
        res.assert_status(200);
        let res = mv(
            &app,
            &t.member,
            &own,
            json!({ "issue": "GAP-2", "to_column": col(&own, "To Do"), "after": "GAP-1" }),
        )
        .await;
        res.assert_status(200);
    }
    assert_eq!(
        keys_in(&view(&app, &t.member, &own).await, "To Do"),
        ["GAP-1", "GAP-2", "GAP-3"]
    );
}

// ------------------------------------------------------------------ sprints

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sprint_state_machine(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SM").await;
    issue(&app, &t.member, "SM", "a").await;
    let board = scrum(&app, &t).await;
    let s1 = sprint(&app, &t.admin, &board, json!({ "goal": "Ship it" })).await;
    s1.assert_status(201);
    assert_eq!(s1.json["name"], "Sprint 1");
    assert_eq!(s1.json["state"], "future");
    let s1 = id(&s1.json);
    let s2 = id(&sprint(&app, &t.admin, &board, json!({ "name": "Two" }))
        .await
        .json);
    assert_invalid(
        &sprint(&app, &t.admin, &board, json!({ "name": "" })).await,
        "name",
    );
    assert_invalid(
        &sprint(
            &app,
            &t.admin,
            &board,
            json!({ "start_date": "2026-02-10", "end_date": "2026-02-01" }),
        )
        .await,
        "end_date",
    );

    // future -> closed is not allowed; starting needs an end date.
    sprint_action(&app, &t.admin, &s1, "complete", json!({}))
        .await
        .assert_status(409);
    assert_invalid(
        &sprint_action(&app, &t.admin, &s1, "start", json!({})).await,
        "end_date",
    );
    add_to_sprint(&app, &t.member, &s1, &["SM-1"])
        .await
        .assert_status(200);
    let res = sprint_action(
        &app,
        &t.admin,
        &s1,
        "start",
        json!({ "start_date": "2026-02-02", "end_date": "2026-02-13" }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["state"], "active");
    assert_eq!(res.json["snapshot"]["committed_count"], 1);
    sprint_action(
        &app,
        &t.admin,
        &s1,
        "start",
        json!({ "end_date": "2026-02-13" }),
    )
    .await
    .assert_status(409);
    // One active sprint per board, unless parallel sprints are allowed.
    let res = sprint_action(
        &app,
        &t.admin,
        &s2,
        "start",
        json!({ "end_date": "2099-02-13" }),
    )
    .await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("Sprint 1"));
    let s = app
        .delete(&format!("/api/v1/sprints/{s1}"))
        .token(&t.admin)
        .send()
        .await;
    s.assert_status(409);
    app.patch(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .json(json!({ "allow_parallel_sprints": true }))
        .send()
        .await
        .assert_status(200);
    sprint_action(
        &app,
        &t.admin,
        &s2,
        "start",
        json!({ "end_date": "2099-02-13" }),
    )
    .await
    .assert_status(200);
    let res = app
        .patch(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .json(json!({ "allow_parallel_sprints": false }))
        .send()
        .await;
    assert_invalid(&res, "allow_parallel_sprints");
    let v = view(&app, &t.member, &board).await;
    assert_eq!(v["sprints"].as_array().unwrap().len(), 2);
    assert_eq!(keys_in(&v, "To Do"), ["SM-1"]);

    // active -> closed, then nothing more.
    sprint_action(&app, &t.admin, &s2, "complete", json!({}))
        .await
        .assert_status(200);
    let res = sprint_action(
        &app,
        &t.admin,
        &s1,
        "complete",
        json!({ "move_incomplete_to": "backlog" }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["state"], "closed");
    sprint_action(&app, &t.admin, &s1, "complete", json!({}))
        .await
        .assert_status(409);
    sprint_action(&app, &t.admin, &s1, "start", json!({}))
        .await
        .assert_status(409);
    add_to_sprint(&app, &t.member, &s1, &["SM-1"])
        .await
        .assert_status(409);
    let patch = |body: Value| {
        app.patch(&format!("/api/v1/sprints/{s1}"))
            .token(&t.admin)
            .json(body)
            .send()
    };
    patch(json!({ "end_date": "2026-03-01" }))
        .await
        .assert_status(409);
    let res = patch(json!({ "name": "Renamed" })).await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "Renamed");
    assert_invalid(
        &sprint_action(
            &app,
            &t.admin,
            &s1,
            "complete",
            json!({ "move_incomplete_to": "space" }),
        )
        .await,
        "move_incomplete_to",
    );

    // Deleting a future sprint returns its issues to the backlog.
    let s3 = id(&sprint(&app, &t.admin, &board, json!({})).await.json);
    add_to_sprint(&app, &t.member, &s3, &["SM-1"])
        .await
        .assert_status(200);
    app.delete(&format!("/api/v1/sprints/{s3}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let backlog = app
        .get(&format!("/api/v1/boards/{}/backlog", id(&board)))
        .token(&t.viewer)
        .send()
        .await;
    backlog.assert_status(200);
    assert_eq!(backlog.json["backlog"]["items"][0]["key"], "SM-1");
    app.get(&format!("/api/v1/sprints/{s3}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn completing_a_sprint_carries_unfinished_work_over(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "CO").await;
    let done = status_id(&app, &t.admin, "CO", "Done").await;
    for (s, e) in [("a", 3), ("b", 5), ("c", 8), ("d", 1)] {
        create_issue(
            &app,
            &t.member,
            "CO",
            json!({ "summary": s, "estimate": e }),
        )
        .await;
    }
    let board = scrum(&app, &t).await;
    let s1 = id(&sprint(&app, &t.admin, &board, json!({})).await.json);
    add_to_sprint(&app, &t.member, &s1, &["CO-1", "CO-2", "CO-3"])
        .await
        .assert_status(200);
    let started = sprint_action(
        &app,
        &t.admin,
        &s1,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await;
    assert_eq!(started.json["snapshot"]["committed_points"], 16.0);
    // Scope change mid-sprint, and some work done.
    add_to_sprint(&app, &t.member, &s1, &["CO-4"])
        .await
        .assert_status(200);
    for k in ["CO-1", "CO-4"] {
        app.patch(&format!("/api/v1/issues/{k}"))
            .token(&t.member)
            .json(json!({ "status_id": done }))
            .send()
            .await
            .assert_status(200);
    }
    let topic = format!("project:{}", t.id());
    let mut rx = app.state.events.subscribe();
    drain(&app, &mut rx, &topic).await;
    let res = sprint_action(
        &app,
        &t.admin,
        &s1,
        "complete",
        json!({ "move_incomplete_to": "next" }),
    )
    .await;
    res.assert_status(200);
    let snap = &res.json["snapshot"];
    assert_eq!(snap["committed_count"], 3);
    assert_eq!(snap["completed_count"], 2);
    assert_eq!(snap["completed_points"], 4.0);
    assert_eq!(snap["incomplete_count"], 2);
    assert_eq!(snap["incomplete_points"], 13.0);
    let next = snap["issues"]["moved_to"].as_str().unwrap().to_owned();
    let events = drain(&app, &mut rx, &topic).await;
    assert_eq!(kinds(&events), ["sprint.created", "sprint.completed"]);
    assert_eq!(events[1].data["moved_to"], next);

    let n = app
        .get(&format!("/api/v1/sprints/{next}"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(n.json["name"], "Sprint 2");
    assert_eq!(n.json["state"], "future");
    assert_eq!(n.json["issue_count"], 2);
    assert_eq!(n.json["points"], 13.0);
    // The move is in the issue's history.
    let hist = app
        .get("/api/v1/issues/CO-2/activity")
        .token(&t.viewer)
        .send()
        .await;
    let sprint_changes: Vec<&Value> = hist.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["field"] == "sprint")
        .collect();
    assert_eq!(sprint_changes.len(), 2);
    assert_eq!(sprint_changes[1]["old"]["id"], s1);
    assert_eq!(sprint_changes[1]["new"]["id"], next);

    // Carry over to the backlog, or to a chosen sprint.
    sprint_action(
        &app,
        &t.admin,
        &next,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await
    .assert_status(200);
    let s3 = id(&sprint(&app, &t.admin, &board, json!({ "name": "Later" }))
        .await
        .json);
    let res = sprint_action(
        &app,
        &t.admin,
        &next,
        "complete",
        json!({ "move_incomplete_to": s3 }),
    )
    .await;
    res.assert_status(200);
    let later = app
        .get(&format!("/api/v1/sprints/{s3}"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(later.json["issue_count"], 2);
    sprint_action(
        &app,
        &t.admin,
        &s3,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await
    .assert_status(200);
    sprint_action(
        &app,
        &t.admin,
        &s3,
        "complete",
        json!({ "move_incomplete_to": "backlog" }),
    )
    .await
    .assert_status(200);
    let backlog = app
        .get(&format!("/api/v1/boards/{}/backlog", id(&board)))
        .token(&t.viewer)
        .send()
        .await;
    let keys: Vec<&str> = backlog.json["backlog"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["CO-2", "CO-3"], "done issues leave the backlog");
    assert_eq!(backlog.json["sprints"], json!([]));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn backlog_and_current_sprint_hook(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BL").await;
    for s in ["a", "b", "c", "d"] {
        issue(&app, &t.member, "BL", s).await;
    }
    let board = scrum(&app, &t).await;
    let s1 = id(&sprint(&app, &t.admin, &board, json!({})).await.json);
    // Add in a chosen position, atomically.
    let res = app
        .post(&format!("/api/v1/sprints/{s1}/issues"))
        .token(&t.member)
        .json(json!({ "issues": ["BL-4", "BL-3"], "before": "BL-1" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["issue_count"], 2);
    let backlog = app
        .get(&format!("/api/v1/boards/{}/backlog", id(&board)))
        .token(&t.viewer)
        .send()
        .await;
    let sprint_keys: Vec<&str> = backlog.json["sprints"][0]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(sprint_keys, ["BL-4", "BL-3"]);
    let keys: Vec<&str> = backlog.json["backlog"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["BL-1", "BL-2"]);
    // Remove (ignores issues not in the sprint).
    let res = app
        .post(&format!("/api/v1/sprints/{s1}/issues/remove"))
        .token(&t.member)
        .json(json!({ "issues": ["BL-3", "BL-1"] }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["issue_count"], 1);
    assert_invalid(
        &add_to_sprint(&app, &t.member, &s1, &["NOPE-1"]).await,
        "issues",
    );
    assert_invalid(&add_to_sprint(&app, &t.member, &s1, &[]).await, "issues");

    // currentSprint() for search.
    let project = Uuid::parse_str(t.id()).unwrap();
    assert_eq!(
        sprints::current_sprint_ids(app.db(), t.viewer.id, None)
            .await
            .unwrap(),
        Vec::<Uuid>::new()
    );
    sprint_action(
        &app,
        &t.admin,
        &s1,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await
    .assert_status(200);
    let s1_id = Uuid::parse_str(&s1).unwrap();
    assert_eq!(
        sprints::current_sprint_ids(app.db(), t.viewer.id, Some(project))
            .await
            .unwrap(),
        [s1_id]
    );
    assert_eq!(
        sprints::current_sprint_ids(app.db(), t.outsider.id, None)
            .await
            .unwrap(),
        Vec::<Uuid>::new()
    );
}

// ------------------------------------------------------------------ reports

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .expect("timestamp")
        .with_timezone(&Utc)
}

async fn history(db: &PgPool, issue: Uuid, when: &str, field: &str, old: Value, new: Value) {
    sqlx::query(
        "INSERT INTO issue_history (issue_id, at, field, old_value, new_value) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(issue)
    .bind(at(when))
    .bind(field)
    .bind(old)
    .bind(new)
    .execute(db)
    .await
    .expect("insert history");
}

/// The hand-computed fixture of the report tests (see the comments in
/// `reports_match_hand_computed_fixtures`). History is written directly with
/// explicit timestamps, exactly like an import.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn reports_match_hand_computed_fixtures(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "REP").await;
    let db = app.db().clone();
    let st = |name: &str, id: &str, cat: &str| json!({ "id": id, "name": name, "category": cat, "color": "#000000" });
    let todo_id = status_id(&app, &t.admin, "REP", "To Do").await;
    let doing_id = status_id(&app, &t.admin, "REP", "In Progress").await;
    let done_id = status_id(&app, &t.admin, "REP", "Done").await;
    let todo = st("To Do", &todo_id, "todo");
    let doing = st("In Progress", &doing_id, "in_progress");
    let done = st("Done", &done_id, "done");
    // A 3 pts, B 5, C 5 -> 8 (re-estimated), D 2 (added mid-sprint).
    let mut ids = Vec::new();
    for (s, status, est) in [
        ("A", &done_id, 3),
        ("B", &done_id, 5),
        ("C", &doing_id, 8),
        ("D", &done_id, 2),
    ] {
        let i = create_issue(
            &app,
            &t.member,
            "REP",
            json!({ "summary": s, "status_id": status, "estimate": est }),
        )
        .await;
        ids.push(Uuid::parse_str(&id(&i)).unwrap());
    }
    sqlx::query("DELETE FROM issue_history WHERE issue_id = ANY($1)")
        .bind(&ids)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE issues SET created_at = $2 WHERE id = ANY($1)")
        .bind(&ids)
        .bind(at("2026-01-01T00:00:00Z"))
        .execute(&db)
        .await
        .unwrap();
    let board = scrum(&app, &t).await;
    let board_id = Uuid::parse_str(&id(&board)).unwrap();
    let sprint_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sprints (id, board_id, project_id, number, name, state, start_date, end_date,
                              started_at, completed_at)
         VALUES ($1, $2, $3, 1, 'Imported', 'closed', '2026-01-05', '2026-01-09', $4, $5)",
    )
    .bind(sprint_id)
    .bind(board_id)
    .bind(Uuid::parse_str(t.id()).unwrap())
    .bind(at("2026-01-05T09:00:00Z"))
    .bind(at("2026-01-09T17:00:00Z"))
    .execute(&db)
    .await
    .unwrap();
    let sp = json!({ "id": sprint_id, "name": "Imported" });
    let (a, b, c, d) = (ids[0], ids[1], ids[2], ids[3]);
    for i in [a, b, c] {
        history(
            &db,
            i,
            "2026-01-04T12:00:00Z",
            "sprint",
            Value::Null,
            sp.clone(),
        )
        .await;
    }
    history(
        &db,
        d,
        "2026-01-06T10:00:00Z",
        "sprint",
        Value::Null,
        sp.clone(),
    )
    .await;
    history(
        &db,
        a,
        "2026-01-05T10:00:00Z",
        "status",
        todo.clone(),
        doing.clone(),
    )
    .await;
    history(
        &db,
        a,
        "2026-01-06T15:00:00Z",
        "status",
        doing.clone(),
        done.clone(),
    )
    .await;
    history(
        &db,
        b,
        "2026-01-08T11:00:00Z",
        "status",
        todo.clone(),
        done.clone(),
    )
    .await;
    history(
        &db,
        c,
        "2026-01-07T09:00:00Z",
        "status",
        todo.clone(),
        doing.clone(),
    )
    .await;
    history(
        &db,
        c,
        "2026-01-07T08:00:00Z",
        "estimate",
        json!(5),
        json!(8),
    )
    .await;
    history(
        &db,
        d,
        "2026-01-09T12:00:00Z",
        "status",
        todo.clone(),
        done.clone(),
    )
    .await;
    // Completion carried C over to the backlog.
    history(
        &db,
        c,
        "2026-01-09T17:00:00Z",
        "sprint",
        sp.clone(),
        Value::Null,
    )
    .await;

    // Burndown (points), end of each UTC day:
    //   01-05: scope A3+B5+C5 = 13, done 0           -> remaining 13
    //   01-06: + D2 = 15, A done 3                    -> 12
    //   01-07: C re-estimated to 8: 18, done 3        -> 15
    //   01-08: B done: 8                              -> 10
    //   01-09 (until completion 17:00): D done: 10    -> 8
    // Ideal: 13 over 4 days.
    let res = app
        .get(&format!("/api/v1/sprints/{sprint_id}/burndown"))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["committed"], 13.0);
    let remaining: Vec<f64> = res.json["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["remaining"].as_f64().unwrap())
        .collect();
    assert_eq!(remaining, [13.0, 12.0, 15.0, 10.0, 8.0]);
    let ideal: Vec<f64> = res.json["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["ideal"].as_f64().unwrap())
        .collect();
    assert_eq!(ideal, [13.0, 9.75, 6.5, 3.25, 0.0]);
    assert_eq!(res.json["points"][0]["date"], "2026-01-05");

    let res = app
        .get(&format!("/api/v1/sprints/{sprint_id}/burnup?unit=count"))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let pairs: Vec<(f64, f64)> = res.json["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["scope"].as_f64().unwrap(),
                p["completed"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        [(3.0, 0.0), (4.0, 1.0), (4.0, 1.0), (4.0, 2.0), (4.0, 3.0)]
    );
    assert_invalid(
        &app.get(&format!("/api/v1/sprints/{sprint_id}/burnup?unit=hours"))
            .token(&t.viewer)
            .send()
            .await,
        "unit",
    );

    // Velocity: no snapshot (imported), so replayed: committed 13, completed A3+B5+D2.
    let res = app
        .get(&format!("/api/v1/boards/{board_id}/velocity"))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let v = &res.json["sprints"][0];
    assert_eq!(
        (
            v["committed_points"].as_f64(),
            v["completed_points"].as_f64()
        ),
        (Some(13.0), Some(10.0))
    );
    assert_eq!(
        (v["committed_count"].as_i64(), v["completed_count"].as_i64()),
        (Some(3), Some(3))
    );
    assert_eq!(res.json["average_completed_points"], 10.0);
    assert_invalid(
        &app.get(&format!("/api/v1/boards/{board_id}/velocity?sprints=0"))
            .token(&t.viewer)
            .send()
            .await,
        "sprints",
    );

    // CFD, end of each day 01-05..01-09.
    let res = app
        .get(&format!(
            "/api/v1/boards/{board_id}/cfd?from=2026-01-05&to=2026-01-09"
        ))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let series: Vec<(String, Vec<i64>)> = res.json["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["counts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c.as_i64().unwrap())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        series,
        [
            ("To Do".to_owned(), vec![3, 3, 2, 1, 0]),
            ("In Progress".to_owned(), vec![1, 0, 1, 1, 1]),
            ("In Review".to_owned(), vec![0, 0, 0, 0, 0]),
            ("Done".to_owned(), vec![0, 1, 1, 2, 3]),
        ]
    );
    assert_eq!(res.json["columns"][3]["counts"], json!([0, 1, 1, 2, 3]));
    assert_eq!(res.json["dates"].as_array().unwrap().len(), 5);
    assert_invalid(
        &app.get(&format!(
            "/api/v1/boards/{board_id}/cfd?from=2026-01-09&to=2026-01-05"
        ))
        .token(&t.viewer)
        .send()
        .await,
        "from",
    );
    assert_invalid(
        &app.get(&format!(
            "/api/v1/boards/{board_id}/cfd?from=2024-01-01&to=2026-01-05"
        ))
        .token(&t.viewer)
        .send()
        .await,
        "from",
    );

    // Cycle/lead time (hours). Lead: A 135, B 179, D 204. Cycle: A 29; B and
    // D went straight from To Do to Done, so they have no cycle time.
    let res = app
        .get(&format!(
            "/api/v1/boards/{board_id}/cycle-time?from=2026-01-01&to=2026-01-10"
        ))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let lead = &res.json["lead_time"];
    assert_eq!(lead["count"], 3);
    assert_eq!(res.json["issue_count"], 3);
    assert_eq!(
        (
            lead["p50"].as_f64(),
            lead["p75"].as_f64(),
            lead["p95"].as_f64()
        ),
        (Some(179.0), Some(204.0), Some(204.0))
    );
    assert_eq!(lead["mean"], 172.67);
    let cycle = &res.json["cycle_time"];
    assert_eq!(
        (
            cycle["p50"].as_f64(),
            cycle["p75"].as_f64(),
            cycle["mean"].as_f64()
        ),
        (Some(29.0), Some(29.0), Some(29.0))
    );
    assert_eq!(cycle["count"], 1);
    assert_eq!(res.json["issues"][0]["id"], a.to_string());
    assert_eq!(res.json["issues"][0]["cycle_hours"], 29.0);
    let skipped: Vec<_> = res.json["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["cycle_hours"].is_null())
        .collect();
    assert_eq!(skipped.len(), 2);
    // Outside the range: nothing.
    let res = app
        .get(&format!(
            "/api/v1/boards/{board_id}/cycle-time?from=2026-02-01&to=2026-02-10"
        ))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(res.json["lead_time"]["count"], 0);
    assert_eq!(res.json["lead_time"]["p50"], Value::Null);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn velocity_uses_sprint_snapshots(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "VEL").await;
    let done = status_id(&app, &t.admin, "VEL", "Done").await;
    let board = scrum(&app, &t).await;
    for n in 1..=3 {
        create_issue(
            &app,
            &t.member,
            "VEL",
            json!({ "summary": "x", "estimate": n }),
        )
        .await;
        let s = id(&sprint(&app, &t.admin, &board, json!({})).await.json);
        add_to_sprint(&app, &t.member, &s, &[&format!("VEL-{n}")])
            .await
            .assert_status(200);
        sprint_action(
            &app,
            &t.admin,
            &s,
            "start",
            json!({ "end_date": "2099-01-01" }),
        )
        .await
        .assert_status(200);
        if n != 2 {
            app.patch(&format!("/api/v1/issues/VEL-{n}"))
                .token(&t.member)
                .json(json!({ "status_id": done }))
                .send()
                .await
                .assert_status(200);
        }
        sprint_action(&app, &t.admin, &s, "complete", json!({}))
            .await
            .assert_status(200);
    }
    let res = app
        .get(&format!("/api/v1/boards/{}/velocity?sprints=2", id(&board)))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let rows: Vec<(String, f64, f64)> = res.json["sprints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["committed_points"].as_f64().unwrap(),
                s["completed_points"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("Sprint 2".to_owned(), 2.0, 0.0),
            ("Sprint 3".to_owned(), 3.0, 3.0)
        ]
    );
    assert_eq!(res.json["average_completed_points"], 1.5);
    // The live sprint's burndown works before completion too.
    let s = id(&sprint(&app, &t.admin, &board, json!({})).await.json);
    let res = app
        .get(&format!("/api/v1/sprints/{s}/burndown"))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(409);
}

// ------------------------------------------------------------- performance

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn board_view_of_5000_issues_is_fast(pool: PgPool) {
    const N: usize = 5000;
    let app = TestApp::new(pool);
    let t = team(&app, "PERF").await;
    let project = Uuid::parse_str(t.id()).unwrap();
    let statuses: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM statuses WHERE project_id = $1 ORDER BY position")
            .bind(project)
            .fetch_all(app.db())
            .await
            .unwrap();
    let ty: Uuid = Uuid::parse_str(&type_id(&app, &t.admin, "PERF", "Task").await).unwrap();
    let people = [Some(t.admin.id), Some(t.member.id), None];
    let ids: Vec<Uuid> = (0..N).map(|_| Uuid::now_v7()).collect();
    let numbers: Vec<i64> = (1..=i64::try_from(N).unwrap()).collect();
    let st: Vec<Uuid> = (0..N).map(|n| statuses[n % statuses.len()]).collect();
    let assignees: Vec<Option<Uuid>> = (0..N).map(|n| people[n % 3]).collect();
    let estimates: Vec<f64> = (0..N)
        .map(|n| f64::from(u32::try_from(n % 8).unwrap()))
        .collect();
    let summaries: Vec<String> = (0..N)
        .map(|n| format!("Issue number {n} with a realistic summary"))
        .collect();
    sqlx::query(
        "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, assignee_id, estimate, rank, labels)
         SELECT x.id, $1, x.n, $2, x.s, x.summary, x.a, x.e, x.r, ARRAY['backend']
           FROM unnest($3::uuid[], $4::bigint[], $5::uuid[], $6::text[], $7::uuid[], $8::float8[], $9::text[])
                AS x(id, n, s, summary, a, e, r)",
    )
    .bind(project)
    .bind(ty)
    .bind(&ids)
    .bind(&numbers)
    .bind(&st)
    .bind(&summaries)
    .bind(&assignees)
    .bind(&estimates)
    .bind(rank::spread(N))
    .execute(app.db())
    .await
    .unwrap();
    sqlx::query("UPDATE projects SET issue_seq = $2 WHERE id = $1")
        .bind(project)
        .bind(i64::try_from(N).unwrap())
        .execute(app.db())
        .await
        .unwrap();
    sqlx::query("ANALYZE issues")
        .execute(app.db())
        .await
        .unwrap();
    let board = create_board(
        &app,
        &t.admin,
        "PERF",
        json!({ "name": "Big", "kind": "kanban", "swimlanes": "assignee",
                "ordering": "board", "hide_done_after_days": null }),
    )
    .await;
    let path = format!("/api/v1/boards/{}/view", id(&board));
    let first = app.get(&path).token(&t.member).send().await;
    first.assert_status(200);
    assert_eq!(first.json["total"], N);
    // Bounded: at most 200 cards per column, true counts, continuation.
    for c in first.json["columns"].as_array().unwrap() {
        let shown: usize = c["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["cards"].as_array().unwrap().len())
            .sum();
        assert_eq!(shown, 200);
        assert_eq!(c["count"], 1250);
        assert!(c["next_cursor"].is_string());
    }
    // Unchanged: 304 from the ETag.
    let etag = first.header("etag").expect("etag").to_owned();
    let res = app
        .get(&path)
        .token(&t.member)
        .header("if-none-match", &etag)
        .send()
        .await;
    res.assert_status(304);
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..25 {
        let start = Instant::now();
        app.get(&path)
            .token(&t.member)
            .send()
            .await
            .assert_status(200);
        times.push(start.elapsed());
    }
    times.sort();
    let p50 = times[times.len() / 2];
    let p95 = times[(times.len() * 95).div_ceil(100) - 1];
    println!(
        "board view, {N} issues: p50 {p50:?}, p95 {p95:?}, {} KiB",
        first.bytes.len() / 1024
    );
    // A loose bound: the machine is shared and this is a debug build.
    assert!(p95 < Duration::from_secs(3), "p95 {p95:?}");

    // Moves stay quick on a big board (board ordering materialises no rows twice).
    let start = Instant::now();
    let res = mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "PERF-1", "to_column": col(&board, "Done"), "before": "PERF-4" }),
    )
    .await;
    res.assert_status(200);
    println!("move on a {N}-issue board: {:?}", start.elapsed());
}

// ------------------------------------------------------------ round two

fn card_keys(cards: &Value) -> Vec<String> {
    cards
        .as_array()
        .expect("cards")
        .iter()
        .map(|c| c["key"].as_str().expect("key").to_owned())
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn view_is_bounded_with_continuation_and_an_etag(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BND").await;
    for n in 0..5 {
        let assignee = if n < 3 {
            json!(t.member.id)
        } else {
            Value::Null
        };
        create_issue(
            &app,
            &t.member,
            "BND",
            json!({ "summary": format!("s{n}"), "assignee_id": assignee, "estimate": 1 }),
        )
        .await;
    }
    let board = create_board(
        &app,
        &t.admin,
        "BND",
        json!({ "name": "B", "kind": "kanban", "swimlanes": "assignee" }),
    )
    .await;
    let b = id(&board);
    let res = app
        .get(&format!("/api/v1/boards/{b}/view?limit=2"))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let todo = column_view(&res.json, "To Do");
    assert_eq!(
        (todo["count"].as_i64(), todo["points"].as_f64()),
        (Some(5), Some(5.0))
    );
    assert_eq!(res.json["total"], 5);
    assert_eq!(res.json["column_limit"], 2);
    assert_eq!(keys_in(&res.json, "To Do"), ["BND-1", "BND-2"]);
    // Lanes keep true counts, even for cards not returned.
    let lanes: Vec<(String, i64)> = todo["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["lane"].as_str().unwrap().to_owned(),
                l["count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        lanes,
        [(t.member.id.to_string(), 3), ("none".to_owned(), 2)]
    );
    assert_eq!(res.json["lanes"][1]["count"], 2);
    // Continue the column, then a lane cell.
    let cursor = todo["next_cursor"].as_str().unwrap();
    let todo_id = col(&board, "To Do");
    let page = app
        .get(&format!(
            "/api/v1/boards/{b}/columns/{todo_id}/cards?cursor={cursor}&limit=2"
        ))
        .token(&t.viewer)
        .send()
        .await;
    page.assert_status(200);
    assert_eq!(card_keys(&page.json["items"]), ["BND-3", "BND-4"]);
    let next = page.json["next_cursor"].as_str().unwrap();
    let page = app
        .get(&format!(
            "/api/v1/boards/{b}/columns/{todo_id}/cards?cursor={next}"
        ))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(card_keys(&page.json["items"]), ["BND-5"]);
    assert_eq!(page.json["next_cursor"], Value::Null);
    let cell_cursor = todo["lanes"][0]["next_cursor"].as_str().unwrap();
    let page = app
        .get(&format!(
            "/api/v1/boards/{b}/columns/{todo_id}/cards?lane={}&cursor={cell_cursor}",
            t.member.id
        ))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(card_keys(&page.json["items"]), ["BND-3"]);
    let page = app
        .get(&format!(
            "/api/v1/boards/{b}/columns/{todo_id}/cards?lane=none"
        ))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(card_keys(&page.json["items"]), ["BND-4", "BND-5"]);
    app.get(&format!(
        "/api/v1/boards/{b}/columns/{}/cards",
        Uuid::now_v7()
    ))
    .token(&t.viewer)
    .send()
    .await
    .assert_status(404);
    assert_invalid(
        &app.get(&format!("/api/v1/boards/{b}/view?limit=0"))
            .token(&t.viewer)
            .send()
            .await,
        "limit",
    );
    assert_invalid(
        &app.get(&format!(
            "/api/v1/boards/{b}/columns/{todo_id}/cards?cursor=garbage"
        ))
        .token(&t.viewer)
        .send()
        .await,
        "cursor",
    );

    // ETag: 304 while nothing changes; a move changes it.
    let res = app
        .get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.viewer)
        .send()
        .await;
    let etag = res.header("etag").unwrap().to_owned();
    assert!(etag.starts_with("W/\""));
    let again = app
        .get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.viewer)
        .header("if-none-match", &etag)
        .send()
        .await;
    again.assert_status(304);
    assert_eq!(again.header("etag"), Some(etag.as_str()));
    mv(
        &app,
        &t.member,
        &board,
        json!({ "issue": "BND-5", "to_column": col(&board, "Done") }),
    )
    .await
    .assert_status(200);
    let changed = app
        .get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.viewer)
        .header("if-none-match", &etag)
        .send()
        .await;
    changed.assert_status(200);
    assert_ne!(changed.header("etag"), Some(etag.as_str()));
    // Renaming what lookups show (a status, an assignee) changes it too.
    let path = format!("/api/v1/boards/{b}/view");
    let e1 = current_etag(&app, &t.viewer, &path).await;
    let todo_status = status_id(&app, &t.admin, "BND", "To Do").await;
    app.patch(&format!("/api/v1/projects/BND/statuses/{todo_status}"))
        .token(&t.admin)
        .json(json!({ "name": "Backlog" }))
        .send()
        .await
        .assert_status(200);
    let e2 = current_etag(&app, &t.viewer, &path).await;
    assert_ne!(e1, e2, "status rename");
    app.set_names(t.member.id, &t.member.username, "Renamed")
        .await;
    assert_ne!(
        e2,
        current_etag(&app, &t.viewer, &path).await,
        "assignee rename"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn backlog_pages_its_unsprinted_issues(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BLP").await;
    for n in 0..5 {
        issue(&app, &t.member, "BLP", &format!("b{n}")).await;
    }
    let board = scrum(&app, &t).await;
    let s = id(&sprint(&app, &t.member, &board, json!({})).await.json);
    add_to_sprint(&app, &t.member, &s, &["BLP-1"])
        .await
        .assert_status(200);
    let path = format!("/api/v1/boards/{}/backlog", id(&board));
    let first = app
        .get(&format!("{path}?limit=2"))
        .token(&t.viewer)
        .send()
        .await;
    first.assert_status(200);
    assert_eq!(
        card_keys(&first.json["backlog"]["items"]),
        ["BLP-2", "BLP-3"]
    );
    assert_eq!(first.json["backlog"]["total"], 4);
    assert_eq!(card_keys(&first.json["sprints"][0]["cards"]), ["BLP-1"]);
    let cursor = first.json["backlog"]["next_cursor"].as_str().unwrap();
    let second = app
        .get(&format!("{path}?limit=2&cursor={cursor}"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(
        card_keys(&second.json["backlog"]["items"]),
        ["BLP-4", "BLP-5"]
    );
    assert_eq!(second.json["backlog"]["next_cursor"], Value::Null);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sprint_scope_respects_filters_and_other_boards(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SCP").await;
    create_issue(
        &app,
        &t.member,
        "SCP",
        json!({ "summary": "a", "labels": ["team-a"] }),
    )
    .await;
    issue(&app, &t.member, "SCP", "unlabelled").await;
    let a = create_board(
        &app,
        &t.admin,
        "SCP",
        json!({ "name": "A", "kind": "scrum", "filter": { "labels": ["team-a"] } }),
    )
    .await;
    let other = scrum(&app, &t).await;
    let sa = id(&sprint(&app, &t.member, &a, json!({})).await.json);
    let res = add_to_sprint(&app, &t.member, &sa, &["SCP-2"]).await;
    assert_invalid(&res, "issues");
    assert!(
        res.json["errors"]["issues"][0]
            .as_str()
            .unwrap()
            .contains("SCP-2")
    );
    add_to_sprint(&app, &t.member, &sa, &["SCP-1"])
        .await
        .assert_status(200);
    sprint_action(
        &app,
        &t.member,
        &sa,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await
    .assert_status(200);
    // Taking an issue from another board's active sprint needs force.
    let so = id(&sprint(&app, &t.member, &other, json!({})).await.json);
    let res = add_to_sprint(&app, &t.member, &so, &["SCP-1"]).await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("Sprint 1"));
    let res = app
        .post(&format!("/api/v1/sprints/{so}/issues"))
        .token(&t.member)
        .json(json!({ "issues": ["SCP-1"], "force": true }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["issue_count"], 1);
    // A board with an active sprint cannot be deleted.
    let res = app
        .delete(&format!("/api/v1/boards/{}", id(&a)))
        .token(&t.admin)
        .send()
        .await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("active"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn column_layout_uses_if_match_and_status_deletes_announce_changes(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "VER").await;
    let board = kanban(&app, &t).await;
    let layout: Vec<Value> = board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| json!({ "id": c["id"], "name": c["name"], "status_ids": c["status_ids"] }))
        .collect();
    let put = |version: &str| {
        app.put(&format!("/api/v1/boards/{}/columns", id(&board)))
            .token(&t.admin)
            .header("if-match", version)
            .json(json!({ "columns": layout.clone() }))
            .send()
    };
    let res = put("\"1\"").await;
    res.assert_status(200);
    assert_eq!(res.json["version"], 2);
    let res = put("\"1\"").await;
    res.assert_status(409);
    assert!(res.json["detail"].as_str().unwrap().contains("version 2"));
    put("garbage").await.assert_status(400);
    // GET returns the version as an ETag, usable as If-Match.
    let got = app
        .get(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(got.header("etag"), Some("\"2\""));
    let res = put(got.header("etag").unwrap()).await;
    res.assert_status(200);
    assert_eq!(res.header("etag"), Some("\"3\""));
    // `If-Match: *` matches any version.
    let res = put("*").await;
    res.assert_status(200);
    assert_eq!(res.header("etag"), Some("\"4\""));

    let topic = format!("project:{}", t.id());
    let mut rx = app.state.events.subscribe();
    drain(&app, &mut rx, &topic).await;
    // A column change says who made it (editors name them in a conflict).
    put("*").await.assert_status(200);
    let events = drain(&app, &mut rx, &topic).await;
    let saved = events
        .iter()
        .find(|e| e.kind == "board.updated")
        .expect("board.updated");
    assert_eq!(saved.data["actor_id"], t.admin.id.to_string());
    let review = status_id(&app, &t.admin, "VER", "In Review").await;
    app.delete(&format!("/api/v1/projects/VER/statuses/{review}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let events = drain(&app, &mut rx, &topic).await;
    let updated: Vec<&Event> = events
        .iter()
        .filter(|e| e.kind == "board.updated")
        .collect();
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].data["id"], id(&board));
    let after = app
        .get(&format!("/api/v1/boards/{}", id(&board)))
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(after.json["version"], 6);
    assert_eq!(after.json["columns"][2]["status_ids"], json!([]));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ideal_line_starts_from_work_left_at_the_start(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "IDL").await;
    let done = status_id(&app, &t.admin, "IDL", "Done").await;
    create_issue(
        &app,
        &t.member,
        "IDL",
        json!({ "summary": "a", "estimate": 3, "status_id": done }),
    )
    .await;
    create_issue(
        &app,
        &t.member,
        "IDL",
        json!({ "summary": "b", "estimate": 5 }),
    )
    .await;
    let board = scrum(&app, &t).await;
    let s = id(&sprint(&app, &t.member, &board, json!({})).await.json);
    add_to_sprint(&app, &t.member, &s, &["IDL-1", "IDL-2"])
        .await
        .assert_status(200);
    let today = Utc::now().date_naive();
    sprint_action(
        &app,
        &t.member,
        &s,
        "start",
        json!({ "start_date": today, "end_date": today + chrono::Duration::days(4) }),
    )
    .await
    .assert_status(200);
    let res = app
        .get(&format!("/api/v1/sprints/{s}/burndown?tz=UTC"))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["committed"], 8.0);
    assert_eq!(res.json["committed_remaining"], 5.0);
    assert_eq!(res.json["points"][0]["ideal"], 5.0);
    assert_eq!(res.json["time_zone"], "UTC");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn cfd_matches_unknown_statuses_by_name_or_category(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "CFX").await;
    let i = issue(&app, &t.member, "CFX", "imported").await;
    let issue_id = Uuid::parse_str(&id(&i)).unwrap();
    // History from an imported copy: other status ids, same names/categories.
    let old =
        json!({ "id": Uuid::now_v7(), "name": "TO DO", "category": "todo", "color": "#000000" });
    let new =
        json!({ "id": Uuid::now_v7(), "name": "Finished", "category": "done", "color": "#000000" });
    history(
        app.db(),
        issue_id,
        "2026-01-02T12:00:00Z",
        "status",
        old,
        new,
    )
    .await;
    sqlx::query("UPDATE issues SET created_at = '2026-01-01T00:00:00Z' WHERE id = $1")
        .bind(issue_id)
        .execute(app.db())
        .await
        .unwrap();
    let board = kanban(&app, &t).await;
    let res = app
        .get(&format!(
            "/api/v1/boards/{}/cfd?from=2026-01-01&to=2026-01-02",
            id(&board)
        ))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    let series: Vec<(String, Vec<i64>)> = res.json["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["counts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c.as_i64().unwrap())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        series,
        [
            ("To Do".to_owned(), vec![1, 0]),
            ("In Progress".to_owned(), vec![0, 0]),
            ("In Review".to_owned(), vec![0, 0]),
            ("Done".to_owned(), vec![0, 1]),
        ],
        "no extra series for the imported ids"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn reports_follow_the_time_zone(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "TZ").await;
    let board = scrum(&app, &t).await;
    let a = create_issue(
        &app,
        &t.member,
        "TZ",
        json!({ "summary": "a", "estimate": 2 }),
    )
    .await;
    let a = Uuid::parse_str(&id(&a)).unwrap();
    sqlx::query("UPDATE issues SET created_at = '2026-01-01T00:00:00Z'")
        .execute(app.db())
        .await
        .unwrap();
    let sprint_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sprints (id, board_id, project_id, number, name, state, start_date, end_date,
                              started_at, completed_at)
         VALUES ($1, $2, $3, 1, 'Late', 'closed', '2026-01-05', '2026-01-06', $4, $5)",
    )
    .bind(sprint_id)
    .bind(Uuid::parse_str(&id(&board)).unwrap())
    .bind(Uuid::parse_str(t.id()).unwrap())
    .bind(at("2026-01-05T09:00:00Z"))
    .bind(at("2026-01-07T17:00:00Z"))
    .execute(app.db())
    .await
    .unwrap();
    let st = |name: &str, cat: &str| json!({ "id": Uuid::now_v7(), "name": name, "category": cat });
    history(
        app.db(),
        a,
        "2026-01-04T00:00:00Z",
        "sprint",
        Value::Null,
        json!({ "id": sprint_id, "name": "Late" }),
    )
    .await;
    // Done at 20:00 UTC on the 5th: already the 6th in Tokyo (UTC+9).
    history(
        app.db(),
        a,
        "2026-01-05T20:00:00Z",
        "status",
        st("To Do", "todo"),
        st("Done", "done"),
    )
    .await;
    let remaining = |res: &TestResponse| -> Vec<Option<f64>> {
        res.json["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["remaining"].as_f64())
            .collect()
    };
    let utc = app
        .get(&format!("/api/v1/sprints/{sprint_id}/burndown?tz=UTC"))
        .token(&t.viewer)
        .send()
        .await;
    utc.assert_status(200);
    // Completed late (the 7th): the series runs to the completion date.
    assert_eq!(remaining(&utc), [Some(0.0), Some(0.0), Some(0.0)]);
    let tokyo = app
        .get(&format!(
            "/api/v1/sprints/{sprint_id}/burndown?tz=Asia/Tokyo"
        ))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(tokyo.json["time_zone"], "Asia/Tokyo");
    assert_eq!(
        remaining(&tokyo),
        [Some(2.0), Some(0.0), Some(0.0), Some(0.0)],
        "completed on the 8th in Tokyo"
    );
    // The viewer's preference is the default.
    app.put("/api/v1/me/preferences")
        .token(&t.viewer)
        .json(json!({ "theme": "dark", "timezone": "Asia/Tokyo" }))
        .send()
        .await
        .assert_status(200);
    let pref = app
        .get(&format!("/api/v1/sprints/{sprint_id}/burndown"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(pref.json["time_zone"], "Asia/Tokyo");
    assert_invalid(
        &app.get(&format!(
            "/api/v1/sprints/{sprint_id}/burndown?tz=Mars/Base"
        ))
        .token(&t.viewer)
        .send()
        .await,
        "tz",
    );
    let cfd = app
        .get(&format!(
            "/api/v1/boards/{}/cfd?from=2026-01-05&to=2026-01-05&tz=Asia/Tokyo",
            id(&board)
        ))
        .token(&t.viewer)
        .send()
        .await;
    cfd.assert_status(200);
    assert_eq!(cfd.json["time_zone"], "Asia/Tokyo");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn boards_and_sprints_round_trip_through_import(pool: PgPool) {
    use oxidocket::agile::import;
    let app = TestApp::new(pool);
    let t = team(&app, "RT").await;
    let done = status_id(&app, &t.admin, "RT", "Done").await;
    for (s, e) in [("a", 3), ("b", 5), ("c", 1)] {
        create_issue(
            &app,
            &t.member,
            "RT",
            json!({ "summary": s, "estimate": e }),
        )
        .await;
    }
    let board = create_board(
        &app,
        &t.admin,
        "RT",
        json!({ "name": "Own", "kind": "scrum", "ordering": "board", "filter": { "labels": [] } }),
    )
    .await;
    limit_with(&app, &t, &board, "In Progress", 2, "hard").await;
    let s1 = id(&sprint(&app, &t.member, &board, json!({})).await.json);
    add_to_sprint(&app, &t.member, &s1, &["RT-1", "RT-2"])
        .await
        .assert_status(200);
    sprint_action(
        &app,
        &t.member,
        &s1,
        "start",
        json!({ "end_date": "2099-01-01" }),
    )
    .await
    .assert_status(200);
    app.patch("/api/v1/issues/RT-1")
        .token(&t.member)
        .json(json!({ "status_id": done }))
        .send()
        .await
        .assert_status(200);
    sprint_action(
        &app,
        &t.member,
        &s1,
        "complete",
        json!({ "move_incomplete_to": "next" }),
    )
    .await
    .assert_status(200);
    let project = Uuid::parse_str(t.id()).unwrap();

    let mut conn = app.db().acquire().await.unwrap();
    let data = import::export_project(&mut conn, &app.state.config.secret_key, project)
        .await
        .unwrap();
    assert_eq!(data.boards.len(), 1);
    assert_eq!(data.sprints.len(), 2);
    assert_eq!(data.sprint_issues.len(), 1);
    assert_eq!(data.board_ranks.len(), 3);
    // Stable serialisation.
    let json = serde_json::to_string(&data).unwrap();
    let parsed: import::AgileData = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, data);

    // Import as is: export -> import -> export is identical.
    sqlx::query("DELETE FROM boards WHERE project_id = $1")
        .bind(project)
        .execute(&mut *conn)
        .await
        .unwrap();
    import::insert(&mut conn, &app.state.config.secret_key, &parsed)
        .await
        .unwrap();
    assert_eq!(
        import::export_project(&mut conn, &app.state.config.secret_key, project)
            .await
            .unwrap(),
        data
    );
    assert!(matches!(
        import::insert(&mut conn, &app.state.config.secret_key, &parsed).await,
        Err(oxidocket::error::ApiError::Conflict(_))
    ));

    // Import as a copy: fresh board, column and sprint ids, history remapped.
    let mut map = std::collections::HashMap::new();
    for b in &data.boards {
        map.insert(b.id, Uuid::now_v7());
    }
    for c in &data.columns {
        map.insert(c.id, Uuid::now_v7());
    }
    for s in &data.sprints {
        map.insert(s.id, Uuid::now_v7());
    }
    let f = |id: Uuid| map.get(&id).copied().unwrap_or(id);
    let copy = data.remap(&f);
    assert_ne!(copy.sprints[0].id, data.sprints[0].id);
    assert_eq!(
        copy.sprints[0].snapshot.as_ref().unwrap()["moved_to"],
        json!(f(data.sprints[1].id))
    );
    sqlx::query("DELETE FROM boards WHERE project_id = $1")
        .bind(project)
        .execute(&mut *conn)
        .await
        .unwrap();
    import::insert(&mut conn, &app.state.config.secret_key, &copy)
        .await
        .unwrap();
    let issues: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM issues WHERE project_id = $1")
        .bind(project)
        .fetch_all(&mut *conn)
        .await
        .unwrap();
    let changed = import::remap_history(&mut conn, &issues, &f).await.unwrap();
    assert!(changed >= 3, "{changed}");
    drop(conn);
    let new_s1 = f(Uuid::parse_str(&s1).unwrap());
    let res = app
        .get(&format!(
            "/api/v1/sprints/{new_s1}/burnup?unit=count&tz=UTC"
        ))
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        (
            res.json["committed"].as_f64(),
            res.json["completed"].as_f64()
        ),
        (Some(2.0), Some(1.0))
    );
    // Completion through the API: the carried-over issue still counts on
    // the last day (its move out comes after completed_at).
    assert_eq!(res.json["scope"], 2.0);
    let last = res.json["points"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|p| !p["scope"].is_null())
        .unwrap();
    assert_eq!(
        (last["scope"].as_f64(), last["completed"].as_f64()),
        (Some(2.0), Some(1.0))
    );
    let new_board = copy.boards[0].id;
    let v = app
        .get(&format!("/api/v1/boards/{new_board}/velocity"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(v.json["sprints"][0]["completed_points"], 3.0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sprint_goal_may_be_null(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let board = scrum(&app, &t).await;
    let res = sprint(&app, &t.admin, &board, json!({ "goal": null })).await;
    res.assert_status(201);
    assert_eq!(res.json["goal"], "");
    let res = app
        .patch(&format!("/api/v1/sprints/{}", id(&res.json)))
        .token(&t.admin)
        .json(json!({ "goal": null }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["goal"], "");
}

/// A hard-limited board whose OQL names a person (by username, or by display
/// name) keeps accepting writes, and still enforces its limit. A board like
/// this saved before names were encrypted is just the same text.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_with_a_person_named_in_the_boards_oql_still_works(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HN").await;
    let doing = status_id(&app, &t.admin, "HN", "In Progress").await;
    for n in 0..4 {
        issue(&app, &t.member, "HN", &format!("n{n}")).await;
    }
    // A display name that is not the username: only the directory knows it.
    app.set_names(t.member.id, &t.member.username, "Wanda Wipson")
        .await;
    let mut last = String::new();
    for (name, oql) in [("By display name", "assignee = \"Wanda Wipson\"".to_owned())] {
        let board = create_board(
            &app,
            &t.admin,
            "HN",
            json!({ "name": name, "kind": "kanban", "filter_oql": oql }),
        )
        .await;
        last = board["id"].as_str().unwrap().to_owned();
        limit_with(&app, &t, &board, "In Progress", 1, "hard").await;
    }
    let patch = |key: &str, body: Value| {
        app.patch(&format!("/api/v1/issues/{key}"))
            .token(&t.admin)
            .json(body)
            .send()
    };
    // Creating and editing issues is not blocked.
    issue(&app, &t.member, "HN", "created after").await;
    patch(
        "HN-1",
        json!({ "assignee_id": t.member.id, "status_id": doing }),
    )
    .await
    .assert_status(200);
    // The limit of one still holds for the person named in the filter (only
    // the directory of names can tell who that is).
    let res = patch(
        "HN-2",
        json!({ "assignee_id": t.member.id, "status_id": doing }),
    )
    .await;
    res.assert_status(409);
    // The check used this pod's own directory (no second copy of every name).
    assert!(app.state.directory.is_loaded());
    // Someone else is outside both filters.
    patch("HN-3", json!({ "status_id": doing }))
        .await
        .assert_status(200);
    // The board can still be edited.
    app.patch(&format!("/api/v1/boards/{last}"))
        .token(&t.admin)
        .json(json!({ "name": "Renamed board" }))
        .send()
        .await
        .assert_status(200);
}
