//! Shared fixtures for the work-tracking tests: a project with one user per role.
#![allow(dead_code)]

use serde_json::{Value, json};

use crate::common::{TestApp, TestUser};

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
