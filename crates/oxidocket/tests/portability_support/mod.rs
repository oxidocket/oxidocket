// SPDX-License-Identifier: MPL-2.0

//! Shared helpers for the portability tests: run jobs, export and download,
//! upload and apply, pack and unpack archives, a second instance, and a
//! realistic seeded project.
#![allow(dead_code, clippy::unwrap_used, clippy::too_many_lines)]

use std::collections::BTreeMap;

use oxidocket::{coord::jobs, portability::codec::sha256_hex};
use serde_json::{Value, json};
use sqlx::{
    Executor, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::io::Read;
use uuid::Uuid;

use crate::{
    common::{self, TestApp, TestUser},
    work_support::{self, create_issue, status_id, team, type_id},
};

/// Run queued jobs until none is left.
pub async fn run_jobs(app: &TestApp) {
    while jobs::run_once(&app.state, "test").await.expect("run job") {}
}

/// Start an export at `path`, run it, and download the archive.
pub async fn export(app: &TestApp, user: &TestUser, path: &str) -> Vec<u8> {
    let res = app.post(path).token(user).send().await;
    res.assert_status(202);
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    assert_eq!(
        res.json["download_url"],
        format!("/api/v1/exports/{job}/download")
    );
    run_jobs(app).await;
    let status = app
        .get(&format!("/api/v1/jobs/{job}"))
        .token(user)
        .send()
        .await;
    assert_eq!(status.json["status"], "succeeded", "{}", status.json);
    let dl = app
        .get(&format!("/api/v1/exports/{job}/download"))
        .token(user)
        .send()
        .await;
    dl.assert_status(200);
    assert_eq!(dl.header("content-type"), Some("application/zstd"));
    assert!(
        dl.header("content-disposition")
            .unwrap()
            .contains(".tar.zst")
    );
    assert_eq!(
        dl.header("x-content-sha256").unwrap(),
        sha256_hex(&dl.bytes)
    );
    dl.bytes.clone()
}

/// Upload an archive (raw body) and return the plan.
pub async fn upload(
    app: &TestApp,
    user: &TestUser,
    path: &str,
    bytes: Vec<u8>,
) -> common::TestResponse {
    app.post(path)
        .token(user)
        .body("application/zstd", bytes)
        .send()
        .await
}

/// Apply an import through the API and its job; returns the job result.
pub async fn apply_import(app: &TestApp, user: &TestUser, id: &str, options: Value) -> Value {
    let res = app
        .post(&format!("/api/v1/imports/{id}/apply"))
        .token(user)
        .json(options)
        .send()
        .await;
    res.assert_status(202);
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    run_jobs(app).await;
    let status = app
        .get(&format!("/api/v1/jobs/{job}"))
        .token(user)
        .send()
        .await;
    assert_eq!(status.json["status"], "succeeded", "{}", status.json);
    status.json["result"].clone()
}

/// The members of a `.tar.zst`, by name, in archive order.
pub fn unpack(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let tar = zstd::stream::decode_all(bytes).unwrap();
    let mut archive = tar::Archive::new(tar.as_slice());
    archive
        .entries()
        .unwrap()
        .map(|e| {
            let mut e = e.unwrap();
            let name = e.path().unwrap().to_string_lossy().into_owned();
            let mut data = Vec::new();
            e.read_to_end(&mut data).unwrap();
            (name, data)
        })
        .collect()
}

/// Re-pack members (raw names, any entry type) into a `.tar.zst`.
pub fn pack(members: &[(&[u8], tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, kind, data) in members {
        let mut h = tar::Header::new_ustar();
        h.as_old_mut().name[..name.len()].copy_from_slice(name);
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(*kind);
        h.set_cksum();
        tar.append(&h, *data).unwrap();
    }
    zstd::stream::encode_all(tar.into_inner().unwrap().as_slice(), 3).unwrap()
}

pub fn repack(members: &[(String, Vec<u8>)]) -> Vec<u8> {
    let owned: Vec<(&[u8], tar::EntryType, &[u8])> = members
        .iter()
        .map(|(n, d)| (n.as_bytes(), tar::EntryType::Regular, d.as_slice()))
        .collect();
    pack(&owned)
}

/// Rewrite the manifest so its hashes match `members` again (a consistent
/// but hand-modified archive).
pub fn rehash(members: &mut [(String, Vec<u8>)]) {
    let mut manifest: Value = serde_json::from_slice(&members[0].1).unwrap();
    for (name, data) in members.iter().skip(1) {
        manifest["files"][name] = json!({
            "bytes": data.len(), "records": String::from_utf8_lossy(data).lines().count(), "sha256": sha256_hex(data)
        });
    }
    members[0].1 = serde_json::to_vec_pretty(&manifest).unwrap();
}

/// A second, empty, migrated database on the same server: "instance B".
pub async fn fresh_instance(pool: &PgPool) -> (TestApp, String) {
    let name = format!("portability_b_{}", Uuid::now_v7().simple());
    pool.execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .await
        .unwrap();
    let opts: PgConnectOptions = pool.connect_options().as_ref().clone().database(&name);
    let pool_b = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(opts)
        .await
        .unwrap();
    oxidocket::db::MIGRATOR.run(&pool_b).await.unwrap();
    (TestApp::new(pool_b), name)
}

pub async fn drop_instance(pool: &PgPool, b: TestApp, name: &str) {
    b.db().close().await;
    pool.execute(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
    )))
    .await
    .unwrap();
}

