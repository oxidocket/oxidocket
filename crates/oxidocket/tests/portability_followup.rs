//! Portability follow-ups: text references follow renamed people and
//! projects (code left alone), and plans warn about OQL that names
//! projects outside the archive.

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
use work_support::create_issue;

/// Text that refers to `oxi_member` and to OXI issues, in prose and in code.
const TEXT: &str =
    "Ask @oxi_member about OXI-1.\n\nNot `@oxi_member` or `OXI-1`:\n\n```\n@oxi_member OXI-1\n```";
/// The same after `oxi_member` arrives as `oxi_member-imported` and OXI as NEW.
const MOVED: &str = "Ask @oxi_member-imported about NEW-1.\n\nNot `@oxi_member` or `OXI-1`:\n\n```\n@oxi_member OXI-1\n```";

/// The project and the number of the issue that holds the text.
async fn seed_text(app: &TestApp) -> (work_support::Team, String) {
    let t = seed_project(app, "OXI").await;
    let created = create_issue(
        app,
        &t.member,
        "OXI",
        json!({ "summary": "Follow-up to OXI-1", "description": TEXT }),
    )
    .await;
    let key = created["key"].as_str().unwrap().to_owned();
    app.post(&format!("/api/v1/issues/{key}/comments"))
        .token(&t.member)
        .json(json!({ "body": TEXT }))
        .send()
        .await
        .assert_status(201);
    (t, key.trim_start_matches("OXI-").to_owned())
}

async fn issue_texts(app: &TestApp, user: &TestUser, key: &str) -> (Value, Value) {
    let issue = app
        .get(&format!("/api/v1/issues/{key}"))
        .token(user)
        .send()
        .await
        .json
        .clone();
    let comments = app
        .get(&format!("/api/v1/issues/{key}/comments"))
        .token(user)
        .send()
        .await
        .json
        .clone();
    (issue, comments["items"][0]["body"].clone())
}

/// A second instance where `oxi_member`'s name is taken.
async fn target(pool: &PgPool) -> (TestApp, String, TestUser) {
    let (b, db_b) = fresh_instance(pool).await;
    let root = b.admin("root").await;
    let other = b.user("oxi_member").await;
    sqlx::query("UPDATE users SET email = 'someone.else@b.example' WHERE id = $1")
        .bind(other.id)
        .execute(b.db())
        .await
        .unwrap();
    (b, db_b, root)
}

