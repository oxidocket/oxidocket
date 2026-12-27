// SPDX-License-Identifier: MPL-2.0

//! Mentions and notifications: who is told what, bursts, visibility, settings,
//! the inbox API and live delivery.

mod attachment_support;
mod common;
mod work_support;

use common::{TestApp, TestUser};
use oxidocket::{auth::Viewer, coord::jobs};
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
    // The first count looks at every project once, for 2 seconds at most.
    let ask = async || {
        app.get("/api/v1/notifications/unread-count")
            .token(user)
            .send()
            .await
    };
    let res = common::until_answered(ask).await;
    res.assert_status(200);
    res.json["unread"].as_i64().expect("test helper")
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

/// A change of something else mentions nobody again; a change of the text tells
/// only those who are new in it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_a_changed_description_mentions_people(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let new = json!({ "summary": "Plan", "description": "@men_viewer, look" });
    create_issue(&app, &t.admin, "MEN", new).await;
    drain(&app).await;
    let told = async |user: &TestUser| {
        let all = inbox(&app, user).await;
        let mentions = all
            .iter()
            .filter(|n| reasons(n).contains(&"mentioned".into()));
        mentions.map(|n| n["events"].as_i64()).collect::<Vec<_>>()
    };
    assert_eq!(told(&t.viewer).await, [Some(1)]);
    let change = async |changes: Value| {
        app.patch("/api/v1/issues/MEN-1")
            .token(&t.admin)
            .json(changes)
            .send()
            .await
            .assert_status(200);
        drain(&app).await;
    };

    change(json!({ "priority": "high" })).await;
    change(json!({ "summary": "Plans", "description": "@men_viewer, look" })).await;
    app.post("/api/v1/projects/MEN/issues/bulk-update")
        .token(&t.admin)
        .json(json!({ "issues": ["MEN-1"], "changes": { "priority": "low" } }))
        .send()
        .await
        .assert_status(200);
    drain(&app).await;
    assert_eq!(told(&t.viewer).await, [Some(1)]);
    assert_eq!(told(&t.member).await, []);

    change(json!({ "description": "@men_viewer and @men_member, look" })).await;
    assert_eq!(told(&t.viewer).await, [Some(1)]);
    assert_eq!(told(&t.member).await, [Some(1)]);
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

/// Whoever saves a page mentions only the people whose names they added, however
/// long ago the others were told.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_mention_that_stays_is_no_news(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let p = write_page(&app, &t.member, "MEN", "@men_viewer").await;
    drain(&app).await;
    // Or the quiet period would hide it.
    sqlx::query("UPDATE notifications SET updated_at = updated_at - interval '25 hours'")
        .execute(app.db())
        .await
        .expect("a day");
    let first = inbox(&app, &t.viewer).await;
    assert_eq!(first.len(), 1);
    for by in [&t.admin, &t.member] {
        let text = format!("@men_viewer, says {}", by.username);
        edit_page(&app, by, &p, &text).await;
        drain(&app).await;
        assert_eq!(inbox(&app, &t.viewer).await, first, "{text}");
    }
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

/// A move takes its locks in the order of everything else that writes entries:
/// first the areas, also those of the old project, and then the entries by id.
/// While it waits for one, it holds none that comes later, so nothing that
/// holds the first and wants the others can block it for good.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_takes_its_locks_in_order(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "OLD").await;
    work_support::create_project(&app, &t.admin, "NEW").await;
    let page = write_page(&app, &t.member, "OLD", "x").await["id"].clone();
    // By id in the opposite order of the persons, in which an index has them.
    sqlx::query(
        "INSERT INTO notifications (id, user_id, page_id, project_id, reasons)
         SELECT lpad((100 - row_number() OVER (ORDER BY u.id))::text, 32, '0')::uuid, u.id, p.id, p.project_id, ARRAY['mentioned']
           FROM users u, pages p ORDER BY u.id",
    )
    .execute(app.db())
    .await
    .expect("entries");
    let rest = "SELECT id FROM notifications ORDER BY id OFFSET 1 FOR UPDATE NOWAIT";
    for (first, then) in [
        (
            "SELECT id FROM notifications ORDER BY id LIMIT 1 FOR UPDATE",
            rest,
        ),
        (
            "SELECT user_id FROM notification_areas WHERE project_id = (SELECT project_id FROM pages) LIMIT 1 FOR UPDATE",
            rest,
        ),
    ] {
        let home: uuid::Uuid = sqlx::query_scalar("SELECT project_id FROM pages")
            .fetch_one(app.db())
            .await
            .expect("home");
        let to = if home.to_string() == t.id() {
            "NEW"
        } else {
            "OLD"
        };
        let mut other = app.db().begin().await.expect("tx");
        sqlx::query(first)
            .execute(&mut *other)
            .await
            .expect("first");
        let path = format!("{}/move", page_path(&page));
        let moving = call(
            &app,
            &t.admin,
            Method::POST,
            &path,
            json!({ "project": to, "parent_id": null }),
        );
        let checking = async {
            let waits = "SELECT count(*) FROM pg_stat_activity
                          WHERE datname = current_database() AND wait_event_type = 'Lock'";
            let mut waited = false;
            for _ in 0..500 {
                let n: i64 = sqlx::query_scalar(waits)
                    .fetch_one(app.db())
                    .await
                    .expect("n");
                if n > 0 {
                    waited = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(waited, "nothing waits for {first}");
            let free = sqlx::query(then).fetch_all(&mut *other).await;
            assert!(free.expect(first).len() > 2);
            other.commit().await.expect("commit");
        };
        tokio::join!(moving, checking);
    }
    app.db().close().await;
}

/// Entries are marked read in the order of their ids, as a move takes them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn entries_are_marked_read_by_id(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    for _ in 0..2 {
        write_page(&app, &t.admin, "MEN", "@men_viewer").await;
    }
    drain(&app).await;
    let mut holder = app.db().begin().await.expect("tx");
    let mut ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM notifications ORDER BY id")
        .fetch_all(&mut *holder)
        .await
        .expect("ids");
    let one = "SELECT id FROM notifications WHERE id = $1 FOR UPDATE NOWAIT";
    let first = sqlx::query(one).bind(ids[0]).execute(&mut *holder).await;
    first.expect("free");
    let last = ids[1];
    ids.reverse();
    let read = app.post("/api/v1/notifications/read").token(&t.viewer);
    let (read, ()) = tokio::join!(read.json(json!({ "ids": ids })).send(), async {
        app.someone_waits_for_a_lock().await;
        let next = sqlx::query(one).bind(last).execute(&mut *holder).await;
        next.expect("the later one is free");
        holder.commit().await.expect("commit");
    });
    assert_eq!(read.json["marked"], 2);
    app.db().close().await;
}