/// A project with a realistic spread of data, built through the API.
pub async fn seed_project(app: &TestApp, key: &str) -> work_support::Team {
    let t = team(app, key).await;
    let (admin, member) = (&t.admin, &t.member);
    let epic = create_issue(
        app,
        member,
        key,
        json!({
            "summary": "Checkout revamp", "type_id": type_id(app, admin, key, "Epic").await,
            "description": "## Why\n\nBecause *speed*.", "labels": ["q3", "payments"]
        }),
    )
    .await;
    let story = create_issue(app, member, key, json!({
        "summary": "Card form", "type_id": type_id(app, admin, key, "Story").await,
        "parent": epic["key"], "assignee_id": member.id, "estimate": 3.5, "due_date": "2027-01-15",
        "priority": "high"
    }))
    .await;
    let sub = create_issue(app, member, key, json!({
        "summary": "Validate CVC", "type_id": type_id(app, admin, key, "Sub-task").await, "parent": story["key"]
    }))
    .await;
    let bug = create_issue(
        app,
        admin,
        key,
        json!({ "summary": "Totals off by one cent", "priority": "highest" }),
    )
    .await;
    let gone = create_issue(app, admin, key, json!({ "summary": "Deleted later" })).await;
    // History: status changes and edits.
    let done = status_id(app, admin, key, "Done").await;
    let doing = status_id(app, admin, key, "In Progress").await;
    for (issue, status) in [(&sub, &doing), (&sub, &done), (&bug, &doing)] {
        app.patch(&format!(
            "/api/v1/issues/{}",
            issue["key"].as_str().unwrap()
        ))
        .token(member)
        .json(json!({ "status_id": status }))
        .send()
        .await
        .assert_status(200);
    }
    app.patch(&format!("/api/v1/issues/{}", bug["key"].as_str().unwrap()))
        .token(admin)
        .json(json!({ "summary": "Totals off by one cent (EUR)", "labels": ["money"] }))
        .send()
        .await
        .assert_status(200);
    for (issue, body) in [
        (&story, "Looks **good**"),
        (&story, "Second thought"),
        (&bug, "Repro attached"),
    ] {
        app.post(&format!(
            "/api/v1/issues/{}/comments",
            issue["key"].as_str().unwrap()
        ))
        .token(member)
        .json(json!({ "body": body }))
        .send()
        .await
        .assert_status(201);
    }
    for (from, kind, to) in [(&bug, "blocks", &story), (&story, "relates_to", &epic)] {
        app.post(&format!(
            "/api/v1/issues/{}/links",
            from["key"].as_str().unwrap()
        ))
        .token(member)
        .json(json!({ "kind": kind, "issue": to["key"] }))
        .send()
        .await
        .assert_status(201);
    }
    app.post(&format!(
        "/api/v1/issues/{}/watchers",
        bug["key"].as_str().unwrap()
    ))
    .token(&t.viewer)
    .json(json!({}))
    .send()
    .await
    .assert_status(200);
    app.delete(&format!("/api/v1/issues/{}", gone["key"].as_str().unwrap()))
        .token(admin)
        .send()
        .await
        .assert_status(204);
    let todo = status_id(app, admin, key, "To Do").await;
    app.put(&format!("/api/v1/projects/{key}/workflow/transitions"))
        .token(admin)
        .json(json!({ "restricted": true, "transitions": [
            { "from_status_id": todo, "to_status_id": doing },
            { "from_status_id": doing, "to_status_id": done }
        ]}))
        .send()
        .await
        .assert_status(200);
    seed_agile_and_filters(app, &t, key).await;
    t
}

