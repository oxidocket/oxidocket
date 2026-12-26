// SPDX-License-Identifier: MPL-2.0

//! Attachments that pages use: who reads them, when they go, and what becomes
//! of them when a page moves to another project.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod log_support;
mod portability_support;
mod work_support;

use attachment_support::{comment, count, done, edit, id, link, page, send, upload, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, blocks_touched, own_pool};
use log_support::{Logs, statements};
use oxidocket::attachments::{self, moves::MAX_REWRITE};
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

/// Rows for a first look, and then two sizes to compare.
const SIZES: [i32; 3] = [2, 1000, 3000];

/// `blocks` were touched for each of the [`SIZES`]. Three times the rows are
/// about three times the work, not nine times.
fn assert_in_line(what: &str, blocks: &[i64]) {
    let [_, some, many] = blocks else {
        panic!("{blocks:?}")
    };
    assert!(*many < some * 4, "{what}: {blocks:?} blocks");
}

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

/// `n` files that only this page refers to.
async fn own_files(app: &TestApp, page: Uuid, n: i32) {
    sqlx::query(
        "WITH contents AS (
             INSERT INTO attachment_contents SELECT gen_random_uuid() FROM generate_series(1, $2)
             RETURNING id),
         files AS (
             INSERT INTO attachments (id, content_id, project_id, name_ct, media_type, size_bytes, state)
             SELECT c.id, c.id, p.project_id, '', '', 1, 'ready' FROM contents c, pages p WHERE p.id = $1
             RETURNING id)
         INSERT INTO attachment_refs SELECT id, 'pages', $1 FROM files",
    )
    .bind(page)
    .bind(n)
    .execute(app.db())
    .await
    .unwrap();
}

/// Everyone who writes in the project waits for these. Counting statements does
/// not show work that grows with the square of the rows inside one of them, so
/// the blocks they touch are counted too.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_references_go_in_a_few_statements(pool: PgPool) {
    let pool = own_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = team(&app, "BLK").await;
    let mut files = Vec::new();
    for _ in 0..5 {
        files.push(upload(&app, &t.member, "BLK").await);
    }
    let refs = "attachment_refs";
    let mut counts = Vec::new();
    let mut work = [Vec::new(), Vec::new(), Vec::new()];
    for n in SIZES {
        // A save looks at the oldest 100 beyond the newest 1,000 versions: the
        // first one, which is too young to go, and 99 of these.
        let mut p = page(&app, &t.member, "BLK", &Value::Null, "").await;
        old_versions(&app, id(&p), n, &files).await;
        old_versions(&app, id(&p), 999, &[]).await;
        assert_eq!(count(app.db(), refs).await, i64::from(n) * 5);
        p["version"] = json!(p["version"].as_i64().unwrap() + i64::from(n) + 999);
        let save = statements(edit(&app, &t.member, &p, "x"));
        let (blocks, (prune, _)) = blocks_touched(&pool, save).await;
        work[0].push(blocks);
        assert_eq!(count(app.db(), refs).await, i64::from(n - n.min(99)) * 5);
        // The same trigger, for all the others at once.
        let delete = sqlx::query("DELETE FROM page_versions WHERE page_id = $1").bind(id(&p));
        let (blocks, res) = blocks_touched(&pool, delete.execute(&pool)).await;
        res.unwrap();
        work[1].push(blocks);
        assert_eq!(count(app.db(), refs).await, 0);

        let top = page(&app, &t.member, "BLK", &Value::Null, "").await;
        children(&app, id(&top), n, &files).await;
        assert_eq!(count(app.db(), refs).await, i64::from(n) * 10);
        trash(&app, &t.member, &top).await;
        let path = format!("/pages/{}?permanent=true", id(&top));
        let delete = statements(done(&app, &t.admin, Method::DELETE, &path, Value::Null));
        let (blocks, (purge, _)) = blocks_touched(&pool, delete).await;
        work[2].push(blocks);
        assert_eq!(count(app.db(), refs).await, 0);
        counts.push([prune, purge]);
    }
    assert!(counts.iter().all(|c| *c == counts[0]), "{counts:?}");
    for (what, blocks) in ["prune", "versions", "purge"].iter().zip(&work) {
        assert_in_line(what, blocks);
    }
    pool.close().await;
}

/// The rows that all steps of the logged plans handled, those they threw away
/// included.
fn rows_handled(plans: &str) -> f64 {
    let after = |line: &str, what: &str| -> Option<f64> {
        let rest = line.split_once(what)?.1;
        let end = rest.find(|c: char| c != '.' && !c.is_ascii_digit());
        rest[..end.unwrap_or(rest.len())].parse().ok()
    };
    let (mut sum, mut loops) = (0.0, 0.0);
    for line in plans.lines() {
        if let Some(rows) = after(line, "(actual rows=") {
            loops = after(line, " loops=").unwrap();
            sum += rows * loops;
        } else if line.trim_start().starts_with("Rows Removed by") {
            sum += after(line, ": ").unwrap() * loops;
        }
    }
    sum
}

/// What a statement deleted is in memory: to compare all of it with each
/// reference touches no block. That happens with a plan that was made for a few
/// rows and kept.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_trigger_does_not_compare_every_reference_with_every_version(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t = team(&app, "BLK").await;
    let mut files = Vec::new();
    for _ in 0..5 {
        files.push(upload(&app, &t.member, "BLK").await);
    }
    let mut conn = pool.acquire().await.unwrap();
    sqlx::raw_sql(
        "LOAD 'auto_explain';
         SET plan_cache_mode = force_generic_plan;
         SET auto_explain.log_min_duration = 0;
         SET auto_explain.log_nested_statements = on;
         SET auto_explain.log_analyze = on;
         SET auto_explain.log_timing = off;
         SET auto_explain.log_level = notice",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let mut each = Vec::new();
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
        each.push(rows_handled(&plans) / f64::from(n));
    }
    assert!(each[1] < each[0] * 2.0, "{each:?} rows for each version");
    conn.close().await.unwrap();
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
    let pool = own_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let t = two_projects(&app).await;
    let (own, shared) = (
        upload(&app, &t.member, "OLD").await,
        upload(&app, &t.member, "OLD").await,
    );
    let task = issue(&app, &t.member, "OLD", "x").await;
    comment(&app, &t.member, &task, &link(shared)).await;
    let body = format!("{} {}", link(own), link(shared));
    let (mut counts, mut work) = (Vec::new(), Vec::new());
    for n in SIZES {
        let top = page(&app, &t.member, "OLD", &Value::Null, &body).await;
        children(&app, id(&top), n, &[own, shared]).await;
        own_files(&app, id(&top), n).await;
        let going = statements(move_to(&app, &t.admin, &top, "NEW"));
        let (blocks, (took, res)) = blocks_touched(&pool, going).await;
        res.assert_status(200);
        counts.push(took);
        work.push(blocks);
        done(
            &app,
            &t.admin,
            Method::DELETE,
            &format!("/pages/{}", id(&top)),
            Value::Null,
        )
        .await;
        let path = format!("/pages/{}?permanent=true", id(&top));
        // Its own file went along, so the next page needs another one.
        done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
        sqlx::query("UPDATE attachments SET project_id = $1::uuid WHERE id = $2")
            .bind(t.id())
            .bind(own)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert!(counts.iter().all(|c| *c == counts[0]), "{counts:?}");
    assert_in_line("move", &work);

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