/// Whoever changes who can see something locks the project before anything
/// else of it: while they wait for it, whoever holds it can lock every area
/// and refer to the project. So also for what a trigger does on its own.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn whoever_changes_access_locks_the_project_first(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    let root = app.in_person(&app.admin("root1").await).await;
    let space = app.post("/api/v1/me/space").token(&t.member);
    let space = space.json(json!({})).send().await.json["id"].clone();
    let space = space.as_str().expect("id").to_owned();
    write_page(&app, &t.member, "MEN", "x").await;
    write_page(&app, &t.member, &space, "x").await;
    sqlx::query(
        "INSERT INTO notifications (id, user_id, page_id, project_id, reasons)
         SELECT gen_random_uuid(), u.id, p.id, p.project_id, ARRAY['mentioned'] FROM users u, pages p",
    )
    .execute(app.db())
    .await
    .expect("entries");
    let (team, outsider, viewer) = (t.id().to_owned(), t.outsider.id, t.viewer.id);
    let members = |project: &str| format!("/projects/{project}/members");
    let one = |project: &str, who| format!("/projects/{project}/members/{who}");
    let new = json!({ "user_id": outsider, "role": "viewer" });
    let admin = &t.admin;
    let owner = &t.member;
    let left = format!(
        "UPDATE users SET is_active = false WHERE id = '{0}';
         UPDATE users SET deactivated_at = now() - interval '8 days' WHERE id = '{0}'",
        owner.id
    );
    // An empty path: the statement alone, for the triggers.
    for (project, by, method, path, body) in [
        (&team, admin, Method::POST, members(&team), new.clone()),
        (
            &team,
            admin,
            Method::PATCH,
            one(&team, outsider),
            json!({ "role": "member" }),
        ),
        (
            &team,
            admin,
            Method::DELETE,
            one(&team, outsider),
            Value::Null,
        ),
        (
            &team,
            &t.viewer,
            Method::DELETE,
            one(&team, viewer),
            Value::Null,
        ),
        (
            &team,
            admin,
            Method::PATCH,
            "/projects/MEN".into(),
            json!({ "visibility": "internal" }),
        ),
        (&space, owner, Method::POST, members(&space), new),
        (
            &space,
            owner,
            Method::DELETE,
            one(&space, outsider),
            Value::Null,
        ),
        (
            &space,
            owner,
            Method::PATCH,
            "/me/space".into(),
            json!({ "visibility": "internal" }),
        ),
        (
            &space,
            owner,
            Method::PATCH,
            "/me/space".into(),
            json!({ "visibility": "private" }),
        ),
        (
            &space,
            &root,
            Method::POST,
            format!("/admin/spaces/{space}/access"),
            json!({ "reason": "asked" }),
        ),
        (
            &team,
            admin,
            Method::PUT,
            String::new(),
            json!(format!(
                "DELETE FROM project_members WHERE project_id = '{team}' AND user_id = '{}'",
                owner.id
            )),
        ),
        (
            &team,
            admin,
            Method::PUT,
            String::new(),
            json!(format!(
                "INSERT INTO project_members (project_id, user_id, role) VALUES ('{team}', '{viewer}', 'viewer')"
            )),
        ),
        (
            &space,
            admin,
            Method::PUT,
            String::new(),
            json!("UPDATE space_access SET expires_at = now()"),
        ),
        (
            &space,
            &root,
            Method::POST,
            format!("/admin/spaces/{space}/owner"),
            json!({ "user_id": outsider }),
        ),
    ] {
        let what = format!("{method} {path} {body}");
        if path.ends_with("/owner") {
            let done = sqlx::raw_sql(sqlx::AssertSqlSafe(left.clone()));
            done.execute(app.db()).await.expect("left");
        }
        let mut holder = app.db().begin().await.expect("tx");
        let lock = "SELECT 1 FROM projects WHERE id = $1::uuid FOR NO KEY UPDATE";
        let lock = sqlx::query(lock).bind(project);
        lock.execute(&mut *holder).await.expect("held");
        let change = async {
            match body.as_str() {
                Some(sql) if path.is_empty() => {
                    let done = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()));
                    done.execute(app.db()).await.expect(sql);
                }
                _ => call(&app, by, method.clone(), &path, body.clone()).await,
            }
        };
        tokio::join!(change, async {
            app.someone_waits_for_a_lock().await;
            for sql in [
                "SELECT 1 FROM notification_areas WHERE project_id = $1::uuid FOR UPDATE NOWAIT",
                "SELECT 1 FROM projects WHERE id = $1::uuid FOR KEY SHARE NOWAIT",
            ] {
                let free = sqlx::query(sql).bind(project).execute(&mut *holder);
                assert!(free.await.expect(&what).rows_affected() > 0, "{what}");
            }
            // A statement on its own has its row before any trigger runs.
            if !path.is_empty() {
                let sql =
                    "SELECT 1 FROM project_members WHERE project_id = $1::uuid FOR UPDATE NOWAIT";
                let free = sqlx::query(sql).bind(project).execute(&mut *holder);
                free.await.expect(&what);
            }
            // That does not see a row that was only just added: whoever adds the
            // same one waits for it.
            if method == Method::POST && path.ends_with("/members") {
                let patience = "SET LOCAL lock_timeout = '2s'";
                sqlx::query(patience)
                    .execute(&mut *holder)
                    .await
                    .expect("set");
                let sql = "INSERT INTO project_members (project_id, user_id, role) VALUES ($1::uuid, $2, 'viewer')";
                let same = sqlx::query(sql).bind(project).bind(outsider);
                same.execute(&mut *holder).await.expect(&what);
            }
            holder.rollback().await.expect("rollback");
        });
    }
    app.db().close().await;
}

/// As for people (`tests/lock_order.rs`): a change of a project does not wait
/// for those who only refer to it, as an audit entry does, nor they for it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn changing_a_project_does_not_wait_for_references(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(common::own_pool(pool.clone()).await);
    let t = team(&app, "MEN").await;
    let mut import = app.db().begin().await.expect("tx");
    let refer = sqlx::query("SELECT 1 FROM projects FOR KEY SHARE");
    refer.execute(&mut *import).await.expect("held");
    let change = json!({ "visibility": "internal" });
    let change = call(&app, &t.admin, Method::PATCH, "/projects/MEN", change);
    let done = tokio::time::timeout(std::time::Duration::from_secs(20), change).await;
    done.expect("it waited");
    import.rollback().await.expect("rollback");
    app.db().close().await;

    // And no change of a column makes PostgreSQL lock it as if it were deleted.
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT indexrelid::regclass::text FROM pg_index
          WHERE indrelid = 'projects'::regclass AND indisunique
            AND indpred IS NULL AND indexprs IS NULL ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .expect("indexes");
    assert_eq!(keys, ["projects_key_key", "projects_pkey"]);
}

/// `{page}`, `{trashed}`, `{issue}`, `{comment}`, `{file}`, `{files}` (links to
/// some), `"{tickets}"` and `"{entries}"` in a request by `who` are whatever there is at that moment: others create and delete it
/// meanwhile.
async fn fill(app: &TestApp, who: &TestUser, text: &str) -> String {
    let mut text = text.to_owned();
    for (name, sql) in [
        (
            "{page}",
            "SELECT id::text FROM pages WHERE deleted_at IS NULL AND $1::uuid IS NOT NULL ORDER BY random() LIMIT 1",
        ),
        (
            "{trashed}",
            "SELECT id::text FROM pages WHERE id = trash_root_id AND $1::uuid IS NOT NULL ORDER BY random() LIMIT 1",
        ),
        (
            "{issue}",
            "SELECT p.key || '-' || i.number FROM issues i JOIN projects p ON p.id = i.project_id
              WHERE $1::uuid IS NOT NULL ORDER BY random() LIMIT 1",
        ),
        (
            "{comment}",
            "SELECT p.key || '-' || i.number || '/comments/' || c.id
               FROM comments c JOIN issues i ON i.id = c.issue_id JOIN projects p ON p.id = i.project_id
              WHERE $1::uuid IS NOT NULL ORDER BY random() LIMIT 1",
        ),
        (
            "{file}",
            "SELECT id::text FROM attachments WHERE $1::uuid IS NOT NULL ORDER BY random() LIMIT 1",
        ),
        (
            "{files}",
            "SELECT string_agg('[a](/api/v1/attachments/' || id || '/content)', ' ')
               FROM (SELECT id FROM attachments WHERE $1::uuid IS NOT NULL ORDER BY random() LIMIT 3) a",
        ),
        (
            "\"{tickets}\"",
            "SELECT string_agg(to_json(key)::text, ',')
               FROM (SELECT p.key || '-' || i.number AS key FROM issues i JOIN projects p ON p.id = i.project_id
                      WHERE p.key = 'ONE' AND $1::uuid IS NOT NULL ORDER BY random() LIMIT 3) i",
        ),
        (
            "\"{entries}\"",
            "SELECT string_agg(to_json(id)::text, ',')
               FROM (SELECT id FROM notifications WHERE user_id = $1 ORDER BY random() LIMIT 40) n",
        ),
    ] {
        if text.contains(name) {
            let found: Option<Option<String>> = sqlx::query_scalar(sql)
                .bind(who.id)
                .fetch_optional(app.db())
                .await
                .expect(name);
            text = text.replace(name, &found.flatten().unwrap_or_default());
        }
    }
    text
}

/// The answers that are the server's fault, of several who each do their
/// requests one after the other, all at the same time.
async fn faults(
    app: &TestApp,
    clients: Vec<Vec<(&TestUser, axum::http::Method, String, Value)>>,
) -> Vec<String> {
    let clients = clients.into_iter().map(|requests| async move {
        let mut faults = Vec::new();
        for (by, method, path, body) in requests {
            let path = fill(app, by, &path).await;
            let body = fill(app, by, &body.to_string()).await;
            let body: Value = serde_json::from_str(&body).expect("still JSON");
            let what = format!("{method} {path} {body}");
            let req = app.request(method, &format!("/api/v1{path}")).token(by);
            let res = if body.is_null() { req } else { req.json(body) };
            let res = res.send().await;
            if res.status.is_server_error() {
                faults.push(format!("{what}: {}", res.text()));
            }
        }
        faults
    });
    futures_util::future::join_all(clients).await.concat()
}

