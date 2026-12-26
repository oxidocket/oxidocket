// SPDX-License-Identifier: MPL-2.0

//! The lock order of attachments (docs/ARCHITECTURE.md, Database): whoever
//! removes or adds references locks the files first, so nobody holds a
//! reference that a deletion of its file waits for. Each test stops one
//! transaction halfway, lets the other run into it, and then goes on: with
//! another order, one of the two would end in a deadlock.
#![allow(clippy::unwrap_used)]

mod attachment_support;
mod common;
mod work_support;

use std::time::Duration;

use attachment_support::{comment, count, id, link, page, upload, wrongly_counted};
use axum::http::Method;
use common::{TestApp, TestResponse, own_pool};
use oxidocket::{
    attachments::{self, By, Owner},
    notifications::{Subject, before_delete},
    work,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use work_support::{Team, create_project, issue, team};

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
                attachments::sync_refs(conn, t.id().parse().unwrap(), owner, by, &[], "")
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
    attachments::sync_refs(&mut tx, project, owner, by, &[], &link(low))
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
        attachments::sync_refs(&mut tx, project, owner, by, &[], &link(high))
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

/// Whoever has the project's space counter never waits for the project. Its
/// deletion locks it `FOR UPDATE` and then waits for its files, and a deletion of
/// one of them waits for the counter.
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
    let mut going = app.db().begin().await.unwrap();
    let rest = async {
        while count(app.db(), "attachments").await < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // As the project's deletion does.
        sqlx::query("SELECT 1 FROM projects WHERE id = $1 FOR UPDATE")
            .bind(project)
            .execute(&mut *going)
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
    going.commit().await.unwrap();
    let left: (i64, i64) = sqlx::query_as("SELECT files, bytes FROM attachment_usage")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, (0, 0));
}

/// Tickets come before files, also the one that a new comment is about and those
/// that make room for another. Someone else edits one of them with the same file.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn whoever_waits_for_a_file_has_the_tickets(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "TBF").await;
    let member = &t.member;
    for summary in ["a", "b", "c"] {
        issue(&app, member, "TBF", summary).await;
    }
    for what in ["a comment", "a new place"] {
        // No room for another one between them.
        sqlx::query("UPDATE issues SET rank = lpad(number::text, $1, '0')")
            .bind(i32::try_from(work::rank::WIDTH).unwrap())
            .execute(app.db())
            .await
            .unwrap();
        let file = upload(&app, member, "TBF").await;
        let request = if what == "a comment" {
            app.post("/api/v1/issues/TBF-1/comments")
                .json(json!({ "body": link(file) }))
        } else {
            let to = json!({ "description": link(file), "rank": { "after": "TBF-1" } });
            app.patch("/api/v1/issues/TBF-3").json(to)
        };
        let mut tx = app.db().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM attachments WHERE id = $1 FOR UPDATE")
            .bind(file)
            .execute(&mut *tx)
            .await
            .unwrap();
        let rest = async {
            app.someone_waits_for_a_lock().await;
            let free: Vec<i32> = sqlx::query_scalar(
                "SELECT number::int FROM issues WHERE number < 3 FOR NO KEY UPDATE SKIP LOCKED",
            )
            .fetch_all(&mut *tx)
            .await
            .unwrap();
            tx.commit().await.unwrap();
            free
        };
        let (res, free) = tokio::join!(request.token(member).send(), rest);
        assert!(res.status.is_success(), "{what}: {}", res.text());
        // The comment has its own ticket only.
        let others: &[i32] = if what == "a comment" { &[2] } else { &[] };
        assert_eq!(free, others, "{what}");
    }
    drop(app);
    own.close().await;
}

