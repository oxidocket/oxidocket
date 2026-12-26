// SPDX-License-Identifier: MPL-2.0

//! Mentions and notifications: who is told what, bursts, visibility, settings,
//! the inbox API and live delivery.

mod common;
mod work_support;

use common::{TestApp, TestUser};
use oxidocket::coord::jobs;
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{
    add_member, assert_invalid, create_issue, issue, listen, open, status_id, team,
};

/// Run queued background jobs (the notification fan-out) until none are left.
async fn drain(app: &TestApp) {
    while jobs::run_once(&app.state, "test")
        .await
        .expect("test helper")
    {}
}

async fn inbox(app: &TestApp, user: &TestUser) -> Vec<Value> {
    let res = app.get("/api/v1/notifications").token(user).send().await;
    res.assert_status(200);
    res.json["items"].as_array().expect("test helper").clone()
}

fn reasons(n: &Value) -> Vec<String> {
    n["reasons"]
        .as_array()
        .expect("test helper")
        .iter()
        .map(|r| r.as_str().expect("test helper").to_owned())
        .collect()
}

async fn unread(app: &TestApp, user: &TestUser) -> i64 {
    app.get("/api/v1/notifications/unread-count")
        .token(user)
        .send()
        .await
        .json["unread"]
        .as_i64()
        .expect("test helper")
}