/// Taking someone's access away never fails because the project changes.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn removing_a_member_while_the_project_changes_works(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    write_page(&app, &t.member, "MEN", "@men_viewer @men_member").await;
    let mut people = Vec::new();
    for n in 0..4 {
        people.push(app.user(&format!("person{n}")).await);
    }
    sqlx::query(
        "INSERT INTO notifications (id, user_id, page_id, project_id, reasons)
         SELECT gen_random_uuid(), u.id, p.id, p.project_id, ARRAY['mentioned'] FROM users u, pages p",
    )
    .execute(app.db())
    .await
    .expect("entries");
    let admin = &t.admin;
    let visibility = |n| json!({ "visibility": if n % 2 == 0 { "internal" } else { "private" } });
    let switching = (0..60).map(|n| (admin, Method::PATCH, "/projects/MEN".into(), visibility(n)));
    let mut clients = vec![switching.collect()];
    for who in &people {
        let new = json!({ "user_id": who.id, "role": "viewer" });
        let one = format!("/projects/MEN/members/{}", who.id);
        let both = [
            (admin, Method::POST, "/projects/MEN/members".into(), new),
            (admin, Method::DELETE, one, Value::Null),
        ];
        clients.push(both.into_iter().cycle().take(60).collect());
    }
    assert_eq!(faults(&app, clients).await, [""; 0]);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM project_members")
        .fetch_one(app.db())
        .await
        .expect("members");
    assert_eq!(left, 3);
    app.db().close().await;
}

