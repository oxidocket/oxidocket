// SPDX-License-Identifier: MPL-2.0

//! The lock order of attachments (docs/ARCHITECTURE.md, Database): whoever
//! removes or adds references locks the files first, so nobody holds a
//! reference that a deletion of its file waits for. Each test stops one
//! transaction halfway, lets the other run into it, and then goes on: with
//! another order, one of the two would end in a deadlock.
#![allow(clippy::unwrap_used)]

mod common;
mod work_support;

use std::time::Duration;

use common::{TestApp, TestUser, own_pool};
use oxidocket::attachments::{self, By, Owner};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use work_support::{Team, issue, team};

async fn upload(app: &TestApp, user: &TestUser, key: &str) -> Uuid {
    let res = app
        .post(&format!("/api/v1/projects/{key}/attachments?name=a"))
        .token(user)
        .body("", "a file")
        .send()
        .await;
    res.assert_status(201);
    id(&res.json)
}

fn id(resource: &Value) -> Uuid {
    resource["id"].as_str().unwrap().parse().unwrap()
}

fn link(file: Uuid) -> String {
    format!("[a](/api/v1/attachments/{file}/content)")
}

async fn comment(app: &TestApp, user: &TestUser, issue: &Value, body: &str) -> Uuid {
    let key = issue["key"].as_str().unwrap();
    let res = app
        .post(&format!("/api/v1/issues/{key}/comments"))
        .token(user)
        .json(json!({ "body": body }))
        .send()
        .await;
    res.assert_status(201);
    id(&res.json)
}

async fn count(db: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(db)
        .await
        .unwrap()
}

/// How a transaction gives up the reference of a comment.
#[derive(Debug, Clone, Copy)]
enum GiveUp {
    /// The comment is deleted, alone or with its issue.
    Delete,
    /// It is edited and mentions the file no more.
    Edit,
}

impl GiveUp {
    async fn run(self, conn: &mut PgConnection, t: &Team, comment: Uuid) {
        match self {
            Self::Delete => {
                sqlx::query("DELETE FROM comments WHERE id = $1")
                    .bind(comment)
                    .execute(conn)
                    .await
                    .unwrap();
            }
            Self::Edit => {
                let (owner, by) = (Owner::Comment(comment), By::User(t.member.id));
                attachments::sync_refs(conn, t.id().parse().unwrap(), owner, by, &[""])
                    .await
                    .unwrap();
            }
        }
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_and_what_refers_to_it_go_at_the_same_time(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "DLK").await;
    let issue = issue(&app, &t.member, "DLK", "x").await;
    for how in [GiveUp::Delete, GiveUp::Edit] {
        let file = upload(&app, &t.member, "DLK").await;
        let first = comment(&app, &t.member, &issue, &link(file)).await;
        let second = comment(&app, &t.member, &issue, &link(file)).await;
        let mut tx = app.db().begin().await.unwrap();
        // The deletion of the file reaches the references in the other order.
        how.run(&mut tx, &t, second).await;
        let path = format!("/api/v1/attachments/{file}");
        let deletion = app.delete(&path).token(&t.admin).send();
        let rest = async {
            app.someone_waits_for_a_lock().await;
            how.run(&mut tx, &t, first).await;
            tx.commit().await.unwrap();
        };
        let (res, ()) = tokio::join!(deletion, rest);
        assert_eq!(res.status, 204, "{how:?}: {}", res.text());
        assert_eq!(count(app.db(), "attachment_refs").await, 0);
    }
    drop(app);
    own.close().await;
}

/// The files of a project are locked by id, whatever their order on disk, so
/// a text that refers to several of them never meets the deletion halfway.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_goes_while_a_text_refers_to_its_files(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "PRJ").await;
    let project: Uuid = t.id().parse().unwrap();
    let low = upload(&app, &t.member, "PRJ").await;
    let high = upload(&app, &t.member, "PRJ").await;
    // Rewritten, so that it comes after the other one on disk.
    sqlx::query("UPDATE attachments SET unused_since = now() WHERE id = $1")
        .bind(low)
        .execute(app.db())
        .await
        .unwrap();
    let mut tx = app.db().begin().await.unwrap();
    let by = By::User(t.member.id);
    let owner = Owner::Comment(Uuid::now_v7());
    attachments::sync_refs(&mut tx, project, owner, by, &[&link(low)])
        .await
        .unwrap();
    let deletion = async {
        sqlx::query("DELETE FROM projects WHERE id = $1")
            .bind(project)
            .execute(app.db())
            .await
    };
    let rest = async {
        app.someone_waits_for_a_lock().await;
        let owner = Owner::Comment(Uuid::now_v7());
        attachments::sync_refs(&mut tx, project, owner, by, &[&link(high)])
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let (deleted, ()) = tokio::join!(deletion, rest);
    deleted.unwrap();
    for table in ["attachments", "attachment_refs", "attachment_usage"] {
        assert_eq!(count(app.db(), table).await, 0, "{table}");
    }
    drop(app);
    own.close().await;
}

/// The project comes before its files: the audit entry of a deleted file
/// refers to the project.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_is_deleted_while_its_project_goes(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "BTH").await;
    let file = upload(&app, &t.member, "BTH").await;
    let mut tx = app.db().begin().await.unwrap();
    // The project's deletion has the project, but not its files yet.
    sqlx::query("SELECT 1 FROM projects WHERE id = $1::uuid FOR UPDATE")
        .bind(t.id())
        .execute(&mut *tx)
        .await
        .unwrap();
    let path = format!("/api/v1/attachments/{file}");
    let deletion = app.delete(&path).token(&t.member).send();
    let rest = async {
        app.someone_waits_for_a_lock().await;
        sqlx::query("DELETE FROM projects WHERE id = $1::uuid")
            .bind(t.id())
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let (res, ()) = tokio::join!(deletion, rest);
    assert_eq!(res.status, 404, "{}", res.text());
    drop(app);
    own.close().await;
}

/// The real requests, all at once: an issue with many comments against the
/// file they all refer to.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_issue_with_many_comments_and_its_file_are_deleted_together(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MNY").await;
    for _ in 0..5 {
        let file = upload(&app, &t.member, "MNY").await;
        let issue = issue(&app, &t.member, "MNY", "x").await;
        for _ in 0..25 {
            comment(&app, &t.member, &issue, &link(file)).await;
        }
        let key = issue["key"].as_str().unwrap();
        app.patch(&format!("/api/v1/issues/{key}"))
            .token(&t.member)
            .json(json!({ "description": link(file) }))
            .send()
            .await
            .assert_status(200);
        let (issue_path, file_path) = (
            format!("/api/v1/issues/{key}"),
            format!("/api/v1/attachments/{file}"),
        );
        let (gone, file_gone) = tokio::join!(
            app.delete(&issue_path).token(&t.admin).send(),
            app.delete(&file_path).token(&t.admin).send(),
        );
        assert_eq!(gone.status, 204, "{}", gone.text());
        // Without its issue, the file may be one that only its uploader sees.
        assert!(
            [204, 404].contains(&file_gone.status.as_u16()),
            "{}",
            file_gone.text()
        );
    }
}

