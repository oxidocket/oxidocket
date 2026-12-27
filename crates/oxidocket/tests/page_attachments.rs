// SPDX-License-Identifier: MPL-2.0

//! Attachments that pages use: who reads them, when they go, and what becomes
//! of them when a page moves to another project.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod log_support;
mod plan_support;
mod portability_support;
mod work_support;

use std::collections::{BTreeMap, BTreeSet};

use attachment_support::{comment, count, done, edit, id, link, page, send, upload, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, own_pool};
use log_support::Logs;
use oxidocket::attachments::{
    self,
    import::{ImportedFile, insert_files},
    moves::MAX_REWRITE,
};
use plan_support::{
    SIZES,
    Statistics::{Emptied, New, Old},
    UNTIL_PLANS_ARE_KEPT, assert_in_line, assert_linear, assert_no_list_is_searched,
    explained_pool, for_each, measure, rows_handled, unindexed_pool,
};
use portability_support::{apply_import, drop_instance, fresh_instance, run_jobs};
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
    for _ in 0..7 {
        files.push(upload(&app, &uploader, "ACC").await);
    }
    let [live, old, trashed, trashed_old, ticket, described, unused] = files[..] else {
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
    let described_by = json!({ "summary": "s", "description": link(described) });
    work_support::create_issue(&app, &uploader, "ACC", described_by).await;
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

    // Live page, its old version, page in the trash, its old version, comment, issue.
    let (yes, no) = (true, false);
    for (tickets, pages, member, viewer) in [
        (
            yes,
            yes,
            [yes, yes, yes, yes, yes, yes],
            [yes, yes, no, no, yes, yes],
        ),
        (
            no,
            yes,
            [yes, yes, yes, yes, no, no],
            [yes, yes, no, no, no, no],
        ),
        (
            yes,
            no,
            [no, no, no, no, yes, yes],
            [no, no, no, no, yes, yes],
        ),
    ] {
        areas(&app, &t, tickets, pages).await;
        for (user, expected) in [
            (&t.admin, member),
            (&t.member, member),
            (&t.viewer, viewer),
            (&uploader, viewer),
            (&t.outsider, [no; 6]),
        ] {
            for (n, file) in [live, old, trashed, trashed_old, ticket, described]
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
    assert_eq!(count(app.db(), "attachments").await, 6);
    areas(&app, &t, true, true).await;
    for file in [live, old, trashed, trashed_old, ticket, described] {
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

/// A project admin sees the ids of other people's unused files, and writes one
/// into a text that its uploader saves next. That gives no access to the file.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_id_that_someone_else_wrote_is_not_its_uploaders(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "PLT").await;
    let private = upload(&app, &t.member, "PLT").await;
    let planted = format!("typpo {}", link(private));
    let fixed = format!("typo {}", link(private));
    let still_private = async |what: &str| {
        assert_eq!(count(app.db(), "attachment_refs").await, 0, "{what}");
        assert!(!reads(&app, &t.admin, private).await, "{what}");
        assert!(reads(&app, &t.member, private).await, "{what}");
    };

    let mut p = page(&app, &t.member, "PLT", &Value::Null, "mine").await;
    p = edit(&app, &t.admin, &p, &planted).await;
    still_private("planted").await;
    // A conflict that the uploader resolves with the text of the other one.
    let path = format!("/pages/{}", id(&p));
    let stale = json!({ "version": 1, "body": "mine, too" });
    let conflict = send(&app, &t.member, Method::PATCH, &path, stale).await;
    conflict.assert_status(409);
    let taken = format!(
        "{} mine, too",
        conflict.json["current"]["body"].as_str().unwrap()
    );
    p = edit(&app, &t.member, &p, &taken).await;
    still_private("taken over").await;
    let title = json!({ "version": p["version"], "title": "new" });
    p = done(&app, &t.member, Method::PATCH, &path, title)
        .await
        .json;
    still_private("title").await;
    p = edit(&app, &t.member, &p, &fixed).await;
    still_private("page").await;
    edit(&app, &t.member, &p, "without").await;
    let restore = format!("{path}/versions/2/restore");
    p = done(&app, &t.member, Method::POST, &restore, Value::Null)
        .await
        .json;
    still_private("restored").await;

    let task = issue(&app, &t.member, "PLT", "x").await;
    let task_path = format!("/issues/{}", task["key"].as_str().unwrap());
    let own_comment = comment(&app, &t.member, &task, "mine").await;
    let comment_path = format!("{task_path}/comments/{own_comment}");
    for (path, field) in [(&task_path, "description"), (&comment_path, "body")] {
        for (user, text) in [(&t.admin, &planted), (&t.member, &fixed)] {
            done(&app, user, Method::PATCH, path, json!({ field: text })).await;
        }
        still_private(field).await;
    }
    let bulk = json!({ "issues": [task["id"]], "changes": { "description": planted } });
    done(
        &app,
        &t.member,
        Method::POST,
        "/projects/PLT/issues/bulk-update",
        bulk,
    )
    .await;
    still_private("bulk").await;

    // The admin removes it, but the uploader still has the text from before.
    p = edit(&app, &t.admin, &p, "").await;
    p = edit(&app, &t.member, &p, &fixed).await;
    still_private("stale tab").await;

    // Where nobody else wrote it, the uploader's link counts, and then for
    // everyone who saves it.
    let other = page(&app, &t.member, "PLT", &Value::Null, "").await;
    edit(&app, &t.member, &other, &fixed).await;
    assert!(reads(&app, &t.viewer, private).await);
    edit(&app, &t.admin, &p, &planted).await;
    assert_eq!(count(app.db(), "attachment_refs").await, 4);
}

/// Someone clears a text and puts it back. They cannot read the picture any
/// more, so it is gone for everyone but its uploader, whose next save brings it
/// back, in every kind of text.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_picture_that_was_shown_comes_back_with_its_uploader(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BCK").await;
    let p = page(&app, &t.member, "BCK", &Value::Null, "").await;
    let task = issue(&app, &t.member, "BCK", "x").await;
    let task_path = format!("/issues/{}", task["key"].as_str().unwrap());
    let on_task = comment(&app, &t.member, &task, "mine").await;
    let comment_path = format!("{task_path}/comments/{on_task}");
    let page_path = format!("/pages/{}", id(&p));
    for (path, field) in [
        (&task_path, "description"),
        (&comment_path, "body"),
        (&page_path, "body"),
    ] {
        let file = upload(&app, &t.member, "BCK").await;
        let save = async |user: &TestUser, text: String| {
            let mut change = json!({ field: text });
            if path == &page_path {
                let now = done(&app, user, Method::GET, path, Value::Null).await;
                change["version"] = now.json["version"].clone();
            }
            done(&app, user, Method::PATCH, path, change).await;
        };
        save(&t.member, link(file)).await;
        assert!(reads(&app, &t.viewer, file).await, "{path}");
        save(&t.admin, "-".to_owned()).await;
        if path == &page_path {
            // Its versions keep a file in use. Without them, as after pruning:
            sqlx::query("DELETE FROM page_versions")
                .execute(app.db())
                .await
                .unwrap();
        }
        save(&t.admin, link(file)).await;
        assert!(!reads(&app, &t.viewer, file).await, "{path}");
        save(&t.member, format!("{}.", link(file))).await;
        assert!(reads(&app, &t.viewer, file).await, "{path}");
    }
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

/// `n` pages below `parent`, each with some `versions`, a reference of all these to
/// every one of `files`, and all else that goes along with a page.
async fn children(app: &TestApp, parent: Uuid, n: i32, versions: i32, files: &[Uuid]) {
    sqlx::query(
        "WITH pages AS (
             INSERT INTO pages (id, short_id, project_id, parent_id, title, slug, body, rank)
             SELECT gen_random_uuid(), translate(lpad(to_oct(n), 8, '0'), '01234567', '23456789'),
                    p.project_id, p.id, 'n', 'n' || n, '', lpad(n::text, 12, '0')
               FROM pages p, generate_series(1, $2) n WHERE p.id = $1
             RETURNING id),
         versions AS (
             INSERT INTO page_versions (id, page_id, version, title, body)
             SELECT gen_random_uuid(), id, v, 'n', '' FROM pages, generate_series(1, $4) v RETURNING id),
         owners AS (
             SELECT 'pages' AS of, id FROM pages UNION ALL SELECT 'page_versions', id FROM versions),
         mentions AS (
             INSERT INTO attachment_mentions SELECT of, id, gen_random_uuid() FROM owners),
         addresses AS (
             INSERT INTO pi_values (id, kind, owner_table, owner_id, owner_column, value_ct, value_bidx)
             SELECT gen_random_uuid(), 'email', of, id::text, 'body', '', '' FROM owners),
         words AS (INSERT INTO page_words SELECT id, '' FROM pages),
         links AS (
             INSERT INTO text_links (project_id, page_id, to_page)
             SELECT p.project_id, g.id, 'x' FROM pages g, public.pages p WHERE p.id = $1),
         news AS (
             INSERT INTO notifications (id, user_id, page_id, project_id, reasons)
             SELECT gen_random_uuid(), m.user_id, g.id, m.project_id, ARRAY['mentioned']
               FROM pages g, public.pages p JOIN project_members m USING (project_id) WHERE p.id = $1)
         INSERT INTO attachment_refs SELECT f, of, id FROM owners, unnest($3) f",
    )
    .bind(parent)
    .bind(n)
    .bind(files)
    .bind(versions)
    .execute(app.db())
    .await
    .unwrap();
}

/// `n` files that only this page refers to, and `n` that `other` refers to too.
async fn files_of(app: &TestApp, page: Uuid, other: Uuid, n: i32) {
    let project_id = sqlx::query_scalar("SELECT project_id FROM pages WHERE id = $1")
        .bind(page)
        .fetch_one(app.db())
        .await
        .unwrap();
    let files: Vec<ImportedFile> = (0..2 * n)
        .map(|_| ImportedFile {
            id: Uuid::now_v7(),
            content_id: Uuid::now_v7(),
            project_id,
            uploaded_by: None,
            name: "a".into(),
            size_bytes: 1,
            sha256: String::new(),
            created_at: chrono::Utc::now(),
        })
        .collect();
    let mut conn = app.db().acquire().await.unwrap();
    insert_files(&mut conn, &app.state.config.secret_key, &files)
        .await
        .unwrap();
    let ids: Vec<Uuid> = files.iter().map(|f| f.id).collect();
    for (owner, ids) in [(page, &ids[..]), (other, &ids[ids.len() / 2..])] {
        sqlx::query(
            "INSERT INTO attachment_refs (attachment_id, owner_table, owner_id)
             SELECT unnest($1::uuid[]), 'pages', $2",
        )
        .bind(ids)
        .bind(owner)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
}

/// Everyone who writes in the project waits for these.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_references_go_in_a_few_statements(pool: PgPool) {
    let pool = explained_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = team(&app, "BLK").await;
    let mut files = Vec::new();
    for _ in 0..5 {
        files.push(upload(&app, &t.member, "BLK").await);
    }
    let refs = "attachment_refs";
    for statistics in [Old, New, Emptied] {
        let mut work = [(); 5].map(|()| Vec::new());
        for n in SIZES {
            // A save looks at the oldest 100 beyond the newest 1,000 versions: the
            // first one, which is too young to go, and 99 of these.
            let mut p = page(&app, &t.member, "BLK", &Value::Null, "").await;
            statistics.gather(&pool, false).await;
            old_versions(&app, id(&p), n, &files).await;
            old_versions(&app, id(&p), 999, &[]).await;
            statistics.gather(&pool, true).await;
            assert_eq!(count(app.db(), refs).await, i64::from(n) * 5);
            p["version"] = json!(p["version"].as_i64().unwrap() + i64::from(n) + 999);
            let (prune, _) = measure(&pool, edit(&app, &t.member, &p, "x")).await;
            assert_eq!(count(app.db(), refs).await, i64::from(n - n.min(99)) * 5);
            // The same trigger, for all the others at once.
            let delete = sqlx::query("DELETE FROM page_versions WHERE page_id = $1").bind(id(&p));
            let (versions, res) = measure(&pool, delete.execute(&pool)).await;
            res.unwrap();
            assert_eq!(count(app.db(), refs).await, 0);

            let top = page(&app, &t.member, "BLK", &Value::Null, "").await;
            statistics.gather(&pool, false).await;
            children(&app, id(&top), n, 1, &files).await;
            statistics.gather(&pool, true).await;
            assert_eq!(count(app.db(), refs).await, i64::from(n) * 10);
            let (trashed, ()) = measure(&pool, trash(&app, &t.member, &top)).await;
            let path = format!("/pages/{}/restore", id(&top));
            let restore = done(&app, &t.member, Method::POST, &path, Value::Null);
            let (restored, _) = measure(&pool, restore).await;
            trash(&app, &t.member, &top).await;
            let path = format!("/pages/{}?permanent=true", id(&top));
            let delete = done(&app, &t.admin, Method::DELETE, &path, Value::Null);
            let (purge, _) = measure(&pool, delete).await;
            assert_eq!(count(app.db(), refs).await, 0);
            let done = [prune, versions, trashed, restored, purge];
            for (work, one) in work.iter_mut().zip(done) {
                work.push(one);
            }
        }
        let [prune, rest @ ..] = &work;
        // It removes 99 versions, however many there are.
        assert_in_line("prune", statistics, prune, |_| 10_000);
        for (what, work) in ["versions", "trash", "restore", "purge"].iter().zip(rest) {
            assert_in_line(what, statistics, work, for_each);
        }
    }
    pool.close().await;
}

/// What a statement deleted is in memory: to compare all of it with each
/// reference touches no block. That happens with a plan that was made for a few
/// rows and kept.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_trigger_does_not_compare_every_reference_with_every_version(pool: PgPool) {
    let pool = explained_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = team(&app, "BLK").await;
    let mut files = Vec::new();
    for _ in 0..5 {
        files.push(upload(&app, &t.member, "BLK").await);
    }
    let mut conn = pool.acquire().await.unwrap();
    let kept = "SET plan_cache_mode = force_generic_plan; SET auto_explain.log_min_duration = 0";
    sqlx::raw_sql(kept).execute(&mut *conn).await.unwrap();
    for n in [2, 3000] {
        let p = page(&app, &t.member, "BLK", &Value::Null, "").await;
        old_versions(&app, id(&p), n, &files).await;
        let logs = Logs::default();
        let guard = logs.capture();
        sqlx::query("DELETE FROM page_versions WHERE page_id = $1")
            .bind(id(&p))
            .execute(&mut *conn)
            .await
            .unwrap();
        drop(guard);
        let plans = logs.text();
        assert!(plans.contains("DELETE FROM attachment_refs"), "{plans}");
        let (rows, _) = rows_handled(&plans);
        assert!(rows < f64::from(n) * 100.0, "{rows} rows for {n} versions");
    }
    drop(conn);
    pool.close().await;
}

/// Each time there are more than PostgreSQL knows about, from the time before. The
/// foreign key of each page must not read the versions of all others.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_pages_with_many_versions_are_deleted(pool: PgPool) {
    let pool = explained_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = team(&app, "BLK").await;
    let file = upload(&app, &t.member, "BLK").await;
    for n in [1000, 2500] {
        let top = page(&app, &t.member, "BLK", &Value::Null, "").await;
        Old.gather(&pool, false).await;
        children(&app, id(&top), n, 31, &[file]).await;
        trash(&app, &t.member, &top).await;
        let path = format!("/pages/{}?permanent=true", id(&top));
        let delete = done(&app, &t.admin, Method::DELETE, &path, Value::Null);
        let (purge, _) = measure(&pool, delete).await;
        assert_eq!(count(app.db(), "attachment_refs").await, 0);
        assert_linear("purge", Old, n * 32, &purge, i64::from(n) * 600);
    }
    pool.close().await;
}