/// All that changes who sees what, and what is shown, at once in a few
/// projects: none of it may end as a deadlock, neither a request nor a job.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn changes_at_the_same_time_do_not_fail(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::{attachments::CLEANUP_JOB, pages::trash};
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "ONE").await;
    // Whose accounts change, so that the tokens of the others stay.
    let spare = [app.user("spare0").await, app.user("spare1").await];
    let root = [app.admin("root0").await, app.admin("root1").await];
    work_support::create_project(&app, &t.admin, "TWO").await;
    let space = app.post("/api/v1/me/space").token(&t.admin);
    let space = space.json(json!({})).send().await.json["id"].clone();
    let projects = ["ONE", "TWO", space.as_str().expect("id")];
    let everyone = "@one_admin @one_member @one_viewer @one_outsider @spare0 @spare1 @root0 @root1";
    // Texts are about everyone, and use files that other texts use as well.
    let text = format!("{everyone} {{files}}");
    for project in projects {
        for _ in 0..3 {
            attachment_support::upload(&app, &t.admin, project).await;
        }
        for _ in 0..2 {
            write_page(&app, &t.admin, project, everyone).await;
        }
    }
    for _ in 0..6 {
        let ticket = json!({ "summary": "t", "description": everyone });
        create_issue(&app, &t.admin, "ONE", ticket).await;
    }
    drain(&app).await;

    let seed: u64 = rand::random();
    let mut random = random(seed);
    let people = [&t.member, &t.viewer, &t.outsider, &spare[0], &spare[1]];
    let readers = [
        &t.member,
        &t.viewer,
        &t.outsider,
        &t.admin,
        &root[0],
        &root[1],
    ];
    let mut clients = Vec::new();
    for _ in 0..6 {
        let mut requests = Vec::new();
        for _ in 0..110 {
            let project = projects[random(3)];
            let team = projects[random(2)];
            let who = people[random(people.len())];
            let reader = readers[random(readers.len())];
            let (root, spare, yes) = (&root[random(2)], &spare[random(2)], random(2) == 0);
            let admin = &t.admin;
            let one = format!("/projects/{project}/members/{}", who.id);
            let account = format!("/users/{}", spare.id);
            let role = if yes { "viewer" } else { "member" };
            let visibility = if yes { "internal" } else { "private" };
            let (method, by, path, body) = match random(39) {
                0 | 1 => (
                    Method::POST,
                    admin,
                    format!("/projects/{project}/members"),
                    json!({ "user_id": who.id, "role": role }),
                ),
                2 => (Method::DELETE, admin, one, Value::Null),
                3 => (Method::PATCH, admin, one, json!({ "role": role })),
                4 => (
                    Method::PATCH,
                    admin,
                    format!("/projects/{team}"),
                    json!({ "visibility": visibility }),
                ),
                5 => (
                    Method::PATCH,
                    admin,
                    "/projects/TWO".into(),
                    json!({ "tickets_enabled": yes }),
                ),
                6 => (
                    Method::PATCH,
                    admin,
                    "/me/space".into(),
                    // Mostly private: only then does an administrator have to open it.
                    json!({ "visibility": (["private", "private", "private", "internal"][random(4)]),
                            "name": format!("space-{}", random(3)) }),
                ),
                7 | 8 => (
                    Method::POST,
                    admin,
                    format!("/projects/{project}/pages"),
                    json!({ "title": "New", "body": text }),
                ),
                9 => (
                    Method::POST,
                    admin,
                    format!("/projects/{project}/pages"),
                    json!({ "title": "Below", "body": text, "parent_id": "{page}" }),
                ),
                10 | 36..=38 => (
                    Method::POST,
                    admin,
                    "/pages/{page}/move".into(),
                    json!({ "project": project, "parent_id": null }),
                ),
                11 | 12 => (Method::DELETE, admin, "/pages/{page}".into(), Value::Null),
                13 => (
                    Method::POST,
                    admin,
                    "/pages/{trashed}/restore".into(),
                    Value::Null,
                ),
                14 => (
                    Method::DELETE,
                    admin,
                    "/pages/{trashed}?permanent=true".into(),
                    Value::Null,
                ),
                28 | 29 => (
                    Method::PATCH,
                    admin,
                    "/pages/{page}".into(),
                    json!({ "version": 1 + random(2), "body": text }),
                ),
                30 => (
                    Method::PATCH,
                    admin,
                    "/issues/{issue}".into(),
                    json!({ "description": text }),
                ),
                31 => (
                    Method::PATCH,
                    admin,
                    "/issues/{comment}".into(),
                    json!({ "body": text }),
                ),
                32 => (
                    Method::POST,
                    admin,
                    "/projects/ONE/issues/bulk-update".into(),
                    json!({ "issues": ["{tickets}"], "changes": { "description": text } }),
                ),
                35 => (
                    Method::POST,
                    admin,
                    "/pages/{page}/versions/1/restore".into(),
                    Value::Null,
                ),
                33 | 34 => (
                    Method::DELETE,
                    admin,
                    "/attachments/{file}".into(),
                    Value::Null,
                ),
                15 | 27 => (
                    Method::POST,
                    admin,
                    format!("/projects/{team}/issues"),
                    json!({ "summary": "New", "description": text }),
                ),
                16 | 17 => (
                    Method::POST,
                    admin,
                    "/issues/{issue}/comments".into(),
                    json!({ "body": text }),
                ),
                18 => (
                    Method::DELETE,
                    admin,
                    "/issues/{comment}".into(),
                    Value::Null,
                ),
                19 => (Method::DELETE, admin, "/issues/{issue}".into(), Value::Null),
                20 => (
                    Method::PATCH,
                    root,
                    account,
                    json!({ "is_admin": yes, "is_active": random(2) == 0 }),
                ),
                21 => (
                    Method::PATCH,
                    root,
                    "/admin/settings".into(),
                    json!({ "personal_spaces_enabled": random(3) > 0, "max_token_lifetime_days": 90,
                            "existing_tokens": { "action": "grace", "days": 30 } }),
                ),
                22 => (
                    Method::POST,
                    root,
                    format!("/admin/spaces/{}/access", projects[2]),
                    json!({ "reason": "asked" }),
                ),
                23 | 24 => (
                    Method::POST,
                    reader,
                    "/notifications/read".into(),
                    json!({ "ids": ["{entries}"] }),
                ),
                25 => (
                    Method::POST,
                    reader,
                    "/notifications/read".into(),
                    json!({ "all": true }),
                ),
                _ => (
                    Method::GET,
                    reader,
                    "/notifications/unread-count".into(),
                    Value::Null,
                ),
            };
            requests.push((by, method, path, body));
        }
        clients.push(requests);
    }
    let working = async || {
        loop {
            drain(&app).await;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let passing = async {
        loop {
            // What takes a month or an hour, in the order of locks. And tokens
            // that a change of the settings or an account has something to do with.
            for sql in [
                "SELECT 1 FROM projects ORDER BY id FOR NO KEY UPDATE;
                 UPDATE pages SET deleted_at = now() - interval '1 year' WHERE trash_root_id =
                    (SELECT id FROM pages WHERE id = trash_root_id ORDER BY random() LIMIT 1)",
                "SELECT 1 FROM projects WHERE kind = 'personal' FOR NO KEY UPDATE;
                 UPDATE space_access SET expires_at = now()
                  WHERE id = (SELECT id FROM space_access WHERE expires_at > now() LIMIT 1)",
                "UPDATE attachments SET unused_since = now() - interval '1 year'
                  WHERE id = (SELECT id FROM attachments WHERE unused_since IS NOT NULL LIMIT 1
                                 FOR NO KEY UPDATE SKIP LOCKED)",
                "UPDATE api_tokens SET revoked_at = NULL, expires_at = NULL
                  WHERE id = (SELECT id FROM api_tokens ORDER BY random() LIMIT 1)",
            ] {
                sqlx::raw_sql(sql).execute(app.db()).await.expect(sql);
            }
            for job in [trash::JOB, CLEANUP_JOB] {
                let queued = jobs::enqueue(app.db(), job, json!({}), None).await;
                queued.expect("queued");
            }
            for project in projects {
                let path = format!("/api/v1/projects/{project}/attachments?name=a");
                let sent = app.post(&path).token(&t.admin).body("", b"a file".to_vec());
                let sent = sent.send().await;
                assert!(!sent.status.is_server_error(), "{}", sent.text());
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let faults = tokio::select! {
        faults = faults(&app, clients) => faults,
        ((), ()) = async { tokio::join!(working(), working()) } => unreachable!(),
        () = passing => unreachable!(),
    };
    assert_eq!(faults, [""; 0], "seed {seed}");
    let failed: Vec<String> =
        sqlx::query_scalar("SELECT last_error FROM jobs WHERE last_error IS NOT NULL")
            .fetch_all(app.db())
            .await
            .expect("jobs");
    assert_eq!(failed, [""; 0], "seed {seed}");
    assert_eq!(
        attachment_support::wrongly_counted(app.db()).await,
        0,
        "seed {seed}"
    );
    app.db().close().await;
}

/// Whatever changes or deletes many people's entries locks them by id, and
/// before that what they are about. The foreign keys on their own would take
/// them in any order.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn entries_are_locked_by_id_after_what_they_are_about(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::pages::trash;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    let run = async |conn: &mut sqlx::PgConnection, sql: String| {
        let done = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()));
        done.execute(conn).await.expect(&sql).rows_affected()
    };
    for what in ["page", "purge", "issue", "comment", "job", "page job"] {
        let mut conn = app.db().acquire().await.expect("conn");
        let both = "@men_member @men_viewer";
        let ticket = create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
        let key = ticket["key"].as_str().expect("key");
        let said = comment(&app, &t.admin, key, both).await;
        let said = said["id"].as_str().expect("id");
        if what != "job" {
            drain(&app).await;
        }
        let text = if what == "page job" { both } else { "x" };
        let page = write_page(&app, &t.admin, "MEN", text).await["id"].clone();
        let page = page.as_str().expect("id");
        if !what.ends_with("job") {
            drain(&app).await;
        }
        let issue = ticket["id"].as_str().expect("id");
        let (about, table, subject) = match what {
            "page" | "purge" | "page job" => (format!("'{page}', NULL, NULL"), "pages", page),
            "comment" => (format!("NULL, '{issue}', '{said}'"), "comments", said),
            _ => (format!("NULL, '{issue}', '{said}'"), "issues", issue),
        };
        // The ids are in the opposite order of the persons, in which an index
        // and a job have them. Two days old: another mention is news again.
        run(
            &mut conn,
            format!(
                "DELETE FROM notifications;
                 INSERT INTO notifications (id, user_id, page_id, issue_id, comment_id, project_id, actor_id, reasons, updated_at)
                 SELECT lpad((100 - row_number() OVER (ORDER BY id))::text, 32, '0')::uuid, id, {about}, '{}', '{}', ARRAY['mentioned'], now() - interval '2 days'
                   FROM users WHERE id IN ('{}', '{}') ORDER BY id",
                t.id(),
                t.admin.id,
                t.member.id,
                t.viewer.id
            ),
        )
        .await;
        if matches!(what, "page" | "purge") {
            let path = format!("/pages/{page}");
            call(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
        }
        if what == "purge" {
            run(
                &mut conn,
                "UPDATE pages SET deleted_at = now() - interval '1 year' WHERE deleted_at IS NOT NULL".into(),
            )
            .await;
            let queued = jobs::enqueue(app.db(), trash::JOB, json!({}), None).await;
            queued.expect("queued");
        }
        let mut holder = app.db().begin().await.expect("tx");
        let first = "SELECT id FROM notifications ORDER BY id LIMIT 1 FOR UPDATE";
        assert_eq!(run(&mut holder, first.into()).await, 1);
        let change = async {
            let path = match what {
                "page" => format!("/pages/{page}?permanent=true"),
                "issue" => format!("/issues/{key}"),
                "comment" => format!("/issues/{key}/comments/{said}"),
                _ => return drain(&app).await,
            };
            call(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
        };
        tokio::join!(change, async {
            app.someone_waits_for_a_lock().await;
            let rest = "SELECT id FROM notifications ORDER BY id OFFSET 1 FOR UPDATE NOWAIT";
            assert_eq!(run(&mut holder, rest.into()).await, 1, "{what}");
            // The comments of a ticket go with it, and a job tells of one.
            let too = (table == "issues").then_some(("comments", said));
            for (table, id) in [(table, subject)].into_iter().chain(too) {
                let held = format!("SELECT 1 FROM {table} WHERE id = '{id}' FOR UPDATE NOWAIT");
                let held = sqlx::raw_sql(sqlx::AssertSqlSafe(held));
                assert!(held.execute(&mut *conn).await.is_err(), "{what}: {table}");
            }
            holder.commit().await.expect("commit");
        });
        let left: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notifications WHERE comment_id IS NULL")
                .fetch_one(app.db())
                .await
                .expect("count");
        let kept = matches!(what, "comment" | "page job");
        assert_eq!(left, if kept { 2 } else { 0 }, "{what}");
    }
    app.db().close().await;
}

/// The administrator's own area and the place of the owner's notices are
/// locked together, by person: a change of the settings takes both so too.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn opening_a_space_locks_areas_by_person(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(common::own_pool(pool).await);
    let owner = app.user("owner").await;
    let root = app.in_person(&app.admin("root1").await).await;
    assert!(owner.id < root.id);
    let space = app.post("/api/v1/me/space").token(&owner).json(json!({}));
    let space = space.send().await.json["id"].clone();
    let space = space.as_str().expect("id");
    let lock = async |conn: &mut sqlx::PgConnection, who: uuid::Uuid| {
        let sql = "SELECT 1 FROM notification_areas WHERE user_id = $1 FOR UPDATE NOWAIT";
        let done = sqlx::query(sql).bind(who).execute(conn).await;
        assert_eq!(done.expect("free").rows_affected(), 1);
    };
    sqlx::query(
        "INSERT INTO notification_areas (user_id, project_id, area, updated_at, shown, unread)
         VALUES ($1, $3::uuid, 'notices', now(), false, false), ($2, $3::uuid, 'pages', now(), false, false)",
    )
    .bind(owner.id)
    .bind(root.id)
    .bind(space)
    .execute(app.db())
    .await
    .expect("areas");
    let mut holder = app.db().begin().await.expect("tx");
    lock(&mut holder, owner.id).await;
    let path = format!("/admin/spaces/{space}/access");
    let opening = call(
        &app,
        &root,
        Method::POST,
        &path,
        json!({ "reason": "asked" }),
    );
    tokio::join!(opening, async {
        app.someone_waits_for_a_lock().await;
        lock(&mut holder, root.id).await;
        holder.commit().await.expect("commit");
    });
    assert_eq!(unread(&app, &owner).await, 1);
    // Only locked: whoever may open the space changes nothing for its owner.
    for sql in [
        "UPDATE notification_areas SET shown = false, unread = false",
        "UPDATE space_access SET expires_at = expires_at",
    ] {
        let done = sqlx::query(sql).execute(app.db()).await.expect(sql);
        assert!(done.rows_affected() > 0, "{sql}");
    }
    let marked: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT user_id FROM notification_areas WHERE shown OR unread")
            .fetch_all(app.db())
            .await
            .expect("marked");
    assert!(!marked.contains(&owner.id));
    app.db().close().await;
}

/// A job holds a personal space against changes, some of which mark areas more
/// than once: none is new in between. In a project it need not wait for them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_job_waits_for_a_change_of_a_space_only(pool: PgPool) {
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    let space = app
        .post("/api/v1/me/space")
        .token(&t.admin)
        .json(json!({ "visibility": "internal" }));
    let space = space.send().await.json["id"].clone();
    for (project, waits) in [("MEN", false), (space.as_str().expect("id"), true)] {
        write_page(&app, &t.admin, project, "@men_viewer").await;
        let mut change = app.db().begin().await.expect("tx");
        sqlx::query("SELECT 1 FROM projects FOR NO KEY UPDATE")
            .execute(&mut *change)
            .await
            .expect("held");
        if waits {
            tokio::join!(drain(&app), async {
                app.someone_waits_for_a_lock().await;
                change.rollback().await.expect("rollback");
            });
        } else {
            let done = tokio::time::timeout(std::time::Duration::from_secs(20), drain(&app));
            done.await.expect("it waited");
            change.rollback().await.expect("rollback");
        }
    }
    assert_eq!(inbox(&app, &t.viewer).await.len(), 2);
    app.db().close().await;
}