/// Whoever has the project's space counter never waits for the project. An
/// edit of the project locks it `FOR UPDATE`, and may itself be waited for by
/// a text that waits for a file, whose deletion waits for the counter.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn counting_the_space_never_waits_for_the_project(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "CNT").await;
    let project: Uuid = t.id().parse().unwrap();
    upload(&app, &t.member, "CNT").await;
    let (send, body) = tokio::sync::mpsc::channel::<Result<&'static str, std::io::Error>>(1);
    let pieces = futures_util::stream::unfold(body, |mut body| async {
        body.recv().await.map(|piece| (piece, body))
    });
    let uploading = app
        .post("/api/v1/projects/CNT/attachments?name=a")
        .token(&t.member)
        .body("", axum::body::Body::from_stream(pieces))
        .send();
    let mut editing = app.db().begin().await.unwrap();
    let rest = async {
        while count(app.db(), "attachments").await < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // As PATCH /projects does.
        sqlx::query("SELECT 1 FROM projects WHERE id = $1 FOR UPDATE")
            .bind(project)
            .execute(&mut *editing)
            .await
            .unwrap();
        send.send(Ok("a file")).await.unwrap();
        drop(send);
    };
    let finished = async { tokio::join!(uploading, rest).0 };
    let res = tokio::time::timeout(Duration::from_secs(10), finished)
        .await
        .expect("the end of an upload waits for the project");
    res.assert_status(201);
    // Nor when one transaction changes the counter for each of several files.
    let mut several = app.db().begin().await.unwrap();
    for sql in [
        "SET LOCAL lock_timeout = '5s'",
        "UPDATE attachments SET size_bytes = size_bytes + 1",
        "DELETE FROM attachments",
    ] {
        sqlx::query(sql).execute(&mut *several).await.unwrap();
    }
    several.commit().await.unwrap();
    editing.commit().await.unwrap();
    let left: (i64, i64) = sqlx::query_as("SELECT files, bytes FROM attachment_usage")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, (0, 0));
}
