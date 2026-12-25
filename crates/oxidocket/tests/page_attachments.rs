// SPDX-License-Identifier: MPL-2.0

//! Attachments that pages use: who reads them, when they go, and what becomes
//! of them when a page moves to another project.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod log_support;
mod portability_support;
mod work_support;

use std::time::{Duration, Instant};

use attachment_support::{comment, count, done, edit, id, link, page, send, upload};
use axum::http::Method;
use common::{TestApp, TestUser};
use log_support::statements;
use oxidocket::attachments;
use portability_support::run_jobs;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{Team, issue, team};

async fn areas(app: &TestApp, t: &Team, tickets: bool, pages: bool) {
    let path = format!("/projects/{}", t.key());
    let areas = json!({ "tickets_enabled": tickets, "pages_enabled": pages });
    done(app, &t.admin, Method::PATCH, &path, areas).await;
}

async fn reads(app: &TestApp, user: &TestUser, file: Uuid) -> bool {
    let path = format!("/attachments/{file}/content");
    let res = send(app, user, Method::GET, &path, Value::Null).await;
    assert!([200, 404].contains(&res.status.as_u16()), "{}", res.text());
    res.status == 200
}

async fn trash(app: &TestApp, by: &TestUser, page: &Value) {
    let path = format!("/pages/{}", id(page));
    done(app, by, Method::DELETE, &path, Value::Null).await;
}

/// Run the cleanup, and again 31 days later.
async fn clean_up(app: &TestApp) {
    let run = async || {
        let mut conn = app.db().acquire().await.unwrap();
        sqlx::query("DELETE FROM jobs WHERE kind = $1")
            .bind(attachments::CLEANUP_JOB)
            .execute(&mut *conn)
            .await
            .unwrap();
        attachments::housekeeping(&mut conn).await.unwrap();
        run_jobs(app).await;
    };
    run().await;
    sqlx::query("UPDATE attachments SET unused_since = unused_since - interval '31 days'")
        .execute(app.db())
        .await
        .unwrap();
    run().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_is_read_by_whoever_reads_the_page_or_version(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ACC").await;
    let uploader = app.user("uploader").await;
    work_support::add_member(&app, "ACC", &t.admin, &uploader, "member").await;
    let mut files = Vec::new();
    for _ in 0..6 {
        files.push(upload(&app, &uploader, "ACC").await);
    }
    let [live, old, trashed, trashed_old, ticket, unused] = files[..] else {
        unreachable!()
    };
    let first = page(&app, &uploader, "ACC", &Value::Null, &link(old)).await;
    let block = format!("::file[a]{{ref={live}}}");
    edit(&app, &uploader, &first, &block).await;
    let second = page(&app, &uploader, "ACC", &Value::Null, &link(trashed_old)).await;
    edit(&app, &uploader, &second, &link(trashed)).await;
    trash(&app, &t.member, &second).await;
    let task = issue(&app, &t.member, "ACC", "x").await;
    comment(&app, &uploader, &task, &link(ticket)).await;
    // Uploading a file gives no access to it once others decide who reads it.
    let role = format!("/projects/ACC/members/{}", uploader.id);
    done(
        &app,
        &t.admin,
        Method::PATCH,
        &role,
        json!({ "role": "viewer" }),
    )
    .await;

    // Live page, its old version, page in the trash, its old version, comment.
    let (yes, no) = (true, false);
    for (tickets, pages, member, viewer) in [
        (yes, yes, [yes, yes, yes, yes, yes], [yes, yes, no, no, yes]),
        (no, yes, [yes, yes, yes, yes, no], [yes, yes, no, no, no]),
        (yes, no, [no, no, no, no, yes], [no, no, no, no, yes]),
    ] {
        areas(&app, &t, tickets, pages).await;
        for (user, expected) in [
            (&t.admin, member),
            (&t.member, member),
            (&t.viewer, viewer),
            (&uploader, viewer),
            (&t.outsider, [no; 5]),
        ] {
            for (n, file) in [live, old, trashed, trashed_old, ticket]
                .into_iter()
                .enumerate()
            {
                assert_eq!(
                    reads(&app, user, file).await,
                    expected[n],
                    "file {n} for {}, tickets {tickets}, pages {pages}",
                    user.id
                );
                // Nobody deletes, or lists as unused, what they cannot look at.
                if !expected[n] {
                    let path = format!("/attachments/{file}");
                    send(&app, user, Method::DELETE, &path, Value::Null)
                        .await
                        .assert_status(404);
                }
            }
            assert_eq!(reads(&app, user, unused).await, user.id == uploader.id);
        }
        let list = done(
            &app,
            &t.admin,
            Method::GET,
            "/projects/ACC/attachments/unused",
            Value::Null,
        )
        .await;
        let listed: Vec<Uuid> = list.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(id)
            .collect();
        assert_eq!(listed, [unused]);
    }
    // The pages are off: their files stay, as those in the trash do.
    clean_up(&app).await;
    assert_eq!(count(app.db(), "attachments").await, 5);
    areas(&app, &t, true, true).await;
    for file in [live, old, trashed, trashed_old, ticket] {
        assert!(reads(&app, &t.member, file).await);
    }
}

/// Knowing an id, or seeing it in the trash or in an area that is off, does
/// not help to publish a file.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_gives_no_access_to_a_file_its_writer_cannot_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HIJ").await;
    let (theirs, ticket) = (
        upload(&app, &t.admin, "HIJ").await,
        upload(&app, &t.admin, "HIJ").await,
    );
    let task = issue(&app, &t.member, "HIJ", "x").await;
    comment(&app, &t.admin, &task, &link(ticket)).await;
    areas(&app, &t, false, true).await;
    let text = format!("{} {}", link(theirs), link(ticket));
    let mine = page(&app, &t.member, "HIJ", &Value::Null, &text).await;
    assert_eq!(count(app.db(), "attachment_refs").await, 1);
    for file in [theirs, ticket] {
        assert!(!reads(&app, &t.member, file).await);
    }
    // With the tickets on it can be read, so the next save may use it.
    areas(&app, &t, true, true).await;
    edit(&app, &t.member, &mine, &format!("{text}.")).await;
    let used = "attachment_refs WHERE owner_table IN ('pages', 'page_versions')";
    assert_eq!(count(app.db(), used).await, 2);
    assert!(!reads(&app, &t.member, theirs).await);
}

