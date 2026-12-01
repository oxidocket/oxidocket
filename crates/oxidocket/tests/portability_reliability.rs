//! Portability, round 2: precise dry runs, explained and permanent failures,
//! safe user matching, multi-project exports, id remapping on copies,
//! privilege review, trailing data, and Jira edge cases.

// Test helpers panic on malformed responses by design.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
mod portability_support;
mod work_support;

use std::io::Write;

use common::TestApp;
use oxidocket::coord::jobs;
use portability_support::{
    apply_import, drop_instance, export, fresh_instance, rehash, repack, run_jobs, seed_project,
    unpack, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::create_issue;

fn findings<'a>(plan: &'a Value, list: &str) -> Vec<&'a Value> {
    plan[list].as_array().unwrap().iter().collect()
}

fn member<'a>(files: &'a mut [(String, Vec<u8>)], name: &str) -> &'a mut Vec<u8> {
    &mut files.iter_mut().find(|(n, _)| n == name).unwrap().1
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_dry_run_reports_field_problems_with_their_location(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let mut files = unpack(&export(&app, &root, "/api/v1/projects/OXI/export").await);
    let issues = member(&mut files, "issues.ndjson");
    *issues = String::from_utf8(issues.clone())
        .unwrap()
        .replace(
            "\"summary\":\"Card form\"",
            &format!("\"summary\":\"{}\"", "x".repeat(300)),
        )
        .into_bytes();
    let statuses = member(&mut files, "statuses.ndjson");
    *statuses = String::from_utf8(statuses.clone())
        .unwrap()
        .replace("\"name\":\"In Review\"", "\"name\":\"done\"")
        .into_bytes();
    rehash(&mut files);
    let plan = upload(&app, &root, "/api/v1/projects/import", repack(&files)).await;
    plan.assert_status(201);
    let plan = plan.json;
    assert_eq!(plan["ready"], false);
    let errors = findings(&plan, "errors");
    let summary = errors
        .iter()
        .find(|e| e["field"] == "summary")
        .unwrap_or_else(|| panic!("{plan}"));
    assert_eq!(summary["code"], "invalid_field");
    assert_eq!(summary["file"], "issues.ndjson");
    assert_eq!(summary["line"], 2);
    assert_eq!(summary["record"], "OXI-2");
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .starts_with("issues.ndjson line 2 (OXI-2): summary must be at most 255 characters"),
        "{summary}"
    );
    let name = errors
        .iter()
        .find(|e| e["code"] == "duplicate_name")
        .unwrap_or_else(|| panic!("{plan}"));
    assert_eq!(name["file"], "statuses.ndjson");

    let refused = app
        .post(&format!(
            "/api/v1/imports/{}/apply",
            plan["id"].as_str().unwrap()
        ))
        .token(&root)
        .json(json!({ "project_key": "NEW" }))
        .send()
        .await;
    refused.assert_status(422);
    assert!(
        refused
            .text()
            .contains("summary must be at most 255 characters"),
        "{}",
        refused.text()
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn failed_applies_are_permanent_explained_and_retryable(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_project(&a, "OXI").await;
    let bytes = export(&a, &root, "/api/v1/projects/OXI/export").await;
    let files = unpack(&bytes);
    let first_comment: Value = serde_json::from_slice(
        files
            .iter()
            .find(|(n, _)| n == "comments.ndjson")
            .unwrap()
            .1
            .split(|b| *b == b'\n')
            .next()
            .unwrap(),
    )
    .unwrap();

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    // Something the dry run cannot know about: a comment here with the same id.
    b.post("/api/v1/projects")
        .token(&importer)
        .json(json!({ "key": "ZZZ", "name": "Other" }))
        .send()
        .await
        .assert_status(201);
    let other = create_issue(&b, &importer, "ZZZ", json!({ "summary": "elsewhere" })).await;
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body) VALUES ($1, $2, $3, 'clash')",
    )
    .bind(Uuid::parse_str(first_comment["id"].as_str().unwrap()).unwrap())
    .bind(Uuid::parse_str(other["id"].as_str().unwrap()).unwrap())
    .bind(importer.id)
    .execute(b.db())
    .await
    .unwrap();
    let plan = upload(&b, &importer, "/api/v1/projects/import", bytes)
        .await
        .json
        .clone();
    assert_eq!(plan["ready"], true, "{plan}");
    let id = plan["id"].as_str().unwrap().to_owned();

    let started = b
        .post(&format!("/api/v1/imports/{id}/apply"))
        .token(&importer)
        .json(json!({}))
        .send()
        .await;
    started.assert_status(202);
    let job_id = started.json["job_id"].as_str().unwrap().to_owned();
    run_jobs(&b).await;
    let job = jobs::get(b.db(), Uuid::parse_str(&job_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, "failed", "a conflict is not retried");
    assert_eq!(job.attempts, 1);
    assert!(
        job.last_error
            .as_deref()
            .unwrap()
            .contains("comments.ndjson line 1"),
        "{:?}",
        job.last_error
    );

    let shown = b
        .get(&format!("/api/v1/imports/{id}"))
        .token(&importer)
        .send()
        .await
        .json
        .clone();
    assert_eq!(shown["ready"], false);
    let failure = &shown["last_failure"];
    assert_eq!(failure["file"], "comments.ndjson");
    assert_eq!(failure["line"], 1);
    assert_eq!(failure["permanent"], true);
    let message = failure["message"].as_str().unwrap();
    assert!(message.contains("already exists"), "{message}");
    assert!(!message.contains("validation failed"));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM projects WHERE key = 'OXI'")
        .fetch_one(b.db())
        .await
        .unwrap();
    assert_eq!(left, 0, "nothing was applied");

    // Fix the cause and retry: the failure clears and the import succeeds.
    sqlx::query("DELETE FROM comments WHERE body = 'clash'")
        .execute(b.db())
        .await
        .unwrap();
    apply_import(&b, &importer, &id, json!({})).await;
    let shown = b
        .get(&format!("/api/v1/imports/{id}"))
        .token(&importer)
        .send()
        .await
        .json
        .clone();
    assert_eq!(shown["last_failure"], Value::Null);
    assert!(shown["applied_at"].is_string());
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn usernames_never_match_across_auth_sources(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_project(&a, "OXI").await;
    let bytes = export(&a, &root, "/api/v1/projects/OXI/export?include_emails=true").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let ldap = b.user("oxi_member").await;
    sqlx::query(
        "UPDATE users SET auth_source = 'ldap', external_id = 'cn=x', email = NULL WHERE id = $1",
    )
    .bind(ldap.id)
    .execute(b.db())
    .await
    .unwrap();
    let plan = upload(&b, &importer, "/api/v1/projects/import", bytes)
        .await
        .json
        .clone();
    assert_eq!(plan["ready"], false);
    let member = findings(&plan, "users")
        .into_iter()
        .find(|u| u["username"] == "oxi_member")
        .unwrap()
        .clone();
    assert_eq!(member["action"], "needs_review");
    let review = findings(&plan, "errors")
        .into_iter()
        .find(|e| e["code"] == "needs_review")
        .unwrap()
        .clone();
    assert!(
        review["message"]
            .as_str()
            .unwrap()
            .contains("signs in via ldap"),
        "{review}"
    );

    // An explicit mapping resolves it.
    let options = json!({ "user_mapping": { member["archive_id"].as_str().unwrap(): ldap.id } });
    let id = plan["id"].as_str().unwrap();
    let fixed = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(options.clone())
        .send()
        .await
        .json
        .clone();
    assert_eq!(fixed["ready"], true, "{fixed}");
    apply_import(&b, &importer, id, options).await;

    // Placeholders carry names only: no email, sign-in identity or password.
    let (email, source, external, active, password): (Option<String>, String, Option<String>, bool, Option<String>) =
        sqlx::query_as("SELECT email, auth_source, external_id, is_active, password_hash FROM users WHERE username = 'oxi_admin'")
            .fetch_one(b.db())
            .await
            .unwrap();
    assert_eq!(
        (email, source.as_str(), external, active, password),
        (None, "local", None, false, None)
    );
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_instance_admins_may_export_emails(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = seed_project(&app, "OXI").await;
    app.post("/api/v1/projects/OXI/export?include_emails=true")
        .token(&t.admin)
        .send()
        .await
        .assert_status(403);
    app.post("/api/v1/projects/export")
        .token(&t.admin)
        .json(json!({ "projects": ["OXI"], "include_emails": true }))
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn projects_export_together_with_the_links_between_them(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_project(&a, "OXI").await;
    let ops = seed_project(&a, "OPS").await;
    a.post("/api/v1/issues/OXI-4/links")
        .token(&root)
        .json(json!({ "kind": "blocks", "issue": "OPS-1" }))
        .send()
        .await
        .assert_status(201);

    // Alone, the link cannot travel: the job result says so.
    let res = a
        .post("/api/v1/projects/OXI/export")
        .token(&root)
        .send()
        .await;
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    run_jobs(&a).await;
    let result = a
        .get(&format!("/api/v1/jobs/{job}"))
        .token(&root)
        .send()
        .await
        .json["result"]
        .clone();
    assert_eq!(result["warnings"][0]["code"], "links_dropped", "{result}");
    assert_eq!(result["warnings"][0]["count"], 1);

    // A project admin of only one of them cannot export both.
    a.post("/api/v1/projects/export")
        .token(&ops.admin)
        .json(json!({ "projects": ["OXI", "OPS"] }))
        .send()
        .await
        .assert_status(404);
    // Together, it does.
    let res = a
        .post("/api/v1/projects/export")
        .token(&root)
        .json(json!({ "projects": ["OXI", "OPS"] }))
        .send()
        .await;
    res.assert_status(202);
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    run_jobs(&a).await;
    let dl = a
        .get(&format!("/api/v1/exports/{job}/download"))
        .token(&root)
        .send()
        .await;
    dl.assert_status(200);
    assert!(
        dl.header("content-disposition")
            .unwrap()
            .contains("oxidocket-ops-and-1-more-")
    );
    let files = unpack(&dl.bytes);
    let manifest: Value = serde_json::from_slice(&files[0].1).unwrap();
    assert_eq!(manifest["scope"]["project_keys"], json!(["OPS", "OXI"]));
    let result = a
        .get(&format!("/api/v1/jobs/{job}"))
        .token(&root)
        .send()
        .await
        .json["result"]
        .clone();
    assert_eq!(result["warnings"], json!([]));

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", dl.bytes.clone())
        .await
        .json
        .clone();
    assert_eq!(plan["ready"], true, "{plan}");
    assert_eq!(plan["projects"].as_array().unwrap().len(), 2);
    apply_import(&b, &importer, plan["id"].as_str().unwrap(), json!({})).await;
    let links = b
        .get("/api/v1/issues/OXI-4/links")
        .token(&importer)
        .send()
        .await
        .json
        .clone();
    assert!(
        links
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["kind"] == "blocks" && l["issue"]["key"] == "OPS-1"),
        "{links}"
    );
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn copies_remap_ids_inside_history(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let bytes = export(&app, &root, "/api/v1/projects/OXI/export").await;
    let plan = upload(&app, &root, "/api/v1/projects/import", bytes)
        .await
        .json
        .clone();
    apply_import(
        &app,
        &root,
        plan["id"].as_str().unwrap(),
        json!({ "project_key": "OXI2" }),
    )
    .await;
    // Every status id in the copy's history points at the copy's statuses.
    let stray: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM issue_history h
           JOIN issues i ON i.id = h.issue_id JOIN projects p ON p.id = i.project_id
          WHERE p.key = 'OXI2' AND h.field = 'status'
            AND (h.new_value->>'id')::uuid NOT IN (SELECT s.id FROM statuses s WHERE s.project_id = p.id)",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(stray, 0);
    let parent_keys: Vec<String> = sqlx::query_scalar(
        "SELECT h.new_value->>'key' FROM issue_history h
           JOIN issues i ON i.id = h.issue_id JOIN projects p ON p.id = i.project_id
          WHERE p.key = 'OXI2' AND h.field = 'parent' AND h.new_value ? 'key'",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert!(
        parent_keys.iter().all(|k| k.starts_with("OXI2-")),
        "{parent_keys:?}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn instance_plans_name_the_administrators_they_create(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    a.admin("boss").await;
    seed_project(&a, "OXI").await;
    let bytes = export(&a, &root, "/api/v1/admin/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let plan = upload(&b, &root_b, "/api/v1/admin/import", bytes)
        .await
        .json
        .clone();
    assert_eq!(plan["privileges"]["administrators_created"], 1, "{plan}");
    assert_eq!(
        plan["privileges"]["password_logins_created"], 0,
        "no hashes were exported"
    );
    let warning = findings(&plan, "warnings")
        .into_iter()
        .find(|w| w["code"] == "creates_administrators")
        .unwrap()
        .clone();
    assert!(
        warning["message"]
            .as_str()
            .unwrap()
            .contains("1 administrator"),
        "{warning}"
    );
    let boss = findings(&plan, "users")
        .into_iter()
        .find(|u| u["username"] == "boss")
        .unwrap()
        .clone();
    assert_eq!(
        (boss["is_admin"].clone(), boss["has_password"].clone()),
        (json!(true), json!(false))
    );

    // Discarding an upload is audited.
    let id = plan["id"].as_str().unwrap();
    b.delete(&format!("/api/v1/imports/{id}"))
        .token(&root_b)
        .send()
        .await
        .assert_status(204);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'import.delete' AND target_id = $1",
    )
    .bind(id)
    .fetch_one(b.db())
    .await
    .unwrap();
    assert_eq!(audited, 1);
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn data_after_the_archive_is_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let good = export(&app, &root, "/api/v1/projects/OXI/export").await;
    // Inside the compressed stream, after the tar's end.
    let mut tar = zstd::stream::decode_all(good.as_slice()).unwrap();
    tar.extend_from_slice(b"hidden payload");
    let res = upload(
        &app,
        &root,
        "/api/v1/projects/import",
        zstd::stream::encode_all(tar.as_slice(), 3).unwrap(),
    )
    .await;
    res.assert_status(422);
    assert!(
        res.text().contains("data after the end of the tar stream"),
        "{}",
        res.text()
    );
    // After the compressed stream.
    let mut tail = good.clone();
    tail.write_all(b"garbage after the frame").unwrap();
    upload(&app, &root, "/api/v1/projects/import", tail)
        .await
        .assert_status(422);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn jira_adf_bodies_local_dates_and_mentions_convert_and_losses_are_reported(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let adf = |content: Value| json!({ "type": "doc", "version": 1, "content": content });
    let export = json!({ "issues": [{
        "key": "ADF-1",
        "fields": {
            "project": { "key": "ADF", "name": "Cloud" },
            "summary": "From Jira Cloud",
            "issuetype": { "name": "Task" },
            "status": { "name": "To Do", "statusCategory": { "key": "new" } },
            "reporter": { "accountId": "acc-ann", "displayName": "Ann Lee", "emailAddress": "ann@cloud.example" },
            "created": "23.05.2024 14:47",
            "updated": "24.05.2024 09:00",
            "duedate": "irgendwann",
            "description": adf(json!([
                { "type": "paragraph", "content": [
                    { "type": "text", "text": "Ask " },
                    { "type": "mention", "attrs": { "id": "acc-ann", "text": "@Ann Lee" } },
                    { "type": "text", "text": " about ", "marks": [] },
                    { "type": "text", "text": "this", "marks": [{ "type": "strong" }] }
                ]},
                { "type": "decisionList", "content": [{ "type": "text", "text": "ship it" }] }
            ])),
            "comment": { "comments": [
                { "author": { "accountId": "acc-ann", "displayName": "Ann Lee" }, "created": "25.05.2024 10:00",
                  "body": adf(json!([{ "type": "paragraph", "content": [{ "type": "text", "text": "Done", "marks": [{ "type": "em" }] }] }])) },
                { "author": { "accountId": "acc-ann" }, "created": "someday", "body": "lost?" }
            ]}
        }
    }]});
    let path = "/api/v1/projects/import/jira?date_format=%25d.%25m.%25Y%20%25H%3A%25M&locale=de";
    let plan = app
        .post(path)
        .token(&root)
        .body("application/json", export.to_string())
        .send()
        .await;
    plan.assert_status(201);
    let plan = plan.json;
    assert_eq!(plan["ready"], true, "{plan}");
    let dropped: Vec<&str> = findings(&plan, "warnings")
        .into_iter()
        .filter(|w| w["code"] == "jira_dropped")
        .map(|w| w["message"].as_str().unwrap())
        .collect();
    assert!(
        dropped
            .iter()
            .any(|m| m.contains("due date \"irgendwann\"")),
        "{dropped:?}"
    );
    assert!(
        dropped
            .iter()
            .any(|m| m.contains("comment created \"someday\"")),
        "{dropped:?}"
    );
    assert!(
        findings(&plan, "warnings")
            .iter()
            .any(|w| w["message"].as_str().unwrap().contains("decisionList")),
        "{plan}"
    );
    apply_import(&app, &root, plan["id"].as_str().unwrap(), json!({})).await;
    let issue = app
        .get("/api/v1/issues/ADF-1")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(issue["created_at"], "2024-05-23T14:47:00Z");
    assert_eq!(issue["description"], "Ask @ann about **this**\n\nship it");
    let comments = app
        .get("/api/v1/issues/ADF-1/comments")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(comments["items"].as_array().unwrap().len(), 1);
    assert_eq!(comments["items"][0]["body"], "*Done*");

    // Without the date format the issue cannot be read: a clear 422.
    let res = app
        .post("/api/v1/projects/import/jira")
        .token(&root)
        .body("application/json", export.to_string())
        .send()
        .await;
    res.assert_status(422);
    assert!(res.text().contains("date_format"), "{}", res.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn large_repetitive_jira_exports_are_not_mistaken_for_bombs(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // ~20 MB of very repetitive text: its converted archive compresses far
    // beyond the ratio limit meant for foreign archives.
    let issues: Vec<Value> = (1..=600)
        .map(|n| {
            json!({ "key": format!("REP-{n}"), "fields": {
                "project": { "key": "REP" }, "summary": format!("Issue {n}"),
                "description": "The same sentence again. ".repeat(1300),
                "issuetype": { "name": "Task" }, "status": { "name": "Open" },
                "created": "2024-01-01T10:00:00.000+0000"
            }})
        })
        .collect();
    let body = json!({ "issues": issues }).to_string();
    assert!(body.len() > 16 << 20);
    let plan = app
        .post("/api/v1/projects/import/jira")
        .token(&root)
        .body("application/json", body)
        .send()
        .await;
    plan.assert_status(201);
    assert_eq!(plan.json["ready"], true, "{}", plan.json);
    apply_import(&app, &root, plan.json["id"].as_str().unwrap(), json!({})).await;
    app.get("/api/v1/issues/REP-600")
        .token(&root)
        .send()
        .await
        .assert_status(200);
}
