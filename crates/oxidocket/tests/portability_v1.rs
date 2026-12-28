// SPDX-License-Identifier: MPL-2.0

//! Archives written in format version 1 still import. The two in
//! `tests/fixtures/archives` were written by the last build of that version
//! (`seed_project` twice, exported alone and with the whole instance).
#![allow(clippy::unwrap_used)]

mod common;
mod portability_support;
mod work_support;

use common::TestApp;
use portability_support::{apply_import, archive_fixture, export, unpack, upload};
use serde_json::{Value, json};
use sqlx::PgPool;

/// `new` has the values of `old`, and maybe more fields, also inside objects.
fn has(new: &Value, old: &Value) -> bool {
    match (new.as_object(), old.as_object()) {
        (Some(new), Some(old)) => old
            .iter()
            .all(|(field, value)| new.get(field).is_some_and(|n| has(n, value))),
        _ => new == old,
    }
}

/// Every record of the first archive is in the second, with the same values;
/// a later format can only have more fields.
fn assert_contains(old: &[u8], new: &[u8]) {
    let lines = |data: &[u8]| -> Vec<Value> {
        String::from_utf8(data.to_vec())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    let new = unpack(new);
    for (name, data) in unpack(old).into_iter().skip(1) {
        let there = lines(&new.iter().find(|(n, _)| *n == name).unwrap().1);
        for record in lines(&data) {
            let kept = there.iter().any(|t| has(t, &record));
            assert!(kept, "{name}: {record}");
        }
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_archive_of_version_1_imports(pool: PgPool) {
    let app = TestApp::new(pool);
    let importer = app.admin("importer").await;
    let old = archive_fixture("project-v1");
    let plan = upload(&app, &importer, "/api/v1/projects/import", old.clone()).await;
    plan.assert_status(201);
    assert_eq!(plan.json["ready"], true, "{}", plan.json);
    assert_eq!(plan.json["warnings"], json!([]));
    let id = plan.json["id"].as_str().unwrap();
    apply_import(&app, &importer, id, json!({})).await;
    let project = app
        .get("/api/v1/projects/OXI")
        .token(&importer)
        .send()
        .await;
    assert_eq!(project.json["tickets_enabled"], true);
    assert_eq!(project.json["pages_enabled"], true);
    let new = export(&app, &importer, "/api/v1/projects/OXI/export").await;
    assert_contains(&old, &new);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_instance_archive_of_version_1_imports(pool: PgPool) {
    let app = TestApp::new(pool);
    let importer = app.admin("importer").await;
    let old = archive_fixture("instance-v1");
    let plan = upload(&app, &importer, "/api/v1/admin/import", old.clone()).await;
    plan.assert_status(201);
    assert_eq!(plan.json["ready"], true, "{}", plan.json);
    let id = plan.json["id"].as_str().unwrap();
    apply_import(&app, &importer, id, json!({})).await;
    let new = export(&app, &importer, "/api/v1/admin/export").await;
    assert_contains(&old, &new);
}
