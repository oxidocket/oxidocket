// SPDX-License-Identifier: MPL-2.0

//! An import, an export and the cleanup after them, with thousands of pages and
//! tickets, whatever PostgreSQL knows about those (docs/ARCHITECTURE.md,
//! Database).
#![allow(clippy::unwrap_used)]

mod attachment_support;
mod common;
mod log_support;
mod plan_support;
mod portability_support;
mod work_support;

use std::{collections::BTreeMap, path::Path};

use attachment_support::count;
use common::{TestApp, TestUser};
use log_support::Logs;
use oxidocket::{
    attachments::{
        self,
        import::{ImportedFile, insert_files, put_chunk},
    },
    portability::codec::sha256_hex,
};
use plan_support::{
    Statistics::{self, Emptied, New, Old},
    UNTIL_PLANS_ARE_KEPT, assert_linear, assert_no_list_is_searched, explained_pool, measure,
    unindexed_pool,
};
use portability_support::{apply_import, run_jobs, upload};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;
use work_support::create_project;

const N: i32 = 2000;

/// A project with `n` pages and `n` tickets, and with `n` of all that they can
/// have. Each text names a page, a ticket, a file, a file that is not there, and
/// an address. There is another file for each that no text names. `at`: the
/// first of the short ids.
async fn seed(app: &TestApp, by: &TestUser, key: &str, at: i32, n: i32) {
    let project: Uuid = create_project(app, by, key).await["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let mut conn = app.db().acquire().await.unwrap();
    let secret = &app.state.config.secret_key;
    let bytes = |i: i32| format!("file {i}").into_bytes();
    let files: Vec<ImportedFile> = (0..2 * n)
        .map(|i| ImportedFile {
            id: Uuid::now_v7(),
            content_id: Uuid::now_v7(),
            project_id: project,
            uploaded_by: None,
            name: "a".into(),
            size_bytes: i64::try_from(bytes(i).len()).unwrap(),
            sha256: sha256_hex(&bytes(i)),
            created_at: chrono::Utc::now(),
        })
        .collect();
    insert_files(&mut conn, secret, &files).await.unwrap();
    for (f, i) in files.iter().zip(0..) {
        let bytes = bytes(i);
        put_chunk(&mut conn, secret, f.content_id, 0, &bytes)
            .await
            .unwrap();
    }
    let ids: Vec<Uuid> = files.iter().map(|f| f.id).collect();
    sqlx::query(
        "WITH texts AS (
             SELECT n, translate(lpad(to_oct($4 + n), 8, '0'), '01234567', '23456789') AS short_id,
                    lpad(n::text, 12, '0') AS rank,
                    format('![a](/api/v1/attachments/%s/content) ![b](/api/v1/attachments/%s/content)
                            [p](/p/%s) %s-%s a%s@example.com', ($3::uuid[])[n], gen_random_uuid(),
                           translate(lpad(to_oct($4 + n % $2 + 1), 8, '0'), '01234567', '23456789'), $5, n, n) AS body
               FROM generate_series(1, $2) n),
         new_pages AS (
             INSERT INTO pages (id, short_id, project_id, title, slug, body, rank, version)
             SELECT gen_random_uuid(), short_id, $1, 'n', 'n' || n, body, rank, 2 FROM texts
             RETURNING id, body),
         new_versions AS (
             INSERT INTO page_versions (id, page_id, version, title, body)
             SELECT gen_random_uuid(), id, v, 'n', body FROM new_pages, generate_series(1, 2) v),
         -- One ticket is above all others.
         epic AS (SELECT gen_random_uuid() AS id),
         new_issues AS (
             INSERT INTO issues (id, project_id, number, type_id, status_id, summary, description, rank, parent_id)
             SELECT CASE n WHEN 1 THEN epic.id ELSE gen_random_uuid() END, $1, n,
                    (SELECT id FROM issue_types
                      WHERE project_id = $1 AND name = CASE n WHEN 1 THEN 'Epic' ELSE 'Task' END),
                    (SELECT id FROM statuses WHERE project_id = $1 ORDER BY id LIMIT 1), 's', body, rank,
                    CASE WHEN n > 1 THEN epic.id END
               FROM texts, epic RETURNING id, number, description),
         new_comments AS (
             INSERT INTO comments (id, issue_id, body)
             SELECT gen_random_uuid(), id, description FROM new_issues),
         new_links AS (
             INSERT INTO issue_links (id, source_id, target_id, kind)
             SELECT gen_random_uuid(), a.id, b.id, 'blocks'
               FROM new_issues a JOIN new_issues b ON b.number = a.number + 1),
         new_watchers AS (
             INSERT INTO issue_watchers (issue_id, user_id)
             SELECT i.id, m.user_id FROM new_issues i, project_members m WHERE m.project_id = $1),
         new_history AS (
             INSERT INTO issue_history (issue_id, field, old_value, new_value)
             SELECT id, 'summary', to_jsonb('b@example.com'::text), to_jsonb('s'::text) FROM new_issues)
         INSERT INTO attachment_refs (attachment_id, owner_table, owner_id)
         SELECT f, 'pages', gen_random_uuid() FROM unnest($3) f",
    )
    .bind(project)
    .bind(n)
    .bind(&ids)
    .bind(at)
    .bind(key)
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// Export both projects, and return the archive.
async fn export(app: &TestApp, by: &TestUser) -> Vec<u8> {
    let both = json!({ "projects": ["FEW", "SRC"] });
    let res = app.post("/api/v1/projects/export").token(by).json(both);
    let res = res.send().await;
    res.assert_status(202);
    run_jobs(app).await;
    let url = res.json["download_url"].as_str().unwrap();
    let archive = app.get(url).token(by).send().await;
    archive.assert_status(200);
    archive.bytes.clone()
}

/// Run the cleanup of files.
async fn clean_up(app: &TestApp) {
    sqlx::query("DELETE FROM jobs")
        .execute(app.db())
        .await
        .unwrap();
    let mut conn = app.db().acquire().await.unwrap();
    attachments::housekeeping(&mut conn).await.unwrap();
    drop(conn);
    run_jobs(app).await;
}

/// Delete all pages and tickets, their files and projects.
async fn empty(pool: &PgPool) {
    for table in [
        "pages",
        "issues",
        "attachment_refs",
        "attachments",
        "projects",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
            .execute(pool)
            .await
            .unwrap();
    }
}

/// Whatever PostgreSQL knows about the tables, and however often this was done
/// before on the same connection.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_list_of_texts_is_not_searched_for_each_row(pool: PgPool) {
    let pool = unindexed_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let (root, ada) = (app.admin("root").await, app.user("ada").await);
    seed(&app, &ada, "FEW", 0, 2).await;
    seed(&app, &ada, "SRC", 100, 10).await;
    let archive = export(&app, &ada).await;
    let logs = Logs::default();
    for round in 0..UNTIL_PLANS_ARE_KEPT {
        empty(&pool).await;
        if round == 0 {
            Emptied.gather(&pool, false).await;
        }
        let _guard = logs.capture();
        let plan = upload(&app, &root, "/api/v1/projects/import", archive.clone()).await;
        plan.assert_status(201);
        let id = plan.json["id"].as_str().unwrap();
        Box::pin(apply_import(&app, &root, id, json!({}))).await;
        export(&app, &root).await;
        let unused = "UPDATE attachments SET unused_since = now() - interval '31 days'";
        sqlx::raw_sql(unused).execute(&pool).await.unwrap();
        clean_up(&app).await;
    }
    assert_no_list_is_searched(&logs.text());
    pool.close().await;
}