async fn comment(app: &TestApp, user: &TestUser, key: &str, body: &str) -> Value {
    let res = app
        .post(&format!("/api/v1/issues/{key}/comments"))
        .token(user)
        .json(json!({ "body": body }))
        .send()
        .await;
    res.assert_status(201);
    res.json.clone()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mentions_reach_people_who_can_see_the_project_only(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    issue(&app, &t.admin, "MEN", "talk").await;
    drain(&app).await;
    let c = comment(
        &app,
        &t.member,
        "MEN-1",
        "@men_viewer and @MEN_OUTSIDER and @men_member and @nobody, look",
    )
    .await;
    // The comment is stored as written: mentions are plain, portable Markdown.
    assert!(c["body"].as_str().unwrap().contains("@MEN_OUTSIDER"));
    drain(&app).await;

    let v = inbox(&app, &t.viewer).await;
    assert_eq!(v.len(), 1);
    assert_eq!(reasons(&v[0]), ["mentioned"]);
    assert_eq!(v[0]["issue"]["key"], "MEN-1");
    assert_eq!(v[0]["actor"]["username"], "men_member");
    assert_eq!(v[0]["comment_id"], c["id"]);
    assert!(v[0]["read_at"].is_null());
    // Outsiders are never told (that would leak the private project), nor is
    // the author about their own comment.
    assert_eq!(inbox(&app, &t.outsider).await, Vec::<Value>::new());
    assert_eq!(inbox(&app, &t.member).await, Vec::<Value>::new());
    // The reporter watches the issue: told about the comment.
    let a = inbox(&app, &t.admin).await;
    assert_eq!(reasons(&a[0]), ["commented"]);

    // Editing a comment notifies only newly mentioned people.
    let path = format!(
        "/api/v1/issues/MEN-1/comments/{}",
        c["id"].as_str().unwrap()
    );
    app.patch(&path)
        .token(&t.member)
        .json(json!({ "body": "@men_viewer again, and @men_admin" }))
        .send()
        .await
        .assert_status(200);
    drain(&app).await;
    assert_eq!(inbox(&app, &t.viewer).await[0]["events"], 1);
    assert!(reasons(&inbox(&app, &t.admin).await[0]).contains(&"mentioned".to_owned()));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mentionable_people_respect_visibility(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "PPL").await;
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };
    let res = app
        .get("/api/v1/projects/PPL/mentionable?q=ppl")
        .token(&t.viewer)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(names(&res.json), ["ppl_admin", "ppl_member", "ppl_viewer"]);
    let res = app
        .get("/api/v1/projects/PPL/mentionable?usernames=PPL_member,ppl_outsider,ghost")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(names(&res.json), ["ppl_member"]);
    // Outsiders cannot even learn the project exists; anonymous callers must sign in.
    app.get("/api/v1/projects/PPL/mentionable")
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);
    app.get("/api/v1/projects/PPL/mentionable")
        .send()
        .await
        .assert_status(401);
    // Internal projects: everyone signed in can be mentioned.
    app.patch("/api/v1/projects/PPL")
        .token(&t.admin)
        .json(json!({ "visibility": "internal" }))
        .send()
        .await
        .assert_status(200);
    let res = app
        .get("/api/v1/projects/PPL/mentionable?q=outsider")
        .token(&t.outsider)
        .send()
        .await;
    assert_eq!(names(&res.json), ["ppl_outsider"]);
    assert_invalid(
        &app.get("/api/v1/projects/PPL/mentionable?limit=x")
            .token(&t.viewer)
            .send()
            .await,
        "limit",
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn assignment_changes_and_resolution_notify_watchers_not_the_actor(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ASG").await;
    let carol = app.user("carol").await;
    add_member(&app, "ASG", &t.admin, &carol, "member").await;
    create_issue(
        &app,
        &t.admin,
        "ASG",
        json!({ "summary": "x", "description": "cc @carol" }),
    )
    .await;
    drain(&app).await;
    assert_eq!(reasons(&inbox(&app, &carol).await[0]), ["mentioned"]);
    assert!(
        inbox(&app, &t.admin).await.is_empty(),
        "no self-notifications"
    );

    // Assigning someone tells them; assigning yourself tells nobody new.
    app.patch("/api/v1/issues/ASG-1")
        .token(&t.admin)
        .json(json!({ "assignee_id": t.member.id }))
        .send()
        .await
        .assert_status(200);
    drain(&app).await;
    let m = inbox(&app, &t.member).await;
    assert_eq!(m.len(), 1);
    assert_eq!(reasons(&m[0]), ["assigned"]);
    assert_eq!(inbox(&app, &t.admin).await, Vec::<Value>::new());

    // The assignee (now a watcher) resolves it: the reporter hears `resolved`.
    let done = status_id(&app, &t.admin, "ASG", "Done").await;
    app.patch("/api/v1/issues/ASG-1")
        .token(&t.member)
        .json(json!({ "status_id": done }))
        .send()
        .await
        .assert_status(200);
    drain(&app).await;
    let a = inbox(&app, &t.admin).await;
    assert_eq!(reasons(&a[0]), ["resolved"]);
    assert!(
        a[0]["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("status"))
    );
    // Carol was only mentioned and does not watch: no news about edits.
    assert_eq!(inbox(&app, &carol).await.len(), 1);

    // Rank-only moves notify nobody.
    issue(&app, &t.admin, "ASG", "y").await;
    drain(&app).await;
    let before = inbox(&app, &t.member).await.len();
    app.post("/api/v1/issues/ASG-1/rank")
        .token(&t.admin)
        .json(json!({ "after": "ASG-2" }))
        .send()
        .await
        .assert_status(200);
    drain(&app).await;
    assert_eq!(inbox(&app, &t.member).await.len(), before);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn bursts_by_one_actor_fold_into_one_entry(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BUR").await;
    issue(&app, &t.admin, "BUR", "x").await;
    for (n, p) in ["low", "high", "highest"].iter().enumerate() {
        app.patch("/api/v1/issues/BUR-1")
            .token(&t.member)
            .json(json!({ "priority": p, "summary": format!("x{n}") }))
            .send()
            .await
            .assert_status(200);
    }
    comment(&app, &t.member, "BUR-1", "done tweaking").await;
    drain(&app).await;
    let a = inbox(&app, &t.admin).await;
    assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!(a[0]["events"], 4);
    assert_eq!(a[0]["comments"], 1, "three edits and one comment");
    assert_eq!(reasons(&a[0]), ["commented", "updated"]);
    assert_eq!(a[0]["fields"], json!(["priority", "summary"]));

    // Another actor starts their own entry; once read, a new event starts afresh.
    app.patch("/api/v1/issues/BUR-1")
        .token(&t.viewer)
        .json(json!({ "summary": "nope" }))
        .send()
        .await
        .assert_status(403);
    let carol = app.user("carol").await;
    add_member(&app, "BUR", &t.admin, &carol, "member").await;
    comment(&app, &carol, "BUR-1", "me too").await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.admin).await.len(), 2);
    app.post("/api/v1/notifications/read")
        .token(&t.admin)
        .json(json!({ "all": true }))
        .send()
        .await
        .assert_status(200);
    comment(&app, &carol, "BUR-1", "and again").await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.admin).await.len(), 3);
    assert_eq!(unread(&app, &t.admin).await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unwatching_and_settings_control_what_arrives(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SET").await;
    issue(&app, &t.admin, "SET", "x").await;
    // Unwatching stops comment and change notifications for that issue...
    app.delete(&format!("/api/v1/issues/SET-1/watchers/{}", t.admin.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    comment(&app, &t.member, "SET-1", "hello").await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.admin).await, Vec::<Value>::new());
    // ...but mentions still arrive, unless turned off in settings.
    comment(&app, &t.member, "SET-1", "@set_admin ping").await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.admin).await.len(), 1);

    let res = app
        .get("/api/v1/notifications/settings")
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(
        res.json,
        json!({ "mentioned": true, "assigned": true, "commented": true, "updated": true, "resolved": true })
    );
    let off = json!({ "mentioned": false, "assigned": true, "commented": true, "updated": true, "resolved": true });
    let res = app
        .put("/api/v1/notifications/settings")
        .token(&t.viewer)
        .json(off.clone())
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        app.get("/api/v1/notifications/settings")
            .token(&t.viewer)
            .send()
            .await
            .json,
        off
    );
    comment(&app, &t.member, "SET-1", "@set_viewer ping").await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.viewer).await, Vec::<Value>::new());

    assert_invalid(
        &app.put("/api/v1/notifications/settings")
            .token(&t.viewer)
            .json(json!({ "mentioned": true }))
            .send()
            .await,
        "assigned",
    );
    assert_invalid(
        &app.put("/api/v1/notifications/settings")
            .token(&t.viewer)
            .json(json!({ "mentioned": true, "assigned": true, "commented": true, "updated": true, "resolved": true, "email": true }))
            .send()
            .await,
        "email",
    );
    app.get("/api/v1/notifications/settings")
        .send()
        .await
        .assert_status(401);
    let reader = app.user_with_scopes("reader", &["read"]).await;
    app.put("/api/v1/notifications/settings")
        .token(&reader)
        .json(off)
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn losing_access_hides_notifications(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LOS").await;
    issue(&app, &t.admin, "LOS", "secret").await;
    comment(&app, &t.member, "LOS-1", "@los_viewer see this").await;
    drain(&app).await;
    assert_eq!(unread(&app, &t.viewer).await, 1);
    let id = inbox(&app, &t.viewer).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    app.delete(&format!("/api/v1/projects/LOS/members/{}", t.viewer.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    assert_eq!(inbox(&app, &t.viewer).await, Vec::<Value>::new());
    assert_eq!(unread(&app, &t.viewer).await, 0);
    let res = app
        .post("/api/v1/notifications/read")
        .token(&t.viewer)
        .json(json!({ "ids": [id] }))
        .send()
        .await;
    assert_eq!(res.json["marked"], 0);
    // Comments while they cannot see it never reach them.
    comment(&app, &t.member, "LOS-1", "@los_viewer still there?").await;
    drain(&app).await;

    add_member(&app, "LOS", &t.admin, &t.viewer, "viewer").await;
    let back = inbox(&app, &t.viewer).await;
    assert_eq!(back.len(), 1);
    assert_eq!(back[0]["events"], 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_inbox_api(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "INB").await;
    for n in 0..3 {
        issue(&app, &t.admin, "INB", &format!("i{n}")).await;
        comment(&app, &t.member, &format!("INB-{}", n + 1), "hi").await;
    }
    drain(&app).await;
    app.get("/api/v1/notifications")
        .send()
        .await
        .assert_status(401);
    let all = inbox(&app, &t.admin).await;
    let keys: Vec<&str> = all
        .iter()
        .map(|n| n["issue"]["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["INB-3", "INB-2", "INB-1"], "newest first");

    let page = app
        .get("/api/v1/notifications?limit=2")
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(page.json["items"].as_array().unwrap().len(), 2);
    let cursor = page.json["next_cursor"].as_str().unwrap();
    let rest = app
        .get(&format!("/api/v1/notifications?limit=2&cursor={cursor}"))
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(rest.json["items"][0]["issue"]["key"], "INB-1");

    // Mark one read; the unread filter and count follow.
    let res = app
        .post("/api/v1/notifications/read")
        .token(&t.admin)
        .json(json!({ "ids": [all[0]["id"]] }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json, json!({ "marked": 1, "unread": 2 }));
    let unread_only = app
        .get("/api/v1/notifications?unread=true")
        .token(&t.admin)
        .send()
        .await;
    assert_eq!(unread_only.json["items"].as_array().unwrap().len(), 2);
    assert!(inbox(&app, &t.admin).await[0]["read_at"].is_string());

    // Someone else cannot mark your notifications.
    let res = app
        .post("/api/v1/notifications/read")
        .token(&t.member)
        .json(json!({ "ids": [all[1]["id"]] }))
        .send()
        .await;
    assert_eq!(res.json["marked"], 0);
    assert_eq!(unread(&app, &t.admin).await, 2);

    for bad in [
        json!({}),
        json!({ "ids": [] }),
        json!({ "ids": [all[1]["id"]], "all": true }),
    ] {
        assert_invalid(
            &app.post("/api/v1/notifications/read")
                .token(&t.admin)
                .json(bad)
                .send()
                .await,
            "ids",
        );
    }
    assert_invalid(
        &app.get("/api/v1/notifications?unread=maybe")
            .token(&t.admin)
            .send()
            .await,
        "unread",
    );
    let res = app
        .post("/api/v1/notifications/read")
        .token(&t.admin)
        .json(json!({ "all": true }))
        .send()
        .await;
    assert_eq!(res.json, json!({ "marked": 2, "unread": 0 }));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn notifications_arrive_live_on_the_user_topic(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "LIV").await;
    issue(&app, &t.admin, "LIV", "x").await;
    drain(&app).await;
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &format!("user:{}", t.viewer.id)).await;
    assert_eq!(sse.next().await.0, "ready");
    comment(&app, &t.member, "LIV-1", "hey @liv_viewer").await;
    drain(&app).await;
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "notification.created");
    // It says that something is new, not how much: nothing was counted.
    let entry = inbox(&app, &t.viewer).await[0].clone();
    let what = json!({
        "id": entry["id"], "issue_id": entry["issue"]["id"], "page_id": null, "space_id": null,
    });
    assert_eq!(ev["data"], what);
    app.post("/api/v1/notifications/read")
        .token(&t.viewer)
        .json(json!({ "all": true }))
        .send()
        .await
        .assert_status(200);
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "notifications.read");
    assert_eq!(ev["data"], json!({ "ids": null }));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_fan_out_job_is_idempotent(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "IDE").await;
    issue(&app, &t.admin, "IDE", "x").await;
    drain(&app).await;
    comment(&app, &t.member, "IDE-1", "hi").await;
    let job_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM jobs WHERE kind = $1 AND status = 'queued'")
            .bind(oxidocket::notifications::JOB)
            .fetch_one(app.db())
            .await
            .unwrap();
    let job = jobs::get(app.db(), job_id).await.unwrap().unwrap();
    // A retry after a crash runs the same job again.
    oxidocket::notifications::run_job(app.state.clone(), job.clone())
        .await
        .unwrap();
    oxidocket::notifications::run_job(app.state.clone(), job)
        .await
        .unwrap();
    assert_eq!(inbox(&app, &t.admin).await[0]["events"], 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_fan_outs_fold_into_one_entry(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RAC").await;
    issue(&app, &t.admin, "RAC", "x").await;
    drain(&app).await;
    for n in 0..6 {
        comment(&app, &t.member, "RAC-1", &format!("c{n}")).await;
    }
    let ids: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT id FROM jobs WHERE kind = $1 AND status = 'queued' ORDER BY id")
            .bind(oxidocket::notifications::JOB)
            .fetch_all(app.db())
            .await
            .unwrap();
    assert_eq!(ids.len(), 6);
    let mut work = Vec::new();
    for id in ids {
        let job = jobs::get(app.db(), id).await.unwrap().unwrap();
        work.push(oxidocket::notifications::run_job(app.state.clone(), job));
    }
    for r in futures_util::future::join_all(work).await {
        r.unwrap();
    }
    let a = inbox(&app, &t.admin).await;
    assert_eq!(a.len(), 1, "one unread entry per issue and actor: {a:?}");
    assert_eq!(a[0]["events"], 6);
    assert_eq!(a[0]["comments"], 6);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_huge_fan_out_does_not_make_unrelated_streams_resync(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "BIG").await;
    app.patch("/api/v1/projects/BIG")
        .token(&t.admin)
        .json(json!({ "visibility": "internal" }))
        .send()
        .await
        .assert_status(200);
    let i = issue(&app, &t.admin, "BIG", "popular").await;
    let issue_id = uuid::Uuid::parse_str(i["id"].as_str().unwrap()).unwrap();
    drain(&app).await;
    // 2,000 watchers: far more events in one burst than any one buffer holds.
    sqlx::query(
        "WITH u AS (
             INSERT INTO users (id, username_ct, username_bidx, display_name_ct)
             SELECT gen_random_uuid(), convert_to('w' || g, 'UTF8'), convert_to('w' || g, 'UTF8'),
                    convert_to('Watcher ' || g, 'UTF8') FROM generate_series(1, 2000) g
             RETURNING id)
         INSERT INTO issue_watchers (issue_id, user_id) SELECT $1, id FROM u",
    )
    .bind(issue_id)
    .execute(app.db())
    .await
    .unwrap();
    let (_, mut sse, _) = open(&app, Some(&t.outsider), &format!("user:{}", t.outsider.id)).await;
    assert_eq!(sse.next().await.0, "ready");

    comment(&app, &t.member, "BIG-1", "hello everyone").await;
    let started = std::time::Instant::now();
    drain(&app).await;
    eprintln!("fan-out to 2,001 recipients took {:?}", started.elapsed());
    let notified: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notifications WHERE issue_id = $1")
            .bind(issue_id)
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(notified, 2001, "2,000 watchers and the reporter");

    // The outsider's next event is their own, not a `resync`.
    let probe =
        oxidocket::coord::events::Event::new(format!("user:{}", t.outsider.id), "probe", json!({}));
    app.state.events.publish(app.db(), &probe).await.unwrap();
    let (kind, _) = sse.next().await;
    assert_eq!(kind, "probe");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_changes_reach_your_other_tabs(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "TAB").await;
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &format!("user:{}", t.viewer.id)).await;
    assert_eq!(sse.next().await.0, "ready");
    let off = json!({ "mentioned": true, "assigned": false, "commented": true, "updated": true, "resolved": true });
    app.put("/api/v1/notifications/settings")
        .token(&t.viewer)
        .json(off.clone())
        .send()
        .await
        .assert_status(200);
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "notification_settings.updated");
    assert_eq!(ev["data"], off);
}

// -------------------------------------------------------------------- pages

async fn write_page(app: &TestApp, by: &TestUser, project: &str, body: &str) -> Value {
    let res = app
        .post(&format!("/api/v1/projects/{project}/pages"))
        .token(by)
        .json(json!({ "title": "Plan for ada@example.com", "body": body }))
        .send()
        .await;
    res.assert_status(201);
    res.json.clone()
}

async fn edit_page(app: &TestApp, by: &TestUser, page: &Value, body: &str) {
    let path = format!("/api/v1/pages/{}", page["id"].as_str().expect("id"));
    let now = app.get(&path).token(by).send().await;
    let change = json!({ "body": body, "version": now.json["version"] });
    let res = app.patch(&path).token(by).json(change).send().await;
    res.assert_status(200);
}

async fn call(app: &TestApp, by: &TestUser, method: axum::http::Method, path: &str, body: Value) {
    let req = app.request(method, &format!("/api/v1{path}")).token(by);
    let res = if body.is_null() { req } else { req.json(body) }
        .send()
        .await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_tells_people_it_newly_mentions(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let text = "@men_viewer @men_member @men_outsider @nobody `@men_admin`";
    let p = write_page(&app, &t.member, "MEN", text).await;
    drain(&app).await;
    let got = inbox(&app, &t.viewer).await;
    assert_eq!(got.len(), 1);
    assert_eq!(reasons(&got[0]), ["mentioned"]);
    assert_eq!(got[0]["issue"], Value::Null);
    assert_eq!(got[0]["space"], Value::Null);
    assert_eq!(got[0]["page"]["id"], p["id"]);
    assert_eq!(got[0]["page"]["path"], p["path"]);
    assert_eq!(got[0]["page"]["title"], "Plan for ada@example.com");
    assert_eq!(got[0]["actor"]["username"], "men_member");
    // Not the author, not who cannot see it, not a name in code.
    for by in [&t.member, &t.outsider, &t.admin] {
        assert_eq!(inbox(&app, by).await, Vec::<Value>::new());
    }

    // An edit tells only the people who were not mentioned before.
    edit_page(&app, &t.member, &p, "@men_viewer and @men_admin").await;
    drain(&app).await;
    assert_eq!(unread(&app, &t.viewer).await, 1);
    assert_eq!(inbox(&app, &t.viewer).await[0]["events"], 1);
    assert_eq!(unread(&app, &t.admin).await, 1);

    // Back to an old version: nobody.
    edit_page(&app, &t.member, &p, "nobody").await;
    let restore = format!(
        "/pages/{}/versions/2/restore",
        p["id"].as_str().expect("id")
    );
    let version = json!({ "version": 3 });
    call(&app, &t.member, axum::http::Method::POST, &restore, version).await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.admin).await[0]["events"], 1);

    // Not wanted.
    let off = json!({ "mentioned": false, "assigned": true, "commented": true, "updated": true, "resolved": true });
    call(
        &app,
        &t.viewer,
        axum::http::Method::PUT,
        "/notifications/settings",
        off,
    )
    .await;
    write_page(&app, &t.member, "MEN", "@men_viewer").await;
    drain(&app).await;
    assert_eq!(unread(&app, &t.viewer).await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_cannot_be_used_to_flood_someone(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let p = write_page(&app, &t.member, "MEN", "@men_viewer").await;
    drain(&app).await;
    let first = inbox(&app, &t.viewer).await;
    let again = async || {
        edit_page(&app, &t.member, &p, "-").await;
        edit_page(&app, &t.member, &p, "@men_viewer").await;
        drain(&app).await;
    };
    // In and out of the text: no news, unread or read.
    again().await;
    assert_eq!(inbox(&app, &t.viewer).await, first);
    let all = json!({ "all": true });
    call(
        &app,
        &t.viewer,
        axum::http::Method::POST,
        "/notifications/read",
        all,
    )
    .await;
    again().await;
    assert_eq!(unread(&app, &t.viewer).await, 0);
    // The next day it is.
    sqlx::query("UPDATE notifications SET updated_at = updated_at - interval '25 hours'")
        .execute(app.db())
        .await
        .expect("a day");
    again().await;
    assert_eq!(unread(&app, &t.viewer).await, 1);

    // Quiet for one author is not quiet for another.
    edit_page(&app, &t.admin, &p, "-").await;
    edit_page(&app, &t.admin, &p, "@men_viewer").await;
    drain(&app).await;
    assert_eq!(unread(&app, &t.viewer).await, 2);
}

/// `n` pages by `by`, each mentioning the viewer; their ids.
async fn mention_in_pages(app: &TestApp, by: &TestUser, project: &str, n: i64) -> Vec<Value> {
    let mut pages = Vec::new();
    for _ in 0..n {
        let page = write_page(app, by, project, "@men_viewer").await;
        pages.push(page["id"].clone());
        drain(app).await;
    }
    pages
}

fn page_path(id: &Value) -> String {
    format!("/pages/{}", id.as_str().expect("id"))
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn beyond_the_limit_mentions_are_one_entry_and_none_is_lost(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let pages = mention_in_pages(&app, &t.member, "MEN", MAX_UNREAD + 4).await;
    let (single, folded) = pages.split_at(usize::try_from(MAX_UNREAD).expect("limit"));
    let first = async || inbox(&app, &t.viewer).await[0].clone();
    let ids = |pages: &Value| -> Vec<Value> {
        let pages = pages.as_array().expect("pages").iter();
        pages.map(|p| p["id"].clone()).collect()
    };
    assert_eq!(unread(&app, &t.viewer).await, MAX_UNREAD + 1);
    let entry = first().await;
    assert_eq!(entry["page"]["id"], folded[3]);
    let others = [&folded[2], &folded[1], &folded[0]].map(Clone::clone);
    assert_eq!(ids(&entry["more_pages"]), others);
    assert_eq!(entry["more_pages_count"], 3);
    assert_eq!(inbox(&app, &t.viewer).await[1]["more_pages_count"], 0);

    // Another author has entries of their own, and one that is shared.
    let theirs = mention_in_pages(&app, &t.admin, "MEN", MAX_UNREAD + 2).await;
    assert_eq!(unread(&app, &t.viewer).await, 2 * (MAX_UNREAD + 1));
    let entry = first().await;
    assert_eq!(entry["page"]["id"], theirs[single.len() + 1]);
    assert_eq!(entry["more_pages_count"], 1);
    let entry = async || {
        let all = inbox(&app, &t.viewer).await;
        all[single.len() + 1].clone()
    };
    assert_eq!(entry().await["more_pages_count"], 3);

    // A page that the reader can no longer see is not named.
    let hidden = page_path(&folded[1]);
    call(&app, &t.admin, Method::DELETE, &hidden, Value::Null).await;
    let left = entry().await;
    assert_eq!(
        ids(&left["more_pages"]),
        [folded[2].clone(), folded[0].clone()]
    );
    assert_eq!(left["more_pages_count"], 2);
    let restore = format!("{hidden}/restore");
    call(&app, &t.admin, Method::POST, &restore, Value::Null).await;
    let space = app.post("/api/v1/me/space").token(&t.admin);
    let space = space.json(json!({})).send().await.json["id"].clone();
    for (project, named) in [(space, 1), (json!("MEN"), 3)] {
        let to = json!({ "project": project, "parent_id": null });
        for page in [&folded[0], &folded[1]] {
            let path = format!("{}/move", page_path(page));
            call(&app, &t.admin, Method::POST, &path, to.clone()).await;
        }
        assert_eq!(ids(&entry().await["more_pages"]).len(), named);
    }

    // The page that stands for the others goes: the next one does.
    let gone = page_path(&folded[3]);
    call(&app, &t.admin, Method::DELETE, &gone, Value::Null).await;
    let seen = entry().await;
    assert_eq!(seen["page"]["id"], folded[2]);
    assert_eq!(ids(&seen["more_pages"]), others[1..]);
    let forever = format!("{gone}?permanent=true");
    call(&app, &t.admin, Method::DELETE, &forever, Value::Null).await;
    assert_eq!(unread(&app, &t.viewer).await, 2 * (MAX_UNREAD + 1));

    // Read together, but not if something came after the reader looked.
    let late = mention_in_pages(&app, &t.member, "MEN", 1).await;
    let read = async |entry: &Value| {
        let read = json!({ "ids": [entry["id"]] });
        call(&app, &t.viewer, Method::POST, "/notifications/read", read).await;
    };
    read(&seen).await;
    assert_eq!(unread(&app, &t.viewer).await, 2 * (MAX_UNREAD + 1));
    let entry = first().await;
    assert_eq!(entry["page"]["id"], late[0]);
    assert_eq!(entry["more_pages_count"], 3);
    read(&entry).await;
    assert_eq!(unread(&app, &t.viewer).await, 2 * MAX_UNREAD + 1);
    // Then there is a new one.
    mention_in_pages(&app, &t.member, "MEN", 1).await;
    assert_eq!(first().await["more_pages_count"], 0);
    let read: Vec<Value> = inbox(&app, &t.viewer)
        .await
        .into_iter()
        .filter(|n| !n["read_at"].is_null())
        .collect();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0]["more_pages_count"], 3);
    let all = json!({ "all": true });
    call(&app, &t.viewer, Method::POST, "/notifications/read", all).await;
    assert_eq!(unread(&app, &t.viewer).await, 0);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications")
        .fetch_one(app.db())
        .await
        .expect("count");
    assert_eq!(rows, 2 * (MAX_UNREAD + 1) + 1);
}

/// Whatever someone can no longer see, the next mention arrives.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mentions_arrive_after_many_that_are_hidden(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    work_support::create_project(&app, &t.member, "OLD").await;
    add_member(&app, "OLD", &t.member, &t.viewer, "viewer").await;
    let trashed = mention_in_pages(&app, &t.member, "MEN", MAX_UNREAD).await;
    for id in &trashed {
        call(&app, &t.member, Method::DELETE, &page_path(id), Value::Null).await;
    }
    mention_in_pages(&app, &t.member, "OLD", MAX_UNREAD).await;
    let leave = format!("/projects/OLD/members/{}", t.viewer.id);
    call(&app, &t.member, Method::DELETE, &leave, Value::Null).await;
    assert_eq!(unread(&app, &t.viewer).await, 0);
    let seen = mention_in_pages(&app, &t.member, "MEN", 2).await;
    let got = inbox(&app, &t.viewer).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["page"]["id"], seen[1]);
    assert_eq!(got[0]["more_pages"][0]["id"], seen[0]);
    assert_eq!(got[0]["more_pages_count"], 1);
}