/// A scrum board with a started sprint, a filter shared with the project
/// (starred by a member) and a private filter (instance archives only).
async fn seed_agile_and_filters(app: &TestApp, t: &work_support::Team, key: &str) {
    let board = app
        .post(&format!("/api/v1/projects/{key}/boards"))
        .token(&t.admin)
        .json(json!({ "name": "Team board", "kind": "scrum" }))
        .send()
        .await;
    board.assert_status(201);
    let board = board.json["id"].as_str().unwrap().to_owned();
    let sprint = app
        .post(&format!("/api/v1/boards/{board}/sprints"))
        .token(&t.admin)
        .json(json!({ "goal": "Ship the card form" }))
        .send()
        .await;
    sprint.assert_status(201);
    let sprint = sprint.json["id"].as_str().unwrap().to_owned();
    app.post(&format!("/api/v1/sprints/{sprint}/issues"))
        .token(&t.admin)
        .json(json!({ "issues": [format!("{key}-2"), format!("{key}-4")] }))
        .send()
        .await
        .assert_status(200);
    app.post(&format!("/api/v1/sprints/{sprint}/start"))
        .token(&t.admin)
        .json(json!({ "end_date": "2027-03-01" }))
        .send()
        .await
        .assert_status(200);
    let shared = app
        .post("/api/v1/filters")
        .token(&t.admin)
        .json(json!({ "name": format!("{key} hot"), "oql": format!("project = {key} AND priority = highest"), "visibility": "project", "project": key }))
        .send()
        .await;
    shared.assert_status(201);
    app.put(&format!(
        "/api/v1/filters/{}/star",
        shared.json["id"].as_str().unwrap()
    ))
    .token(&t.member)
    .send()
    .await;
    app.post("/api/v1/filters")
        .token(&t.member)
        .json(json!({ "name": format!("{key} mine"), "oql": "priority = high" }))
        .send()
        .await
        .assert_status(201);
}

/// Archive members as a map, with the manifest's volatile fields removed.
pub fn comparable(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    unpack(bytes)
        .into_iter()
        .map(|(name, data)| {
            if name == "manifest.json" {
                let mut m: Value = serde_json::from_slice(&data).unwrap();
                m.as_object_mut().unwrap().remove("created_at");
                (name, serde_json::to_vec_pretty(&m).unwrap())
            } else {
                (name, data)
            }
        })
        .collect()
}

pub fn assert_same(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) {
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    for (name, data) in a {
        assert!(
            data == &b[name],
            "{name} differs:\n--- A\n{}\n--- B\n{}",
            String::from_utf8_lossy(data),
            String::from_utf8_lossy(&b[name])
        );
    }
}

/// Which text uses which file, and which only names one of another project, row
/// by row. An archive has neither: an import finds them in the texts.
pub async fn files_of_texts(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT t.kind || ' ' || t.owner_table || ' ' || t.owner_id || ' ' || t.attachment_id
           FROM (SELECT 'uses' AS kind, owner_table, owner_id, attachment_id FROM attachment_refs
                 UNION ALL
                 SELECT 'names', owner_table, owner_id, attachment_id FROM attachment_mentions) t
           JOIN attachments a ON a.id = t.attachment_id ORDER BY 1",
    )
    .fetch_all(app.db())
    .await
    .unwrap()
}

/// An archive that an earlier build wrote.
pub fn archive_fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/archives/{name}.tar.zst",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

pub fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/jira/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}