/// What an old version shows is there when it is restored, by anyone.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_restored_version_has_its_files(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RES").await;
    let file = upload(&app, &t.member, "RES").await;
    let mut p = page(&app, &t.member, "RES", &Value::Null, &link(file)).await;
    p = edit(&app, &t.member, &p, "nothing").await;
    clean_up(&app).await;
    let path = format!("/pages/{}/versions/1/restore", id(&p));
    done(&app, &t.admin, Method::POST, &path, Value::Null).await;
    let of_page = "attachment_refs WHERE owner_table = 'pages'";
    assert_eq!(count(app.db(), of_page).await, 1);
    assert!(reads(&app, &t.viewer, file).await);
    // Gone with the page, and only then unused.
    trash(&app, &t.admin, &p).await;
    clean_up(&app).await;
    assert_eq!(count(app.db(), "attachments").await, 1);
    let path = format!("/pages/{}?permanent=true", id(&p));
    done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    assert_eq!(count(app.db(), "attachment_refs").await, 0);
    clean_up(&app).await;
    assert_eq!(count(app.db(), "attachments").await, 0);
}

// ----------------------------------------------------------- many at a time

/// `n` old versions of a page, each with a reference to every one of `files`.
async fn old_versions(app: &TestApp, page: Uuid, n: i32, files: &[Uuid]) {
    sqlx::query(
        "WITH added AS (
             INSERT INTO page_versions (id, page_id, version, title, body, created_at)
             SELECT gen_random_uuid(), $1, n, 'p', 'text', now() - interval '31 days'
               FROM generate_series((SELECT max(version) + 1 FROM page_versions WHERE page_id = $1),
                                    (SELECT max(version) + $2 FROM page_versions WHERE page_id = $1)) n
             RETURNING id),
         raised AS (UPDATE pages SET version = version + $2 WHERE id = $1)
         INSERT INTO attachment_refs SELECT f, 'page_versions', id FROM added, unnest($3) f",
    )
    .bind(page)
    .bind(n)
    .bind(files)
    .execute(app.db())
    .await
    .unwrap();
}