/// `n` pages in the project, written straight to the database.
async fn seed_pages(app: &TestApp, project: uuid::Uuid, n: i32) -> Vec<uuid::Uuid> {
    sqlx::query_scalar(
        "INSERT INTO pages (id, short_id, project_id, title, slug, body, rank, version)
         SELECT gen_random_uuid(), 'a' || translate(lpad(n::text, 7, '0'), '01', 'xy'), $1, 't', 't' || n, '', n::text, 1
           FROM generate_series(1, $2) n RETURNING id",
    )
    .bind(project)
    .bind(n)
    .fetch_all(app.db())
    .await
    .expect("pages")
}

async fn queue_mentions(app: &TestApp, by: &TestUser, of: &TestUser, pages: &[uuid::Uuid]) {
    use oxidocket::notifications::{self, Activity};
    let mut tx = app.db().begin().await.expect("tx");
    for page in pages {
        let activity = Activity {
            page_id: Some(*page),
            actor_id: by.id,
            mentioned: vec![of.id],
            at: chrono::Utc::now(),
            ..Activity::default()
        };
        notifications::queue(&mut tx, &activity)
            .await
            .expect("queue");
    }
    tx.commit().await.expect("commit");
}

/// What one author can do to someone's inbox has an end: it has no more
/// entries with thousands of mentions than with a few.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_mentions_take_no_more_room_than_a_few(pool: PgPool) {
    use oxidocket::notifications::{MAX_PAGES, MAX_UNREAD};
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let all: usize = 2000;
    let pages = seed_pages(&app, t.id().parse().expect("id"), 2000).await;
    queue_mentions(&app, &t.member, &t.viewer, &pages).await;

    // Whatever one person has caused, somebody else's is next.
    let ticket = json!({ "summary": "t", "description": "@men_member" });
    create_issue(&app, &t.admin, "MEN", ticket).await;
    for _ in 0..2 {
        assert!(jobs::run_once(&app.state, "test").await.expect("a job"));
    }
    assert_eq!(unread(&app, &t.member).await, 1);

    drain(&app).await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id = $1")
        .bind(t.viewer.id)
        .fetch_one(app.db())
        .await
        .expect("rows");
    assert_eq!(rows, MAX_UNREAD + 1);
    assert_eq!(unread(&app, &t.viewer).await, MAX_UNREAD + 1);
    let first = async || inbox(&app, &t.viewer).await[0].clone();
    let named = |entry: &Value| entry["more_pages"].as_array().expect("pages").len();
    let single = usize::try_from(MAX_UNREAD).expect("limit");
    // It counts to a thousand.
    let entry = first().await;
    assert_eq!(named(&entry), MAX_PAGES - 1);
    assert_eq!(entry["more_pages_count"], 999);

    // Most of them go, the newest too: it names others that are left.
    sqlx::query(
        "UPDATE pages SET deleted_at = now(), trash_root_id = id
          WHERE id IN (SELECT page_id FROM notification_pages ORDER BY mentioned_at DESC LIMIT $1)",
    )
    .bind(i64::try_from(all - single - 100).expect("count"))
    .execute(app.db())
    .await
    .expect("trash");
    let entry = first().await;
    assert_eq!(entry["page"]["project"]["key"], "MEN");
    assert_eq!(named(&entry), MAX_PAGES - 1);
    assert_eq!(entry["more_pages_count"], 99);
    assert_eq!(entry["events"], 100);
    assert_eq!(unread(&app, &t.viewer).await, MAX_UNREAD + 1);

    // With none left, or without the project, there is nothing to say.
    let hide = "UPDATE pages SET deleted_at = now(), trash_root_id = id
                 WHERE deleted_at IS NULL AND id IN (SELECT page_id FROM notification_pages)";
    sqlx::query(hide).execute(app.db()).await.expect("trash");
    assert_eq!(unread(&app, &t.viewer).await, MAX_UNREAD);
    leave(&app, "MEN", &t.admin, &t.viewer).await;
    assert_eq!(inbox(&app, &t.viewer).await, Vec::<Value>::new());
    assert_eq!(unread(&app, &t.viewer).await, 0);
}