/// A job does not wait for long: whoever holds a space for minutes would have
/// all workers wait. It comes back later, and that is not a failed attempt.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_job_that_waits_too_long_goes_back_to_the_queue(pool: PgPool) {
    let mut config = oxidocket::config::Config::for_tests("postgres://unused");
    config.notify_wait = std::time::Duration::from_millis(200);
    let app = TestApp::with_config(common::own_pool(pool).await, config);
    let t = team(&app, "MEN").await;
    let space = app
        .post("/api/v1/me/space")
        .token(&t.admin)
        .json(json!({ "visibility": "internal" }));
    let space = space.send().await.json["id"].clone();
    let space = space.as_str().expect("id");
    write_page(&app, &t.admin, space, "@men_viewer").await;
    write_page(&app, &t.admin, "MEN", "@men_viewer").await;
    let mut change = app.db().begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM projects WHERE id = $1::uuid FOR NO KEY UPDATE")
        .bind(space)
        .execute(&mut *change)
        .await
        .expect("held");
    let done = tokio::time::timeout(std::time::Duration::from_secs(20), drain(&app));
    done.await.expect("it waited");
    assert_eq!(
        inbox(&app, &t.viewer).await.len(),
        1,
        "the other job is done"
    );
    let jobs =
        "SELECT status, attempts, last_error, run_at > now() FROM jobs WHERE status <> 'succeeded'";
    let left: Vec<(String, i32, Option<String>, bool)> = sqlx::query_as(jobs)
        .fetch_all(app.db())
        .await
        .expect("jobs");
    assert_eq!(left, [("queued".to_owned(), 0, None, true)]);
    change.rollback().await.expect("rollback");
    sqlx::query("UPDATE jobs SET run_at = now() WHERE status = 'queued'")
        .execute(app.db())
        .await
        .expect("due");
    drain(&app).await;
    assert_eq!(inbox(&app, &t.viewer).await.len(), 2);
    app.db().close().await;
}

/// What a job is about can change while it waits: a page that moved is found
/// in its new project, and a comment that is gone still mentioned someone.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_job_copes_with_what_changed_meanwhile(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "OLD").await;
    let new = work_support::create_project(&app, &t.admin, "NEW").await;
    add_member(&app, "NEW", &t.admin, &t.outsider, "viewer").await;
    write_page(&app, &t.admin, "OLD", "@old_outsider @old_viewer").await;
    let mut moving = app.db().begin().await.expect("tx");
    sqlx::query("UPDATE pages SET project_id = $1::uuid")
        .bind(new["id"].as_str().expect("id"))
        .execute(&mut *moving)
        .await
        .expect("moved");
    tokio::join!(drain(&app), async {
        app.someone_waits_for_a_lock().await;
        moving.commit().await.expect("commit");
    });
    assert_eq!(inbox(&app, &t.viewer).await, Vec::<Value>::new());
    assert_eq!(inbox(&app, &t.outsider).await.len(), 1);

    let ticket = create_issue(&app, &t.admin, "OLD", json!({ "summary": "t" })).await;
    let key = ticket["key"].as_str().expect("key");
    let said = comment(&app, &t.admin, key, "@old_viewer").await["id"].clone();
    let path = format!("/issues/{key}/comments/{}", said.as_str().expect("id"));
    call(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    drain(&app).await;
    assert_eq!(inbox(&app, &t.viewer).await.len(), 1);
    let failed: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE last_error IS NOT NULL")
        .fetch_one(app.db())
        .await
        .expect("jobs");
    assert_eq!(failed, 0);
    app.db().close().await;
}

/// Also those that are read already, on their own or of many.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn read_mentions_go_with_their_pages_too(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let t = team(&app, "OLD").await;
    work_support::create_project(&app, &t.admin, "NEW").await;
    add_member(&app, "NEW", &t.admin, &t.member, "member").await;
    add_member(&app, "NEW", &t.admin, &t.viewer, "viewer").await;
    let mut pages = Vec::new();
    for _ in 0..=MAX_UNREAD {
        let page = write_page(&app, &t.member, "OLD", "@old_viewer").await;
        pages.push(page["id"].clone());
        drain(&app).await;
    }
    let all = json!({ "all": true });
    call(&app, &t.viewer, Method::POST, "/notifications/read", all).await;
    let (single, of_many) = (&pages[0], pages.last().expect("pages"));
    for page in [single, of_many] {
        let to = json!({ "project": "NEW", "parent_id": null });
        let path = format!("{}/move", page_path(page));
        call(&app, &t.admin, Method::POST, &path, to).await;
    }
    leave(&app, "OLD", &t.admin, &t.viewer).await;
    let got = inbox(&app, &t.viewer).await;
    let ids: Vec<&Value> = got.iter().map(|n| &n["page"]["id"]).collect();
    assert_eq!(ids, [of_many, single]);
    assert!(got.iter().all(|n| !n["read_at"].is_null()));
    assert_eq!(unread(&app, &t.viewer).await, 0);
}

/// How many rows and index entries of the notifications `work` reads.
async fn rows_read(app: &TestApp, work: impl AsyncFnOnce(&mut sqlx::PgConnection)) -> i64 {
    let mut tx = app.db().begin().await.expect("tx");
    // The tables here are so small that reading all of them would be cheaper.
    let no_scan = sqlx::query("SET LOCAL enable_seqscan = off");
    no_scan.execute(&mut *tx).await.expect("set");
    // Also counts what the connection did before and has not reported yet.
    let so_far = async |conn: &mut sqlx::PgConnection| -> i64 {
        sqlx::query_scalar(
            "SELECT sum(pg_stat_get_xact_tuples_returned(oid))::bigint FROM pg_class
              WHERE relname IN ('notifications', 'notification_areas')
                 OR oid IN (SELECT indexrelid FROM pg_index
                             WHERE indrelid IN ('notifications'::regclass, 'notification_areas'::regclass))",
        )
        .fetch_one(conn)
        .await
        .expect("rows read")
    };
    let before = so_far(&mut tx).await;
    work(&mut tx).await;
    so_far(&mut tx).await - before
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
                notifications::unread_count(conn, Viewer::in_person(me))
                    .await
                    .expect("badge"),
                5
            );
            for unread in [true, false] {
                let list =
                    notifications::list(conn, key, Viewer::in_person(me), unread, None, 50).await;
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

/// An entry for `who` in each of `n` new projects with this visibility, the
/// first one the oldest.
async fn seed_projects(app: &TestApp, who: &TestUser, key: &str, visibility: &str, n: i32) {
    let mut tx = app.db().begin().await.expect("tx");
    sqlx::query(
        "INSERT INTO projects (id, key, name, visibility)
         SELECT gen_random_uuid(), $1 || n, 'x', $2 FROM generate_series(1, $3) n",
    )
    .bind(key)
    .bind(visibility)
    .bind(n)
    .execute(&mut *tx)
    .await
    .expect("projects");
    sqlx::query(
        "INSERT INTO notifications (id, user_id, issue_id, project_id, reasons, updated_at)
         SELECT gen_random_uuid(), $1, (SELECT id FROM issues LIMIT 1), id, ARRAY['mentioned'],
                now() + substr(key, length($2) + 1)::int * interval '1 second'
           FROM projects WHERE key LIKE $2 || '%'",
    )
    .bind(who.id)
    .bind(key)
    .execute(&mut *tx)
    .await
    .expect("entries");
    tx.commit().await.expect("commit");
}

/// Neither do hidden projects: each is found out once. And of those that
/// someone can see, only as many are looked at as it takes.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_number_of_projects_does_not_matter(pool: PgPool) {
    use oxidocket::notifications;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
    let me = t.viewer.id;
    seed_projects(&app, &t.viewer, "SEE", "internal", 3).await;
    seed_projects(&app, &t.viewer, "HID", "private", 1_500).await;
    assert_eq!(unread(&app, &t.viewer).await, 3);
    let badge = async |expected: i64| {
        // Often enough for a connection to keep a plan that fits any person.
        for _ in 0..6 {
            assert_eq!(unread(&app, &t.viewer).await, expected);
        }
        // Without what an index still has of rows that are gone. They stay while
        // anything older runs, such as the statistics that PostgreSQL makes.
        let mut tries = 1;
        loop {
            let vacuum = sqlx::query("VACUUM notification_areas");
            vacuum.execute(app.db()).await.expect("vacuum");
            let rows = rows_read(&app, async |conn| {
                let count = notifications::unread_count(conn, Viewer::in_person(me)).await;
                assert_eq!(count.expect("badge"), expected);
            })
            .await;
            if rows < 60 || tries == 20 {
                break rows;
            }
            tries += 1;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    };
    let rows = badge(3).await;
    assert!(rows < 60, "{rows} rows with many hidden projects");

    // Shown first and hidden later costs their reader nothing, not even once.
    seed_projects(&app, &t.viewer, "WAS", "internal", 1_500).await;
    sqlx::query("UPDATE projects SET visibility = 'private' WHERE key LIKE 'WAS%'")
        .execute(app.db())
        .await
        .expect("hidden");
    let marked: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notification_areas WHERE shown OR unread")
            .fetch_one(app.db())
            .await
            .expect("marked");
    assert_eq!(marked, 3);
    let rows = badge(3).await;
    assert!(rows < 60, "{rows} rows after many were hidden");

    seed_projects(&app, &t.viewer, "ALL", "internal", 1_500).await;
    let key = &app.state.config.secret_key;
    let rows = rows_read(&app, async |conn| {
        let list = notifications::list(conn, key, Viewer::in_person(me), false, None, 10).await;
        assert_eq!(list.expect("inbox").len(), 11);
    })
    .await;
    assert!(
        rows < 400,
        "{rows} rows for a page of many visible projects"
    );

    // Page by page, all of them come, in order.
    let mut after = None;
    let mut all = Vec::new();
    loop {
        let mut conn = app.db().acquire().await.expect("conn");
        let mut tries = 1;
        // Reading may take 2 s, of which this needs less than 1, but not on a busy
        // computer. Each try begins anew: this is about what comes, not how soon.
        let list = loop {
            match notifications::list(&mut conn, key, Viewer::in_person(me), false, after, 399)
                .await
            {
                Ok(list) => break list,
                Err(oxidocket::error::ApiError::Overloaded) if tries < 20 => tries += 1,
                Err(e) => panic!("{e:?} after {tries} tries"),
            }
        };
        all.extend(list.iter().map(|n| (n.updated_at, n.id)));
        after = all.last().copied();
        if list.len() < 400 {
            break;
        }
    }
    assert_eq!(all.len(), 1_503);
    assert!(all.is_sorted_by(|a, b| a > b));
}

/// What was found out before the time was over is kept: whoever tries again
/// gets there.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_slow_inbox_is_not_lost_for_good(pool: PgPool) {
    use oxidocket::notifications;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
    seed_projects(&app, &t.viewer, "SEE", "internal", 2).await;
    seed_projects(&app, &t.viewer, "HID", "private", 200).await;
    let slow = "CREATE OR REPLACE FUNCTION ticket_role_of(p_user uuid, p_project uuid) RETURNS text
                LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                    PERFORM pg_sleep(0.01);
                    RETURN project_role_of(p_user, p_project, 'in_person');
                END $$";
    sqlx::query(slow).execute(app.db()).await.expect("slow");
    let mut conn = app.db().acquire().await.expect("conn");
    let mut tries = 1;
    // Also when all are marked read, which has its own limit.
    let marked = async || {
        let started = std::time::Instant::now();
        let events = &app.state.events;
        let viewer = Viewer::in_person(t.viewer.id);
        let marked = notifications::mark_all_read(app.db(), events, viewer).await;
        assert!(started.elapsed().as_secs() < 5);
        marked.expect("marked")
    };
    let count = loop {
        match notifications::unread_count(&mut conn, Viewer::in_person(t.viewer.id)).await {
            Ok(n) => break n,
            Err(oxidocket::error::ApiError::Overloaded) if tries < 20 => tries += 1,
            Err(e) => panic!("{e:?} after {tries} tries"),
        }
    };
    assert!(tries > 1, "not slow enough to test anything");
    assert_eq!((count, marked().await), (2, 2));
    drop(conn);
    app.db().close().await;
}