/// Files come before notifications, as in a move of pages: a deletion that waits
/// for a file has no notification yet that someone else could wait for.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_deletion_has_the_files_before_the_notifications(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "FBN").await;
    let member = &t.member;
    for what in ["comment", "issue", "page", "version"] {
        let file = upload(&app, member, "FBN").await;
        let issue = issue(&app, member, "FBN", "x").await;
        let said = comment(&app, member, &issue, &link(file)).await;
        let page = page(&app, member, "FBN", &Value::Null, &link(file)).await;
        let (page_id, key) = (id(&page), issue["key"].as_str().unwrap());
        if what == "version" {
            // Only an old version still refers to the file.
            attachment_support::edit(&app, member, &page, "x").await;
        }
        let path = match what {
            "comment" => format!("/api/v1/issues/{key}/comments/{said}"),
            "issue" => format!("/api/v1/issues/{key}"),
            _ => {
                let path = format!("/api/v1/pages/{page_id}");
                let trashed = app.delete(&path).token(&t.admin).send().await;
                trashed.assert_status(204);
                format!("{path}?permanent=true")
            }
        };
        sqlx::query("DELETE FROM notifications")
            .execute(app.db())
            .await
            .unwrap();
        let about_page = matches!(what, "page" | "version");
        sqlx::query(
            "INSERT INTO notifications (id, user_id, page_id, issue_id, comment_id, project_id, actor_id, reasons)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, $5::uuid, $6, ARRAY['mentioned'])",
        )
        .bind(t.viewer.id)
        .bind(about_page.then_some(page_id))
        .bind((!about_page).then(|| id(&issue)))
        .bind((!about_page).then_some(said))
        .bind(t.id())
        .bind(member.id)
        .execute(app.db())
        .await
        .unwrap();
        let mut tx = app.db().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM attachments WHERE id = $1 FOR UPDATE")
            .bind(file)
            .execute(&mut *tx)
            .await
            .unwrap();
        let rest = async {
            app.someone_waits_for_a_lock().await;
            let free = sqlx::query("SELECT 1 FROM notifications FOR UPDATE SKIP LOCKED")
                .fetch_optional(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            free.is_some()
        };
        let (deleted, free) = tokio::join!(app.delete(&path).token(&t.admin).send(), rest);
        deleted.assert_status(204);
        assert!(free, "{what}: notifications before files");
    }
    drop(app);
    own.close().await;
}

// ------------------------------------- pages that move to another project

/// Two projects, and a page in the first with a file that only it uses.
struct Moving {
    t: Team,
    target: Uuid,
    page: Value,
    file: Uuid,
}

async fn moving(app: &TestApp) -> Moving {
    let t = team(app, "OLD").await;
    let target = id(&create_project(app, &t.admin, "NEW").await);
    let file = upload(app, &t.member, "OLD").await;
    let page = page(app, &t.member, "OLD", &Value::Null, &link(file)).await;
    Moving {
        t,
        target,
        page,
        file,
    }
}

impl Moving {
    async fn send(&self, app: &TestApp, page: &Value, to: &str) -> TestResponse {
        let path = format!("/pages/{}/move", id(page));
        let to = json!({ "project": to, "parent_id": null });
        attachment_support::send(app, &self.t.admin, Method::POST, &path, to).await
    }

    /// What a move does first: lock both projects, then bring the files.
    async fn half(&self, app: &TestApp, conn: &mut PgConnection) {
        let mut projects = [self.t.id().parse().unwrap(), self.target];
        projects.sort_unstable();
        for project in projects {
            work::lock_project(conn, project).await.unwrap();
        }
        let key = &app.state.config.secret_key;
        let pages = [id(&self.page)];
        let moved = attachments::moves::with_pages(
            conn,
            key,
            self.t.admin.id,
            self.target,
            &pages,
            1 << 30,
        )
        .await
        .unwrap();
        assert_eq!((moved.files, moved.copied), (1, 0));
    }

    async fn is_in(&self, app: &TestApp) -> Uuid {
        sqlx::query_scalar("SELECT project_id FROM attachments WHERE id = $1")
            .bind(self.file)
            .fetch_one(app.db())
            .await
            .unwrap()
    }
}