/// Whatever PostgreSQL knows about the tables, and however often this was done
/// before on the same connection.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_list_of_pages_is_not_searched_for_each_row(pool: PgPool) {
    let pool = unindexed_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = two_projects(&app).await;
    let stays = page(&app, &t.member, "OLD", &Value::Null, "").await;
    let logs = Logs::default();
    for round in 0..UNTIL_PLANS_ARE_KEPT {
        let (own, shared) = (
            upload(&app, &t.member, "OLD").await,
            upload(&app, &t.member, "OLD").await,
        );
        let body = format!("{} {}", link(own), link(shared));
        let task = issue(&app, &t.member, "OLD", "x").await;
        comment(&app, &t.member, &task, &link(shared)).await;
        let mut top = page(&app, &t.member, "OLD", &Value::Null, &body).await;
        if round == 0 {
            Emptied.gather(&pool, false).await;
        }
        old_versions(&app, id(&top), 1010, &[own]).await;
        children(&app, id(&top), 10, 1, &[own, shared]).await;
        files_of(&app, id(&top), id(&stays), 10).await;
        top["version"] = json!(top["version"].as_i64().unwrap() + 1010);
        let _guard = logs.capture();
        edit(&app, &t.member, &top, &body).await;
        trash(&app, &t.member, &top).await;
        let path = format!("/pages/{}/restore", id(&top));
        done(&app, &t.member, Method::POST, &path, Value::Null).await;
        move_to(&app, &t.admin, &top, "NEW")
            .await
            .assert_status(200);
        trash(&app, &t.admin, &top).await;
        let path = format!("/pages/{}?permanent=true", id(&top));
        done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
        let path = format!("/issues/{}", task["key"].as_str().unwrap());
        done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    }
    assert_no_list_is_searched(&logs.text());
    pool.close().await;
}