async fn leave(app: &TestApp, project: &str, admin: &TestUser, who: &TestUser) {
    let path = format!("/projects/{project}/members/{}", who.id);
    call(app, admin, axum::http::Method::DELETE, &path, Value::Null).await;
}

/// A mention is news again a day after the last one in the same page, whatever
/// other pages in the same entry did meanwhile. And one page counts once.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_entry_for_many_knows_when_each_page_mentioned_you(pool: PgPool) {
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    mention_in_pages(&app, &t.member, "MEN", MAX_UNREAD).await;
    let mut pages = Vec::new();
    for _ in 0..2 {
        pages.push(write_page(&app, &t.member, "MEN", "@men_viewer").await);
        drain(&app).await;
    }
    let again = async || {
        edit_page(&app, &t.member, &pages[0], "-").await;
        edit_page(&app, &t.member, &pages[0], "@men_viewer").await;
        drain(&app).await;
    };
    let entry = async || inbox(&app, &t.viewer).await[0].clone();
    let before = entry().await;
    assert_eq!(before["more_pages_count"], 1);
    again().await;
    assert_eq!(entry().await, before, "the same day, it is no news");

    // A day later it is, and still one page. The other page is as new as ever.
    let age = async || {
        sqlx::query(
            "UPDATE notification_pages SET mentioned_at = mentioned_at - interval '25 hours'
              WHERE page_id = $1",
        )
        .bind(
            pages[0]["id"]
                .as_str()
                .expect("id")
                .parse::<uuid::Uuid>()
                .expect("id"),
        )
        .execute(app.db())
        .await
        .expect("a day");
    };
    age().await;
    again().await;
    let after = entry().await;
    assert_ne!(after["id"], before["id"]);
    assert_eq!(after["page"]["id"], pages[0]["id"]);
    assert_eq!(
        (&after["more_pages_count"], &after["events"]),
        (&json!(1), &json!(2))
    );

    // Also when the entry was read, and changed an hour ago.
    let all = json!({ "all": true });
    call(
        &app,
        &t.viewer,
        axum::http::Method::POST,
        "/notifications/read",
        all,
    )
    .await;
    again().await;
    assert_eq!(unread(&app, &t.viewer).await, 0);
    age().await;
    again().await;
    assert_eq!(unread(&app, &t.viewer).await, 1);
}

