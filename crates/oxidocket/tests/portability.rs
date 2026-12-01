//! Data portability: export, import (dry run and apply), Jira import, and the
//! acceptance test that matters: export -> import into a fresh database ->
//! export again gives identical archives.

// Test helpers panic on malformed responses by design.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
mod work_support;

use std::{
    collections::BTreeMap,
    io::{Read, Write},
    time::Duration,
};

use common::{TestApp, TestUser};
use oxidocket::{
    coord::jobs,
    portability::{
        Limits, apply,
        archive::{self, sha256_hex},
        format::{Dataset, FORMAT_VERSION},
        plan::ImportOptions,
        store,
    },
};
use serde_json::{Value, json};
use sqlx::{
    Connection, Executor, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;
use work_support::{add_member, create_issue, status_id, team, type_id};

// ------------------------------------------------------------------ helpers

/// Run queued jobs until none is left.
async fn run_jobs(app: &TestApp) {
    while jobs::run_once(&app.state, "test").await.expect("run job") {}
}

/// Start an export at `path`, run it, and download the archive.
async fn export(app: &TestApp, user: &TestUser, path: &str) -> Vec<u8> {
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
async fn upload(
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
async fn apply_import(app: &TestApp, user: &TestUser, id: &str, options: Value) -> Value {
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
fn unpack(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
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
fn pack(members: &[(&[u8], tar::EntryType, &[u8])]) -> Vec<u8> {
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

fn repack(members: &[(String, Vec<u8>)]) -> Vec<u8> {
    let owned: Vec<(&[u8], tar::EntryType, &[u8])> = members
        .iter()
        .map(|(n, d)| (n.as_bytes(), tar::EntryType::Regular, d.as_slice()))
        .collect();
    pack(&owned)
}

/// Rewrite the manifest so its hashes match `members` again (a consistent
/// but hand-modified archive).
fn rehash(members: &mut [(String, Vec<u8>)]) {
    let mut manifest: Value = serde_json::from_slice(&members[0].1).unwrap();
    for (name, data) in members.iter().skip(1) {
        manifest["files"][name] = json!({
            "bytes": data.len(), "records": String::from_utf8_lossy(data).lines().count(), "sha256": sha256_hex(data)
        });
    }
    members[0].1 = serde_json::to_vec_pretty(&manifest).unwrap();
}

/// A second, empty, migrated database on the same server: "instance B".
async fn fresh_instance(pool: &PgPool) -> (TestApp, String) {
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

async fn drop_instance(pool: &PgPool, b: TestApp, name: &str) {
    b.db().close().await;
    pool.execute(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
    )))
    .await
    .unwrap();
}

/// A project with a realistic spread of data, built through the API.
async fn seed_project(app: &TestApp, key: &str) -> work_support::Team {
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
    t
}

/// Archive members as a map, with the manifest's volatile fields removed.
fn comparable(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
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

fn assert_same(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) {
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

// -------------------------------------------------------- round trips (5)

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn project_round_trip_into_a_fresh_instance_is_identical(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root_a = a.admin("root").await;
    seed_project(&a, "OXI").await;
    let first = export(&a, &root_a, "/api/v1/projects/OXI/export").await;
    // The archive is deterministic: exporting again gives the same members.
    let again = export(&a, &root_a, "/api/v1/projects/OXI/export").await;
    assert_same(&comparable(&first), &comparable(&again));
    let names: Vec<String> = unpack(&first).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names[0], "manifest.json", "the manifest comes first");

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", first.clone()).await;
    plan.assert_status(201);
    let plan = plan.json;
    assert_eq!(plan["ready"], true, "{plan}");
    assert_eq!(plan["scope"], "project");
    assert_eq!(plan["projects"][0]["key"], "OXI");
    assert_eq!(plan["projects"][0]["ids_preserved"], true);
    assert_eq!(plan["counts"]["issues"], 4);
    assert!(
        plan["users"]
            .as_array()
            .unwrap()
            .iter()
            .all(|u| u["action"] == "create_placeholder")
    );
    let id = plan["id"].as_str().unwrap();
    let result = apply_import(&b, &importer, id, json!({})).await;
    assert_eq!(result["projects"][0]["key"], "OXI");

    let second = export(&b, &importer, "/api/v1/projects/OXI/export").await;
    assert_same(&comparable(&first), &comparable(&second));

    // The data is really there, with authors, history and the hierarchy.
    let sub = b.get("/api/v1/issues/OXI-3").token(&importer).send().await;
    sub.assert_status(200);
    assert_eq!(sub.json["parent"]["key"], "OXI-2");
    assert_eq!(sub.json["status"]["name"], "Done");
    let activity = b
        .get("/api/v1/issues/OXI-3/activity")
        .token(&importer)
        .send()
        .await;
    assert!(
        activity.json["items"].as_array().unwrap().len() >= 3,
        "{}",
        activity.json
    );
    // Placeholders cannot sign in until an admin activates them.
    let member = b
        .get("/api/v1/users?q=oxi_member")
        .token(&importer)
        .send()
        .await;
    assert_eq!(member.json["items"][0]["is_active"], false);
    // New issues continue after the highest number ever used (OXI-5 was deleted).
    let next = create_issue(&b, &importer, "OXI", json!({ "summary": "after import" })).await;
    assert_eq!(next["key"], "OXI-6");
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn instance_round_trip_into_a_fresh_instance_is_identical(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root_a = a.admin("root").await;
    seed_project(&a, "OXI").await;
    seed_project(&a, "OPS").await;
    let first = export(
        &a,
        &root_a,
        "/api/v1/admin/export?include_password_hashes=true",
    )
    .await;
    let manifest: Value = serde_json::from_slice(&unpack(&first)[0].1).unwrap();
    assert_eq!(manifest["scope"]["kind"], "instance");
    assert_eq!(manifest["includes"]["password_hashes"], true);
    assert_eq!(manifest["format_version"], FORMAT_VERSION);

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await; // B's own admin: matched by username
    let plan = upload(&b, &root_b, "/api/v1/admin/import", first.clone()).await;
    plan.assert_status(201);
    assert_eq!(plan.json["ready"], true, "{}", plan.json);
    let root_plan = plan.json["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "root")
        .unwrap()
        .clone();
    assert_eq!(root_plan["action"], "match");
    assert_eq!(root_plan["matched_by"], "username");
    let result = apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;

    let second = export(
        &b,
        &root_b,
        "/api/v1/admin/export?include_password_hashes=true",
    )
    .await;
    // The only ids that change are those of accounts matched to existing
    // ones (root): substitute the import's user map, keep A's profile for
    // them, and the archives are identical.
    let map: BTreeMap<String, String> = result["user_map"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, v)| v.as_str() != Some(k.as_str()))
        .map(|(k, v)| (v.as_str().unwrap().to_owned(), k.clone()))
        .collect();
    assert_eq!(map.len(), 1, "only root is remapped: {map:?}");
    let a_files = comparable(&first);
    let mut b_files = comparable(&second);
    for (name, data) in &mut b_files {
        let mut text = String::from_utf8(data.clone()).unwrap();
        for (b_id, a_id) in &map {
            text = text.replace(b_id.as_str(), a_id);
        }
        *data = text.into_bytes();
        if name == "users.ndjson" {
            // Mapped accounts keep B's profile (password, timestamps).
            let a_users = String::from_utf8(a_files[name].clone()).unwrap();
            let lines: Vec<&str> = std::str::from_utf8(data)
                .unwrap()
                .lines()
                .map(|l| {
                    map.values()
                        .find(|id| l.contains(id.as_str()))
                        .and_then(|id| a_users.lines().find(|al| al.contains(id.as_str())))
                        .unwrap_or(l)
                })
                .collect();
            *data = format!("{}\n", lines.join("\n")).into_bytes();
        }
    }
    // Re-canonicalise (users are sorted by id, which changed for root).
    let canon = |files: &BTreeMap<String, Vec<u8>>| -> BTreeMap<String, Vec<u8>> {
        let (mut ds, _) = Dataset::from_files(files).unwrap();
        ds.sort();
        let mut out: BTreeMap<String, Vec<u8>> = ds
            .to_files()
            .into_iter()
            .map(|(n, d)| (n.to_owned(), d))
            .collect();
        out.insert("manifest.json".into(), Vec::new());
        out
    };
    assert_same(&canon(&a_files), &canon(&b_files));
    // Apart from users.ndjson (re-sorted) the files are byte-identical as is.
    for name in a_files
        .keys()
        .filter(|n| *n != "users.ndjson" && *n != "manifest.json")
    {
        assert_eq!(a_files[name], b_files[name], "{name}");
    }

    // Restored accounts keep their passwords (hashes were opted in).
    let login = b
        .post("/api/v1/auth/login")
        .header("x-requested-with", "oxidocket")
        .json(json!({ "username": "oxi_member", "password": "password123!" }))
        .send()
        .await;
    login.assert_status(200);
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn reimporting_into_the_source_instance_needs_a_new_key_and_new_ids(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let bytes = export(&app, &root, "/api/v1/projects/OXI/export").await;
    let plan = upload(&app, &root, "/api/v1/projects/import", bytes).await;
    plan.assert_status(201);
    assert_eq!(plan.json["ready"], false);
    assert!(
        plan.json["errors"][0]
            .as_str()
            .unwrap()
            .contains("already in use"),
        "{}",
        plan.json
    );
    assert!(
        plan.json["users"]
            .as_array()
            .unwrap()
            .iter()
            .all(|u| u["matched_by"] == "id")
    );
    let id = plan.json["id"].as_str().unwrap().to_owned();

    // Applying with conflicts is refused up front.
    let refused = app
        .post(&format!("/api/v1/imports/{id}/apply"))
        .token(&root)
        .json(json!({}))
        .send()
        .await;
    refused.assert_status(422);
    // Invalid options are rejected by the dry run.
    let bad = app
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&root)
        .json(json!({ "project_key": "bad key" }))
        .send()
        .await;
    bad.assert_status(200);
    assert_eq!(bad.json["ready"], false);

    let planned = app
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&root)
        .json(json!({ "project_key": "OXI2" }))
        .send()
        .await;
    planned.assert_status(200);
    assert_eq!(planned.json["ready"], true, "{}", planned.json);
    assert_eq!(planned.json["projects"][0]["ids_preserved"], false);
    apply_import(&app, &root, &id, json!({ "project_key": "OXI2" })).await;

    let copy = app.get("/api/v1/issues/OXI2-3").token(&root).send().await;
    copy.assert_status(200);
    assert_eq!(copy.json["parent"]["key"], "OXI2-2");
    let original = app.get("/api/v1/issues/OXI-3").token(&root).send().await;
    assert_ne!(copy.json["id"], original.json["id"]);
    assert_eq!(copy.json["created_at"], original.json["created_at"]);

    // Applying twice is refused.
    let twice = app
        .post(&format!("/api/v1/imports/{id}/apply"))
        .token(&root)
        .json(json!({ "project_key": "OXI3" }))
        .send()
        .await;
    twice.assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn user_mapping_overrides_choose_accounts(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let t = seed_project(&a, "OXI").await;
    let bytes = export(&a, &root, "/api/v1/projects/OXI/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let fox = b.user("fox").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", bytes)
        .await
        .json
        .clone();
    let id = plan["id"].as_str().unwrap();
    let options = json!({ "user_mapping": { t.member.id.to_string(): fox.id } });
    let planned = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(options.clone())
        .send()
        .await;
    let m = planned.json["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "oxi_member")
        .unwrap()
        .clone();
    assert_eq!(m["matched_by"], "override");
    assert_eq!(m["local_username"], "fox");
    let unknown = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(json!({ "user_mapping": { t.member.id.to_string(): Uuid::now_v7() } }))
        .send()
        .await;
    assert_eq!(unknown.json["ready"], false);
    let garbage = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(json!({ "user_mapping": { t.member.id.to_string(): "nobody" } }))
        .send()
        .await;
    garbage.assert_status(422);

    apply_import(&b, &importer, id, options).await;
    let story = b.get("/api/v1/issues/OXI-2").token(&importer).send().await;
    assert_eq!(story.json["assignee"]["username"], "fox");
    drop_instance(&pool, b, &db_b).await;
}

// ------------------------------------------------------- hostile archives

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn corrupted_and_hostile_archives_are_rejected(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let good = unpack(&export(&app, &root, "/api/v1/projects/OXI/export").await);
    let rejected = |res: &common::TestResponse, needle: &str| {
        res.assert_status(422);
        let msg = res.json["errors"]["archive"][0]
            .as_str()
            .unwrap_or_default();
        assert!(
            msg.contains(needle),
            "expected {needle:?} in {:?}",
            res.json
        );
    };

    // Tampered member: hash mismatch.
    let mut tampered = good.clone();
    let issues = tampered
        .iter_mut()
        .find(|(n, _)| n == "issues.ndjson")
        .unwrap();
    issues.1 = String::from_utf8(issues.1.clone())
        .unwrap()
        .replace("Card form", "Card farm")
        .into_bytes();
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", repack(&tampered)).await,
        "SHA-256",
    );

    // A member the manifest does not list.
    let mut extra = good.clone();
    extra.push(("evil.ndjson".into(), b"{}\n".to_vec()));
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", repack(&extra)).await,
        "not listed",
    );

    // A listed member that is missing.
    let missing: Vec<_> = good
        .iter()
        .filter(|(n, _)| n != "links.ndjson")
        .cloned()
        .collect();
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", repack(&missing)).await,
        "missing",
    );

    // Path traversal and absolute names, and links.
    for name in [&b"../users.ndjson"[..], b"/etc/passwd.json", b"a/b.ndjson"] {
        let bomb = pack(&[(name, tar::EntryType::Regular, b"{}\n")]);
        rejected(
            &upload(&app, &root, "/api/v1/projects/import", bomb).await,
            "invalid name",
        );
    }
    let link = pack(&[(b"users.ndjson", tar::EntryType::Symlink, b"")]);
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", link).await,
        "not a regular file",
    );

    // Malformed NDJSON with consistent hashes.
    let mut malformed = good.clone();
    malformed
        .iter_mut()
        .find(|(n, _)| n == "comments.ndjson")
        .unwrap()
        .1
        .extend_from_slice(b"{not json\n");
    rehash(&mut malformed);
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", repack(&malformed)).await,
        "comments.ndjson line 4",
    );

    // A dangling reference with consistent hashes.
    let mut dangling = good.clone();
    let w = dangling
        .iter_mut()
        .find(|(n, _)| n == "watchers.ndjson")
        .unwrap();
    w.1 = String::from_utf8(w.1.clone())
        .unwrap()
        .replacen("\"user_id\":\"", "\"user_id\":\"0", 1)
        .into_bytes();
    // (an invalid UUID now: rejected while parsing)
    rehash(&mut dangling);
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", repack(&dangling)).await,
        "watchers.ndjson line 1",
    );

    // A newer format version.
    let mut newer = good.clone();
    let mut manifest: Value = serde_json::from_slice(&newer[0].1).unwrap();
    manifest["format_version"] = json!(FORMAT_VERSION + 1);
    newer[0].1 = serde_json::to_vec(&manifest).unwrap();
    rejected(
        &upload(&app, &root, "/api/v1/projects/import", repack(&newer)).await,
        "newer",
    );

    // Not an archive at all, and an empty body.
    rejected(
        &upload(
            &app,
            &root,
            "/api/v1/projects/import",
            b"PK\x03\x04 zip?".to_vec(),
        )
        .await,
        "not a valid .tar.zst",
    );
    upload(&app, &root, "/api/v1/projects/import", Vec::new())
        .await
        .assert_status(422);

    // Unknown entity types written by a newer minor version: warned, ignored.
    let mut future = good.clone();
    future.push(("sprints.ndjson".into(), b"{\"id\":1}\n".to_vec()));
    rehash(&mut future);
    let res = upload(&app, &root, "/api/v1/projects/import", repack(&future)).await;
    res.assert_status(201);
    assert!(
        res.json["warnings"][0]
            .as_str()
            .unwrap()
            .contains("sprints.ndjson"),
        "{}",
        res.json
    );

    // Nothing hostile was stored.
    let uploads: i64 =
        sqlx::query_scalar("SELECT count(*) FROM portability_archives WHERE kind = 'upload'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(uploads, 1);
}

#[test]
fn decompression_bombs_stop_at_the_limits() {
    let limits = Limits {
        max_upload_bytes: 1 << 20,
        max_uncompressed_bytes: 8 << 20,
        max_ratio: 50,
        ratio_floor_bytes: 1 << 20,
    };
    // One member declaring 64 MiB of zeros (compresses to a few KiB).
    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    let mut h = tar::Header::new_ustar();
    h.set_path("users.ndjson").unwrap();
    h.set_size(64 << 20);
    h.set_cksum();
    enc.write_all(h.as_bytes()).unwrap();
    let zeros = vec![0u8; 1 << 20];
    for _ in 0..64 {
        enc.write_all(&zeros).unwrap();
    }
    let big = enc.finish().unwrap();
    assert!(big.len() < 64 << 10, "{}", big.len());
    let err = archive::read(&big, &limits).unwrap_err();
    assert!(err.0.contains("decompression bomb"), "{err}");

    // Many small members that together exceed the cap: the streaming counter stops it.
    let chunk = vec![b'x'; 2 << 20];
    let names: Vec<String> = (0..10).map(|i| format!("m{i}.ndjson")).collect();
    let members: Vec<(&[u8], tar::EntryType, &[u8])> = names
        .iter()
        .map(|n| (n.as_bytes(), tar::EntryType::Regular, chunk.as_slice()))
        .collect();
    let err = archive::read(&pack(&members), &limits).unwrap_err();
    assert!(err.0.contains("decompression bomb"), "{err}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn uploads_over_the_limit_are_refused_with_413(pool: PgPool) {
    let app = TestApp::new(pool);
    for multipart in [false, true] {
        let body = vec![7u8; 4096];
        let req = if multipart {
            let mut b = b"--XYZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.tar.zst\"\r\n\r\n".to_vec();
            b.extend_from_slice(&body);
            b.extend_from_slice(b"\r\n--XYZ--\r\n");
            axum::http::Request::builder()
                .header("content-type", "multipart/form-data; boundary=XYZ")
                .body(axum::body::Body::from(b))
                .unwrap()
        } else {
            axum::http::Request::builder()
                .body(axum::body::Body::from(body.clone()))
                .unwrap()
        };
        let res = oxidocket::api::portability::read_upload(&app.state, req, 1000).await;
        assert!(matches!(
            res,
            Err(oxidocket::api::portability::UploadError::TooLarge(1000))
        ));
    }
    // Under the limit, multipart and raw bodies give the same bytes.
    let mut b = b"--XYZ\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhi\r\n--XYZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n\r\nDATA\r\n--XYZ--\r\n".to_vec();
    let req = axum::http::Request::builder()
        .header("content-type", "multipart/form-data; boundary=XYZ")
        .body(axum::body::Body::from(std::mem::take(&mut b)))
        .unwrap();
    assert_eq!(
        oxidocket::api::portability::read_upload(&app.state, req, 1000)
            .await
            .ok(),
        Some(b"DATA".to_vec())
    );
}

// ------------------------------------------------------------- atomicity

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_killed_midway_leaves_nothing_behind(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed_project(&a, "OXI").await;
    let bytes = export(&a, &root, "/api/v1/projects/OXI/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", bytes)
        .await
        .json
        .clone();
    let id = Uuid::parse_str(plan["id"].as_str().unwrap()).unwrap();

    // Block the import late (watchers come after projects, issues and
    // comments), then kill its database session as a crashing pod would.
    let mut blocker = b.db().acquire().await.unwrap().detach();
    blocker
        .execute("BEGIN; LOCK TABLE issue_watchers IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let state = b.state.clone();
    let run =
        tokio::spawn(
            async move { apply::apply(&state, id, &ImportOptions::default(), None).await },
        );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let pid: i32 = loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the import never reached the watchers insert"
        );
        let waiting: Option<i32> = sqlx::query_scalar(
            "SELECT pid FROM pg_stat_activity WHERE datname = current_database()
                AND wait_event_type = 'Lock' AND query LIKE 'INSERT INTO issue_watchers%'",
        )
        .fetch_optional(b.db())
        .await
        .unwrap();
        if let Some(pid) = waiting {
            break pid;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    // Mid-way: earlier inserts happened inside the (uncommitted) transaction.
    let killed: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .fetch_one(b.db())
        .await
        .unwrap();
    assert!(killed);
    assert!(run.await.unwrap().is_err(), "the killed import must fail");
    blocker.execute("ROLLBACK").await.unwrap();
    blocker.close().await.unwrap();

    for table in [
        "projects",
        "issues",
        "comments",
        "issue_history",
        "issue_types",
        "statuses",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(b.db())
                .await
                .unwrap();
        assert_eq!(n, 0, "{table} has partial data");
    }
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(b.db())
        .await
        .unwrap();
    assert_eq!(users, 1, "no placeholder accounts were left behind");

    // The retry (as the job queue would run it) applies everything once.
    let result = apply::apply(&b.state, id, &ImportOptions::default(), None)
        .await
        .unwrap();
    assert_eq!(result["counts"]["issues"], 4);
    let again = apply::apply(&b.state, id, &ImportOptions::default(), None)
        .await
        .unwrap();
    assert_eq!(again, result, "a repeated run returns the stored result");
    b.get("/api/v1/issues/OXI-1")
        .token(&importer)
        .send()
        .await
        .assert_status(200);
    drop_instance(&pool, b, &db_b).await;
}

// ----------------------------------------------------------- authorization

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn exports_are_limited_to_project_admins_and_instance_admins(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let other_admin = app.admin("other_admin").await;
    let t = seed_project(&app, "OXI").await;

    app.post("/api/v1/projects/OXI/export")
        .send()
        .await
        .assert_status(401);
    app.post("/api/v1/projects/OXI/export")
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);
    app.post("/api/v1/projects/OXI/export")
        .token(&t.viewer)
        .send()
        .await
        .assert_status(403);
    app.post("/api/v1/projects/OXI/export")
        .token(&t.member)
        .send()
        .await
        .assert_status(403);
    let read_only = app.user_with_scopes("reader", &["read"]).await;
    add_member(&app, "OXI", &t.admin, &read_only, "admin").await;
    app.post("/api/v1/projects/OXI/export")
        .token(&read_only)
        .send()
        .await
        .assert_status(403);
    for who in [&t.admin, &t.member, &t.outsider] {
        app.post("/api/v1/admin/export")
            .token(who)
            .send()
            .await
            .assert_status(403);
    }

    // A project admin's export leaves out emails (admins-only data).
    let bytes = export(&app, &t.admin, "/api/v1/projects/OXI/export").await;
    let files = unpack(&bytes);
    let manifest: Value = serde_json::from_slice(&files[0].1).unwrap();
    assert_eq!(manifest["includes"]["emails"], false);
    let users = &files.iter().find(|(n, _)| n == "users.ndjson").unwrap().1;
    assert!(!String::from_utf8_lossy(users).contains("@example.com"));
    // ...while an instance admin's export includes them, but no password hashes.
    let full = unpack(&export(&app, &root, "/api/v1/admin/export").await);
    let users = String::from_utf8(
        full.iter()
            .find(|(n, _)| n == "users.ndjson")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(users.contains("oxi_member@example.com"));
    assert!(!users.contains("argon2"));
    // Instance archives need the admin scope to download, like to export.
    let job = app
        .post("/api/v1/admin/export")
        .token(&root)
        .send()
        .await
        .json["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    run_jobs(&app).await;
    let raw = oxidocket::auth::token::generate(oxidocket::auth::token::API_TOKEN_PREFIX);
    sqlx::query(
        "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes)
     VALUES ($1, $2, 'read', $3, $4, '{read}')",
    )
    .bind(Uuid::now_v7())
    .bind(root.id)
    .bind(oxidocket::auth::token::hash(&raw))
    .bind(&raw[..8])
    .execute(app.db())
    .await
    .unwrap();
    let root_read = TestUser {
        token: raw,
        ..root.clone()
    };
    let url = format!("/api/v1/exports/{job}/download");
    app.get(&url)
        .token(&root_read)
        .send()
        .await
        .assert_status(403);
    app.get(&url).token(&root).send().await.assert_status(200);

    // Downloads belong to the requester only.
    let res = app
        .post("/api/v1/projects/OXI/export")
        .token(&t.admin)
        .send()
        .await;
    let job = res.json["job_id"].as_str().unwrap().to_owned();
    let url = format!("/api/v1/exports/{job}/download");
    app.get(&url)
        .token(&t.admin)
        .send()
        .await
        .assert_status(409); // not ready
    run_jobs(&app).await;
    app.get(&url)
        .token(&other_admin)
        .send()
        .await
        .assert_status(404);
    app.get(&url)
        .token(&t.member)
        .send()
        .await
        .assert_status(404);
    app.get(&format!("/api/v1/jobs/{job}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(404);
    app.get(&url)
        .token(&t.admin)
        .send()
        .await
        .assert_status(200);
    // ...while they still administer the project.
    app.patch(&format!("/api/v1/projects/OXI/members/{}", t.admin.id))
        .token(&root)
        .json(json!({ "role": "member" }))
        .send()
        .await
        .assert_status(200);
    app.get(&url)
        .token(&t.admin)
        .send()
        .await
        .assert_status(403);

    // Expired exports are gone, and cleanup deletes them.
    let root_job = app
        .post("/api/v1/projects/OXI/export")
        .token(&root)
        .send()
        .await
        .json["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    run_jobs(&app).await;
    sqlx::query("UPDATE portability_archives SET expires_at = now() - interval '1 second'")
        .execute(app.db())
        .await
        .unwrap();
    app.get(&format!("/api/v1/exports/{root_job}/download"))
        .token(&root)
        .send()
        .await
        .assert_status(404);
    assert!(store::cleanup(app.db()).await.unwrap() >= 2);
    let chunks: i64 = sqlx::query_scalar("SELECT count(*) FROM portability_chunks")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(chunks, 0);
    let scheduled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM jobs WHERE kind = 'portability.cleanup'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert!(scheduled >= 1, "storing an archive schedules its cleanup");

    // Every export is audited.
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action IN ('export.request', 'export.download')",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert!(audited >= 6);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_instance_admins_can_import(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let other_admin = app.admin("other_admin").await;
    let t = seed_project(&app, "OXI").await;
    let project = export(&app, &root, "/api/v1/projects/OXI/export").await;
    let instance = export(&app, &root, "/api/v1/admin/export").await;

    for path in [
        "/api/v1/projects/import",
        "/api/v1/projects/import/jira",
        "/api/v1/admin/import",
    ] {
        upload(&app, &t.admin, path, project.clone())
            .await
            .assert_status(403);
        app.post(path)
            .body("application/zstd", project.clone())
            .send()
            .await
            .assert_status(401);
    }
    // Archives must match the endpoint's scope.
    let wrong = upload(&app, &root, "/api/v1/admin/import", project.clone()).await;
    wrong.assert_status(201);
    assert_eq!(wrong.json["ready"], false);
    assert!(
        wrong.json["errors"][0]
            .as_str()
            .unwrap()
            .contains("POST /projects/import")
    );
    let wrong = upload(&app, &root, "/api/v1/projects/import", instance).await;
    assert!(
        wrong.json["errors"][0]
            .as_str()
            .unwrap()
            .contains("POST /admin/import")
    );

    // Imports are private to the admin who uploaded them.
    let id = wrong.json["id"].as_str().unwrap();
    app.get(&format!("/api/v1/imports/{id}"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    app.get(&format!("/api/v1/imports/{id}"))
        .token(&other_admin)
        .send()
        .await
        .assert_status(404);
    app.post(&format!("/api/v1/imports/{id}/apply"))
        .token(&other_admin)
        .json(json!({}))
        .send()
        .await
        .assert_status(404);
    app.delete(&format!("/api/v1/imports/{id}"))
        .token(&other_admin)
        .send()
        .await
        .assert_status(404);
    app.delete(&format!("/api/v1/imports/{id}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    app.get(&format!("/api/v1/imports/{id}"))
        .token(&root)
        .send()
        .await
        .assert_status(404);
}

// -------------------------------------------------------------------- Jira

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/jira/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn imports_a_jira_project_from_its_json_export(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bobby").await;
    sqlx::query("UPDATE users SET email = 'bob@corp.example' WHERE id = $1")
        .bind(bob.id)
        .execute(app.db())
        .await
        .unwrap();

    // Multipart upload, as a browser form would send it.
    let mut body = b"--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"search.json\"\r\nContent-Type: application/json\r\n\r\n".to_vec();
    body.extend_from_slice(&fixture("search.json"));
    body.extend_from_slice(b"\r\n--B--\r\n");
    let plan = app
        .post("/api/v1/projects/import/jira")
        .token(&root)
        .body("multipart/form-data; boundary=B", body)
        .send()
        .await;
    plan.assert_status(201);
    let plan = plan.json;
    assert_eq!(plan["ready"], true, "{plan}");
    assert_eq!(plan["source"], "jira_json");
    assert_eq!(plan["projects"][0]["key"], "LEG");
    assert_eq!(plan["counts"]["issues"], 6);
    assert!(
        plan["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("OTHER-9")),
        "{plan}"
    );
    let users = plan["users"].as_array().unwrap();
    let bob_plan = users
        .iter()
        .find(|u| u["email"] == "bob@corp.example")
        .unwrap_or_else(|| panic!("{plan}"));
    assert_eq!(bob_plan["matched_by"], "email");
    assert_eq!(bob_plan["local_username"], "bobby");
    assert!(
        users
            .iter()
            .any(|u| u["username"] == "alice" && u["action"] == "create_placeholder")
    );
    assert!(users.iter().any(|u| u["display_name"] == "Carol Danvers"));
    apply_import(&app, &root, plan["id"].as_str().unwrap(), json!({})).await;

    let epic = app
        .get("/api/v1/issues/LEG-1")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(epic["type"]["name"], "Epic");
    assert_eq!(epic["status"]["category"], "in_progress");
    assert_eq!(
        epic["description"],
        "## Goal\nReplace the **old** gateway with the new one.\n- PCI scope review\n- Migrate stored cards\n   - tokenise first\n```sql\nSELECT * FROM cards;\n```"
    );
    let story = app
        .get("/api/v1/issues/LEG-2")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(story["parent"]["key"], "LEG-1", "epic link");
    assert_eq!(story["priority"], "high");
    assert_eq!(story["assignee"]["username"], "bobby");
    assert_eq!(story["reporter"]["username"], "alice");
    assert_eq!(story["labels"], json!(["backend", "q3"]));
    assert_eq!(story["estimate"], 5.0);
    assert_eq!(story["due_date"], "2024-02-28");
    assert_eq!(story["created_at"], "2024-01-11T10:00:00Z");
    assert_eq!(story["resolved_at"], "2024-02-20T16:45:10Z");
    assert!(
        story["description"]
            .as_str()
            .unwrap()
            .contains("[the design doc](https://wiki.example/tokenise)")
    );
    let sub = app
        .get("/api/v1/issues/LEG-5")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(sub["parent"]["key"], "LEG-2");
    assert_eq!(sub["type"]["name"], "Sub-task");
    let bug = app
        .get("/api/v1/issues/LEG-3")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(bug["priority"], "highest");
    assert_eq!(bug["status"]["category"], "todo");
    assert!(
        bug["description"]
            .as_str()
            .unwrap()
            .starts_with("| Env | Rate |\n| --- | --- |\n| prod | 3% |")
    );

    let comments = app
        .get("/api/v1/issues/LEG-2/comments")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    let bodies: Vec<&str> = comments["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["body"].as_str().unwrap())
        .collect();
    assert_eq!(
        bodies,
        [
            "Started on this. *Vault* integration needs `token_ttl` set.",
            "> Ship it\n\nApproved ~~for real~~."
        ]
    );
    let links = app
        .get("/api/v1/issues/LEG-3/links")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    let mut kinds: Vec<String> = links
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            format!(
                "{} {}",
                l["kind"].as_str().unwrap(),
                l["issue"]["key"].as_str().unwrap()
            )
        })
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        ["is_blocked_by LEG-2", "relates_to LEG-4"],
        "{links}"
    );
    let dup = app
        .get("/api/v1/issues/LEG-7/links")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(dup[0]["kind"], "duplicates");
    let activity = app
        .get("/api/v1/issues/LEG-2/activity")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    let changes = activity["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["kind"] == "change")
        .count();
    assert_eq!(changes, 2, "status history from the changelog: {activity}");
    // Board order follows Jira's rank.
    let list = app
        .get("/api/v1/projects/LEG/issues?order=rank")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    let order: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        &order[..5],
        ["LEG-3", "LEG-1", "LEG-4", "LEG-2", "LEG-5"],
        "{list}"
    );
    // New issues continue after Jira's numbers.
    assert_eq!(
        create_issue(&app, &root, "LEG", json!({ "summary": "next" })).await["key"],
        "LEG-8"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn imports_a_jira_project_from_its_csv_export(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let plan = upload(
        &app,
        &root,
        "/api/v1/projects/import/jira",
        fixture("export.csv"),
    )
    .await;
    plan.assert_status(201);
    assert_eq!(plan.json["source"], "jira_csv");
    assert_eq!(plan.json["ready"], true, "{}", plan.json);
    apply_import(&app, &root, plan.json["id"].as_str().unwrap(), json!({})).await;

    let story = app
        .get("/api/v1/issues/MOB-2")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(story["parent"]["key"], "MOB-1");
    assert_eq!(story["labels"], json!(["ui", "auth"]));
    assert_eq!(story["assignee"]["display_name"], "Fox Mulder");
    assert_eq!(story["created_at"], "2024-03-04T10:00:00Z");
    assert_eq!(story["due_date"], "2024-03-15");
    assert_eq!(story["estimate"], 3.0);
    assert_eq!(story["status"]["category"], "done");
    assert_eq!(story["description"], "Use **biometrics** when available.");
    let comments = app
        .get("/api/v1/issues/MOB-2/comments")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(
        comments["items"][0]["body"],
        "Prototype is up: [preview](https://mob.example/p)"
    );
    assert_eq!(
        comments["items"][0]["author"]["display_name"], "Fox Mulder",
        "comment authors match by account id"
    );
    let links = app
        .get("/api/v1/issues/MOB-3/links")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(
        links.as_array().unwrap().len(),
        1,
        "inward and outward columns describe one link"
    );
    let epic = app
        .get("/api/v1/issues/MOB-1")
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert_eq!(epic["description"], "# Launch plan\n- iOS\n- Android");

    // Not a Jira export at all.
    let res = upload(
        &app,
        &root,
        "/api/v1/projects/import/jira",
        b"a,b\n1,2\n".to_vec(),
    )
    .await;
    res.assert_status(422);
}