// ------------------------------------------------- moves to another project

async fn move_to(app: &TestApp, by: &TestUser, page: &Value, key: &str) -> TestResponse {
    let path = format!("/pages/{}/move", id(page));
    let to = json!({ "project": key, "parent_id": null });
    send(app, by, Method::POST, &path, to).await
}

/// Two projects with the same admin, who alone sees the second.
async fn two_projects(app: &TestApp) -> Team {
    let t = team(app, "OLD").await;
    work_support::create_project(app, &t.admin, "NEW").await;
    t
}

/// The files of a project and their bytes, as counted and as they are.
async fn usage(app: &TestApp, key: &str) -> (i64, i64) {
    let sql = "SELECT COALESCE(u.files, 0), COALESCE(u.bytes, 0),
                      (SELECT count(*) FROM attachments a WHERE a.project_id = p.id),
                      (SELECT COALESCE(sum(size_bytes), 0)::bigint FROM attachments a WHERE a.project_id = p.id)
                 FROM projects p LEFT JOIN attachment_usage u ON u.project_id = p.id WHERE p.key = $1";
    let (files, bytes, real_files, real_bytes): (i64, i64, i64, i64) = sqlx::query_as(sql)
        .bind(key)
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!((files, bytes), (real_files, real_bytes), "{key}");
    (files, bytes)
}