/// What someone can see does not depend on where a page was when it told them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mentions_go_with_pages_that_move(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let t = team(&app, "OLD").await;
    work_support::create_project(&app, &t.admin, "NEW").await;
    add_member(&app, "NEW", &t.admin, &t.member, "member").await;
    add_member(&app, "NEW", &t.admin, &t.viewer, "viewer").await;
    let mention = async |project: &str, n| {
        let mut ids = Vec::new();
        for _ in 0..n {
            let page = write_page(&app, &t.member, project, "@old_viewer").await;
            ids.push(page["id"].clone());
            drain(&app).await;
        }
        ids
    };
    let single = mention("OLD", MAX_UNREAD).await;
    let old = mention("OLD", 3).await;
    let new = mention("NEW", 1).await;
    assert_eq!(unread(&app, &t.viewer).await, MAX_UNREAD + 2);
    for page in [&old[0], &old[1], &single[0]] {
        let to = json!({ "project": "NEW", "parent_id": null });
        let path = format!("{}/move", page_path(page));
        call(&app, &t.admin, Method::POST, &path, to).await;
    }
    assert_eq!(unread(&app, &t.viewer).await, MAX_UNREAD + 2);
    leave(&app, "OLD", &t.admin, &t.viewer).await;
    let got = inbox(&app, &t.viewer).await;
    assert_eq!(got.len(), 2);
    assert_eq!(unread(&app, &t.viewer).await, 2);
    assert_eq!(got[0]["page"]["id"], new[0]);
    let more: Vec<&Value> = got[0]["more_pages"]
        .as_array()
        .expect("pages")
        .iter()
        .map(|p| &p["id"])
        .collect();
    assert_eq!(more, [&old[1], &old[0]]);
    assert_eq!(got[1]["page"]["id"], single[0]);
}

