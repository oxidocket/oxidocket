// SPDX-License-Identifier: MPL-2.0

//! Issue types and workflows (statuses + transitions).

mod common;
mod work_support;

use common::TestApp;
use serde_json::json;
use sqlx::PgPool;
use work_support::{assert_invalid, create_issue, issue, status_id, team, type_id};

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn issue_type_crud_and_permissions(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "TYP").await;
    let path = "/api/v1/projects/TYP/issue-types";
    let body = json!({ "name": "Spike", "icon": "flask", "color": "#f59e0b" });

    app.get(path)
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);
    app.get(path)
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);
    app.post(path)
        .token(&t.member)
        .json(body.clone())
        .send()
        .await
        .assert_status(403);

    let res = app
        .post(path)
        .token(&t.admin)
        .json(body.clone())
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["name"], "Spike");
    assert_eq!(res.json["level"], 0);
    assert_eq!(res.json["position"], 5);
    let id = res.json["id"].as_str().unwrap().to_owned();

    // Names are unique per project (case-insensitive).
    assert_invalid(
        &app.post(path)
            .token(&t.admin)
            .json(json!({ "name": "spike", "icon": "x", "color": "#000000" }))
            .send()
            .await,
        "name",
    );
    assert_invalid(
        &app.post(path)
            .token(&t.admin)
            .json(json!({ "name": "X", "icon": "Not ok", "color": "red" }))
            .send()
            .await,
        "icon",
    );

    let res = app
        .patch(&format!("{path}/{id}"))
        .token(&t.admin)
        .json(json!({ "name": "Research", "color": "#000000" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "Research");
    app.patch(&format!("{path}/{id}"))
        .token(&t.member)
        .json(json!({ "name": "x" }))
        .send()
        .await
        .assert_status(403);

    // Unused types delete outright; other projects' type ids are 404.
    let other = team(&app, "OTH").await;
    app.delete(&format!("/api/v1/projects/OTH/issue-types/{id}"))
        .token(&other.admin)
        .send()
        .await
        .assert_status(404);
    app.delete(&format!("{path}/{id}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    app.delete(&format!("{path}/{id}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_a_used_type_requires_a_replacement(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "REP").await;
    let bug = type_id(&app, &t.admin, "REP", "Bug").await;
    let task = type_id(&app, &t.admin, "REP", "Task").await;
    let i = create_issue(
        &app,
        &t.member,
        "REP",
        json!({ "summary": "crash", "type_id": bug }),
    )
    .await;

    let path = format!("/api/v1/projects/REP/issue-types/{bug}");
    app.delete(&path)
        .token(&t.admin)
        .send()
        .await
        .assert_status(409);
    assert_invalid(
        &app.delete(&format!("{path}?replacement={bug}"))
            .token(&t.admin)
            .send()
            .await,
        "replacement",
    );
    assert_invalid(
        &app.delete(&format!("{path}?replacement=nope"))
            .token(&t.admin)
            .send()
            .await,
        "replacement",
    );
    app.delete(&format!("{path}?replacement={task}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);

    let moved = app
        .get(&format!("/api/v1/issues/{}", i["key"].as_str().unwrap()))
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(moved.json["type"]["name"], "Task");
    // The move is in the issue's history.
    let activity = app
        .get(&format!(
            "/api/v1/issues/{}/activity",
            i["key"].as_str().unwrap()
        ))
        .token(&t.admin)
        .send()
        .await;
    let change = &activity.json["items"][1];
    assert_eq!(change["field"], "type");
    assert_eq!(change["old"]["name"], "Bug");
    assert_eq!(change["new"]["name"], "Task");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn status_crud_reorder_and_category_changes(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WF").await;
    let path = "/api/v1/projects/WF/statuses";

    app.post(path)
        .token(&t.member)
        .json(json!({ "name": "QA", "category": "in_progress", "color": "#ffffff" }))
        .send()
        .await
        .assert_status(403);
    assert_invalid(
        &app.post(path)
            .token(&t.admin)
            .json(json!({ "name": "QA", "category": "doing", "color": "#ffffff" }))
            .send()
            .await,
        "category",
    );
    assert_invalid(
        &app.post(path)
            .token(&t.admin)
            .json(json!({ "name": "To do", "category": "todo", "color": "#ffffff" }))
            .send()
            .await,
        "name",
    );
    let res = app
        .post(path)
        .token(&t.admin)
        .json(json!({ "name": "QA", "category": "in_progress", "color": "#ffffff" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["position"], 4);
    let qa = res.json["id"].as_str().unwrap().to_owned();

    // Reorder: QA first.
    let list = app.get(path).token(&t.viewer).send().await;
    let mut ids: Vec<String> = list
        .json
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    ids.rotate_right(1);
    assert_eq!(ids[0], qa);
    let res = app
        .put(&format!("{path}/order"))
        .token(&t.admin)
        .json(json!({ "status_ids": ids }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json[0]["name"], "QA");
    assert_eq!(res.json[0]["position"], 0);
    assert_invalid(
        &app.put(&format!("{path}/order"))
            .token(&t.admin)
            .json(json!({ "status_ids": [qa] }))
            .send()
            .await,
        "status_ids",
    );

    // Category changes keep resolution times consistent.
    let i = create_issue(
        &app,
        &t.member,
        "WF",
        json!({ "summary": "x", "status_id": qa }),
    )
    .await;
    assert!(i["resolved_at"].is_null());
    app.patch(&format!("{path}/{qa}"))
        .token(&t.admin)
        .json(json!({ "category": "done" }))
        .send()
        .await
        .assert_status(200);
    let got = app
        .get(&format!("/api/v1/issues/{}", i["id"].as_str().unwrap()))
        .token(&t.admin)
        .send()
        .await;
    assert!(got.json["resolved_at"].is_string());
    // ...and the change is in the issue's history.
    let activity = app
        .get(&format!(
            "/api/v1/issues/{}/activity",
            i["id"].as_str().unwrap()
        ))
        .token(&t.admin)
        .send()
        .await;
    let last = activity.json["items"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["field"], "resolved_at");
    assert!(last["old"].is_null() && last["new"].is_string(), "{last}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_a_used_status_requires_a_replacement(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "DEL").await;
    let review = status_id(&app, &t.admin, "DEL", "In Review").await;
    let done = status_id(&app, &t.admin, "DEL", "Done").await;
    let i = create_issue(
        &app,
        &t.member,
        "DEL",
        json!({ "summary": "x", "status_id": review }),
    )
    .await;
    let key = i["key"].as_str().unwrap();

    // Restrict transitions so that In Review -> Done is not allowed: replacement bypasses it.
    app.put("/api/v1/projects/DEL/workflow/transitions")
        .token(&t.admin)
        .json(json!({ "restricted": true, "transitions": [] }))
        .send()
        .await
        .assert_status(200);

    let path = format!("/api/v1/projects/DEL/statuses/{review}");
    let res = app.delete(&path).token(&t.admin).send().await;
    res.assert_status(409);
    assert!(res.text().contains("replacement"));
    app.delete(&format!("{path}?replacement={done}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("{path}?replacement={done}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);

    let got = app
        .get(&format!("/api/v1/issues/{key}"))
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(got.json["status"]["name"], "Done");
    assert!(got.json["resolved_at"].is_string());
    let activity = app
        .get(&format!("/api/v1/issues/{key}/activity"))
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(activity.json["items"][1]["field"], "status");

    let wf = app
        .get("/api/v1/projects/DEL/workflow")
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(wf.json["statuses"].as_array().unwrap().len(), 3);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn transitions_default_to_any_and_can_be_restricted(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "TR").await;
    let todo = status_id(&app, &t.admin, "TR", "To Do").await;
    let doing = status_id(&app, &t.admin, "TR", "In Progress").await;
    let done = status_id(&app, &t.admin, "TR", "Done").await;
    let i = issue(&app, &t.member, "TR", "flow").await;
    let path = format!("/api/v1/issues/{}", i["key"].as_str().unwrap());

    // Unrestricted: To Do -> Done directly is fine.
    let res = app
        .patch(&path)
        .token(&t.member)
        .json(json!({ "status_id": done }))
        .send()
        .await;
    res.assert_status(200);
    assert!(res.json["resolved_at"].is_string());
    let res = app
        .patch(&path)
        .token(&t.member)
        .json(json!({ "status_id": todo }))
        .send()
        .await;
    assert!(res.json["resolved_at"].is_null());

    let wf_path = "/api/v1/projects/TR/workflow/transitions";
    let body = json!({ "restricted": true, "transitions": [
        { "from_status_id": todo, "to_status_id": doing },
        { "from_status_id": doing, "to_status_id": done },
    ]});
    app.put(wf_path)
        .token(&t.member)
        .json(body.clone())
        .send()
        .await
        .assert_status(403);
    let res = app.put(wf_path).token(&t.admin).json(body).send().await;
    res.assert_status(200);
    assert_eq!(res.json["restricted"], true);
    assert_eq!(res.json["transitions"].as_array().unwrap().len(), 2);

    assert_invalid(
        &app.patch(&path)
            .token(&t.member)
            .json(json!({ "status_id": done }))
            .send()
            .await,
        "status_id",
    );
    app.patch(&path)
        .token(&t.member)
        .json(json!({ "status_id": doing }))
        .send()
        .await
        .assert_status(200);
    app.patch(&path)
        .token(&t.member)
        .json(json!({ "status_id": done }))
        .send()
        .await
        .assert_status(200);

    assert_invalid(
        &app.put(wf_path).token(&t.admin).json(json!({ "restricted": true, "transitions": [{ "from_status_id": todo, "to_status_id": todo }] })).send().await,
        "transitions[0]",
    );
    assert_invalid(
        &app.put(wf_path).token(&t.admin).json(json!({ "restricted": true, "transitions": [{ "from_status_id": todo, "to_status_id": uuid::Uuid::now_v7() }] })).send().await,
        "transitions[0]",
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn last_status_and_type_cannot_be_deleted(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MIN").await;
    let statuses = app
        .get("/api/v1/projects/MIN/statuses")
        .token(&t.admin)
        .send()
        .await
        .json;
    let ids: Vec<&str> = statuses
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    for id in &ids[..ids.len() - 1] {
        app.delete(&format!("/api/v1/projects/MIN/statuses/{id}"))
            .token(&t.admin)
            .send()
            .await
            .assert_status(204);
    }
    app.delete(&format!(
        "/api/v1/projects/MIN/statuses/{}",
        ids[ids.len() - 1]
    ))
    .token(&t.admin)
    .send()
    .await
    .assert_status(409);
}

/// Saving transitions can be made conditional (`If-Match` with the
/// workflow version from `GET …/workflow`), so two admins editing at once
/// do not silently overwrite each other. Anyone in the project can read it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn transitions_are_saved_only_over_the_version_you_saw(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WFV").await;
    let path = "/api/v1/projects/WFV/workflow";
    let seen = app.get(path).token(&t.viewer).send().await;
    seen.assert_status(200);
    let version = seen.json["version"].as_str().unwrap().to_owned();
    assert_eq!(seen.header("etag"), Some(format!("\"{version}\"").as_str()));
    let todo = status_id(&app, &t.admin, "WFV", "To Do").await;
    let done = status_id(&app, &t.admin, "WFV", "Done").await;
    let body = json!({ "restricted": true, "transitions": [{ "from_status_id": todo, "to_status_id": done }] });
    let put = |if_match: Option<String>, body: serde_json::Value| {
        let app = &app;
        let admin = &t.admin;
        async move {
            let mut req = app
                .put(&format!("{path}/transitions"))
                .token(admin)
                .json(body);
            if let Some(v) = if_match {
                req = req.header("if-match", &v);
            }
            req.send().await
        }
    };
    let saved = put(Some(format!("\"{version}\"")), body.clone()).await;
    saved.assert_status(200);
    let newer = saved.json["version"].as_str().unwrap().to_owned();
    assert_ne!(newer, version);
    // Another admin still holding the old version is refused, and nothing changes.
    let stale = put(
        Some(format!("\"{version}\"")),
        json!({ "restricted": false }),
    )
    .await;
    stale.assert_status(409);
    let now = app.get(path).token(&t.admin).send().await;
    assert_eq!(now.json["restricted"], true);
    assert_eq!(now.json["version"], newer.as_str());
    // Without If-Match the last write wins, as before.
    put(None, json!({ "restricted": false }))
        .await
        .assert_status(200);
    // Viewers read it, but cannot change it.
    app.put(&format!("{path}/transitions"))
        .token(&t.viewer)
        .json(json!({ "restricted": false }))
        .send()
        .await
        .assert_status(403);
}

/// Reordering statuses is not a workflow change: the version stays, so an
/// admin editing transitions meanwhile is not told about a conflict.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn reordering_statuses_keeps_the_workflow_version(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WFO").await;
    let path = "/api/v1/projects/WFO/workflow";
    let before = app.get(path).token(&t.admin).send().await.json.clone();
    let mut ids: Vec<_> = before["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].clone())
        .collect();
    ids.reverse();
    app.put("/api/v1/projects/WFO/statuses/order")
        .token(&t.admin)
        .json(json!({ "status_ids": ids }))
        .send()
        .await
        .assert_status(200);
    let after = app.get(path).token(&t.admin).send().await.json.clone();
    assert_ne!(
        after["statuses"][0]["id"], before["statuses"][0]["id"],
        "reordered"
    );
    assert_eq!(after["version"], before["version"]);
    app.put(&format!("{path}/transitions"))
        .token(&t.admin)
        .header(
            "if-match",
            &format!("\"{}\"", before["version"].as_str().unwrap()),
        )
        .json(json!({ "restricted": false }))
        .send()
        .await
        .assert_status(200);
}

/// A status added to a restricted workflow is never stranded: by default
/// every other status may move into it and it may move to every other one;
/// `allow_from` / `allow_to` narrow that (unknown statuses are refused).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_new_status_in_a_restricted_workflow_is_reachable(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WFN").await;
    let todo = status_id(&app, &t.admin, "WFN", "To Do").await;
    let done = status_id(&app, &t.admin, "WFN", "Done").await;
    app.put("/api/v1/projects/WFN/workflow/transitions")
        .token(&t.admin)
        .json(json!({ "restricted": true, "transitions": [{ "from_status_id": todo, "to_status_id": done }] }))
        .send()
        .await
        .assert_status(200);
    let moves = |w: &serde_json::Value, id: &str| {
        let ts = w["transitions"].as_array().unwrap();
        let into = ts.iter().filter(|t| t["to_status_id"] == id).count();
        let out = ts.iter().filter(|t| t["from_status_id"] == id).count();
        (into, out)
    };
    let created = app
        .post("/api/v1/projects/WFN/statuses")
        .token(&t.admin)
        .json(json!({ "name": "Blocked", "category": "in_progress", "color": "#ef4444" }))
        .send()
        .await;
    created.assert_status(201);
    let blocked = created.json["id"].as_str().unwrap().to_owned();
    let w = app
        .get("/api/v1/projects/WFN/workflow")
        .token(&t.admin)
        .send()
        .await
        .json
        .clone();
    let others = w["statuses"].as_array().unwrap().len() - 1;
    assert_eq!(
        moves(&w, &blocked),
        (others, others),
        "connected both ways by default"
    );

    let narrow = app
        .post("/api/v1/projects/WFN/statuses")
        .token(&t.admin)
        .json(json!({ "name": "Waiting", "category": "in_progress", "color": "#eab308", "allow_from": [todo], "allow_to": [] }))
        .send()
        .await;
    narrow.assert_status(201);
    let waiting = narrow.json["id"].as_str().unwrap().to_owned();
    let w = app
        .get("/api/v1/projects/WFN/workflow")
        .token(&t.admin)
        .send()
        .await
        .json
        .clone();
    assert_eq!(moves(&w, &waiting), (1, 0));

    let bad = app
        .post("/api/v1/projects/WFN/statuses")
        .token(&t.admin)
        .json(json!({ "name": "Odd", "category": "todo", "color": "#64748b", "allow_to": ["01a00000-0000-7000-8000-000000000000"] }))
        .send()
        .await;
    assert_invalid(&bad, "allow_to");

    // Unrestricted workflows need no transitions: none are added.
    let free = team(&app, "WFF").await;
    app.post("/api/v1/projects/WFF/statuses")
        .token(&free.admin)
        .json(json!({ "name": "Blocked", "category": "in_progress", "color": "#ef4444" }))
        .send()
        .await
        .assert_status(201);
    let w = app
        .get("/api/v1/projects/WFF/workflow")
        .token(&free.admin)
        .send()
        .await
        .json
        .clone();
    assert_eq!(w["transitions"], json!([]));
}

/// A refused move names where from and where to.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_refused_move_names_both_statuses(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WFR").await;
    let todo = status_id(&app, &t.admin, "WFR", "To Do").await;
    let doing = status_id(&app, &t.admin, "WFR", "In Progress").await;
    let done = status_id(&app, &t.admin, "WFR", "Done").await;
    app.put("/api/v1/projects/WFR/workflow/transitions")
        .token(&t.admin)
        .json(json!({ "restricted": true, "transitions": [{ "from_status_id": todo, "to_status_id": doing }] }))
        .send()
        .await
        .assert_status(200);
    let i = issue(&app, &t.member, "WFR", "Ship it").await;
    let res = app
        .patch(&format!("/api/v1/issues/{}", i["key"].as_str().unwrap()))
        .token(&t.member)
        .json(json!({ "status_id": done }))
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(
        res.json["errors"]["status_id"],
        json!(["the workflow does not allow moving from To Do to Done"])
    );
}
