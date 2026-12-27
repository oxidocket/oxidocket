// SPDX-License-Identifier: MPL-2.0

//! Projects and membership.

mod common;
mod work_support;

use common::{TestApp, own_pool};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{assert_invalid, create_project, meanwhile, set_role, team};

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn creating_a_project_makes_the_creator_admin_and_seeds_defaults(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "OXI", "name": "OxiDocket", "description": "Core", "color": "#22c55e", "icon": "rocket" }))
        .send()
        .await;
    res.assert_status(201);
    let p = &res.json;
    assert_eq!(p["key"], "OXI");
    assert_eq!(p["my_role"], "admin");
    assert_eq!(p["visibility"], "private");
    assert_eq!(p["is_archived"], false);
    assert_eq!(p["lead"]["username"], "alice");
    assert_eq!(p["color"], "#22c55e");

    let types = app
        .get("/api/v1/projects/OXI/issue-types")
        .token(&alice)
        .send()
        .await;
    let names: Vec<_> = types
        .json
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["Epic", "Story", "Task", "Bug", "Sub-task"]);
    assert!(types.json[0]["icon"].is_string() && types.json[0]["color"].is_string());

    let wf = app
        .get("/api/v1/projects/OXI/workflow")
        .token(&alice)
        .send()
        .await;
    wf.assert_status(200);
    let statuses: Vec<_> = wf.json["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["category"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("To Do", "todo"),
            ("In Progress", "in_progress"),
            ("In Review", "in_progress"),
            ("Done", "done")
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    assert_eq!(wf.json["restricted"], false);

    let audit: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'project.create'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(audit, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn project_validation(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    for key in ["ox", "O", "1OX", "OX-1", "ABCDEFGHIJK"] {
        let res = app
            .post("/api/v1/projects")
            .token(&alice)
            .json(json!({ "key": key, "name": "x" }))
            .send()
            .await;
        assert_invalid(&res, "key");
    }
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "OK", "name": "  ", "color": "green", "icon": "Bad Icon" }))
        .send()
        .await;
    assert_invalid(&res, "name");
    assert_invalid(&res, "color");
    assert_invalid(&res, "icon");
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "OK", "name": "x", "visibility": "public" }))
        .send()
        .await;
    assert_invalid(&res, "visibility");
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "name": "x" }))
        .send()
        .await;
    assert_invalid(&res, "key");
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "OK", "name": "x", "lead_id": uuid::Uuid::now_v7() }))
        .send()
        .await;
    assert_invalid(&res, "lead_id");

    create_project(&app, &alice, "DUP").await;
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "DUP", "name": "again" }))
        .send()
        .await;
    assert_invalid(&res, "key");

    // Anonymous callers cannot create.
    app.post("/api/v1/projects")
        .json(json!({ "key": "ANON", "name": "x" }))
        .send()
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn visibility_and_roles(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let root = app.admin("root").await;

    // Outsiders and anonymous callers cannot see a private project; same 404 as a missing one.
    let hidden = app
        .get("/api/v1/projects/SEC")
        .token(&t.outsider)
        .send()
        .await;
    hidden.assert_status(404);
    let missing = app
        .get("/api/v1/projects/NOPE")
        .token(&t.outsider)
        .send()
        .await;
    assert_eq!(hidden.json, missing.json);
    app.get("/api/v1/projects/SEC")
        .send()
        .await
        .assert_status(401);

    for (user, role) in [
        (&t.admin, "admin"),
        (&t.member, "member"),
        (&t.viewer, "viewer"),
        (&root, "admin"),
    ] {
        let res = app.get("/api/v1/projects/sec").token(user).send().await;
        res.assert_status(200);
        assert_eq!(res.json["my_role"], role);
        // By UUID too.
        app.get(&format!("/api/v1/projects/{}", t.id()))
            .token(user)
            .send()
            .await
            .assert_status(200);
    }

    // Listing only shows visible projects.
    let list = app.get("/api/v1/projects").token(&t.outsider).send().await;
    assert_eq!(list.json["items"].as_array().unwrap().len(), 0);
    let list = app.get("/api/v1/projects").token(&t.viewer).send().await;
    assert_eq!(list.json["items"][0]["key"], "SEC");

    // Only admins edit project settings.
    for user in [&t.member, &t.viewer] {
        app.patch("/api/v1/projects/SEC")
            .token(user)
            .json(json!({ "name": "x" }))
            .send()
            .await
            .assert_status(403);
    }
    app.patch("/api/v1/projects/SEC")
        .token(&t.outsider)
        .json(json!({ "name": "x" }))
        .send()
        .await
        .assert_status(404);

    // Internal projects are visible (read-only) to every signed-in user.
    let res = app
        .patch("/api/v1/projects/SEC")
        .token(&t.admin)
        .json(json!({ "visibility": "internal" }))
        .send()
        .await;
    res.assert_status(200);
    let res = app
        .get("/api/v1/projects/SEC")
        .token(&t.outsider)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["my_role"], "viewer");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn update_archive_and_unarchive(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ARC").await;
    let res = app
        .patch("/api/v1/projects/ARC")
        .token(&t.admin)
        .json(json!({ "name": "Renamed", "description": "New", "lead_id": t.member.id, "color": null }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "Renamed");
    assert_eq!(res.json["lead"]["id"], t.member.id.to_string());
    assert!(res.json["color"].is_null());
    let res = app
        .patch("/api/v1/projects/ARC")
        .token(&t.admin)
        .json(json!({ "lead_id": null }))
        .send()
        .await;
    assert!(res.json["lead"].is_null());
    assert_invalid(
        &app.patch("/api/v1/projects/ARC")
            .token(&t.admin)
            .json(json!({ "name": "" }))
            .send()
            .await,
        "name",
    );

    // Members cannot archive; admins can.
    app.delete("/api/v1/projects/ARC")
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    app.delete("/api/v1/projects/ARC")
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let res = app
        .get("/api/v1/projects/ARC")
        .token(&t.member)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["is_archived"], true);

    // Hidden from default listings, shown with ?archived=true.
    let list = app.get("/api/v1/projects").token(&t.member).send().await;
    assert_eq!(list.json["items"], serde_json::json!([]));
    let list = app
        .get("/api/v1/projects?archived=true")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(list.json["items"].as_array().unwrap().len(), 1);

    // Archived projects are read-only.
    let res = app
        .post("/api/v1/projects/ARC/issues")
        .token(&t.member)
        .json(json!({ "summary": "x" }))
        .send()
        .await;
    res.assert_status(409);

    // Unarchive.
    let res = app
        .patch("/api/v1/projects/ARC")
        .token(&t.admin)
        .json(json!({ "is_archived": false }))
        .send()
        .await;
    assert_eq!(res.json["is_archived"], false);
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE target_type = 'project' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert!(actions.contains(&"project.archive".to_owned()));
    assert!(actions.contains(&"project.unarchive".to_owned()));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn project_list_paginates_by_key(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    for key in ["CC", "AA", "BB"] {
        create_project(&app, &alice, key).await;
    }
    let page = app
        .get("/api/v1/projects?limit=2")
        .token(&alice)
        .send()
        .await;
    let keys: Vec<_> = page.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].clone())
        .collect();
    assert_eq!(keys, [json!("AA"), json!("BB")]);
    let cursor = page.json["next_cursor"].as_str().unwrap().to_owned();
    let page = app
        .get(&format!("/api/v1/projects?limit=2&cursor={cursor}"))
        .token(&alice)
        .send()
        .await;
    assert_eq!(page.json["items"][0]["key"], "CC");
    assert!(page.json["next_cursor"].is_null());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn member_management(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEM").await;
    let carol = app.user("carol").await;

    let list = app
        .get("/api/v1/projects/MEM/members")
        .token(&t.viewer)
        .send()
        .await;
    list.assert_status(200);
    assert_eq!(list.json.as_array().unwrap().len(), 3);
    app.get("/api/v1/projects/MEM/members")
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);

    // Only admins manage members.
    let add = json!({ "user_id": carol.id, "role": "member" });
    app.post("/api/v1/projects/MEM/members")
        .token(&t.member)
        .json(add.clone())
        .send()
        .await
        .assert_status(403);
    let res = app
        .post("/api/v1/projects/MEM/members")
        .token(&t.admin)
        .json(add.clone())
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["user"]["username"], "carol");
    assert_eq!(res.json["role"], "member");
    app.post("/api/v1/projects/MEM/members")
        .token(&t.admin)
        .json(add)
        .send()
        .await
        .assert_status(409);
    assert_invalid(
        &app.post("/api/v1/projects/MEM/members")
            .token(&t.admin)
            .json(json!({ "user_id": carol.id, "role": "owner" }))
            .send()
            .await,
        "role",
    );
    assert_invalid(
        &app.post("/api/v1/projects/MEM/members")
            .token(&t.admin)
            .json(json!({ "user_id": uuid::Uuid::now_v7(), "role": "member" }))
            .send()
            .await,
        "user_id",
    );

    let path = format!("/api/v1/projects/MEM/members/{}", carol.id);
    let res = app
        .patch(&path)
        .token(&t.admin)
        .json(json!({ "role": "viewer" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["role"], "viewer");

    // Members may leave; they cannot remove others.
    app.delete(&format!("/api/v1/projects/MEM/members/{}", t.viewer.id))
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("/api/v1/projects/MEM/members/{}", t.member.id))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    app.delete(&path)
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    app.delete(&path)
        .token(&t.admin)
        .send()
        .await
        .assert_status(404);

    let audit: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action LIKE 'project.member_%'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert!(audit >= 5);
}