/// How many rows and index entries of `notifications` `work` reads.
async fn rows_read(app: &TestApp, work: impl AsyncFnOnce(&mut sqlx::PgConnection)) -> i64 {
    let mut tx = app.db().begin().await.expect("tx");
    work(&mut tx).await;
    sqlx::query_scalar(
        "SELECT sum(pg_stat_get_xact_tuples_returned(oid))::bigint FROM pg_class
          WHERE oid = 'notifications'::regclass
             OR oid IN (SELECT indexrelid FROM pg_index WHERE indrelid = 'notifications'::regclass)",
    )
    .fetch_one(&mut *tx)
    .await
    .expect("rows read")
}

/// Whatever is hidden from someone displaces nothing that they can see, and
/// reading their inbox does not even touch it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hidden_entries_cost_nothing_and_hide_nothing(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::notifications;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    mention_in_pages(&app, &t.member, "MEN", 3).await;
    for key in ["LFT", "OFF"] {
        work_support::create_project(&app, &t.member, key).await;
        add_member(&app, key, &t.member, &t.viewer, "viewer").await;
        create_issue(&app, &t.member, key, json!({ "summary": "t" })).await;
    }
    mention_in_pages(&app, &t.member, "OFF", 2).await;
    let seed = async |n: i32| {
        sqlx::query(
            "INSERT INTO notifications (id, user_id, issue_id, project_id, reasons, updated_at)
             SELECT gen_random_uuid(), $1, i.id, i.project_id, ARRAY['mentioned'], now() + interval '1 minute'
               FROM issues i, generate_series(1, $2)",
        )
        .bind(t.viewer.id)
        .bind(n)
        .execute(app.db())
        .await
        .expect("seed");
    };
    seed(10).await;
    assert_eq!(unread(&app, &t.viewer).await, 25);
    // Removed from one project, and in the other the tickets are switched off.
    leave(&app, "LFT", &t.member, &t.viewer).await;
    let off = json!({ "tickets_enabled": false });
    call(&app, &t.member, Method::PATCH, "/projects/OFF", off).await;

    let read = async || {
        rows_read(&app, async |conn| {
            let me = t.viewer.id;
            let key = &app.state.config.secret_key;
            assert_eq!(
                notifications::unread_count(conn, me).await.expect("badge"),
                5
            );
            for unread in [true, false] {
                let list = notifications::list(conn, key, me, unread, None, 50).await;
                assert_eq!(list.expect("inbox").len(), 5);
            }
        })
        .await
    };
    let few = read().await;
    assert!(few < 100, "{few} rows for 5 entries");
    seed(5_000).await;
    // With and without statistics, as they come late after such a burst.
    for statistics in [false, true] {
        if statistics {
            sqlx::query("ANALYZE notifications")
                .execute(app.db())
                .await
                .expect("analyze");
        }
        let many = read().await;
        assert!(many < 200, "{many} rows with many hidden, {few} with few");
    }

    // Read at once, except for what arrives after the request, and what is
    // hidden: nobody saw it.
    sqlx::query(
        "UPDATE notifications SET arrived_at = now() + interval '1 minute'
          WHERE id = (SELECT id FROM notifications WHERE page_id IS NOT NULL LIMIT 1)",
    )
    .execute(app.db())
    .await
    .expect("later");
    let res = app
        .post("/api/v1/notifications/read")
        .token(&t.viewer)
        .json(json!({ "all": true }))
        .send()
        .await;
    assert_eq!(res.json, json!({ "marked": 4, "unread": 1 }));
    let on = json!({ "tickets_enabled": true });
    call(&app, &t.member, Method::PATCH, "/projects/OFF", on).await;
    assert_eq!(unread(&app, &t.viewer).await, notifications::MAX_COUNTED);
}