/// Which files are shared is decided when nobody can add a reference any more.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_sees_a_reference_that_was_just_written(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let m = moving(&app).await;
    let issue = issue(&app, &m.t.member, "OLD", "x").await;
    let on = comment(&app, &m.t.member, &issue, "x").await;
    let mut tx = app.db().begin().await.unwrap();
    let source: Uuid = m.t.id().parse().unwrap();
    let by = By::User(m.t.member.id);
    attachments::sync_refs(&mut tx, source, Owner::Comment(on), by, &[], &link(m.file))
        .await
        .unwrap();
    let rest = async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    };
    let (res, ()) = tokio::join!(m.send(&app, &m.page, "NEW"), rest);
    res.assert_status(200);
    assert_eq!(m.is_in(&app).await, source);
    assert_eq!(count(app.db(), "attachments").await, 2);
    drop(app);
    own.close().await;
}

/// The files of an issue's comments and of its description are locked at once,
/// by id: with the newer file in the description, a deletion that took those of
/// the comments first or last would meet the move halfway.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_issue_is_deleted_while_a_page_with_its_files_moves(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let m = moving(&app).await;
    let member = &m.t.member;
    let mut files = [
        upload(&app, member, "OLD").await,
        upload(&app, member, "OLD").await,
    ];
    files.sort_unstable();
    let [older, newer] = files;
    for (in_comment, in_description, deletion_first) in [
        (older, newer, false),
        (newer, older, false),
        (older, newer, true),
        (newer, older, true),
    ] {
        let both = format!("{} {}", link(older), link(newer));
        let page = page(&app, member, "OLD", &Value::Null, &both).await;
        let description = json!({ "summary": "s", "description": link(in_description) });
        let issue = work_support::create_issue(&app, member, "OLD", description).await;
        comment(&app, member, &issue, &link(in_comment)).await;
        let path = format!("/api/v1/issues/{}", issue["key"].as_str().unwrap());
        // Someone has the older file, so that both have to wait for it.
        let mut tx = app.db().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM attachments WHERE id = $1 FOR UPDATE")
            .bind(older)
            .execute(&mut *tx)
            .await
            .unwrap();
        let moves = async {
            if deletion_first {
                app.waiting_for_a_lock(1).await;
            }
            m.send(&app, &page, "NEW").await
        };
        let deletes = async {
            if !deletion_first {
                app.waiting_for_a_lock(1).await;
            }
            app.delete(&path).token(&m.t.admin).send().await
        };
        let rest = async {
            app.waiting_for_a_lock(2).await;
            tx.commit().await.unwrap();
        };
        let (moved, deleted, ()) = tokio::join!(moves, deletes, rest);
        moved.assert_status(200);
        deleted.assert_status(204);
        // The next round needs the files in the old project.
        sqlx::query("UPDATE attachments SET project_id = $1::uuid WHERE id = ANY($2)")
            .bind(m.t.id())
            .bind(files.as_slice())
            .execute(app.db())
            .await
            .unwrap();
    }
    drop(app);
    own.close().await;
}

/// A comment that is being edited may get another file. The deletion of its
/// issue waits for it before it has any file: later, it would lock in two rounds.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_issue_waits_for_its_comments_before_it_has_files(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "WTC").await;
    let file = upload(&app, &t.member, "WTC").await;
    let issue = json!({ "summary": "s", "description": link(file) });
    let issue = work_support::create_issue(&app, &t.member, "WTC", issue).await;
    let edited = comment(&app, &t.member, &issue, "x").await;
    let mut tx = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM comments WHERE id = $1 FOR UPDATE")
        .bind(edited)
        .execute(&mut *tx)
        .await
        .unwrap();
    let path = format!("/api/v1/issues/{}", issue["key"].as_str().unwrap());
    let rest = async {
        app.someone_waits_for_a_lock().await;
        let free = sqlx::query("SELECT 1 FROM attachments WHERE id = $1 FOR UPDATE SKIP LOCKED")
            .bind(file)
            .fetch_optional(app.db())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        free.is_some()
    };
    let (deleted, free) = tokio::join!(app.delete(&path).token(&t.admin).send(), rest);
    deleted.assert_status(204);
    assert!(
        free,
        "the deletion had a file while it waited for a comment"
    );
    drop(app);
    own.close().await;
}

