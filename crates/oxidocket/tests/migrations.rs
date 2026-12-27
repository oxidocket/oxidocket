// SPDX-License-Identifier: MPL-2.0

//! A database that is in use must start with every later release: no migration is
//! edited after it is merged, and what an earlier release wrote still works.
#![allow(clippy::unwrap_used)]

mod attachment_support;
mod common;
mod portability_support;
mod work_support;

use std::collections::BTreeMap;

use attachment_support::{done, edit, id, link, page, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestUser};
use oxidocket::db;
use portability_support::{apply_import, drop_instance, fresh_instance, run_jobs, upload};
use serde_json::{Value, json};
use sqlx::PgPool;

/// `shasum -a 384` of each file in `migrations`.
const CHECKSUMS: &str = include_str!("../migrations.sha384");

#[test]
fn no_migration_is_edited_after_it_is_merged() {
    let listed: BTreeMap<&str, &str> = (CHECKSUMS.lines())
        .map(|line| line.split_once("  ").unwrap())
        .map(|(sum, file)| (file, sum))
        .collect();
    let now: BTreeMap<String, String> =
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .map(|file| {
                let version: i64 = file.split('_').next().unwrap().parse().unwrap();
                let migration = db::MIGRATOR.iter().find(|m| m.version == version);
                (file, hex::encode(&*migration.unwrap().checksum))
            })
            .collect();
    for (file, sum) in &listed {
        assert_eq!(
            now.get(*file).map(String::as_str),
            Some(*sum),
            "{file} is not as it was. If it is in `main`, databases have it: they would not start \
             any more. Restore it, and put the change into a new migration. Only if it is not in \
             `main` yet, change its line in migrations.sha384 (shasum -a 384 {file})"
        );
    }
    for (file, sum) in &now {
        assert!(
            listed.contains_key(file.as_str()),
            "a new migration needs a line in migrations.sha384:\n{sum}  {file}"
        );
    }
}

/// What the schema consists of, whatever the order in which it was made.
async fn schema(db: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT * FROM (
             SELECT format('%s.%s %s %s %s', table_name, column_name, data_type, is_nullable, column_default)
               FROM information_schema.columns WHERE table_schema = 'public'
             UNION ALL SELECT indexdef FROM pg_indexes WHERE schemaname = 'public'
             UNION ALL SELECT format('%s %s %s', conrelid::regclass, conname, pg_get_constraintdef(oid))
               FROM pg_constraint WHERE connamespace = 'public'::regnamespace
             UNION ALL SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE NOT tgisinternal
             UNION ALL SELECT pg_get_functiondef(p.oid) FROM pg_proc p
                WHERE pronamespace = 'public'::regnamespace AND prokind = 'f'
                  AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e')
         ) s (part) ORDER BY part",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

/// Someone whom the earlier release knew, signed on now.
async fn person(app: &TestApp, username: &str) -> TestUser {
    let known = TestUser {
        id: app.id_of(username).await,
        username: username.to_owned(),
        token: String::new(),
    };
    app.key_with(&known, &[], &["spaces.include"]).await
}

async fn get(app: &TestApp, by: &TestUser, path: &str) -> Value {
    done(app, by, Method::GET, path, Value::Null).await.json
}

#[sqlx::test(migrations = false)]
async fn a_database_of_an_earlier_release_can_go_on(pool: PgPool) {
    sqlx::raw_sql(include_str!("fixtures/database_0902.sql"))
        .execute(&pool)
        .await
        .unwrap();
    // Its export would have run out since.
    sqlx::raw_sql("UPDATE portability_archives SET expires_at = now() + interval '1 day'")
        .execute(&pool)
        .await
        .unwrap();
    // As a server does when it starts.
    let app = TestApp::new(pool.clone());
    db::prepare(&pool, &app.state.config.secret_key)
        .await
        .unwrap();
    let (new, db_new) = fresh_instance(&pool).await;
    let (ours, theirs) = (schema(&pool).await, schema(new.db()).await);
    drop_instance(&pool, new, &db_new).await;
    for part in &ours {
        assert!(theirs.contains(part), "only after the update: {part}");
    }
    for part in &theirs {
        assert!(ours.contains(part), "missing after the update: {part}");
    }

    // What is there is still there.
    let root = person(&app, "root").await;
    let admin = person(&app, "oxi_admin").await;
    let member = person(&app, "oxi_member").await;
    let viewer = person(&app, "oxi_viewer").await;
    let ticket = get(&app, &member, "/issues/OXI-1").await;
    assert_eq!(ticket["summary"], "Checkout revamp");
    let comments = get(&app, &member, "/issues/OXI-1/comments").await;
    assert!(
        comments.to_string().contains("ada@example.com"),
        "{comments}"
    );
    let inbox = get(&app, &viewer, "/notifications").await;
    let told: Vec<&Value> = (inbox["items"].as_array().unwrap().iter())
        .map(|n| &n["reasons"][0])
        .collect();
    assert!(told.contains(&&json!("mentioned")), "{inbox}");
    let job: uuid::Uuid = sqlx::query_scalar("SELECT id FROM portability_archives")
        .fetch_one(&pool)
        .await
        .unwrap();
    let path = format!("/exports/{job}/download");
    let archive = done(&app, &root, Method::GET, &path, Value::Null)
        .await
        .bytes;

    // People go on with it, also with what is new.
    let file = upload_bytes(&app, &member, "OXI", b"a file".to_vec()).await;
    let text = format!("bob@example.com {}", link(file));
    let first = page(&app, &member, "OXI", &Value::Null, &text).await;
    edit(&app, &admin, &first, &format!("OXI-1 {}", link(file))).await;
    let path = format!("/pages/{}", id(&first));
    assert_eq!(get(&app, &viewer, &path).await["project"]["key"], "OXI");
    let said = json!({ "body": "@oxi_admin see carol@example.com" });
    done(&app, &member, Method::POST, "/issues/OXI-3/comments", said).await;
    run_jobs(&app).await;
    let inbox = get(&app, &admin, "/notifications").await;
    assert_eq!(inbox["items"][0]["issue"]["key"], "OXI-3", "{inbox}");
    let space = json!({ "name": "mine" });
    done(&app, &member, Method::POST, "/me/space", space).await;
    let plan = upload(&app, &root, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    let import = plan.json["id"].as_str().unwrap();
    apply_import(&app, &root, import, json!({ "project_key": "COPY" })).await;
    assert_eq!(
        get(&app, &root, "/issues/COPY-1").await["summary"],
        ticket["summary"]
    );

    // The address of an old comment goes with its ticket.
    let old = "SELECT count(*) FROM pi_values v JOIN comments c ON c.id::text = v.owner_id
                 JOIN issues i ON i.id = c.issue_id JOIN projects p ON p.id = i.project_id
                WHERE v.owner_table = 'comments' AND p.key = 'OXI' AND i.number = 1";
    let addresses = "SELECT count(*) FROM pi_values WHERE owner_table = 'comments'";
    let count = async |sql: &'static str| -> i64 {
        sqlx::query_scalar(sql).fetch_one(&pool).await.unwrap()
    };
    assert_eq!(count(old).await, 1);
    let before = count(addresses).await;
    done(&app, &admin, Method::DELETE, "/issues/OXI-1", Value::Null).await;
    assert_eq!(count(addresses).await, before - 1);
}