/// Tickets have an entry each, and the badge does not count them all.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_badge_counts_up_to_a_limit(pool: PgPool) {
    use oxidocket::notifications::MAX_COUNTED;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
    let seed = async |n: i64, read: bool| {
        sqlx::query(
            "INSERT INTO notifications (id, user_id, issue_id, project_id, reasons, read_at)
             SELECT gen_random_uuid(), $1, i.id, i.project_id, ARRAY['updated'],
                    CASE WHEN $3 THEN now() END
               FROM issues i, generate_series(1, $2)",
        )
        .bind(t.viewer.id)
        .bind(n)
        .bind(read)
        .execute(app.db())
        .await
        .expect("seed");
    };
    seed(MAX_COUNTED - 1, false).await;
    seed(10, true).await;
    assert_eq!(unread(&app, &t.viewer).await, MAX_COUNTED - 1);
    seed(1_000, false).await;
    assert_eq!(unread(&app, &t.viewer).await, MAX_COUNTED);
}

/// The worst case is a missing badge, not a connection that stays busy.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_inbox_that_takes_too_long_is_given_up(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    write_page(&app, &t.member, "MEN", "@men_viewer").await;
    let ticket = json!({ "summary": "t", "description": "@men_viewer" });
    create_issue(&app, &t.member, "MEN", ticket).await;
    drain(&app).await;
    let id = inbox(&app, &t.viewer).await[0]["id"].clone();
    let slow = "CREATE OR REPLACE FUNCTION page_role_of(p_user uuid, p_project uuid) RETURNS text
                LANGUAGE sql VOLATILE AS $$ SELECT 'viewer' FROM pg_sleep(20) $$";
    sqlx::query(slow).execute(app.db()).await.expect("slow");
    let started = std::time::Instant::now();
    for path in ["/notifications", "/notifications/unread-count"] {
        let path = format!("/api/v1{path}");
        app.get(&path)
            .token(&t.viewer)
            .send()
            .await
            .assert_status(503);
    }
    // Marking does not depend on counting.
    let res = app
        .post("/api/v1/notifications/read")
        .token(&t.viewer)
        .json(json!({ "ids": [id] }))
        .send()
        .await;
    assert_eq!(res.json, json!({ "marked": 1, "unread": null }));
    assert!(started.elapsed().as_secs() < 15);
    // A notice about a space does not count either.
    let mut tx = app.db().begin().await.expect("tx");
    let project = t.id().parse().expect("id");
    let (events, admin) = (&app.state.events, Some(t.admin.id));
    oxidocket::notifications::space_reassigned(&mut tx, events, t.viewer.id, admin, project)
        .await
        .expect("told");
    tx.commit().await.expect("commit");
}