/// A moved page names a file of the other project that is just being deleted.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_goes_while_a_page_that_names_it_arrives(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let m = moving(&app).await;
    let there = upload(&app, &m.t.admin, "NEW").await;
    page(&app, &m.t.admin, "NEW", &Value::Null, &link(there)).await;
    let arrives = page(&app, &m.t.member, "OLD", &Value::Null, &link(there)).await;
    let mut tx = app.db().begin().await.unwrap();
    attachments::store::remove(&mut tx, there).await.unwrap();
    let rest = async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    };
    let (res, ()) = tokio::join!(m.send(&app, &arrives, "NEW"), rest);
    res.assert_status(200);
    assert_eq!(
        count(app.db(), "attachment_refs").await,
        2,
        "of the page that did not move"
    );
    drop(app);
    own.close().await;
}

/// Rows of the files, references and mentions that this session read so far. The
/// counts can include earlier transactions: compare two of them.
async fn rows_read(conn: &mut PgConnection) -> i64 {
    sqlx::query_scalar(
        "SELECT sum(seq_tup_read + COALESCE(idx_tup_fetch, 0))::bigint FROM pg_stat_xact_user_tables
          WHERE relname IN ('attachments', 'attachment_refs', 'attachment_mentions')",
    )
    .fetch_one(conn)
    .await
    .unwrap()
}

/// What a text costs does not grow with the files and references that others
/// have: each query finds its rows by an index.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nothing_reads_the_files_of_other_texts(pool: PgPool) {
    const OTHERS: i32 = 20_000;
    let app = TestApp::new(pool);
    let m = moving(&app).await;
    let (member, project) = (&m.t.member, m.t.id().parse::<Uuid>().unwrap());
    let shared = upload(&app, member, "OLD").await;
    let both = format!("{} {}", link(m.file), link(shared));
    let issue = json!({ "summary": "s", "description": both });
    let issue = work_support::create_issue(&app, member, "OLD", issue).await;
    let on_issue = comment(&app, member, &issue, &link(shared)).await;
    let empty = work_support::issue(&app, member, "OLD", "x").await;
    sqlx::query(
        "WITH ids AS MATERIALIZED (SELECT gen_random_uuid() AS id FROM generate_series(1, $2)),
              contents AS (INSERT INTO attachment_contents SELECT id FROM ids),
              files AS (INSERT INTO attachments (id, content_id, project_id, name_ct, media_type, size_bytes, state)
                        SELECT id, id, $1, '', '', 1, 'ready' FROM ids RETURNING id),
              noted AS (INSERT INTO attachment_mentions SELECT 'page_versions', gen_random_uuid(), id FROM ids)
         INSERT INTO attachment_refs
         SELECT id, unnest('{issues,comments,pages,page_versions}'::text[]), gen_random_uuid() FROM files",
    )
    .bind(project)
    .bind(OTHERS)
    .execute(app.db())
    .await
    .unwrap();
    sqlx::query("ANALYZE").execute(app.db()).await.unwrap();

    let by = By::User(member.id);
    let on_issue = Owner::Comment(on_issue);
    let new = Owner::Comment(Uuid::now_v7());
    for (what, owner, text) in [
        ("a text without files", new, ""),
        ("a text with a file", new, both.as_str()),
        ("an edit that removes one", on_issue, ""),
    ] {
        let mut tx = app.db().begin().await.unwrap();
        let start = rows_read(&mut tx).await;
        attachments::sync_refs(&mut tx, project, owner, by, &[], text)
            .await
            .unwrap();
        let read = rows_read(&mut tx).await - start;
        assert!(read < 100, "{what}: {read}");
        if text.is_empty() && owner == new {
            assert_eq!(read, 0, "{what}");
        }
    }
    for (what, sql, row, subject) in [
        (
            "an issue with files",
            "DELETE FROM issues WHERE id = $1",
            id(&issue),
            Some(Subject::Issue),
        ),
        (
            "an empty issue",
            "DELETE FROM issues WHERE id = $1",
            id(&empty),
            Some(Subject::Issue),
        ),
        (
            "versions",
            "DELETE FROM page_versions WHERE page_id = $1",
            id(&m.page),
            None,
        ),
        (
            "a page",
            "DELETE FROM pages WHERE id = $1",
            id(&m.page),
            Some(Subject::Pages),
        ),
    ] {
        let mut tx = app.db().begin().await.unwrap();
        let start = rows_read(&mut tx).await;
        if let Some(subject) = subject {
            before_delete(&mut tx, subject, &[row]).await.unwrap();
        }
        sqlx::query(sql).bind(row).execute(&mut *tx).await.unwrap();
        let read = rows_read(&mut tx).await - start;
        assert!(read < 100, "{what}: {read}");
    }
    // One file is shared with the issue, and is copied.
    let mut tx = app.db().begin().await.unwrap();
    let start = rows_read(&mut tx).await;
    let key = &app.state.config.secret_key;
    let pages = [id(&m.page)];
    let admin = m.t.admin.id;
    let moved = attachments::moves::with_pages(&mut tx, key, admin, m.target, &pages, 1 << 30)
        .await
        .unwrap();
    assert_eq!(moved.copied, 1);
    let read = rows_read(&mut tx).await - start;
    assert!(read < 200, "a move: {read}");
}