async fn plan_and_apply(
    b: &TestApp,
    root: &TestUser,
    path: &str,
    archive: Vec<u8>,
    member: &str,
    keys: Value,
) -> Value {
    let plan = upload(b, root, path, archive).await;
    plan.assert_status(201);
    let id = plan.json["id"].as_str().unwrap().to_owned();
    let mut options = keys;
    options["user_mapping"] = json!({ member: "create" });
    let planned = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(root)
        .json(options.clone())
        .send()
        .await
        .json
        .clone();
    assert_eq!(planned["ready"], true, "{planned}");
    apply_import(b, root, &id, options).await;
    planned
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mentions_and_issue_keys_follow_in_project_archives(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let (t, n) = seed_text(&a).await;
    let archive = export(&a, &root, "/api/v1/projects/OXI/export").await;

    let (b, db_b, root_b) = target(&pool).await;
    plan_and_apply(
        &b,
        &root_b,
        "/api/v1/projects/import",
        archive,
        &t.member.id.to_string(),
        json!({ "project_key": "NEW" }),
    )
    .await;
    let (issue, comment) = issue_texts(&b, &root_b, &format!("NEW-{n}")).await;
    assert_eq!(issue["description"], MOVED, "{issue}");
    assert_eq!(issue["summary"], "Follow-up to NEW-1", "{issue}");
    assert_eq!(comment, MOVED);
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mentions_and_issue_keys_follow_in_instance_archives(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let (t, n) = seed_text(&a).await;
    let archive = export(&a, &root, "/api/v1/admin/export").await;

    let (b, db_b, root_b) = target(&pool).await;
    plan_and_apply(
        &b,
        &root_b,
        "/api/v1/admin/import",
        archive,
        &t.member.id.to_string(),
        json!({ "project_keys": { "OXI": "NEW" } }),
    )
    .await;
    let (issue, comment) = issue_texts(&b, &root_b, &format!("NEW-{n}")).await;
    assert_eq!(issue["description"], MOVED, "{issue}");
    assert_eq!(comment, MOVED);
    drop_instance(&pool, b, &db_b).await;
}

/// Unchanged names and keys leave the text byte for byte.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn text_is_untouched_when_nothing_is_renamed(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let (_, n) = seed_text(&a).await;
    let archive = export(&a, &root, "/api/v1/projects/OXI/export").await;
    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let plan = upload(&b, &root_b, "/api/v1/projects/import", archive).await;
    apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;
    let (issue, comment) = issue_texts(&b, &root_b, &format!("OXI-{n}")).await;
    assert_eq!(issue["description"], TEXT);
    assert_eq!(comment, TEXT);
    drop_instance(&pool, b, &db_b).await;
}

/// Renames that chain never hand a mention to someone else: with archive
/// users `ada` and `ada-imported` and a local `ada`, `@ada` names the
/// imported Ada and `@ADA-imported` the other one.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn chained_renames_keep_mentions_on_the_right_person(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let t = seed_project(&a, "TXT").await;
    let ada = a.user("ada").await;
    let other = a.user("ada-imported").await;
    for u in [&ada, &other] {
        work_support::add_member(&a, "TXT", &t.admin, u, "member").await;
    }
    let text = "@ada and @ADA-imported, see [TXT-1](https://x.test/browse/TXT-1)";
    let created = create_issue(
        &a,
        &t.member,
        "TXT",
        json!({ "summary": "Chained", "description": text }),
    )
    .await;
    let archive = export(&a, &root, "/api/v1/projects/TXT/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let local = b.user("ada").await;
    sqlx::query("UPDATE users SET email = 'someone.else@b.example' WHERE id = $1")
        .bind(local.id)
        .execute(b.db())
        .await
        .unwrap();
    let planned = plan_and_apply(
        &b,
        &root_b,
        "/api/v1/projects/import",
        archive,
        &ada.id.to_string(),
        json!({ "project_key": "NEW" }),
    )
    .await;
    let name = |u: &str| {
        planned["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["username"] == u)
            .unwrap()["local_username"]
            .clone()
    };
    assert_eq!(name("ada"), "ada-imported", "{planned}");
    assert_eq!(name("ada-imported"), "ada-imported-imported", "{planned}");
    let key = created["key"].as_str().unwrap().replace("TXT-", "NEW-");
    let (issue, _) = issue_texts(&b, &root_b, &key).await;
    assert_eq!(
        issue["description"],
        "@ada-imported and @ada-imported-imported, see [NEW-1](https://x.test/browse/TXT-1)",
        "{issue}"
    );
    drop_instance(&pool, b, &db_b).await;
}

/// Jobs that need two connections take them from the pool's own budget and
/// never each hold one while waiting for another.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn job_connections_stay_within_the_pool(
    _: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(3)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .connect_with(connect)
        .await
        .unwrap();
    let take = || async {
        let pair = oxidocket::portability::job_connection_pair(&pool).await?;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        oxidocket::portability::close_job_connection(pair.0).await;
        oxidocket::portability::close_job_connection(pair.1).await;
        Ok::<(), sqlx::Error>(())
    };
    let (a, b, c) = tokio::join!(take(), take(), take());
    a.unwrap();
    b.unwrap();
    c.unwrap();
    assert!(pool.size() <= 3, "{}", pool.size());
}

/// A filter naming a project the archive does not carry, which exists here
/// under the same key, is pointed out; names that mean nothing here and the
/// archive's own projects are not.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn plans_point_out_queries_that_name_local_projects(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let t = seed_project(&a, "OXI").await;
    a.post("/api/v1/filters")
        .token(&t.member)
        .json(json!({
            "name": "OXI and ops",
            "oql": "project in (OXI, OPS) OR key = DOC-1",
            "visibility": "project",
            "project": "OXI"
        }))
        .send()
        .await
        .assert_status(201);
    let archive = export(&a, &root, "/api/v1/projects/OXI/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    work_support::team(&b, "OPS").await;
    let plan = upload(&b, &root_b, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    let found: Vec<&Value> = plan.json["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == "oql_names_local_project")
        .collect();
    assert_eq!(found.len(), 1, "{}", plan.json);
    let w = found[0];
    assert_eq!(w["record"], "OXI and ops", "{w}");
    assert_eq!(w["file"], "saved_filters.ndjson", "{w}");
    let message = w["message"].as_str().unwrap();
    assert!(message.contains("OPS (here: OPS"), "{message}");
    assert!(
        !message.contains("DOC") && !message.contains("OXI ("),
        "{message}"
    );
    assert_eq!(plan.json["ready"], true, "a warning, not an error");
    drop_instance(&pool, b, &db_b).await;
}