/// People who cannot be told take nobody's place, and everyone else is told,
/// in as many jobs as it takes.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_may_mention_any_number_of_people(pool: PgPool) {
    use oxidocket::notifications::MAX_PEOPLE;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let mut names = String::new();
    let mut readers = Vec::new();
    // Older accounts first: strangers, some gone, and then the readers.
    for n in 0..2 * MAX_PEOPLE + 7 {
        let name = format!("crowd{n}");
        let user = app.user(&name).await;
        if n >= MAX_PEOPLE + 2 {
            readers.push(user.id);
        }
        names.extend(["@", name.as_str(), " "]);
    }
    sqlx::query(
        "INSERT INTO project_members (project_id, user_id, role)
         SELECT $1, unnest($2::uuid[]), 'viewer'",
    )
    .bind(t.id().parse::<uuid::Uuid>().expect("id"))
    .bind(&readers)
    .execute(app.db())
    .await
    .expect("members");
    assert!(readers.len() > MAX_PEOPLE);
    write_page(&app, &t.member, "MEN", &names).await;
    let told = async || -> Vec<uuid::Uuid> {
        sqlx::query_scalar("SELECT user_id FROM notifications ORDER BY user_id")
            .fetch_all(app.db())
            .await
            .expect("told")
    };
    assert!(jobs::run_once(&app.state, "test").await.expect("a job"));
    assert_eq!(told().await.len(), MAX_PEOPLE);
    drain(&app).await;
    readers.sort();
    assert_eq!(told().await, readers);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn notifications_about_a_page_follow_it(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let res = app
        .post("/api/v1/me/space")
        .token(&t.admin)
        .json(json!({}))
        .send()
        .await;
    res.assert_status(201);
    let space = res.json["id"].as_str().expect("id").to_owned();
    // In a space nobody else can see: not even that there is something.
    write_page(&app, &t.admin, &space, "@men_viewer").await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.viewer).await, Vec::<Value>::new());

    let p = write_page(&app, &t.admin, "MEN", "@men_viewer").await;
    let path = format!("/pages/{}", p["id"].as_str().expect("id"));
    drain(&app).await;
    let shown = async || {
        (
            inbox(&app, &t.viewer).await.len(),
            unread(&app, &t.viewer).await,
        )
    };
    assert_eq!(shown().await, (1, 1));
    let to = |project: &str| json!({ "project": project, "parent_id": null });
    call(
        &app,
        &t.admin,
        Method::POST,
        &format!("{path}/move"),
        to(&space),
    )
    .await;
    assert_eq!(shown().await, (0, 0));
    call(
        &app,
        &t.admin,
        Method::POST,
        &format!("{path}/move"),
        to("MEN"),
    )
    .await;
    assert_eq!(shown().await, (1, 1));
    call(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    assert_eq!(shown().await, (0, 0));
    // Nobody can see it there, so "mark all read" leaves it unread.
    let all = json!({ "all": true });
    let read = call(&app, &t.viewer, Method::POST, "/notifications/read", all).await;
    assert_eq!(read["marked"], 0);
    call(
        &app,
        &t.admin,
        Method::POST,
        &format!("{path}/restore"),
        Value::Null,
    )
    .await;
    assert_eq!(shown().await, (1, 1));
    let areas = json!({ "pages_enabled": false });
    call(&app, &t.admin, Method::PATCH, "/projects/MEN", areas).await;
    assert_eq!(shown().await, (0, 0));
    let areas = json!({ "pages_enabled": true });
    call(&app, &t.admin, Method::PATCH, "/projects/MEN", areas).await;

    // In the trash before the job ran: nobody is told.
    let late = write_page(&app, &t.admin, "MEN", "@men_member").await;
    let late = format!("/pages/{}", late["id"].as_str().expect("id"));
    call(&app, &t.admin, Method::DELETE, &late, Value::Null).await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.member).await, Vec::<Value>::new());

    call(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    call(
        &app,
        &t.admin,
        Method::DELETE,
        &format!("{path}?permanent=true"),
        Value::Null,
    )
    .await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications")
        .fetch_one(app.db())
        .await
        .expect("count");
    assert_eq!(left, 0);
}

/// Deleting pages for good locks the pages and then what refers to them. The
/// job takes them in the same order, or the two could wait for each other.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_job_waits_for_a_page_before_it_touches_an_entry(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let p = write_page(&app, &t.member, "MEN", "@men_viewer").await;
    drain(&app).await;
    sqlx::query("UPDATE notifications SET updated_at = updated_at - interval '25 hours'")
        .execute(app.db())
        .await
        .expect("a day");
    edit_page(&app, &t.member, &p, "-").await;
    edit_page(&app, &t.member, &p, "@men_viewer").await;

    let mut deletion = app.db().begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM pages FOR UPDATE")
        .execute(&mut *deletion)
        .await
        .expect("the page");
    let delete = async {
        app.someone_waits_for_a_lock().await;
        sqlx::query("SELECT 1 FROM notifications FOR UPDATE NOWAIT")
            .execute(&mut *deletion)
            .await
            .expect("nobody holds the entry");
        deletion.rollback().await.expect("rollback");
    };
    tokio::join!(drain(&app), delete);
    assert_eq!(inbox(&app, &t.viewer).await[0]["events"], 2);
}

/// Administrators read jobs, also about pages that they cannot open: which one
/// it is, that it is one, and who mentions whom is not theirs to know.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_job_does_not_say_who_mentions_whom(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let root = app.admin("root1").await;
    let res = app
        .post("/api/v1/me/space")
        .token(&t.admin)
        .json(json!({}))
        .send()
        .await;
    let space = res.json["id"].as_str().expect("id").to_owned();
    let p = write_page(&app, &t.admin, &space, "@men_viewer").await;
    let ticket = json!({ "summary": "t", "description": "@men_viewer" });
    create_issue(&app, &t.admin, "MEN", ticket).await;
    let secrets = [
        p["id"].as_str().expect("id").to_owned(),
        t.viewer.id.to_string(),
        t.admin.id.to_string(),
        "men_admin".to_owned(),
    ];
    for state in ["queued", "succeeded"] {
        let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM jobs ORDER BY created_at")
            .fetch_all(app.db())
            .await
            .expect("the jobs");
        assert_eq!(ids.len(), 2);
        let mut shown = Vec::new();
        for id in ids {
            for path in ["admin/jobs", "jobs"] {
                let path = format!("/api/v1/{path}/{id}");
                let mut res = app.get(&path).token(&root).send().await;
                res.assert_status(200);
                for secret in &secrets {
                    assert!(!res.text().contains(secret), "{path}: {}", res.text());
                }
                assert_eq!(res.json["status"], state);
                let job = res.json.as_object_mut().expect("a job");
                job.retain(|k, _| !k.ends_with("_at") && k != "id" && k != "hint");
                shown.push((path.contains("admin"), res.json));
            }
        }
        // A page and a ticket look the same.
        assert_eq!(shown[..2], shown[2..]);
        let list = app.get("/api/v1/admin/jobs").token(&root).send().await;
        for secret in &secrets {
            assert!(!list.text().contains(secret), "{}", list.text());
        }
        drain(&app).await;
    }
}
