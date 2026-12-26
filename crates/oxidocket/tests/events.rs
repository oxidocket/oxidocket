// SPDX-License-Identifier: MPL-2.0

//! Realtime: events published on changes, and the SSE stream.

mod common;
mod work_support;

use std::time::Duration;

use common::{TestApp, TestUser};
use oxidocket::coord::events::Event;
use serde_json::json;
use sqlx::PgPool;
use work_support::{caught_up, issue, listen, open, team};

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn stream_authorizes_every_topic(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SSE").await;
    let i = issue(&app, &t.admin, "SSE", "x").await;
    let project = format!("project:{}", t.id());
    let issue_topic = format!("issue:{}", i["id"].as_str().unwrap());

    assert_eq!(open(&app, None, &project).await.0, 401);
    assert_eq!(open(&app, Some(&t.outsider), &project).await.0, 404);
    assert_eq!(open(&app, Some(&t.outsider), &issue_topic).await.0, 404);
    // A missing project looks the same as a hidden one.
    assert_eq!(
        open(
            &app,
            Some(&t.outsider),
            &format!("project:{}", uuid::Uuid::now_v7())
        )
        .await
        .0,
        404
    );
    // Only your own user topic.
    assert_eq!(
        open(&app, Some(&t.viewer), &format!("user:{}", t.admin.id))
            .await
            .0,
        404
    );
    assert_eq!(open(&app, Some(&t.viewer), "project:nope").await.0, 422);
    assert_eq!(open(&app, Some(&t.viewer), "").await.0, 422);
    // One hidden topic rejects the whole subscription.
    let other = team(&app, "OTH").await;
    let mixed = format!("{project},project:{}", other.id());
    assert_eq!(open(&app, Some(&t.viewer), &mixed).await.0, 404);

    let (status, mut sse, content_type) = open(
        &app,
        Some(&t.viewer),
        &format!("{project},{issue_topic},user:{}", t.viewer.id),
    )
    .await;
    assert_eq!(status, 200);
    assert!(content_type.starts_with("text/event-stream"));
    let (kind, data) = sse.next().await;
    assert_eq!(kind, "ready");
    assert_eq!(data["topics"].as_array().unwrap().len(), 3);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn stream_delivers_changes_for_subscribed_topics_only(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "LIVE").await;
    let other = team(&app, "OTH").await;
    caught_up(&app).await;
    let (status, mut sse, _) = open(&app, Some(&t.viewer), &format!("project:{}", t.id())).await;
    assert_eq!(status, 200);
    assert_eq!(sse.next().await.0, "ready");

    issue(&app, &other.admin, "OTH", "not for you").await;
    let created = issue(&app, &t.member, "LIVE", "for you").await;
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "issue.created");
    assert_eq!(ev["topic"], format!("project:{}", t.id()));
    assert_eq!(ev["kind"], "issue.created");
    assert_eq!(ev["data"]["key"], "LIVE-1");
    assert_eq!(ev["data"]["id"], created["id"]);
    // Who made the change, so clients can say "Ada changed the status".
    let member = json!(t.member.id.to_string());
    assert_eq!(ev["data"]["actor_id"], member);

    app.patch("/api/v1/issues/LIVE-1")
        .token(&t.member)
        .json(json!({ "summary": "renamed", "priority": "high" }))
        .send()
        .await
        .assert_status(200);
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "issue.updated");
    assert_eq!(ev["data"]["fields"], json!(["summary", "priority"]));
    assert_eq!(ev["data"]["actor_id"], member);
    assert!(ev["id"].is_string(), "events carry an id: {ev}");

    // Rolled-back changes publish nothing: the next event is the comment.
    app.patch("/api/v1/issues/LIVE-1")
        .token(&t.member)
        .json(json!({ "summary": "" }))
        .send()
        .await
        .assert_status(422);
    app.post("/api/v1/issues/LIVE-1/comments")
        .token(&t.member)
        .json(json!({ "body": "hello" }))
        .send()
        .await
        .assert_status(201);
    let (kind, ev) = sse.next().await;
    assert_eq!(kind, "comment.created");
    assert_eq!(ev["data"]["actor_id"], member);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn one_change_has_one_id_on_every_topic_and_each_change_its_own(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "IDS").await;
    let created = issue(&app, &t.member, "IDS", "x").await;
    let topics = format!(
        "project:{},issue:{}",
        t.id(),
        created["id"].as_str().unwrap()
    );
    caught_up(&app).await;
    let (status, mut sse, _) = open(&app, Some(&t.viewer), &topics).await;
    assert_eq!(status, 200);
    assert_eq!(sse.next().await.0, "ready");

    // Two identical edits in a row are two changes.
    for priority in ["high", "low"] {
        app.patch("/api/v1/issues/IDS-1")
            .token(&t.member)
            .json(json!({ "priority": priority }))
            .send()
            .await
            .assert_status(200);
    }
    let mut seen = Vec::new();
    for _ in 0..4 {
        let (kind, ev) = sse.next().await;
        assert_eq!(kind, "issue.updated");
        seen.push((ev["id"].as_str().unwrap().to_owned(), ev["topic"].clone()));
    }
    // Each change arrives on both topics with the same id...
    assert_eq!(seen[0].0, seen[1].0);
    assert_eq!(seen[2].0, seen[3].0);
    assert_ne!(seen[0].1, seen[1].1);
    // ...and the two changes have different ids.
    assert_ne!(seen[0].0, seen[2].0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_change_publishes_an_event(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let mut rx = app.state.events.subscribe();
    let t = team(&app, "EVT").await;
    let project_topic = format!("project:{}", t.id());

    let i = issue(&app, &t.member, "EVT", "one").await;
    issue(&app, &t.member, "EVT", "two").await;
    let key = "EVT-1";
    app.patch(&format!("/api/v1/issues/{key}"))
        .token(&t.member)
        .json(json!({ "summary": "uno" }))
        .send()
        .await
        .assert_status(200);
    app.post(&format!("/api/v1/issues/{key}/rank"))
        .token(&t.member)
        .json(json!({ "after": "EVT-2" }))
        .send()
        .await
        .assert_status(200);
    app.post(&format!("/api/v1/issues/{key}/comments"))
        .token(&t.member)
        .json(json!({ "body": "c" }))
        .send()
        .await
        .assert_status(201);
    app.post(&format!("/api/v1/issues/{key}/links"))
        .token(&t.member)
        .json(json!({ "kind": "blocks", "issue": "EVT-2" }))
        .send()
        .await
        .assert_status(201);
    app.post(&format!("/api/v1/issues/{key}/watchers"))
        .token(&t.viewer)
        .json(json!({}))
        .send()
        .await
        .assert_status(200);
    app.patch("/api/v1/projects/EVT")
        .token(&t.admin)
        .json(json!({ "name": "Events" }))
        .send()
        .await
        .assert_status(200);
    app.post("/api/v1/projects/EVT/statuses")
        .token(&t.admin)
        .json(json!({ "name": "QA", "category": "in_progress", "color": "#123456" }))
        .send()
        .await
        .assert_status(201);
    app.delete(&format!("/api/v1/issues/{key}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);

    let mut project_kinds = Vec::new();
    let mut issue_kinds = Vec::new();
    let issue_topic = format!("issue:{}", i["id"].as_str().unwrap());
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        if ev.topic == project_topic {
            project_kinds.push(ev.kind.clone());
        }
        if ev.topic == issue_topic {
            issue_kinds.push(ev.kind);
        }
    }
    assert_eq!(
        project_kinds,
        [
            "project.created",
            "member.added",
            "member.added",
            "issue.created",
            "issue.created",
            "issue.updated",
            "issue.ranked",
            "comment.created",
            "link.created",
            "link.created",
            "watcher.added",
            "project.updated",
            "status.created",
            "issue.deleted",
        ]
    );
    assert_eq!(
        issue_kinds,
        [
            "issue.created",
            "issue.updated",
            "issue.ranked",
            "comment.created",
            "link.created",
            "watcher.added",
            "issue.deleted"
        ]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn slow_consumers_are_told_to_resync(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SLOW").await;
    let topic = format!("project:{}", t.id());
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(sse.next().await.0, "ready");
    // Overflow the subscriber's buffer before it reads anything else.
    for n in 0..1500 {
        app.state
            .events
            .deliver_local(Event::new(&topic, "issue.updated", json!({ "n": n })));
    }
    let (kind, data) = sse.next().await;
    assert_eq!(kind, "resync");
    assert!(data["missed"].as_u64().unwrap() > 0);
    // The stream keeps going afterwards.
    let (kind, _) = sse.next().await;
    assert_eq!(kind, "issue.updated");
}

/// The event about the removal may be among those a slow stream missed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_stream_that_missed_events_checks_access(pool: PgPool) {
    // Nothing relays events here, so the stream does not see the removal.
    let app = TestApp::new(pool);
    let t = team(&app, "MISS").await;
    let topic = format!("project:{}", t.id());
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(sse.next().await.0, "ready");
    app.delete(&format!("/api/v1/projects/MISS/members/{}", t.viewer.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    for n in 0..1500 {
        let ev = Event::new(&topic, "issue.updated", json!({ "n": n }));
        app.state.events.deliver_local(ev);
    }
    assert_eq!(sse.next().await.0, "revoked");
    assert!(sse.ended().await);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn losing_membership_ends_the_stream_at_once(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "GONE").await;
    caught_up(&app).await;
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &format!("project:{}", t.id())).await;
    assert_eq!(sse.next().await.0, "ready");
    app.delete(&format!("/api/v1/projects/GONE/members/{}", t.viewer.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let (kind, _) = sse.next().await;
    assert_eq!(kind, "revoked");
    assert!(sse.ended().await);
}

/// Someone who is added follows no topic of the project yet, so they hear of it
/// on their own; nobody else does there.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_change_of_membership_reaches_the_person_too(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "OWN").await;
    caught_up(&app).await;
    let new = app.user("newcomer").await;
    let other = app.user("other").await;
    let own = async |who: &TestUser| {
        let (_, mut sse, _) = open(&app, Some(who), &format!("user:{}", who.id)).await;
        assert_eq!(sse.next().await.0, "ready");
        sse
    };
    let (mut theirs, mut others) = (own(&new).await, own(&other).await);
    let members = "/api/v1/projects/OWN/members".to_owned();
    let member = format!("{members}/{}", new.id);
    let add = async |who: &TestUser| {
        app.post(&members)
            .token(&t.admin)
            .json(json!({ "user_id": who.id, "role": "viewer" }))
            .send()
            .await
            .assert_status(201);
    };
    add(&new).await;
    app.patch(&member)
        .token(&t.admin)
        .json(json!({ "role": "member" }))
        .send()
        .await
        .assert_status(200);
    app.delete(&member)
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    for (kind, role) in [
        ("member.added", Some("viewer")),
        ("member.updated", Some("member")),
        ("member.removed", None),
    ] {
        let (heard, event) = theirs.next().await;
        assert_eq!(heard, kind);
        assert_eq!(event["data"]["project_id"], json!(t.id()), "{kind}");
        assert_eq!(event["data"]["user_id"], json!(new.id), "{kind}");
        assert_eq!(event["data"]["role"], json!(role), "{kind}");
    }
    // The first that someone else hears is about themselves.
    add(&other).await;
    let (_, event) = others.next().await;
    assert_eq!(event["data"]["user_id"], json!(other.id));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn member_removed_events_name_the_user(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "MRM").await;
    let mut rx = app.state.events.subscribe();
    app.delete(&format!("/api/v1/projects/MRM/members/{}", t.viewer.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        if ev.kind == "member.removed" {
            assert_eq!(
                ev.data,
                json!({ "project_id": t.id(), "user_id": t.viewer.id })
            );
            break;
        }
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_revoked_token_ends_the_stream_on_the_next_check(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "TOK").await;
    let topic = format!("project:{}", t.id());
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(sse.next().await.0, "ready");
    sqlx::query("UPDATE api_tokens SET revoked_at = now() WHERE user_id = $1")
        .bind(t.viewer.id)
        .execute(app.db())
        .await
        .unwrap();
    // Any access-relevant event on a followed topic triggers the check (the
    // periodic one runs every minute).
    app.state
        .events
        .deliver_local(Event::new(&topic, "project.updated", json!({})));
    let (kind, data) = sse.next().await;
    assert_eq!(kind, "revoked");
    assert!(data["reason"].as_str().unwrap().contains("authentication"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn issue_streams_end_when_their_project_goes_private(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "PUB").await;
    app.patch("/api/v1/projects/PUB")
        .token(&t.admin)
        .json(json!({ "visibility": "internal" }))
        .send()
        .await
        .assert_status(200);
    let i = issue(&app, &t.admin, "PUB", "x").await;
    // The outsider sees the internal project's issue...
    caught_up(&app).await;
    let (status, mut sse, _) = open(
        &app,
        Some(&t.outsider),
        &format!("issue:{}", i["id"].as_str().unwrap()),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(sse.next().await.0, "ready");
    // ...until the project becomes private: the stream ends at once.
    app.patch("/api/v1/projects/PUB")
        .token(&t.admin)
        .json(json!({ "visibility": "private" }))
        .send()
        .await
        .assert_status(200);
    assert_eq!(sse.next().await.0, "revoked");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn revoking_a_token_ends_its_streams_at_once(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "REV").await;
    caught_up(&app).await;
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &format!("project:{}", t.id())).await;
    assert_eq!(sse.next().await.0, "ready");
    let tokens = app.get("/api/v1/me/tokens").token(&t.viewer).send().await;
    let id = tokens.json["items"][0]["id"].as_str().unwrap().to_owned();
    // A token may revoke itself.
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(204);
    assert_eq!(sse.next().await.0, "revoked");
}