/// An import cannot wait for new statistics: it is one transaction. What runs
/// after it can come before the autovacuum does.
async fn comes_and_goes(pool: PgPool, statistics: Statistics) {
    let pool = explained_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let (root, ada) = (app.admin("root").await, app.user("ada").await);
    // The first statements of the import are about a few rows, and PostgreSQL can
    // keep their plans for the thousands after them.
    seed(&app, &ada, "FEW", 0, 2).await;
    seed(&app, &ada, "SRC", 100, N).await;
    let archive = export(&app, &ada).await;
    empty(&pool).await;
    if statistics == New {
        seed(&app, &ada, "OLD", 100_000, N).await;
    }
    statistics.gather(&pool, false).await;
    let check = |what, work, blocks: i64| {
        eprintln!("{statistics:?} {what}: {work:?}");
        assert_linear(what, statistics, N, &work, i64::from(N) * blocks);
    };
    let n = i64::from(N);

    let plan = upload(&app, &root, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    let id = plan.json["id"].as_str().unwrap();
    let apply = Box::pin(apply_import(&app, &root, id, json!({})));
    let (import, _) = measure(&app, apply).await;
    // Both pages and versions name a file that is not there.
    assert_eq!(count(&pool, "attachment_mentions").await, 0);
    let imported = "attachments a JOIN projects p ON p.id = a.project_id WHERE p.key = 'SRC'";
    assert_eq!(count(&pool, imported).await, n, "those that a text names");
    assert!(
        import.statements.len() < 5 * usize::try_from(N).unwrap(),
        "none for each text: {import:?}"
    );
    check("import", import, 2000);

    statistics.gather(&pool, true).await;
    let (exported, _) = measure(&app, export(&app, &root)).await;
    check("export", exported, 500);

    // Nothing refers to some of them any more, and all are marked wrongly.
    let mark = "DELETE FROM attachment_refs WHERE get_byte(uuid_send(attachment_id), 15) % 2 = 0;
         UPDATE attachments SET unused_since = CASE WHEN EXISTS (
             SELECT 1 FROM attachment_refs WHERE attachment_id = id) THEN now() END";
    sqlx::raw_sql(mark).execute(&pool).await.unwrap();
    let used = "(SELECT DISTINCT attachment_id FROM attachment_refs) r";
    let (all, used) = (count(&pool, "attachments").await, count(&pool, used).await);
    assert!(all - used > n / 3, "{used} of {all}");
    let (marked, ()) = measure(&app, clean_up(&app)).await;
    let unused = "attachments WHERE unused_since IS NOT NULL";
    assert_eq!(count(&pool, unused).await, all - used);
    check("marks", marked, 300);
    sqlx::query("UPDATE attachments SET unused_since = unused_since - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    let (removed, ()) = measure(&app, clean_up(&app)).await;
    assert_eq!(count(&pool, "attachments").await, used);
    check("removals", removed, 300);
    pool.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_pages_and_tickets_with_old_statistics(pool: PgPool) {
    Box::pin(comes_and_goes(pool, Old)).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_pages_and_tickets_where_there_were_many_before(pool: PgPool) {
    Box::pin(comes_and_goes(pool, Emptied)).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn thousands_of_pages_and_tickets_beside_as_many(pool: PgPool) {
    Box::pin(comes_and_goes(pool, New)).await;
}

/// How many queries with a list, or with SQL from a variable, may keep their plan in
/// each file: they are for what a request names, one page of results, a sprint, or
/// the people or spaces of an archive, not for all pages, tickets or files.
const KEPT_PLANS: &[(&str, usize)] = &[
    ("agile/boards.rs", 1),
    ("agile/filter.rs", 2),
    ("agile/reports.rs", 2),
    ("agile/sprints.rs", 7),
    ("agile/view.rs", 6),
    ("agile/wip.rs", 2),
    ("api/admin/audit.rs", 2),
    ("api/admin/jobs.rs", 1),
    ("api/auth/limiter.rs", 1),
    ("api/events.rs", 2),
    ("api/issues.rs", 1),
    ("auth/mod.rs", 1),
    ("auth/token_policy.rs", 1),
    ("coord/jobs.rs", 2),
    ("notifications/mod.rs", 11),
    ("pages/cards.rs", 1),
    ("pi/admin.rs", 1),
    ("pi/store.rs", 3),
    ("portability/export.rs", 2),
    ("portability/plan_spaces.rs", 3),
    ("search/names.rs", 1),
    ("search/quick.rs", 1),
    ("search/recent.rs", 2),
    ("search/suggest.rs", 1),
    ("spaces/admin.rs", 1),
    ("spaces/store.rs", 1),
    ("sso/guards.rs", 1),
    ("text_links.rs", 3),
    ("users.rs", 1),
    ("users/directory.rs", 1),
    ("work/issues.rs", 2),
    ("work/links.rs", 1),
    ("work/rank.rs", 1),
];

/// A query that looks up a list of ids, or whose SQL is in a variable, is planned
/// each time with `.persistent(false)`: docs/ARCHITECTURE.md, Database. No run of a
/// query shows reliably that this is missing, because it only matters from the sixth
/// time on the same connection, and with some statistics.
#[test]
fn each_query_with_a_long_list_is_planned_anew() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeMap::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let kept = kept_plans(&std::fs::read_to_string(&path).unwrap());
                if !kept.is_empty() {
                    let name = path.strip_prefix(&src).unwrap().to_str().unwrap();
                    found.insert(name.to_owned(), kept);
                }
            }
        }
    }
    let short: BTreeMap<&str, usize> = KEPT_PLANS.iter().copied().collect();
    for name in found
        .keys()
        .map(String::as_str)
        .chain(short.keys().copied())
    {
        let lines = found.get(name).map_or(&[][..], Vec::as_slice);
        assert!(
            lines.len() == short.get(name).copied().unwrap_or(0),
            "src/{name}: add `.persistent(false)` to the query with a list, or change \
             KEPT_PLANS if the list stays short. Queries without it are in the lines {lines:?}"
        );
    }
}

/// The lines of the queries with a list, or with SQL from a variable, whose plan
/// can be kept.
fn kept_plans(source: &str) -> Vec<usize> {
    let mut lines = Vec::new();
    for (at, _) in source.match_indices("sqlx::query") {
        let rest = &source[at..];
        let Some(end) = [".fetch", ".execute("]
            .iter()
            .filter_map(|e| rest.find(e))
            .min()
        else {
            continue;
        };
        let query = &rest[..end];
        let (sql, binds) = query.split_once(".bind(").unwrap_or((query, ""));
        let list = ["= ANY", "<> ALL"].iter().any(|op| {
            sql.split(op).skip(1).any(|l| {
                let l = l.trim_start();
                l.starts_with("($") || l.starts_with("({")
            })
        });
        // `of_texts!` of the attachments has a list in it.
        let unknown = (!sql.contains('"') && !binds.is_empty()) || sql.contains("of_texts!");
        if (list || unknown) && !query.contains(".persistent(false)") {
            lines.push(source[..at].matches('\n').count() + 1);
        }
    }
    lines
}