/// Everything that hides entries and shows them again. Each time their reader
/// looks while they are hidden, so that the area is left out from then on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn whatever_shows_entries_again_is_noticed_at_once(pool: PgPool) {
    use axum::http::Method;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let own = async |by: &TestUser| {
        let res = app.post("/api/v1/me/space").token(by).json(json!({}));
        let space = res.send().await;
        space.assert_status(201);
        space.json["id"].as_str().expect("id").to_owned()
    };
    let (space, other) = (own(&t.member).await, own(&t.admin).await);
    add_member(&app, &space, &t.member, &t.viewer, "viewer").await;
    let ticket = json!({ "summary": "t", "description": "@men_viewer" });
    create_issue(&app, &t.member, "MEN", ticket).await;
    let page = write_page(&app, &t.member, "MEN", "@men_viewer").await["id"].clone();
    write_page(&app, &t.member, &space, "@men_viewer").await;
    drain(&app).await;
    let me = t.viewer.id;
    let sql = async |sql: String| {
        let done = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()));
        done.execute(app.db()).await.expect(&sql);
    };
    // An hour in someone's space is not for tokens.
    let viewer = app.in_person(&t.viewer).await;
    let look = async || {
        (
            inbox(&app, &viewer).await.len(),
            unread(&app, &viewer).await,
        )
    };
    // The first two are in the project, the last one in the space.
    assert_eq!(look().await, (3, 3));

    let project = |set: &str| format!("UPDATE projects SET {set} WHERE key = 'MEN'");
    let shared = |set: &str| format!("UPDATE projects SET {set} WHERE id = '{space}'");
    let user = |set: &str| format!("UPDATE users SET {set} WHERE id = '{me}'");
    let leave = |id: &str| {
        format!("DELETE FROM project_members WHERE user_id = '{me}' AND project_id = '{id}'")
    };
    let join = |id: &str| {
        format!(
            "INSERT INTO project_members (project_id, user_id, role) VALUES ('{id}', '{me}', 'viewer')"
        )
    };
    let spaces = |on: bool| {
        format!(
            "UPDATE instance_settings SET settings = settings || '{{\"personal_spaces_enabled\": {on}}}'"
        )
    };
    let hour = "now() + interval '1 hour'";
    let access = format!(
        "INSERT INTO space_access (id, project_id, user_id, reason, expires_at)
         VALUES (gen_random_uuid(), '{space}', '{me}', 'x', {hour})"
    );
    let steps = [
        ("tickets", project("tickets_enabled = false"), 2),
        ("", project("tickets_enabled = true"), 3),
        ("pages", project("pages_enabled = false"), 2),
        ("", project("pages_enabled = true"), 3),
        ("removed", leave(t.id()), 1),
        ("internal", project("visibility = 'internal'"), 3),
        ("private", project("visibility = 'private'"), 1),
        ("administrator", user("is_admin = true"), 3),
        ("", user("is_admin = false"), 1),
        ("member", join(t.id()), 3),
        ("spaces off", spaces(false), 2),
        ("", spaces(true), 3),
        ("not shared", leave(&space), 2),
        ("open space", shared("visibility = 'internal'"), 3),
        ("", shared("visibility = 'private'"), 2),
        (
            "administrator with access",
            format!("{access}; {}", user("is_admin = true")),
            3,
        ),
        (
            "expired",
            format!("UPDATE space_access SET expires_at = now() WHERE user_id = '{me}'"),
            2,
        ),
        (
            "extended",
            format!("UPDATE space_access SET expires_at = {hour} WHERE user_id = '{me}'"),
            3,
        ),
        ("", user("is_admin = false"), 2),
        ("shared", join(&space), 3),
    ];
    for (what, change, seen) in steps {
        sql(change.clone()).await;
        assert_eq!(
            look().await,
            (seen, i64::try_from(seen).expect("few")),
            "{what}: {change}"
        );
    }

    let path = page_path(&page);
    let post = async |what: &str, body| {
        call(
            &app,
            &t.admin,
            Method::POST,
            &format!("{path}/{what}"),
            body,
        )
        .await;
    };
    call(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    assert_eq!(look().await, (2, 2));
    post("restore", Value::Null).await;
    assert_eq!(look().await, (3, 3));
    let to = |project: &str| json!({ "project": project, "parent_id": null });
    post("move", to(&other)).await;
    assert_eq!(look().await, (2, 2));
    post("move", to("MEN")).await;
    assert_eq!(look().await, (3, 3));

    // Nothing unread is not nothing to show, and something new is unread.
    call(
        &app,
        &t.viewer,
        Method::POST,
        "/notifications/read",
        json!({ "all": true }),
    )
    .await;
    assert_eq!(look().await, (3, 0));
    let ticket = json!({ "summary": "t", "description": "@men_viewer" });
    create_issue(&app, &t.member, "MEN", ticket).await;
    drain(&app).await;
    assert_eq!(look().await, (4, 1));
}

