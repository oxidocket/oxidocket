// SPDX-License-Identifier: MPL-2.0

//! Shared fixtures for the work-tracking tests: a project with one user per role.
#![allow(dead_code)]

use std::time::Duration;

use axum::{
    body::Body,
    http::{Request, header},
};
use http_body_util::BodyExt;
use oxidocket::coord::events::Event;
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;
use tower::ServiceExt;
use uuid::Uuid;

use crate::common::{TestApp, TestResponse, TestUser};

pub struct Team {
    /// Project admin (and creator).
    pub admin: TestUser,
    pub member: TestUser,
    pub viewer: TestUser,
    /// Signed in, but not in the project.
    pub outsider: TestUser,
    pub project: Value,
}

impl Team {
    pub fn key(&self) -> &str {
        self.project["key"].as_str().expect("key")
    }

    pub fn id(&self) -> &str {
        self.project["id"].as_str().expect("id")
    }
}

pub async fn create_project(app: &TestApp, owner: &TestUser, key: &str) -> Value {
    let res = app
        .post("/api/v1/projects")
        .token(owner)
        .json(json!({ "key": key, "name": format!("Project {key}") }))
        .send()
        .await;
    res.assert_status(201);
    res.json.clone()
}

pub async fn add_member(app: &TestApp, key: &str, by: &TestUser, user: &TestUser, role: &str) {
    app.post(&format!("/api/v1/projects/{key}/members"))
        .token(by)
        .json(json!({ "user_id": user.id, "role": role }))
        .send()
        .await
        .assert_status(201);
}

/// A private project `key` with an admin, a member, a viewer and an outsider.
pub async fn team(app: &TestApp, key: &str) -> Team {
    let lower = key.to_lowercase();
    let admin = app.user(&format!("{lower}_admin")).await;
    let member = app.user(&format!("{lower}_member")).await;
    let viewer = app.user(&format!("{lower}_viewer")).await;
    let outsider = app.user(&format!("{lower}_outsider")).await;
    let project = create_project(app, &admin, key).await;
    add_member(app, key, &admin, &member, "member").await;
    add_member(app, key, &admin, &viewer, "viewer").await;
    Team {
        admin,
        member,
        viewer,
        outsider,
        project,
    }
}

pub async fn create_issue(app: &TestApp, user: &TestUser, key: &str, body: Value) -> Value {
    let res = app
        .post(&format!("/api/v1/projects/{key}/issues"))
        .token(user)
        .json(body)
        .send()
        .await;
    res.assert_status(201);
    res.json.clone()
}

pub async fn issue(app: &TestApp, user: &TestUser, key: &str, summary: &str) -> Value {
    create_issue(app, user, key, json!({ "summary": summary })).await
}

/// Id of the named status / issue type of a project.
pub async fn status_id(app: &TestApp, user: &TestUser, key: &str, name: &str) -> String {
    named_id(app, user, &format!("/api/v1/projects/{key}/statuses"), name).await
}

pub async fn type_id(app: &TestApp, user: &TestUser, key: &str, name: &str) -> String {
    named_id(
        app,
        user,
        &format!("/api/v1/projects/{key}/issue-types"),
        name,
    )
    .await
}

async fn named_id(app: &TestApp, user: &TestUser, path: &str, name: &str) -> String {
    let res = app.get(path).token(user).send().await;
    res.assert_status(200);
    res.json
        .as_array()
        .expect("list")
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {path}"))["id"]
        .as_str()
        .expect("id")
        .to_owned()
}

/// Keys of the items in a page, in order.
pub fn keys(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| i["key"].as_str().expect("key").to_owned())
        .collect()
}

/// Assert a 422 that names `field`.
#[track_caller]
pub fn assert_invalid(res: &crate::common::TestResponse, field: &str) {
    res.assert_status(422);
    assert!(
        res.json["errors"][field].is_array(),
        "expected a validation error on {field}: {}",
        res.text()
    );
}

/// Give someone this role in the team's project, or none any more.
pub async fn set_role(db: impl sqlx::PgExecutor<'_>, team: &Team, user: Uuid, role: Option<&str>) {
    let sql = if role.is_some() {
        "INSERT INTO project_members (project_id, user_id, role) VALUES ($1::uuid, $2, $3)
         ON CONFLICT (project_id, user_id) DO UPDATE SET role = $3"
    } else {
        "DELETE FROM project_members WHERE project_id = $1::uuid AND user_id = $2 AND $3::text IS NULL"
    };
    let set = sqlx::query(sql).bind(team.id()).bind(user).bind(role);
    set.execute(db).await.expect("role");
}