/// Whoever is no longer an administrator when it is their turn changes nothing,
/// although they were one when they asked.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn members_are_changed_by_who_is_an_administrator_under_the_lock(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "RCE").await;
    let members = "/api/v1/projects/RCE/members";
    let viewer = format!("{members}/{}", t.viewer.id);
    let new = json!({ "user_id": t.outsider.id, "role": "viewer" });
    let who = async || {
        let list = app.get(members).token(&t.member).send().await.json;
        let of = |m: &Value| (m["user"]["id"].to_string(), m["role"].to_string());
        let mut who: Vec<_> = list.as_array().unwrap().iter().map(of).collect();
        who.sort();
        who
    };
    let before = who().await;
    for (request, role, status) in [
        (app.post(members).json(new.clone()), Some("member"), 403),
        (
            app.patch(&viewer).json(json!({ "role": "admin" })),
            Some("member"),
            403,
        ),
        (app.delete(&viewer), Some("member"), 403),
        (app.post(members).json(new), None, 404),
    ] {
        let request = request.token(&t.admin).send();
        let res = meanwhile(&app, &t, t.admin.id, role, request).await;
        res.assert_status(status);
        set_role(app.db(), &t, t.admin.id, Some("admin")).await;
        assert_eq!(who().await, before);
    }
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_last_admin_cannot_leave_or_be_demoted(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LAST").await;
    let me = format!("/api/v1/projects/LAST/members/{}", t.admin.id);
    app.patch(&me)
        .token(&t.admin)
        .json(json!({ "role": "member" }))
        .send()
        .await
        .assert_status(409);
    app.delete(&me)
        .token(&t.admin)
        .send()
        .await
        .assert_status(409);

    // With a second admin, the first may step down.
    let other = format!("/api/v1/projects/LAST/members/{}", t.member.id);
    app.patch(&other)
        .token(&t.admin)
        .json(json!({ "role": "admin" }))
        .send()
        .await
        .assert_status(200);
    app.patch(&me)
        .token(&t.admin)
        .json(json!({ "role": "member" }))
        .send()
        .await
        .assert_status(200);
    app.delete(&other)
        .token(&t.member)
        .send()
        .await
        .assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn read_only_tokens_cannot_change_projects(pool: PgPool) {
    let app = TestApp::new(pool);
    let reader = app.user_with_scopes("reader", &["read"]).await;
    app.get("/api/v1/projects")
        .token(&reader)
        .send()
        .await
        .assert_status(200);
    app.post("/api/v1/projects")
        .token(&reader)
        .json(json!({ "key": "RO", "name": "x" }))
        .send()
        .await
        .assert_status(403);
}

/// Optional text (descriptions) may be sent as `null`: on create it means
/// empty, on update it clears the text. (The web UI used to be refused with
/// "invalid type: null" when a project was created without a description.)
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn optional_text_accepts_null_on_create_and_update(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "NUL", "name": "Nulls", "description": null }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["description"], "");
    let res = app
        .patch("/api/v1/projects/NUL")
        .token(&alice)
        .json(json!({ "description": "Some text" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["description"], "Some text");
    let res = app
        .patch("/api/v1/projects/NUL")
        .token(&alice)
        .json(json!({ "description": null }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["description"], "", "null clears it");
    // A required field still refuses null.
    let res = app
        .patch("/api/v1/projects/NUL")
        .token(&alice)
        .json(json!({ "name": null }))
        .send()
        .await;
    assert_invalid(&res, "name");

    // Issues and issue types: the same rule.
    let res = app
        .post("/api/v1/projects/NUL/issues")
        .token(&alice)
        .json(json!({ "summary": "No description", "description": null }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["description"], "");
    let key = res.json["key"].as_str().unwrap().to_owned();
    let res = app
        .patch(&format!("/api/v1/issues/{key}"))
        .token(&alice)
        .json(json!({ "description": null }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["description"], "");
    let res = app
        .post("/api/v1/projects/NUL/issue-types")
        .token(&alice)
        .json(json!({ "name": "Spike", "description": null, "icon": "bolt", "color": "#4f8fd8" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["description"], "");
    let type_id = res.json["id"].as_str().unwrap().to_owned();
    app.patch(&format!("/api/v1/projects/NUL/issue-types/{type_id}"))
        .token(&alice)
        .json(json!({ "description": null }))
        .send()
        .await
        .assert_status(200);
}

/// Optional lists and flags may be `null` too (the default), and a required
/// field set to `null` is reported as required, not as a serde type error.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn null_defaults_and_required_nulls(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let res = app
        .post("/api/v1/projects")
        .token(&alice)
        .json(json!({ "key": "NUL", "name": null }))
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["name"], json!(["is required"]));
    create_project(&app, &alice, "NUL").await;
    let res = app
        .post("/api/v1/projects/NUL/issues")
        .token(&alice)
        .json(json!({ "summary": "No labels", "labels": null }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["labels"], json!([]));
    let res = app
        .post("/api/v1/projects/NUL/issue-types")
        .token(&alice)
        .json(json!({ "name": "Spike", "icon": "bolt", "color": "#4f8fd8", "level": null }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["level"], 0);
    let res = app
        .post("/api/v1/projects/NUL/boards")
        .token(&alice)
        .json(json!({ "name": "Team", "kind": "scrum", "allow_parallel_sprints": null, "swimlanes": null, "ordering": null,
                      "columns": [{ "name": "All", "status_ids": null, "enforce": null }] }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["allow_parallel_sprints"], false);
    let res = app
        .put("/api/v1/projects/NUL/workflow/transitions")
        .token(&alice)
        .json(json!({ "restricted": false, "transitions": null }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["restricted"], false);
}

/// The OpenAPI document says which create fields take `null`.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn openapi_marks_nullable_create_fields(pool: PgPool) {
    let app = TestApp::new(pool);
    let doc = app.get("/api/v1/openapi.json").send().await.json.clone();
    let schemas = &doc["components"]["schemas"];
    for (schema, field) in [
        ("NewProject", "description"),
        ("NewIssue", "description"),
        ("NewIssue", "labels"),
        ("NewIssueType", "description"),
        ("NewIssueType", "level"),
        ("NewSprint", "goal"),
        ("NewFilter", "description"),
        ("NewBoard", "allow_parallel_sprints"),
        ("TransitionsUpdate", "transitions"),
    ] {
        let ty = &schemas[schema]["properties"][field]["type"];
        assert!(
            ty.as_array().is_some_and(|t| t.contains(&json!("null"))),
            "{schema}.{field}: {ty}"
        );
    }
}
