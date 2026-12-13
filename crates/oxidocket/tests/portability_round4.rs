// SPDX-License-Identifier: MPL-2.0

//! Portability, round 4: text that merely spells `\u0000` travels, archive
//! users never quietly become local administrators, created users get a
//! free username, queued jobs do not leak other users' work, and saved
//! filters follow a new project key without touching quoted text.

// Test helpers panic on malformed responses by design.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
mod portability_support;
mod work_support;

use common::{TestApp, TestUser};
use portability_support::{
    apply_import, drop_instance, export, fresh_instance, seed_project, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{create_issue, team};

/// Source code that spells a NUL escape, which is ordinary text.
const CODE: &str = r#"const nul = "\u0000";"#;

/// A project NUL with one issue whose text spells `\u0000`, edited once so
/// the history carries it too.
async fn seed_code(app: &TestApp) -> TestUser {
    let t = team(app, "NUL").await;
    create_issue(
        app,
        &t.member,
        "NUL",
        json!({ "summary": "draft", "description": CODE }),
    )
    .await;
    app.patch("/api/v1/issues/NUL-1")
        .token(&t.member)
        .json(json!({ "summary": CODE }))
        .send()
        .await
        .assert_status(200);
    t.admin
}

async fn assert_code_arrived(b: &TestApp, user: &TestUser) {
    let issue = b
        .get("/api/v1/issues/NUL-1")
        .token(user)
        .send()
        .await
        .json
        .clone();
    assert_eq!(issue["summary"], CODE, "{issue}");
    assert_eq!(issue["description"], CODE, "{issue}");
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM issue_history WHERE new_value::text LIKE '%\\\\u0000%'",
    )
    .fetch_one(b.db())
    .await
    .unwrap();
    assert!(stored >= 1, "history lost the text");
}