/// The one other file with the content of `file`.
async fn copy_of(app: &TestApp, file: Uuid) -> Uuid {
    sqlx::query_scalar(
        "SELECT b.id FROM attachments a JOIN attachments b USING (content_id)
          WHERE a.id = $1 AND b.id <> a.id",
    )
    .bind(file)
    .fetch_one(app.db())
    .await
    .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_moved_page_takes_its_files_and_copies_shared_ones(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let mut files = Vec::new();
    for n in 0..5 {
        files.push(upload_bytes(&app, &t.member, "OLD", vec![b'a' + n; 10 + usize::from(n)]).await);
    }
    let [own, own_old, on_issue, in_trash, unused] = files[..] else {
        unreachable!()
    };
    let task = issue(&app, &t.member, "OLD", "x").await;
    let on_task = comment(&app, &t.member, &task, &link(on_issue)).await;
    let gone = page(&app, &t.member, "OLD", &Value::Null, &link(in_trash)).await;
    trash(&app, &t.member, &gone).await;

    let first = format!("{} {} a@example.com", link(own_old), link(on_issue));
    let top = page(&app, &t.member, "OLD", &Value::Null, &first).await;
    // Every way to name a file, two shared ones in a text, and next to an address.
    let text = |own: Uuid, issue: Uuid, trash: Uuid| {
        let shout = issue.to_string().to_uppercase();
        format!(
            "é a@example.com[x](/api/v1/attachments/{shout}/content)b@example.com\n\
             ::file[R]{{view=card ref={trash}}}\n```\n{}{}\n```\n{}",
            link(own),
            link(trash),
            link(issue)
        )
    };
    let top = edit(&app, &t.member, &top, &text(own, on_issue, in_trash)).await;
    let child = page(&app, &t.member, "OLD", &top, &link(own)).await;
    // Files are shared also with what is in an area that is off.
    areas(&app, &t, false, true).await;

    let res = move_to(&app, &t.admin, &top, "NEW").await;
    res.assert_status(200);
    let (issue_copy, trash_copy) = (copy_of(&app, on_issue).await, copy_of(&app, in_trash).await);
    let moved = &res.json;
    // The ids are replaced where they were, whatever their case, nothing else is.
    assert_eq!(
        moved["body"].as_str().unwrap().to_lowercase(),
        text(own, issue_copy, trash_copy).to_lowercase()
    );
    assert_eq!(moved["version"], 3, "an open editor learns of it");
    let path = |n: i32| format!("/pages/{}/versions/{n}", id(&top));
    let get = async |path: String| {
        done(&app, &t.admin, Method::GET, &path, Value::Null)
            .await
            .json
    };
    assert_eq!(get(path(3)).await["body"], moved["body"]);
    assert_eq!(
        get(path(1)).await["body"],
        first.replace(&on_issue.to_string(), &issue_copy.to_string())
    );
    let child = get(format!("/pages/{}", id(&child))).await;
    assert_eq!(
        (&child["version"], &child["body"]),
        (&json!(1), &json!(link(own)))
    );
    let stale = json!({ "version": 2, "body": text(own, on_issue, in_trash) });
    send(
        &app,
        &t.admin,
        Method::PATCH,
        &format!("/pages/{}", id(&top)),
        stale,
    )
    .await
    .assert_status(409);

    // Each project has its files, and only its people read them.
    assert_eq!(usage(&app, "OLD").await, (3, 12 + 13 + 14));
    assert_eq!(usage(&app, "NEW").await, (4, 10 + 11 + 12 + 13));
    areas(&app, &t, true, true).await;
    for file in [own, own_old, issue_copy, trash_copy] {
        assert!(reads(&app, &t.admin, file).await);
        assert!(
            !reads(&app, &t.member, file).await,
            "not in the project it went to"
        );
    }
    for file in [on_issue, in_trash, unused] {
        assert!(reads(&app, &t.member, file).await);
    }
    // A copy is the same file, with a name that opens.
    let about = |file: Uuid| get(format!("/attachments/{file}"));
    let (original, copy) = (about(on_issue).await, about(issue_copy).await);
    for field in [
        "name",
        "media_type",
        "size_bytes",
        "sha256",
        "created_at",
        "uploaded_by",
    ] {
        assert_eq!(original[field], copy[field], "{field}");
    }
    let content = async |file: Uuid| {
        let path = format!("/attachments/{file}/content");
        done(&app, &t.admin, Method::GET, &path, Value::Null)
            .await
            .bytes
    };
    assert_eq!(content(issue_copy).await, vec![b'c'; 12]);
    // It does not count against what its uploader may have unused.
    let unused = "attachments WHERE NOT was_used";
    assert_eq!(
        count(app.db(), unused).await,
        1,
        "the one that no text ever used"
    );

    // The log of both projects says how many, not which.
    let logged: Vec<Value> =
        sqlx::query_scalar("SELECT data FROM audit_log WHERE action LIKE 'page.move%'")
            .fetch_all(app.db())
            .await
            .unwrap();
    let data = json!({ "pages": 2, "files": 2, "files_copied": 2 });
    assert_eq!(logged, [data.clone(), data]);

    // One of the two goes: the other keeps the bytes. Both: nothing is left.
    let path = format!(
        "/issues/{}/comments/{on_task}",
        task["key"].as_str().unwrap()
    );
    done(&app, &t.member, Method::DELETE, &path, Value::Null).await;
    done(
        &app,
        &t.member,
        Method::DELETE,
        &format!("/attachments/{on_issue}"),
        Value::Null,
    )
    .await;
    assert_eq!(content(issue_copy).await, vec![b'c'; 12]);
    done(
        &app,
        &t.admin,
        Method::DELETE,
        &format!("/attachments/{issue_copy}"),
        Value::Null,
    )
    .await;
    for (table, left) in [
        ("attachments", 5),
        ("attachment_contents", 4),
        ("attachment_chunks", 4),
    ] {
        assert_eq!(count(app.db(), table).await, left, "{table}");
    }
    usage(&app, "NEW").await;
}

/// Who has the page open learns that its text changed with the move.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_announces_a_changed_text(pool: PgPool) {
    let own = common::own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = two_projects(&app).await;
    work_support::listen(&app).await;
    let file = upload(&app, &t.member, "OLD").await;
    let first = page(&app, &t.member, "OLD", &Value::Null, &link(file)).await;
    let last = page(&app, &t.member, "OLD", &Value::Null, &link(file)).await;
    // The first gets a copy, the last takes the file itself.
    for (p, changed) in [(first, true), (last, false)] {
        let topic = format!("page:{}", id(&p));
        let (_, mut stream, _) = work_support::open(&app, Some(&t.admin), &topic).await;
        assert_eq!(stream.next().await.0, "ready");
        move_to(&app, &t.admin, &p, "NEW").await.assert_status(200);
        let (kind, event) = stream.next().await;
        assert_eq!(kind, "page.moved");
        let fields = event["data"]["fields"].as_array().unwrap();
        assert_eq!(fields.contains(&json!("body")), changed, "{event}");
    }
    drop(app);
    own.close().await;
}