/// `n` pages below `parent`, each with a version and a reference of both to
/// every one of `files`.
async fn children(app: &TestApp, parent: Uuid, n: i32, files: &[Uuid]) {
    sqlx::query(
        "WITH pages AS (
             INSERT INTO pages (id, short_id, project_id, parent_id, title, slug, body, rank)
             SELECT gen_random_uuid(), translate(lpad(to_oct(n), 8, '0'), '01234567', '23456789'),
                    p.project_id, p.id, 'n', 'n' || n, '', lpad(n::text, 12, '0')
               FROM pages p, generate_series(1, $2) n WHERE p.id = $1
             RETURNING id),
         versions AS (
             INSERT INTO page_versions (id, page_id, version, title, body)
             SELECT gen_random_uuid(), id, 1, 'n', '' FROM pages RETURNING id)
         INSERT INTO attachment_refs
         SELECT f, 'pages', id FROM pages, unnest($3) f
          UNION ALL SELECT f, 'page_versions', id FROM versions, unnest($3) f",
    )
    .bind(parent)
    .bind(n)
    .bind(files)
    .execute(app.db())
    .await
    .unwrap();
}

/// Everyone who writes in the project waits for these. Counting statements does
/// not show work that grows with the square of the rows inside one of them, so
/// there is a time limit too: 100 times what they take, half of what they took
/// when they did that.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_references_go_in_a_few_statements(pool: PgPool) {
    const LIMIT: Duration = Duration::from_secs(3);
    let app = TestApp::new(pool.clone());
    let t = team(&app, "BLK").await;
    let mut files = Vec::new();
    for _ in 0..5 {
        files.push(upload(&app, &t.member, "BLK").await);
    }
    let refs = "attachment_refs";
    let mut counts = Vec::new();
    for n in [2, 3000] {
        // A save prunes what is beyond the newest 1,000 versions.
        let mut p = page(&app, &t.member, "BLK", &Value::Null, "").await;
        old_versions(&app, id(&p), n, &files).await;
        old_versions(&app, id(&p), 999, &[]).await;
        assert_eq!(count(app.db(), refs).await, i64::from(n) * 5);
        p["version"] = json!(p["version"].as_i64().unwrap() + i64::from(n) + 999);
        let start = Instant::now();
        let (prune, _) = statements(&pool, edit(&app, &t.member, &p, "x")).await;
        assert!(start.elapsed() < LIMIT, "{:?}", start.elapsed());
        assert_eq!(count(app.db(), refs).await, 0);

        let top = page(&app, &t.member, "BLK", &Value::Null, "").await;
        children(&app, id(&top), n, &files).await;
        assert_eq!(count(app.db(), refs).await, i64::from(n) * 10);
        trash(&app, &t.member, &top).await;
        let path = format!("/pages/{}?permanent=true", id(&top));
        let start = Instant::now();
        let delete = done(&app, &t.admin, Method::DELETE, &path, Value::Null);
        let (purge, _) = statements(&pool, delete).await;
        assert!(start.elapsed() < LIMIT, "{:?}", start.elapsed());
        assert_eq!(count(app.db(), refs).await, 0);
        counts.push([prune, purge]);
    }
    assert_eq!(counts[0], counts[1]);
}