/// The answer to `request`, if someone's role in the project changes after it was
/// asked and before it has the lock of the project.
pub async fn meanwhile(
    app: &TestApp,
    team: &Team,
    user: Uuid,
    role: Option<&str>,
    request: impl Future<Output = TestResponse>,
) -> TestResponse {
    let mut other = app.db().begin().await.expect("tx");
    let project = team.id().parse().expect("id");
    let lock = oxidocket::work::lock_project(&mut other, project).await;
    lock.expect("the lock");
    set_role(&mut *other, team, user, role).await;
    let (answer, ()) = tokio::join!(request, async {
        app.someone_waits_for_a_lock().await;
        other.commit().await.expect("commit");
    });
    answer
}

// ------------------------------------------------------------------- realtime

/// Reads `event:`/`data:` blocks from a streaming SSE body.
pub struct SseReader {
    body: Body,
    buf: String,
}

impl SseReader {
    /// Whether the stream ends (soon) with no further events.
    pub async fn ended(&mut self) -> bool {
        matches!(
            tokio::time::timeout(Duration::from_secs(20), self.body.frame()).await,
            Ok(None)
        ) && !self.buf.contains("data: ")
    }

    /// The next event as (kind, data), skipping heartbeat comments.
    pub async fn next(&mut self) -> (String, Value) {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let mut kind = String::from("message");
                let mut data = String::new();
                for line in block.lines() {
                    if let Some(k) = line.strip_prefix("event: ") {
                        k.clone_into(&mut kind);
                    } else if let Some(d) = line.strip_prefix("data: ") {
                        data.push_str(d);
                    }
                }
                if data.is_empty() {
                    continue; // comment-only block (heartbeat)
                }
                return (kind, serde_json::from_str(&data).expect("json data"));
            }
            let frame = tokio::time::timeout(Duration::from_secs(10), self.body.frame())
                .await
                .expect("timed out waiting for an SSE event")
                .expect("stream ended")
                .expect("body error");
            if let Ok(bytes) = frame.into_data() {
                self.buf
                    .push_str(std::str::from_utf8(&bytes).expect("utf-8"));
            }
        }
    }
}

/// Open `GET /events/stream`; returns (status, reader, content type).
pub async fn open(
    app: &TestApp,
    user: Option<&TestUser>,
    topics: &str,
) -> (u16, SseReader, String) {
    let mut req = Request::get(format!("/api/v1/events/stream?topics={topics}"));
    if let Some(u) = user {
        let (name, value) = u.credential();
        req = req.header(name, value);
    }
    let res = app
        .router
        .clone()
        .oneshot(req.body(Body::empty()).expect("request"))
        .await
        .expect("infallible");
    let status = res.status().as_u16();
    let content_type = res
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().expect("ascii").to_owned())
        .unwrap_or_default();
    (
        status,
        SseReader {
            body: res.into_body(),
            buf: String::new(),
        },
        content_type,
    )
}

/// Start the NOTIFY listener and wait until it relays events.
pub async fn listen(app: &TestApp) {
    app.state.events.spawn_listener(app.db().clone());
    caught_up(app).await;
}

/// What `events` received of everything that was published so far.
pub async fn received(app: &TestApp, events: &mut Receiver<Event>) -> Vec<Event> {
    caught_up(app).await;
    std::iter::from_fn(|| events.try_recv().ok()).collect()
}

/// Wait until everything published so far was relayed. Otherwise a stream that
/// is opened now may still get what happened before.
pub async fn caught_up(app: &TestApp) {
    let mut rx = app.state.events.subscribe();
    let topic = format!("probe:{}", uuid::Uuid::now_v7());
    let probe = Event::new(&topic, "probe", json!({}));
    for _ in 0..100 {
        app.state
            .events
            .publish(app.db(), &probe)
            .await
            .expect("publish");
        let relayed = async { while rx.recv().await.is_ok_and(|ev| ev.topic != topic) {} };
        if tokio::time::timeout(Duration::from_millis(100), relayed)
            .await
            .is_ok()
        {
            return;
        }
    }
    panic!("the event listener does not relay");
}