/// A text that was copied from another project names files that are there. When
/// the page moves there it uses them, as far as the person who moves it reads
/// them through something else.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_moved_page_refers_to_files_it_named_before(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let shown = upload(&app, &t.admin, "NEW").await;
    // Someone may have written the id of a private file for its uploader to move.
    let private = upload(&app, &t.admin, "NEW").await;
    let text = format!("{} {}", link(shown), link(private));
    let there = page(&app, &t.admin, "NEW", &Value::Null, &link(shown)).await;
    let notes = "attachment_mentions";
    assert_eq!(count(app.db(), notes).await, 0, "references are not noted");
    let p = page(&app, &t.member, "OLD", &Value::Null, &text).await;
    let p = edit(&app, &t.member, &p, &format!("{text}.")).await;
    let refs = "attachment_refs";
    assert_eq!(count(app.db(), refs).await, 2, "of the page that is there");
    let moved = move_to(&app, &t.admin, &p, "NEW").await;
    moved.assert_status(200);
    assert_eq!(
        moved.json["version"], p["version"],
        "its text did not change"
    );
    assert_eq!(count(app.db(), refs).await, 2 + 3);
    trash(&app, &t.admin, &there).await;
    let path = format!("/pages/{}?permanent=true", id(&there));
    done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    clean_up(&app).await;
    assert_eq!(count(app.db(), "attachments").await, 1);
    assert!(reads(&app, &t.admin, shown).await);
    // The notes go with the page, and with the names in it.
    assert_eq!(count(app.db(), notes).await, 3);
    let last = edit(&app, &t.admin, &moved.json, "").await;
    assert_eq!(count(app.db(), notes).await, 2);
    let elsewhere = upload(&app, &t.member, "OLD").await;
    let last = edit(&app, &t.admin, &last, &link(elsewhere)).await;
    assert_eq!(count(app.db(), notes).await, 4);
    trash(&app, &t.admin, &last).await;
    let path = format!("/pages/{}?permanent=true", id(&last));
    done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    assert_eq!(count(app.db(), notes).await, 0);
}

/// The page `child` only names a file that is copied for its parent, and shows
/// another that is copied for it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_text_that_only_names_a_copied_file_stays_as_it_is(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let private = upload(&app, &t.admin, "OLD").await;
    let top = page(&app, &t.member, "OLD", &Value::Null, "").await;
    // The member could not read it then.
    let own = upload(&app, &t.member, "OLD").await;
    let both = |own| format!("{} {}", link(own), link(private));
    let child = page(&app, &t.member, "OLD", &top, &both(own)).await;
    edit(&app, &t.admin, &top, &link(private)).await;
    let task = issue(&app, &t.member, "OLD", "x").await;
    comment(&app, &t.admin, &task, &both(own)).await;
    let moved = move_to(&app, &t.admin, &top, "NEW").await;
    moved.assert_status(200);
    let (copy, own) = (copy_of(&app, private).await, copy_of(&app, own).await);
    assert_eq!(moved.json["body"], json!(link(copy)));
    let path = format!("/pages/{}", id(&child));
    let child = done(&app, &t.admin, Method::GET, &path, Value::Null).await;
    assert_eq!(
        (&child.json["body"], &child.json["version"]),
        (&json!(both(own)), &json!(2))
    );
    assert_eq!(files_fit(&app).await, "");
    // The text comes back to the file.
    move_to(&app, &t.admin, &child.json, "OLD")
        .await
        .assert_status(200);
    assert_eq!(shown(&app).await[&id(&child.json)].len(), 2);
}

/// The first page shows a file of another project, whose page comes, brings the
/// file, and goes for good.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_shows_a_file_again_that_it_only_named_meanwhile(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    work_support::create_project(&app, &t.admin, "OPS").await;
    work_support::add_member(&app, "NEW", &t.admin, &t.member, "member").await;
    let b = upload(&app, &t.member, "NEW").await;
    let q = page(&app, &t.member, "NEW", &Value::Null, &link(b)).await;
    let a = upload(&app, &t.admin, "OLD").await;
    let both = format!("{} {}", link(a), link(b));
    let p = page(&app, &t.admin, "OLD", &Value::Null, &both).await;
    let path = format!("/pages/{}/move", id(&q));
    let below = json!({ "project": "OLD", "parent_id": id(&p) });
    done(&app, &t.admin, Method::POST, &path, below).await;
    let task = issue(&app, &t.admin, "OLD", "x").await;
    comment(&app, &t.admin, &task, &both).await;
    move_to(&app, &t.admin, &p, "OPS").await.assert_status(200);
    assert_eq!(files_fit(&app).await, "");
    trash(&app, &t.admin, &q).await;
    let path = format!("/pages/{}?permanent=true", id(&q));
    done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    let back = move_to(&app, &t.admin, &p, "OLD").await;
    back.assert_status(200);
    assert!(back.json["body"].as_str().unwrap().contains(&link(b)));
    assert_eq!(shown(&app).await[&id(&p)].len(), 2);
    assert_eq!(files_fit(&app).await, "");
}

/// The log says what moved, not what was there when the move began.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_that_goes_while_the_move_waits_is_not_counted(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = two_projects(&app).await;
    let (stays, goes) = (
        upload(&app, &t.member, "OLD").await,
        upload(&app, &t.member, "OLD").await,
    );
    let text = format!("{} {}", link(stays), link(goes));
    let p = page(&app, &t.member, "OLD", &Value::Null, &text).await;
    let mut other = app.db().begin().await.unwrap();
    sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(goes)
        .execute(&mut *other)
        .await
        .unwrap();
    let (moved, ()) = tokio::join!(move_to(&app, &t.admin, &p, "NEW"), async {
        app.someone_waits_for_a_lock().await;
        other.commit().await.unwrap();
    });
    moved.assert_status(200);
    let counted: Vec<i64> = sqlx::query_scalar(
        "SELECT (data ->> 'files')::bigint FROM audit_log WHERE action LIKE 'page.move%'",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(counted, [1, 1]);
    app.db().close().await;
}

/// The contents that each text shows.
async fn shown(app: &TestApp) -> BTreeMap<Uuid, BTreeSet<Uuid>> {
    let mut of = BTreeMap::<_, BTreeSet<_>>::new();
    let refs = "SELECT owner_id, content_id FROM attachment_refs r JOIN attachments a ON a.id = r.attachment_id";
    for (owner, content) in sqlx::query_as(refs).fetch_all(app.db()).await.unwrap() {
        of.entry(owner).or_default().insert(content);
    }
    of
}