/// Someone looks while access is being given, and finds nothing yet. Whoever
/// is first, the entries are there afterwards.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn access_given_during_a_look_counts(pool: PgPool) {
    use oxidocket::notifications;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    let ticket = json!({ "summary": "t", "description": "@men_viewer" });
    create_issue(&app, &t.member, "MEN", ticket).await;
    drain(&app).await;
    let hide = async || {
        for sql in [
            "UPDATE projects SET tickets_enabled = false WHERE key = 'MEN'",
            // As if nobody had looked since.
            "UPDATE notification_areas SET shown = true, unread = true",
        ] {
            sqlx::query(sql).execute(app.db()).await.expect("hidden");
        }
    };
    let show = "UPDATE projects SET tickets_enabled = true WHERE key = 'MEN'";
    let look = async |conn: &mut sqlx::PgConnection| {
        let count = notifications::unread_count(conn, Viewer::in_person(t.viewer.id)).await;
        assert_eq!(count.expect("badge"), 0);
    };

    hide().await;
    let mut giving = app.db().begin().await.expect("tx");
    sqlx::query(show)
        .execute(&mut *giving)
        .await
        .expect("shown");
    look(&mut *app.db().acquire().await.expect("conn")).await;
    giving.commit().await.expect("commit");
    assert_eq!(unread(&app, &t.viewer).await, 1);

    hide().await;
    let mut looking = app.db().begin().await.expect("tx");
    look(&mut looking).await;
    let db = app.db().clone();
    let giving = tokio::spawn(async move { sqlx::query(show).execute(&db).await });
    // It waits for the look to end.
    let waits = async || {
        let sql = "SELECT count(*) FROM pg_stat_activity
                    WHERE datname = current_database() AND wait_event_type = 'Lock'";
        let n: i64 = sqlx::query_scalar(sql)
            .fetch_one(app.db())
            .await
            .expect("n");
        n > 0
    };
    for _ in 0..500 {
        if waits().await {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(waits().await && !giving.is_finished());
    looking.commit().await.expect("commit");
    giving.await.expect("joined").expect("shown");
    assert_eq!(unread(&app, &t.viewer).await, 1);
    app.db().close().await;
}

/// Access is given while an area is only just being created: whoever gives it
/// cannot see the area, and a reader who looks in between sees no access yet.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn access_given_while_an_entry_arrives_counts(pool: PgPool) {
    use oxidocket::notifications;
    let app = TestApp::new(common::own_pool(pool).await);
    let t = team(&app, "MEN").await;
    create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
    let space = app
        .post("/api/v1/me/space")
        .token(&t.member)
        .json(json!({}));
    let space = space.send().await.json["id"].clone();
    let space = space.as_str().expect("id");
    write_page(&app, &t.member, space, "x").await;
    let (me, project) = (t.outsider.id, t.id());
    let spaces = |on: bool| {
        format!(
            "UPDATE instance_settings SET settings = settings || '{{\"personal_spaces_enabled\": {on}}}'"
        )
    };
    let hour = format!(
        "INSERT INTO space_access (id, project_id, user_id, reason, expires_at)
         VALUES (gen_random_uuid(), '{space}', '{me}', 'x', now() + interval '1 hour')"
    );
    for give in [
        format!(
            "INSERT INTO project_members (project_id, user_id, role) VALUES ('{project}', '{me}', 'viewer')"
        ),
        format!("UPDATE projects SET visibility = 'internal' WHERE id = '{project}'"),
        format!("UPDATE users SET is_admin = true WHERE id = '{me}'"),
        hour.clone(),
        spaces(true),
    ] {
        let in_space = give == hour || give == spaces(true);
        let run = async |conn: &mut sqlx::PgConnection, sql: String| {
            let done = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()));
            done.execute(conn).await.expect(&sql);
        };
        let mut conn = app.db().acquire().await.expect("conn");
        run(
            &mut conn,
            format!(
                "DELETE FROM notifications; DELETE FROM notification_areas;
                 DELETE FROM project_members WHERE user_id = '{me}';
                 UPDATE projects SET visibility = 'private'; UPDATE users SET is_admin = false WHERE id = '{me}'; {}",
                // An administrator without an hour, or shared without the setting.
                if give == hour {
                    format!("UPDATE users SET is_admin = true WHERE id = '{me}'")
                } else if give == spaces(true) {
                    format!(
                        "INSERT INTO project_members (project_id, user_id, role) VALUES ('{space}', '{me}', 'viewer'); {}",
                        spaces(false)
                    )
                } else {
                    String::new()
                }
            ),
        )
        .await;
        let mut arriving = app.db().begin().await.expect("tx");
        let about = if in_space {
            ("page_id", "pages")
        } else {
            ("issue_id", "issues")
        };
        let entry = format!(
            "INSERT INTO notifications (id, user_id, {}, project_id, reasons)
             SELECT gen_random_uuid(), '{me}', id, project_id, ARRAY['updated'] FROM {}",
            about.0, about.1
        );
        run(&mut arriving, entry).await;
        let mut giving = app.db().begin().await.expect("tx");
        run(&mut giving, give.clone()).await;
        arriving.commit().await.expect("commit");
        let count = notifications::unread_count(&mut conn, Viewer::in_person(me)).await;
        assert_eq!(count.expect("badge"), 0);
        giving.commit().await.expect("commit");
        let count = notifications::unread_count(&mut conn, Viewer::in_person(me)).await;
        assert_eq!(count.expect("badge"), 1, "{give}");
    }
    app.db().close().await;
}

/// Numbers below `n`, always the same for a seed: repeat a failure with it.
fn random(seed: u64) -> impl FnMut(usize) -> usize {
    let mut state = seed;
    move |n| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).expect("fits") % n
    }
}