/// A text or a deletion that waited for a file which left the project does not
/// have it any more.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_that_leaves_is_out_of_reach_for_those_who_waited(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let m = moving(&app).await;
    let issue = issue(&app, &m.t.member, "OLD", "x").await;
    let mut tx = app.db().begin().await.unwrap();
    m.half(&app, &mut tx).await;
    let path = format!("/api/v1/attachments/{}", m.file);
    let rest = async {
        app.waiting_for_a_lock(2).await;
        tx.commit().await.unwrap();
    };
    let body = link(m.file);
    let (_, deleted, ()) = tokio::join!(
        comment(&app, &m.t.member, &issue, &body),
        app.delete(&path).token(&m.t.admin).send(),
        rest
    );
    assert_eq!(deleted.status, 404, "{}", deleted.text());
    assert_eq!(m.is_in(&app).await, m.target);
    assert_eq!(
        count(app.db(), "attachment_refs WHERE owner_table = 'comments'").await,
        0
    );
    drop(app);
    own.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_is_deleted_while_its_page_moves(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let m = moving(&app).await;
    let mut tx = app.db().begin().await.unwrap();
    let source = m.t.id().parse().unwrap();
    attachments::store::lock(&mut tx, source, m.file)
        .await
        .unwrap();
    let rest = async {
        app.someone_waits_for_a_lock().await;
        attachments::store::remove(&mut tx, m.file).await.unwrap();
        tx.commit().await.unwrap();
    };
    let (res, ()) = tokio::join!(m.send(&app, &m.page, "NEW"), rest);
    res.assert_status(200);
    assert_eq!(count(app.db(), "attachments").await, 0);
    drop(app);
    own.close().await;
}