/// What is wrong between the texts, the files they name, and what is recorded.
async fn files_fit(app: &TestApp) -> String {
    sqlx::query_scalar(
        "WITH texts AS (
             SELECT 'pages' AS of, id, project_id, body FROM pages
             UNION ALL SELECT 'page_versions', v.id, project_id, v.body FROM page_versions v JOIN pages g ON g.id = page_id
             UNION ALL SELECT 'comments', c.id, project_id, body FROM comments c JOIN issues i ON i.id = issue_id),
         named AS (
             SELECT DISTINCT of, texts.id, texts.project_id, m[1]::uuid AS file
               FROM texts, regexp_matches(body, '/api/v1/attachments/([0-9a-f-]{36})', 'g') m),
         recorded AS (
             SELECT 'refers to' AS how, owner_table AS of, owner_id AS id, attachment_id AS file FROM attachment_refs
             UNION ALL SELECT 'notes', owner_table, owner_id, attachment_id FROM attachment_mentions)
         SELECT COALESCE(string_agg(what, '; '), '') FROM (
             SELECT concat_ws(' ', of, id, how, file, 'and does not name it') AS what FROM recorded r
              WHERE NOT EXISTS (SELECT 1 FROM named n WHERE (n.of, n.id, n.file) = (r.of, r.id, r.file))
             UNION ALL
             SELECT concat_ws(' ', of, n.id, 'names', file, 'and nothing says so') FROM named n JOIN attachments a ON a.id = file
              WHERE of <> 'comments' AND (SELECT count(*) FROM recorded r WHERE (r.of, r.id, r.file) = (n.of, n.id, n.file)) <> 1
             UNION ALL
             SELECT concat_ws(' ', n.of, n.id, 'refers to', n.file, 'of another project')
               FROM named n JOIN recorded r ON (n.of, n.id, n.file) = (r.of, r.id, r.file) AND how = 'refers to'
               JOIN attachments a ON a.id = n.file AND a.project_id <> n.project_id) x",
    )
    .fetch_one(app.db())
    .await
    .unwrap()
}

/// Pages with files go here and there in an order that nobody thought of. A move
/// never takes a file from a text, and gives it only those that it named and that
/// something else shows where it goes. Nor does an import.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn random_moves_lose_no_file(pool: PgPool) {
    const KEYS: [&str; 3] = ["OLD", "NEW", "OPS"];
    let app = TestApp::new(pool.clone());
    let t = team(&app, "OLD").await;
    let mut files = Vec::new();
    let mut tasks = Vec::new();
    for key in KEYS {
        if key != "OLD" {
            work_support::create_project(&app, &t.admin, key).await;
            work_support::add_member(&app, key, &t.admin, &t.member, "member").await;
        }
        for by in [&t.admin, &t.member] {
            files.push(upload(&app, by, key).await);
        }
        tasks.push(issue(&app, &t.member, key, "x").await);
    }
    let mut state = 14_u64;
    let mut any = move |n: usize| {
        // Knuth's MMIX generator: the same steps each time.
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap() % n
    };
    let mut moves = 0;
    for step in 0..150 {
        let pages: Vec<(Uuid, i32, bool, Uuid)> = sqlx::query_as(
            "SELECT id, version, deleted_at IS NOT NULL, project_id FROM pages ORDER BY id",
        )
        .fetch_all(app.db())
        .await
        .unwrap();
        // The files that were copied are as good as those before.
        let known: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM attachments ORDER BY content_id, id")
                .fetch_all(app.db())
                .await
                .unwrap();
        let text = |any: &mut dyn FnMut(usize) -> usize| {
            let links = [(); 2].map(|()| link(known[any(known.len())]));
            links.join(" ")
        };
        let by = [&t.admin, &t.member][any(2)];
        let key = KEYS[any(3)];
        let does = any(10);
        let there: Vec<_> = pages.iter().filter(|p| !p.2).collect();
        let said = format!("step {step}: {does}");
        if there.len() < 4 || does == 0 {
            let body = text(&mut any);
            page(&app, by, key, &Value::Null, &body).await;
        } else if does == 1 {
            let body = text(&mut any);
            comment(&app, by, &tasks[any(3)], &body).await;
        } else {
            let p = there[any(there.len())];
            let path = format!("/pages/{}", p.0);
            match does {
                2 | 3 => {
                    let new = json!({ "version": p.1, "body": text(&mut any) });
                    done(&app, by, Method::PATCH, &path, new).await;
                }
                4 => {
                    done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
                }
                5 => {
                    let gone: Vec<_> = pages.iter().filter(|p| p.2).collect();
                    let Some(p) = gone.get(any(gone.len().max(1))) else {
                        continue;
                    };
                    let path = format!("/pages/{}", p.0);
                    if any(2) == 0 {
                        let path = format!("{path}?permanent=true");
                        send(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
                    } else {
                        let path = format!("{path}/restore");
                        send(&app, &t.admin, Method::POST, &path, Value::Null).await;
                    }
                }
                _ => {
                    let below = there[any(there.len())];
                    let to = if any(2) == 0 {
                        json!({ "project": key, "parent_id": null })
                    } else {
                        json!({ "project": project_key(&app, below.3).await, "parent_id": below.0 })
                    };
                    let gains = may_gain(&app).await;
                    let mut before = shown(&app).await;
                    let path = format!("{path}/move");
                    let moved = send(&app, &t.admin, Method::POST, &path, to).await;
                    if moved.status == 200 {
                        moves += 1;
                        let texts = texts(&app).await;
                        for (text, project, content) in gains {
                            if texts[&text] == project {
                                before.entry(text).or_default().insert(content);
                            }
                        }
                    }
                    assert_eq!(shown(&app).await, before, "{said}: {}", moved.text());
                }
            }
        }
        assert_eq!(files_fit(&app).await, "", "{said}");
    }
    assert!(moves > 30, "{moves}");

    // An archive says nothing of this: an import finds it in the texts.
    let before = shown(&app).await;
    let root = app.admin("root").await;
    let archive = export_of(&app, &root, &KEYS).await;
    let (other, name) = fresh_instance(&pool).await;
    let importer = other.admin("importer").await;
    import(&other, &importer, archive, json!({})).await;
    assert_eq!(files_fit(&other).await, "", "imported");
    let after = shown(&other).await;
    for (text, files) in &before {
        assert!(
            files.is_subset(&after[text]),
            "{text}: {files:?}, {after:?}"
        );
    }
    drop_instance(&pool, other, &name).await;

    let archive = export_of(&app, &root, &KEYS[..1]).await;
    import(&app, &root, archive, json!({ "project_key": "COPY" })).await;
    assert_eq!(files_fit(&app).await, "", "copied");
    let refs = async |key: &str| {
        let of = "attachment_refs r JOIN attachments a ON a.id = r.attachment_id JOIN projects p ON p.id = a.project_id";
        count(app.db(), &format!("{of} WHERE key = '{key}'")).await
    };
    assert!(refs("OLD").await > 10);
    assert!(refs("COPY").await >= refs("OLD").await);
}

async fn export_of(app: &TestApp, by: &TestUser, keys: &[&str]) -> Vec<u8> {
    let path = "/projects/export";
    let res = send(app, by, Method::POST, path, json!({ "projects": keys })).await;
    res.assert_status(202);
    run_jobs(app).await;
    let url = res.json["download_url"].as_str().unwrap();
    app.get(url).token(by).send().await.bytes.clone()
}