/// Many changes in any order: after each, the inbox and the badge are what a
/// plain query says that knows nothing of `notification_areas`.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_inbox_is_right_after_any_changes(pool: PgPool) {
    use axum::http::Method;
    use oxidocket::notifications;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let two = work_support::create_project(&app, &t.admin, "TWO").await;
    let mut projects = vec![
        t.id().to_owned(),
        two["id"].as_str().expect("id").to_owned(),
    ];
    for by in [&t.member, &t.admin] {
        let res = app.post("/api/v1/me/space").token(by).json(json!({}));
        let res = res.send().await;
        projects.push(res.json["id"].as_str().expect("id").to_owned());
    }
    let mut pages = Vec::new();
    for project in &projects {
        let by = if project == &projects[2] {
            &t.member
        } else {
            &t.admin
        };
        for _ in 0..3 {
            pages.push(write_page(&app, by, project, "x").await["id"].clone());
        }
    }
    let issue = create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
    let issue = issue["id"].as_str().expect("id").to_owned();

    // Something for everyone everywhere, so that what changes access shows.
    for who in [&t.viewer, &t.member, &t.outsider] {
        sqlx::query(
            "INSERT INTO notifications (id, user_id, issue_id, page_id, project_id, reasons, updated_at)
             SELECT gen_random_uuid(), $1, x.issue, x.page, x.project, ARRAY['mentioned'], clock_timestamp()
               FROM (SELECT id AS issue, NULL::uuid AS page, project_id AS project FROM issues
                     UNION ALL SELECT NULL, id, project_id FROM pages) x",
        )
        .bind(who.id)
        .execute(app.db())
        .await
        .expect("entries");
    }

    let seed: u64 = rand::random();
    let mut random = random(seed);
    let plain = "SELECT n.id, n.read_at IS NULL FROM notifications n
         LEFT JOIN pages g ON g.id = n.page_id
          WHERE n.user_id = $1
            AND CASE WHEN n.issue_id IS NOT NULL THEN ticket_role_of($1, n.project_id) IS NOT NULL
                     WHEN n.page_id IS NOT NULL THEN g.deleted_at IS NULL AND page_role_of($1, g.project_id, 'in_person') IS NOT NULL
                     WHEN n.bundle IS NOT NULL THEN page_role_of($1, n.project_id, 'in_person') IS NOT NULL AND EXISTS (
                          SELECT 1 FROM notification_pages m JOIN pages b ON b.id = m.page_id
                           WHERE m.bundle = n.bundle AND b.deleted_at IS NULL)
                     ELSE true END
          ORDER BY n.updated_at DESC, n.id DESC";
    let (mut before, mut differences) = (Vec::new(), 0);
    for step in 0..400 {
        let project = &projects[random(projects.len())];
        let who = [&t.viewer, &t.member, &t.outsider][random(3)];
        let (me, page, yes) = (who.id, &pages[random(pages.len())], random(2) == 0);
        let path = page_path(page);
        let api = async |method: Method, path: &str, body: Value| {
            // Not everything is possible in every state.
            let req = app
                .request(method, &format!("/api/v1{path}"))
                .token(&t.admin);
            if body.is_null() { req } else { req.json(body) }
                .send()
                .await;
        };
        let change = match random(19) {
            0 | 1 => format!(
                "INSERT INTO project_members (project_id, user_id, role)
                 VALUES ('{project}', '{me}', 'viewer') ON CONFLICT DO NOTHING"
            ),
            2 | 3 => format!("DELETE FROM project_members WHERE project_id = '{project}' AND user_id = '{me}'"),
            4 => format!("UPDATE project_members SET role = 'member' WHERE project_id = '{project}'"),
            5 => format!(
                "UPDATE projects SET visibility = '{}' WHERE id = '{project}'",
                if yes { "internal" } else { "private" }
            ),
            6 => format!("UPDATE projects SET tickets_enabled = {yes} WHERE id = '{project}' AND kind = 'team' AND pages_enabled"),
            7 => format!("UPDATE projects SET pages_enabled = {yes} WHERE id = '{project}' AND kind = 'team' AND tickets_enabled"),
            8 => format!("UPDATE users SET is_admin = {yes} WHERE id = '{me}'"),
            9 => format!(
                "UPDATE users SET is_active = {} WHERE id = '{me}'",
                random(4) > 0
            ),
            10 => format!(
                "UPDATE instance_settings SET settings = settings || '{{\"personal_spaces_enabled\": {yes}}}'"
            ),
            11 => format!(
                "INSERT INTO space_access (id, project_id, user_id, reason, expires_at)
                 SELECT gen_random_uuid(), id, '{me}', 'x', now() + interval '1 hour' FROM projects
                  WHERE id = '{project}' AND kind = 'personal'"
            ),
            12 => format!("UPDATE space_access SET expires_at = now() WHERE user_id = '{me}'"),
            13 if yes => {
                api(Method::DELETE, &path, Value::Null).await;
                "SELECT 'trash'".into()
            }
            13 => {
                api(Method::POST, &format!("{path}/restore"), Value::Null).await;
                "SELECT 'restore'".into()
            }
            14 => {
                let to = json!({ "project": project, "parent_id": null });
                api(Method::POST, &format!("{path}/move"), to).await;
                format!("SELECT 'move to {project}'")
            }
            // The same by any other code that changes pages, several at once.
            15 => format!("UPDATE pages SET deleted_at = NULL, trash_root_id = NULL, slug = 's{step}-' || short_id, rank = 'r{step}' || short_id WHERE deleted_at IS NOT NULL"),
            16 => format!(
                "UPDATE pages SET project_id = '{project}', slug = 's{step}-' || short_id, rank = 'r{step}' || short_id
                  WHERE id IN (SELECT id FROM pages ORDER BY md5(id::text || '{step}') LIMIT 3)"
            ),
            17 => format!(
                "UPDATE notifications SET updated_at = clock_timestamp()
                  WHERE id = (SELECT id FROM notifications WHERE user_id = '{me}' ORDER BY id LIMIT 1)"
            ),
            _ if yes => format!(
                "INSERT INTO notifications (id, user_id, issue_id, project_id, reasons, updated_at)
                 SELECT gen_random_uuid(), '{me}', id, project_id, ARRAY['updated'], clock_timestamp()
                   FROM issues WHERE id = '{issue}'"
            ),
            _ => format!(
                "WITH b AS (INSERT INTO notifications (id, user_id, bundle, project_id, reasons, updated_at)
                            SELECT gen_random_uuid(), '{me}', gen_random_uuid(), project_id, ARRAY['mentioned'], clock_timestamp()
                              FROM pages WHERE id = {0} AND {1} RETURNING bundle),
                      s AS (INSERT INTO notifications (id, user_id, page_id, project_id, reasons, updated_at)
                            SELECT gen_random_uuid(), '{me}', id, project_id, ARRAY['mentioned'], clock_timestamp()
                              FROM pages WHERE id = {0} AND NOT {1} RETURNING id)
                 SELECT count(*) FROM b, s;
                 INSERT INTO notification_pages (bundle, page_id, mentioned_at)
                 SELECT bundle, {0}, now() FROM notifications n WHERE bundle IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM notification_pages m WHERE m.bundle = n.bundle)",
                page.to_string().replace('"', "'"),
                random(2) == 0
            ),
        };
        let done = sqlx::raw_sql(sqlx::AssertSqlSafe(change.clone()));
        done.execute(app.db()).await.expect(&change);
        if random(8) == 0 {
            let done =
                notifications::mark_all_read(app.db(), &app.state.events, Viewer::in_person(me))
                    .await;
            done.expect("marked");
        }
        let mut now = Vec::new();
        for who in [&t.viewer, &t.member, &t.outsider] {
            let context = format!("seed {seed}, step {step}: {change}");
            let expected: Vec<(uuid::Uuid, bool)> = sqlx::query_as(plain)
                .bind(who.id)
                .fetch_all(app.db())
                .await
                .expect(&context);
            let mut conn = app.db().acquire().await.expect("conn");
            // Which is asked for first should not matter.
            let mut badge = None;
            if yes {
                badge = Some(
                    notifications::unread_count(&mut conn, Viewer::in_person(who.id))
                        .await
                        .expect(&context),
                );
            }
            let key = &app.state.config.secret_key;
            let list =
                notifications::list(&mut conn, key, Viewer::in_person(who.id), false, None, 500)
                    .await;
            let list: Vec<_> = (list.expect(&context).iter())
                .map(|n| (n.id, n.read_at.is_none()))
                .collect();
            let badge = match badge {
                Some(n) => n,
                None => notifications::unread_count(&mut conn, Viewer::in_person(who.id))
                    .await
                    .expect(&context),
            };
            assert_eq!(list, expected, "{context}");
            let unread = expected.iter().filter(|e| e.1).count();
            assert_eq!(badge, i64::try_from(unread).expect("few"), "{context}");
            now.push(expected);
        }
        // By this the inbox goes through the areas.
        let older: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notifications n LEFT JOIN notification_areas a USING (user_id, project_id, area)
              WHERE a.updated_at IS NULL OR a.updated_at < n.updated_at",
        )
        .fetch_one(app.db())
        .await
        .expect("areas");
        assert_eq!(older, 0, "seed {seed}, step {step}: {change}");
        differences += usize::from(now != before);
        before = now;
    }
    assert!(
        differences > 40,
        "seed {seed}: only {differences} changes were visible"
    );
}

/// All of one's own, however many, and nobody else's.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn marking_all_read_is_for_oneself(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    create_issue(&app, &t.admin, "MEN", json!({ "summary": "t" })).await;
    for (who, n) in [(&t.viewer, 2_500), (&t.member, 3)] {
        sqlx::query(
            "INSERT INTO notifications (id, user_id, issue_id, project_id, reasons)
             SELECT gen_random_uuid(), $1, i.id, i.project_id, ARRAY['updated']
               FROM issues i, generate_series(1, $2)",
        )
        .bind(who.id)
        .bind(n)
        .execute(app.db())
        .await
        .expect("seed");
    }
    let all = app.post("/api/v1/notifications/read").token(&t.viewer);
    let res = all.json(json!({ "all": true })).send().await;
    assert_eq!(res.json, json!({ "marked": 2_500, "unread": 0 }));
    assert_eq!(unread(&app, &t.member).await, 3);
}

/// "Mark all read" goes by when something was added to an entry, so that has
/// to be right for an entry of many as well.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn what_is_added_to_an_entry_arrives_anew(pool: PgPool) {
    use oxidocket::notifications::MAX_UNREAD;
    let app = TestApp::new(pool);
    let t = team(&app, "MEN").await;
    let ticket = json!({ "summary": "t", "description": "@men_viewer" });
    create_issue(&app, &t.member, "MEN", ticket).await;
    mention_in_pages(&app, &t.member, "MEN", MAX_UNREAD + 1).await;
    let recent = async || -> (i64, i64) {
        sqlx::query_as(
            "SELECT count(*) FILTER (WHERE issue_id IS NOT NULL), count(*) FILTER (WHERE bundle IS NOT NULL)
               FROM notifications WHERE user_id = $1 AND arrived_at > now() - interval '1 hour'",
        )
        .bind(t.viewer.id)
        .fetch_one(app.db())
        .await
        .expect("recent")
    };
    sqlx::query("UPDATE notifications SET arrived_at = now() - interval '1 day'")
        .execute(app.db())
        .await
        .expect("older");
    assert_eq!(recent().await, (0, 0));
    comment(&app, &t.member, "MEN-1", "@men_viewer").await;
    mention_in_pages(&app, &t.member, "MEN", 1).await;
    assert_eq!(recent().await, (1, 1));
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
    let slow = "CREATE OR REPLACE FUNCTION page_role_of(p_user uuid, p_project uuid, p_reach text) RETURNS text
                LANGUAGE sql VOLATILE AS $$ SELECT 'viewer' FROM pg_sleep(120) $$";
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
    assert!(started.elapsed().as_secs() < 60);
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
    call(&app, &t.viewer, Method::POST, "/notifications/read", all).await;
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
    let app = TestApp::new(common::own_pool(pool).await);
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
    app.db().close().await;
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