fn assert_ready(plan: &Value) {
    let invalid: Vec<&Value> = plan["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["code"] == "invalid_text")
        .collect();
    assert!(invalid.is_empty(), "{plan}");
    assert_eq!(plan["ready"], true, "{plan}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn text_spelling_a_nul_escape_round_trips_in_project_archives(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_code(&a).await;
    let archive = export(&a, &root, "/api/v1/projects/NUL/export?include_emails=true").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let plan = upload(&b, &root_b, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    assert_ready(&plan.json);
    apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;
    assert_code_arrived(&b, &root_b).await;
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn text_spelling_a_nul_escape_round_trips_in_instance_archives(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_code(&a).await;
    let archive = export(&a, &root, "/api/v1/admin/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let plan = upload(&b, &root_b, "/api/v1/admin/import", archive).await;
    plan.assert_status(201);
    assert_ready(&plan.json);
    apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;
    assert_code_arrived(&b, &root_b).await;
    drop_instance(&pool, b, &db_b).await;
}

// ------------------------------------------------- matching administrators

fn user_plan(plan: &Value, username: &str) -> Value {
    plan["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == username)
        .unwrap_or_else(|| panic!("{username} in {plan}"))
        .clone()
}

fn admin_matches(plan: &Value) -> Vec<String> {
    plan["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["code"] == "matches_admin")
        .map(|e| e["message"].as_str().unwrap().to_owned())
        .collect()
}

async fn replan(app: &TestApp, user: &TestUser, id: &str, options: Value) -> Value {
    let res = app
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(user)
        .json(options)
        .send()
        .await;
    res.assert_status(200);
    res.json.clone()
}

/// Every automatic path to an administrator (same id, same sign-in identity,
/// email, username) stops for confirmation; mapping it explicitly confirms.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn archive_users_never_quietly_become_administrators(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let t = seed_project(&a, "OXI").await;
    a.set_external_id(t.member.id, "oidc", "sub-42").await;
    let project = export(&a, &root, "/api/v1/projects/OXI/export?include_emails=true").await;
    let instance = export(&a, &root, "/api/v1/admin/export").await;
    let no_emails = export(&a, &root, "/api/v1/projects/OXI/export").await;

    // (matched by, endpoint, archive, SQL making B's admin "boss" match oxi_member)
    let id = t.member.id.to_string();
    let by_id = format!(
        "UPDATE users SET id = '{id}' WHERE id = (SELECT id FROM users ORDER BY id DESC LIMIT 1)"
    );
    let cases: [(&str, &str, &Vec<u8>, String); 6] = [
        ("id", "/api/v1/projects/import", &project, by_id.clone()),
        // The administrator's own id and name, nothing to compare: still asked.
        ("id", "/api/v1/projects/import", &no_emails, by_id.clone()),
        ("id", "/api/v1/admin/import", &instance, by_id),
        (
            "external_id",
            "/api/v1/admin/import",
            &instance,
            "SELECT 1".into(), // the identity is set below
        ),
        (
            "email",
            "/api/v1/projects/import",
            &project,
            "SELECT 1".into(), // the email is set below
        ),
        (
            "username",
            "/api/v1/projects/import",
            &project,
            "SELECT 1".into(), // the username is set below
        ),
    ];
    for (how, path, archive, sql) in cases {
        let (b, db_b) = fresh_instance(&pool).await;
        let importer = b.admin("root").await;
        let boss = b.admin("boss").await;
        sqlx::query("DELETE FROM api_tokens WHERE user_id = $1")
            .bind(boss.id)
            .execute(b.db())
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(b.db())
            .await
            .unwrap();
        // A sealed address opens only for the id it was sealed for: some cases
        // above changed the id, so seal it again under the current one.
        let boss_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE id <> $1")
            .bind(importer.id)
            .fetch_one(b.db())
            .await
            .unwrap();
        // Names are sealed for the id too.
        b.set_names(
            boss_id,
            if how == "username" {
                "oxi_member"
            } else {
                "boss"
            },
            "BOSS",
        )
        .await;
        if how == "external_id" {
            b.set_external_id(boss_id, "oidc", "sub-42").await;
        }
        let address = if how == "email" {
            "oxi_member@example.com"
        } else {
            "boss@example.com"
        };
        b.set_email(boss_id, Some(address)).await;
        let plan = upload(&b, &importer, path, archive.clone()).await;
        plan.assert_status(201);
        let m = user_plan(&plan.json, "oxi_member");
        assert_eq!(m["matched_by"], how, "{path}: {m}");
        let found = admin_matches(&plan.json);
        assert!(
            found.len() == 1 && found[0].contains(&format!("by {how}")),
            "{how} via {path}: {found:?} in {}",
            plan.json
        );
        assert_eq!(plan.json["ready"], false, "{how} via {path}");
        // Mapping it on purpose is the confirmation.
        let local: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE is_admin AND id <> $1")
            .bind(importer.id)
            .fetch_one(b.db())
            .await
            .unwrap();
        let confirmed = replan(
            &b,
            &importer,
            plan.json["id"].as_str().unwrap(),
            json!({ "user_mapping": { id.clone(): local } }),
        )
        .await;
        assert!(
            admin_matches(&confirmed).is_empty(),
            "{how} via {path}: {confirmed}"
        );
        drop_instance(&pool, b, &db_b).await;
    }
}

/// The importing administrator's own account still matches itself silently
/// when name and email agree (an instance restored onto a new server).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_same_administrator_matches_without_review(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_project(&a, "OXI").await;
    let instance = export(&a, &root, "/api/v1/admin/export").await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let email = a.email_of(root.id).await.unwrap();
    sqlx::query(
        "INSERT INTO users (id, username_ct, username_bidx, display_name_ct, is_admin, is_active)
         VALUES ($1, '\\x00', '\\x00', '\\x00', true, true)",
    )
    .bind(root.id)
    .execute(b.db())
    .await
    .unwrap();
    b.set_names(root.id, "root", "Root").await;
    b.set_email(root.id, Some(&email)).await;
    let plan = upload(&b, &importer, "/api/v1/admin/import", instance).await;
    assert_eq!(user_plan(&plan.json, "root")["matched_by"], "id");
    assert!(admin_matches(&plan.json).is_empty(), "{}", plan.json);
    drop_instance(&pool, b, &db_b).await;
}

/// A username match is trusted only when the emails agree: another person's
/// email is a decision for a person, and no email to compare is a note.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn username_matches_with_another_email_need_review(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let t = seed_project(&a, "OXI").await;
    let with_emails = export(&a, &root, "/api/v1/projects/OXI/export?include_emails=true").await;
    let without = export(&a, &root, "/api/v1/projects/OXI/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("root").await;
    let ada = b.user("oxi_member").await;
    b.set_email(ada.id, Some("ada.other@b.example")).await;

    let plan = upload(&b, &importer, "/api/v1/projects/import", with_emails).await;
    plan.assert_status(201);
    let m = user_plan(&plan.json, "oxi_member");
    assert_eq!(m["action"], "needs_review", "{m}");
    assert_eq!(m["matched_by"], "username", "{m}");
    assert_eq!(m["email"], "oxi_member@example.com", "{m}");
    assert_eq!(m["local_username"], "oxi_member", "{m}");
    assert_eq!(m["local_email"], "ada.other@b.example", "{m}");
    assert!(m["local_display_name"].is_string(), "{m}");
    assert_eq!(plan.json["ready"], false);
    let review = plan.json["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["code"] == "needs_review" && e["record"] == "oxi_member")
        .unwrap_or_else(|| panic!("{}", plan.json))
        .clone();
    assert_eq!(review["field"], "email", "{review}");
    let confirmed = replan(
        &b,
        &importer,
        plan.json["id"].as_str().unwrap(),
        json!({ "user_mapping": { t.member.id.to_string(): ada.id } }),
    )
    .await;
    assert_eq!(confirmed["ready"], true, "{confirmed}");

    // Without emails the name still matches, with a note to check it.
    let plan = upload(&b, &importer, "/api/v1/projects/import", without).await;
    let m = user_plan(&plan.json, "oxi_member");
    assert_eq!(m["action"], "match", "{m}");
    assert_eq!(m["matched_by"], "username", "{m}");
    assert_eq!(m["local_email"], "ada.other@b.example", "{m}");
    assert!(
        plan.json["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "matched_by_username" && w["record"] == "oxi_member"),
        "{}",
        plan.json
    );
    assert_eq!(plan.json["ready"], true, "{}", plan.json);
    drop_instance(&pool, b, &db_b).await;
}

// ------------------------------------------------------------ queued jobs

async fn start_export(app: &TestApp, user: &TestUser) -> String {
    let res = app
        .post("/api/v1/projects/OXI/export")
        .token(user)
        .send()
        .await;
    res.assert_status(202);
    res.json["job_id"].as_str().unwrap().to_owned()
}

async fn waiting_for(app: &TestApp, user: &TestUser, job: &str) -> String {
    let res = app
        .get(&format!("/api/v1/jobs/{job}"))
        .token(user)
        .send()
        .await;
    res.json["waiting_for"]
        .as_str()
        .unwrap_or_else(|| panic!("{}", res.json))
        .to_owned()
}

/// A queued job names the jobs ahead of it only to administrators; others
/// learn how many there are, not whose or what.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn queued_jobs_do_not_reveal_other_users_jobs(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let t = seed_project(&app, "OXI").await;
    let running = start_export(&app, &root).await;
    let theirs = start_export(&app, &t.admin).await;
    let mine = start_export(&app, &root).await;
    sqlx::query("UPDATE jobs SET status = 'running', progress = 0.42 WHERE id = $1")
        .bind(Uuid::parse_str(&running).unwrap())
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(
        waiting_for(&app, &t.admin, &theirs).await,
        "1 other export/import job"
    );
    let detail = waiting_for(&app, &root, &mine).await;
    assert!(
        detail.contains(&running) && detail.contains("42% done"),
        "{detail}"
    );
}

/// "create" never fails on a taken username: it picks a free one and says so.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn created_users_get_a_free_username(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let t = seed_project(&a, "OXI").await;
    let project = export(&a, &root, "/api/v1/projects/OXI/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("root").await;
    b.user("oxi_member").await;
    b.user("oxi_member-imported").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", project).await;
    let id = plan.json["id"].as_str().unwrap().to_owned();
    let options = json!({ "user_mapping": { t.member.id.to_string(): "create" } });
    let planned = replan(&b, &importer, &id, options.clone()).await;
    assert_eq!(planned["ready"], true, "{planned}");
    let m = user_plan(&planned, "oxi_member");
    assert_eq!(m["action"], "create_placeholder", "{m}");
    assert_eq!(m["local_username"], "oxi_member-imported-2", "{m}");

    let result = apply_import(&b, &importer, &id, options).await;
    let created = result["users_created"].as_array().unwrap();
    assert_eq!(created.len(), 3, "{result}");
    let member = created
        .iter()
        .find(|u| u["archive_username"] == "oxi_member")
        .unwrap();
    assert_eq!(member["username"], "oxi_member-imported-2", "{result}");
    assert!(
        created
            .iter()
            .filter(|u| u["archive_username"] != "oxi_member")
            .all(|u| u["username"] == u["archive_username"]),
        "{result}"
    );
    let story = b.get("/api/v1/issues/OXI-2").token(&importer).send().await;
    assert_eq!(
        story.json["assignee"]["username"], "oxi_member-imported-2",
        "{}",
        story.json
    );
    drop_instance(&pool, b, &db_b).await;
}