async fn import(app: &TestApp, by: &TestUser, archive: Vec<u8>, options: Value) {
    let plan = portability_support::upload(app, by, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    let id = plan.json["id"].as_str().unwrap();
    Box::pin(apply_import(app, by, id, options)).await;
}

async fn project_key(app: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT key FROM projects WHERE id = $1")
        .bind(id)
        .fetch_one(app.db())
        .await
        .unwrap()
}

/// The project of each page and version.
async fn texts(app: &TestApp) -> BTreeMap<Uuid, Uuid> {
    let sql = "SELECT id, project_id FROM pages
                UNION ALL SELECT v.id, project_id FROM page_versions v JOIN pages g ON g.id = page_id";
    let texts: Vec<(Uuid, Uuid)> = sqlx::query_as(sql).fetch_all(app.db()).await.unwrap();
    texts.into_iter().collect()
}

/// Texts that name a file of another project, with that project and the content,
/// if something there shows it.
async fn may_gain(app: &TestApp) -> Vec<(Uuid, Uuid, Uuid)> {
    let named: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT m.owner_id, a.project_id, a.content_id FROM attachment_mentions m JOIN attachments a ON a.id = m.attachment_id
          WHERE EXISTS (SELECT 1 FROM attachment_refs r WHERE r.attachment_id = a.id)",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    let texts = texts(app).await;
    let elsewhere = |n: &(Uuid, Uuid, Uuid)| texts[&n.0] != n.1;
    named.into_iter().filter(elsewhere).collect()
}

/// An id that is part of an address is sealed with it: it is no reference, so
/// a move has nothing to replace there.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_id_in_an_address_is_no_reference(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let file = upload(&app, &t.member, "OLD").await;
    let address =
        format!("/api/v1/attachments/{file}@example.com ::file[x]{{ref={file}@example.com}}");
    page(&app, &t.member, "OLD", &Value::Null, &link(file)).await;
    let only = page(&app, &t.member, "OLD", &Value::Null, &address).await;
    assert_eq!(count(app.db(), "attachment_refs").await, 2);
    let both = format!("{address} {}", link(file));
    let both = page(&app, &t.member, "OLD", &Value::Null, &both).await;
    let moved = move_to(&app, &t.admin, &only, "NEW").await;
    moved.assert_status(200);
    assert_eq!(
        (&moved.json["body"], &moved.json["version"]),
        (&json!(address), &json!(1))
    );
    let moved = move_to(&app, &t.admin, &both, "NEW").await;
    let copy = copy_of(&app, file).await;
    assert_eq!(
        moved.json["body"],
        json!(format!("{address} {}", link(copy)))
    );
    // The next save finds the same reference in it.
    edit(
        &app,
        &t.admin,
        &moved.json,
        &format!("{}.", moved.json["body"].as_str().unwrap()),
    )
    .await;
    let of_copy =
        format!("attachment_refs WHERE attachment_id = '{copy}' AND owner_table = 'pages'");
    assert_eq!(count(app.db(), &of_copy).await, 1);
}

/// Within its project a page keeps its files, whoever else uses them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_within_a_project_leaves_files_alone(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let file = upload(&app, &t.member, "OLD").await;
    let top = page(&app, &t.member, "OLD", &Value::Null, "").await;
    page(&app, &t.member, "OLD", &Value::Null, &link(file)).await;
    let p = page(&app, &t.member, "OLD", &top, &link(file)).await;
    let res = move_to(&app, &t.member, &p, "OLD").await;
    res.assert_status(200);
    assert_eq!(
        (&res.json["version"], &res.json["body"]),
        (&p["version"], &p["body"])
    );
    assert_eq!(count(app.db(), "attachments").await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_that_does_not_fit_changes_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let root = app.admin("root").await;
    let limits = json!({ "max_attachment_mib": 1, "max_project_attachments_mib": 1 });
    done(&app, &root, Method::PATCH, "/admin/settings", limits).await;
    let big = upload_bytes(&app, &t.member, "OLD", vec![b'x'; 600 << 10]).await;
    let task = issue(&app, &t.member, "OLD", "x").await;
    let there = upload_bytes(&app, &t.admin, "NEW", vec![b'x'; 600 << 10]).await;
    let p = page(&app, &t.member, "OLD", &Value::Null, &link(big)).await;
    // First to be handed over, then to be copied.
    for shared in [false, true] {
        if shared {
            comment(&app, &t.member, &task, &link(big)).await;
        }
        let res = move_to(&app, &t.admin, &p, "NEW").await;
        res.assert_status(409);
        assert_eq!(res.json["type"], "attachment_quota_exceeded");
        assert_eq!(usage(&app, "OLD").await, (1, 600 << 10));
        assert_eq!(usage(&app, "NEW").await, (1, 600 << 10));
        assert!(reads(&app, &t.viewer, big).await);
    }
    // A page without files moves, however full the other project is.
    let plain = page(&app, &t.member, "OLD", &Value::Null, "").await;
    move_to(&app, &t.admin, &plain, "NEW")
        .await
        .assert_status(200);
    let path = format!("/attachments/{there}");
    done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
    move_to(&app, &t.admin, &p, "NEW").await.assert_status(200);
}

/// Both projects wait for a move. A shared file in many long versions is what
/// takes long, so that has a limit.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_move_with_many_files_and_versions_is_quick_or_refused(pool: PgPool) {
    let pool = explained_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = two_projects(&app).await;
    let (own, shared) = (
        upload(&app, &t.member, "OLD").await,
        upload(&app, &t.member, "OLD").await,
    );
    let task = issue(&app, &t.member, "OLD", "x").await;
    comment(&app, &t.member, &task, &link(shared)).await;
    let body = format!("{} {}", link(own), link(shared));
    let stays = page(&app, &t.member, "OLD", &Value::Null, "").await;
    for statistics in [Old, New, Emptied] {
        let mut work = Vec::new();
        for n in SIZES {
            let top = page(&app, &t.member, "OLD", &Value::Null, &body).await;
            statistics.gather(&pool, false).await;
            children(&app, id(&top), n, 1, &[own, shared]).await;
            files_of(&app, id(&top), id(&stays), n).await;
            statistics.gather(&pool, true).await;
            let (took, res) = measure(&pool, move_to(&app, &t.admin, &top, "NEW")).await;
            res.assert_status(200);
            work.push(took);
            trash(&app, &t.admin, &top).await;
            let path = format!("/pages/{}?permanent=true", id(&top));
            done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
            // As before: its own file went along, and the others are left over.
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "UPDATE attachments SET project_id = '{}' WHERE id = '{own}';
                 DELETE FROM attachments WHERE id NOT IN ('{own}', '{shared}')",
                t.id()
            )))
            .execute(&pool)
            .await
            .unwrap();
        }
        assert_in_line("move", statistics, &work, for_each);
    }

    // Text of about the limit, then more.
    let top = page(&app, &t.member, "OLD", &Value::Null, &link(shared)).await;
    // Nothing that compresses.
    let noise: String = (0..5_000).map(|_| Uuid::new_v4().to_string()).collect();
    let text = format!("ä {noise} {}", link(shared));
    let n = i32::try_from(MAX_REWRITE / i64::try_from(text.len()).unwrap()).unwrap() - 1;
    old_versions(&app, id(&top), n, &[shared]).await;
    sqlx::query("UPDATE page_versions SET body = $1 WHERE body = 'text'")
        .bind(&text)
        .execute(&pool)
        .await
        .unwrap();
    let over = page(&app, &t.member, "OLD", &Value::Null, &link(shared)).await;
    old_versions(&app, id(&over), n + 2, &[shared]).await;
    sqlx::query("UPDATE page_versions SET body = $1 WHERE body = 'text'")
        .bind(&text)
        .execute(&pool)
        .await
        .unwrap();
    let res = move_to(&app, &t.admin, &over, "NEW").await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "move_too_large");
    // As the answer says: without anything that stays, nothing is copied.
    let said = res.json["detail"].as_str().unwrap();
    assert!(said.contains("under one page"), "{said}");
    move_to(&app, &t.admin, &top, "NEW")
        .await
        .assert_status(200);
    let left = format!(
        "page_versions v JOIN pages g ON g.id = v.page_id
                         WHERE g.id = '{}' AND v.body LIKE '%{shared}%'",
        id(&top)
    );
    assert_eq!(count(app.db(), &left).await, 0);
    pool.close().await;
}

