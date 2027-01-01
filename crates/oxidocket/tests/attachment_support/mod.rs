// SPDX-License-Identifier: MPL-2.0

//! Shared by the tests of attachments: files, and the texts that use them.
#![allow(dead_code)]

use axum::{body::Bytes, http::Method};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestApp, TestResponse, TestUser};

/// `method` on a path below `/api/v1`. No body if `body` is null.
pub async fn send(
    app: &TestApp,
    by: &TestUser,
    method: Method,
    path: &str,
    body: Value,
) -> TestResponse {
    let mut req = app.request(method, &format!("/api/v1{path}")).token(by);
    if !body.is_null() {
        req = req.json(body);
    }
    req.send().await
}

/// The same, which must succeed.
pub async fn done(
    app: &TestApp,
    by: &TestUser,
    method: Method,
    path: &str,
    body: Value,
) -> TestResponse {
    let res = send(app, by, method.clone(), path, body).await;
    assert!(
        res.status.is_success(),
        "{method} {path}: {} {}",
        res.status,
        res.text()
    );
    res
}

/// Upload `bytes` to a project.
pub async fn upload_bytes(app: &TestApp, user: &TestUser, key: &str, bytes: Vec<u8>) -> Uuid {
    let res = app
        .post(&format!("/api/v1/projects/{key}/attachments?name=a"))
        .token(user)
        .body("", bytes)
        .send()
        .await;
    res.assert_status(201);
    id(&res.json)
}

/// Upload a small file to a project.
pub async fn upload(app: &TestApp, user: &TestUser, key: &str) -> Uuid {
    upload_bytes(app, user, key, b"a file".to_vec()).await
}

pub fn id(resource: &Value) -> Uuid {
    resource["id"].as_str().expect("id").parse().expect("uuid")
}

pub fn link(file: Uuid) -> String {
    format!("[a](/api/v1/attachments/{file}/content)")
}

pub async fn comment(app: &TestApp, user: &TestUser, issue: &Value, body: &str) -> Uuid {
    let path = format!("/issues/{}/comments", issue["key"].as_str().expect("key"));
    id(
        &done(app, user, Method::POST, &path, json!({ "body": body }))
            .await
            .json,
    )
}

/// A new page below `parent` (null: at the top level).
pub async fn page(app: &TestApp, by: &TestUser, key: &str, parent: &Value, body: &str) -> Value {
    let path = format!("/projects/{key}/pages");
    let new = json!({ "title": "t", "body": body, "parent_id": parent["id"] });
    done(app, by, Method::POST, &path, new).await.json
}

/// Save another body of a page; returns the page.
pub async fn edit(app: &TestApp, by: &TestUser, page: &Value, body: &str) -> Value {
    let path = format!("/pages/{}", id(page));
    let change = json!({ "version": page["version"], "body": body });
    done(app, by, Method::PATCH, &path, change).await.json
}

/// The rows of a table, or of `table WHERE ...`.
pub async fn count(db: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(db)
        .await
        .expect("count")
}

/// The projects whose space counter is not what their files take.
pub async fn wrongly_counted(db: &PgPool) -> i64 {
    let wrong = "projects p LEFT JOIN attachment_usage u ON u.project_id = p.id
                  WHERE (COALESCE(u.files, 0), COALESCE(u.bytes, 0)) <> (
                      SELECT count(*), COALESCE(sum(size_bytes), 0) FROM attachments WHERE project_id = p.id)";
    count(db, wrong).await
}

/// A body whose pieces the test sends itself.
pub fn slow_body() -> (
    tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    axum::body::Body,
) {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let pieces = futures_util::stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|piece| (piece, rx))
    });
    (tx, axum::body::Body::from_stream(pieces))
}