/// The last two files with one content go at the same moment: one of them has
/// to notice that it is the last.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_shared_content_goes_with_the_last_of_two_files(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let m = moving(&app).await;
    page(&app, &m.t.member, "OLD", &Value::Null, &link(m.file)).await;
    m.send(&app, &m.page, "NEW").await.assert_status(200);
    assert_eq!(count(app.db(), "attachments").await, 2);
    assert_eq!(count(app.db(), "attachment_contents").await, 1);
    let mut tx = app.db().begin().await.unwrap();
    attachments::store::remove(&mut tx, m.file).await.unwrap();
    let rest = async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    };
    let other = async {
        sqlx::query("DELETE FROM attachments WHERE id <> $1")
            .bind(m.file)
            .execute(app.db())
            .await
            .unwrap();
    };
    tokio::join!(other, rest);
    for table in ["attachments", "attachment_contents", "attachment_chunks"] {
        assert_eq!(count(app.db(), table).await, 0, "{table}");
    }
    drop(app);
    own.close().await;
}

/// The real requests, all at once: pages with common files move between two
/// projects while people upload, save, comment, delete files and pages.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn moves_saves_uploads_and_deletions_do_not_deadlock(pool: PgPool) {
    let app = TestApp::new(pool);
    let m = moving(&app).await;
    let (admin, none) = (&m.t.admin, &Value::Null);
    let issues = [
        issue(&app, admin, "OLD", "x").await,
        issue(&app, admin, "NEW", "x").await,
    ];
    for round in 0..12 {
        let (from, to) = if round % 2 == 0 {
            ("OLD", "NEW")
        } else {
            ("NEW", "OLD")
        };
        let mut files = Vec::new();
        for key in [from, from, from, to] {
            files.push(upload(&app, admin, key).await);
        }
        let all: String = files.iter().map(|f| link(*f)).collect();
        let one = page(&app, admin, from, none, &all).await;
        let two = page(&app, admin, from, &one, &link(files[1])).await;
        let stays = page(&app, admin, from, none, &link(files[0])).await;
        let back = page(&app, admin, to, none, &link(files[3])).await;
        let gone = page(&app, admin, from, none, &all).await;
        let path = |p: &Value, more: &str| format!("/api/v1/pages/{}{more}", id(p));
        app.delete(&path(&gone, ""))
            .token(admin)
            .send()
            .await
            .assert_status(204);
        let save = |p: &Value| {
            app.patch(&path(p, ""))
                .token(admin)
                .json(json!({ "version": p["version"], "body": format!("{all}{all}") }))
                .send()
        };
        let task = json!({ "summary": "s", "description": link(files[1]) });
        let task = work_support::create_issue(&app, admin, from, task).await;
        for file in &files {
            comment(&app, admin, &task, &link(*file)).await;
        }
        let task_path = format!("/api/v1/issues/{}", task["key"].as_str().unwrap());
        let results = tokio::join!(
            m.send(&app, &one, to),
            m.send(&app, &back, from),
            save(&two),
            save(&stays),
            app.delete(&path(&gone, "?permanent=true"))
                .token(admin)
                .send(),
            app.delete(&format!("/api/v1/attachments/{}", files[0]))
                .token(admin)
                .send(),
            app.delete(&format!("/api/v1/attachments/{}", files[2]))
                .token(admin)
                .send(),
            app.delete(&task_path).token(admin).send(),
            async {
                tokio::join!(
                    comment(&app, admin, &issues[round % 2], &all),
                    upload(&app, admin, to),
                    upload(&app, admin, from),
                )
            },
        );
        let (a, b, c, d, e, f, g, h, _) = results;
        for res in [&a, &b, &d, &e, &h] {
            assert!(res.status.is_success(), "{}", res.text());
        }
        for res in [&c, &f, &g] {
            // The edit is stale or the file is in the other project by now.
            assert!(
                [200, 204, 404, 409].contains(&res.status.as_u16()),
                "{}",
                res.text()
            );
        }
    }
    assert_eq!(wrongly_counted(app.db()).await, 0);
    let orphans = "attachment_contents c WHERE NOT EXISTS (SELECT 1 FROM attachments WHERE content_id = c.id)";
    assert_eq!(count(app.db(), orphans).await, 0);
}