/// Files, links and words, all three, follow a page to another project.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_moved_page_keeps_its_files_links_and_words(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = two_projects(&app).await;
    let file = upload(&app, &t.member, "OLD").await;
    page(&app, &t.member, "OLD", &Value::Null, &link(file)).await;
    let target = page(&app, &t.member, "OLD", &Value::Null, "x").await;
    let body = format!(
        "turbine {} [t](/p/{})",
        link(file),
        target["short_id"].as_str().unwrap()
    );
    let moved = page(&app, &t.member, "OLD", &Value::Null, &body).await;
    move_to(&app, &t.admin, &moved, "NEW")
        .await
        .assert_status(200);
    let copy = copy_of(&app, file).await;
    assert!(reads(&app, &t.admin, copy).await);

    let found = async |by: &TestUser, q: &str| {
        let path = format!("/search?kinds=pages&q={q}");
        let res = done(&app, by, Method::GET, &path, Value::Null).await;
        res.json["pages"].as_array().unwrap().len()
    };
    assert_eq!(found(&t.admin, "turbine").await, 1);
    assert_eq!(found(&t.member, "turbine").await, 0);
    // The address of a file is not text, so a copy leaves nothing behind.
    for id in [file, copy] {
        assert_eq!(found(&t.admin, &id.to_string()[..13]).await, 0);
    }
    assert_eq!(found(&t.admin, "attachments").await, 0);
    let path = format!("/pages/{}/backlinks", id(&target));
    for (by, n) in [(&t.admin, 1), (&t.member, 0)] {
        let links = done(&app, by, Method::GET, &path, Value::Null).await.json;
        assert_eq!(links["items"].as_array().unwrap().len(), n, "{links}");
    }
}

/// A personal space has files like a project, for the people in it only.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_personal_space_has_files(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.in_person(&app.admin("root").await).await;
    let (ada, ben, eve) = (
        app.user("ada").await,
        app.user("ben").await,
        app.user("eve").await,
    );
    let space = done(&app, &ada, Method::POST, "/me/space", json!({}))
        .await
        .json;
    let space = space["id"].as_str().unwrap();
    let files = format!("/projects/{space}/attachments");
    for by in [&root, &ben] {
        for path in ["usage", "unused"] {
            send(
                &app,
                by,
                Method::GET,
                &format!("{files}/{path}"),
                Value::Null,
            )
            .await
            .assert_status(404);
        }
        app.post(&format!("/api/v1{files}?name=a"))
            .token(by)
            .body("", b"x".to_vec())
            .send()
            .await
            .assert_status(404);
    }
    let file = upload(&app, &ada, space).await;
    let spare = upload(&app, &ada, space).await;
    page(&app, &ada, space, &Value::Null, &link(file)).await;
    assert!(!reads(&app, &ben, file).await);
    work_support::add_member(&app, space, &ada, &ben, "viewer").await;
    for (by, sees) in [(&ada, true), (&ben, true), (&eve, false), (&root, false)] {
        assert_eq!(reads(&app, by, file).await, sees);
    }
    app.post(&format!("/api/v1{files}?name=a"))
        .token(&ben)
        .body("", b"x".to_vec())
        .send()
        .await
        .assert_status(403);
    // An administrator who opened the space reads it like a viewer.
    let access = format!("/admin/spaces/{space}/access");
    let why = json!({ "reason": "ticket 7" });
    done(&app, &root, Method::POST, &access, why).await;
    assert!(reads(&app, &root, file).await);
    assert!(!reads(&app, &root, spare).await);
    let path = format!("/attachments/{spare}");
    done(&app, &ada, Method::DELETE, &path, Value::Null).await;
    // The log that administrators read says nothing of files in a space.
    assert_eq!(
        count(app.db(), "audit_log WHERE target_type = 'attachment'").await,
        0
    );
}

/// A page is found by what a reader sees of its files and links, and the
/// excerpt shows no more than that.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_search_shows_files_and_links_as_a_reader_sees_them(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEE").await;
    let hidden = team(&app, "SEH").await;
    let path = "/api/v1/projects/SEH/attachments?name=payroll.pdf";
    let secret = app.post(path).token(&hidden.member);
    let secret = id(&secret.body("", "%PDF-1.7 a").send().await.json);
    page(&app, &hidden.member, "SEH", &Value::Null, &link(secret)).await;
    let body = format!(
        "Start\n\n::file[plan.pdf]{{ref={secret}}}\n\n\
         :::figure{{align=right width=50}}\n![](/api/v1/attachments/{secret}/content)\nCaption\n:::\n\n\
         See [the report](https://example.com/turbine), https://example.org/pump."
    );
    page(&app, &t.member, "SEE", &Value::Null, &body).await;

    let found = async |q: &str| {
        let path = format!("/search?kinds=pages&q={q}");
        let res = done(&app, &t.viewer, Method::GET, &path, Value::Null).await;
        let hits = res.json["pages"].as_array().unwrap().iter();
        hits.map(|h| h["snippet"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let all = "Start plan.pdf Caption See the report, https://example.org/pump.";
    for q in ["plan", "plan.pdf", "caption", "report", "pump"] {
        assert_eq!(found(q).await, [all], "{q}");
    }
    // Marks, an address behind a link, and the name of a file that the text
    // does not say.
    for q in ["figure", "align", "turbine", "attachments", "payroll"] {
        assert_eq!(found(q).await, [""; 0], "{q}");
    }
}
