// SPDX-License-Identifier: MPL-2.0

//! Data portability: export, import (dry run and apply), Jira import, and the
//! acceptance test that matters: export -> import into a fresh database ->
//! export again gives identical archives.

// Test helpers panic on malformed responses by design.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
mod portability_support;
mod work_support;

use std::{collections::BTreeMap, io::Write, time::Duration};

use common::{TestApp, TestUser};
use oxidocket::portability::{
    Limits, apply,
    codec::{self, Collect},
    format::{Dataset, FORMAT_VERSION},
    plan::ImportOptions,
    store,
};
use portability_support::{
    apply_import, assert_same, comparable, drop_instance, export, fixture, fresh_instance, pack,
    rehash, repack, run_jobs, seed_project, unpack, upload,
};
use serde_json::{Value, json};
use sqlx::{Connection, Executor, PgPool};
use uuid::Uuid;
use work_support::{add_member, create_issue};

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

/// An import can take minutes. It holds the settings from its start, before the
/// people it adds: whoever needs them is told soon to try again, and so cannot
/// wait for the import with something that it needs later. A changed setting can
/// take what everyone's notifications need, so it is written after all the rest.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_locks_the_settings_first_and_writes_them_last(pool: PgPool) {
    const SOON: Duration = Duration::from_secs(20);
    let a = TestApp::new(pool.clone());
    let root_a = a.admin("root").await;
    seed_project(&a, "OXI").await;
    sqlx::query(
        r#"UPDATE instance_settings
              SET settings = '{"instance_name": "Acme", "personal_spaces_enabled": false}'"#,
    )
    .execute(a.db())
    .await
    .unwrap();
    let archive = export(&a, &root_a, "/api/v1/admin/export").await;
    let filters: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM saved_filters")
        .fetch_all(a.db())
        .await
        .unwrap();
    assert_ne!(filters, Vec::<Uuid>::new());

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let cookie = b.session(&root_b).await;
    let mia = b.user("mia").await;
    let made = b.post("/api/v1/me/space").token(&mia).json(json!({}));
    made.send().await.assert_status(201);
    // As after a look that found nothing: a change of the settings marks it.
    sqlx::query(
        "INSERT INTO notification_areas (user_id, project_id, area, updated_at, shown, unread)
         SELECT owner_id, id, 'pages', now(), false, false FROM projects",
    )
    .execute(b.db())
    .await
    .unwrap();
    let plan = upload(&b, &root_b, "/api/v1/admin/import", archive).await;
    assert_eq!(plan.json["ready"], true, "{}", plan.json);

    // An administrator gives someone the address of an account that the import
    // is about to add: first one waits for the other, and then that one.
    let key = &b.state.config.secret_key;
    let address = oxidocket::users::email::seal(key, mia.id, "oxi_member@example.com");
    let mut early = b.db().begin().await.unwrap();
    sqlx::query("UPDATE users SET email_ct = $2, email_bidx = $3 WHERE id = $1")
        .bind(mia.id)
        .bind(&address.ct)
        .bind(&address.bidx)
        .execute(&mut *early)
        .await
        .unwrap();
    // Saved filters are the last records before the settings.
    let mut taken = b.db().begin().await.unwrap();
    for id in filters {
        sqlx::query(
            "INSERT INTO saved_filters (id, owner_id, name, oql, name_bidx, name_sort)
             VALUES ($1, $2, 'x', '', $3, 'x')",
        )
        .bind(id)
        .bind(root_b.id)
        .bind(id.as_bytes().as_slice())
        .execute(&mut *taken)
        .await
        .unwrap();
    }
    let id = plan.json["id"].as_str().unwrap();
    let waits_in = async |table: &str| {
        let sql = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database()
                      AND wait_event_type = 'Lock' AND query LIKE 'INSERT INTO ' || $1 || ' %'";
        let waiting = async {
            while sqlx::query_scalar::<_, i64>(sql)
                .bind(table)
                .fetch_one(b.db())
                .await
                .unwrap()
                == 0
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_secs(20), waiting).await;
        waited.unwrap_or_else(|_| panic!("the import did not wait in {table}"));
    };
    tokio::join!(apply_import(&b, &root_b, id, json!({})), async {
        waits_in("users").await;
        let token = b.post("/api/v1/me/tokens").session(&cookie);
        let token = token.json(json!({ "name": "ci", "scopes": ["read"] }));
        let change = b.patch("/api/v1/admin/settings").token(&root_b);
        let change = change.json(json!({ "instance_name": "Other" }));
        for (what, request) in [("a token", token), ("a change", change)] {
            let res = tokio::time::timeout(SOON, request.send()).await;
            let res = res.unwrap_or_else(|_| panic!("{what} waited for the import"));
            res.assert_status(503);
            assert_eq!(res.json["type"], "overloaded", "{what}");
        }
        early.rollback().await.unwrap();

        waits_in("saved_filters").await;
        let free = sqlx::query("SELECT 1 FROM notification_areas FOR UPDATE SKIP LOCKED")
            .fetch_optional(&mut *taken)
            .await
            .unwrap()
            .is_some();
        assert!(free, "the import wrote the settings before the rest");
        taken.rollback().await.unwrap();
    });
    let restored: Value = sqlx::query_scalar("SELECT settings FROM instance_settings")
        .fetch_one(b.db())
        .await
        .unwrap();
    assert_eq!(restored["instance_name"], "Acme");
    assert_eq!(restored["personal_spaces_enabled"], false);
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn instance_round_trip_into_a_fresh_instance_is_identical(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root_a = a.admin("root").await;
    seed_project(&a, "OXI").await;
    seed_project(&a, "OPS").await;
    // Instance-wide data: an SSO user, a provider (with a secret that must not
    // travel) and customised settings.
    let ops_member: uuid::Uuid = a.id_of("ops_member").await;
    a.set_external_id(ops_member, "ldap", "cn=ops_member,dc=example")
        .await;
    sqlx::query(
        r#"INSERT INTO auth_providers (id, kind, name, enabled, position, config, secrets, secret_names)
         VALUES ($1, 'oidc', 'Corp SSO', true, 1, '{"issuer_url": "https://id.example", "client_id": "oxi"}', '\x00', '{client_secret}')"#,
    )
    .bind(Uuid::now_v7())
    .execute(a.db())
    .await
    .unwrap();
    sqlx::query("UPDATE auth_settings SET local_login_enabled = false")
        .execute(a.db())
        .await
        .unwrap();
    sqlx::query(r#"UPDATE instance_settings SET settings = '{"instance_name": "Acme Docket"}'"#)
        .execute(a.db())
        .await
        .unwrap();
    // Notification settings travel in instance archives (notifications do not).
    sqlx::query(
        "INSERT INTO notification_settings (user_id, mentioned, assigned, commented, updated, resolved, updated_at)
         SELECT id, false, true, true, false, true, '2026-01-02T03:04:05.123456Z' FROM users
          WHERE id = ANY($1)",
    )
    .bind(vec![ops_member, root_a.id])
    .execute(a.db())
    .await
    .unwrap();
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
    assert_eq!(root_plan["matched_by"], "email");
    // What the import grants is spelled out before anything happens.
    let privileges = &plan.json["privileges"];
    assert_eq!(privileges["administrators_created"], 0, "{privileges}");
    assert!(
        privileges["password_logins_created"].as_u64().unwrap() >= 6,
        "{privileges}"
    );
    assert_eq!(privileges["sso_logins_created"], 1, "{privileges}");
    assert_eq!(privileges["replaces_settings"], true);
    assert_eq!(privileges["providers_added"], 1);
    let codes: Vec<&str> = plan.json["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap())
        .collect();
    for code in [
        "local_login_kept",
        "creates_password_logins",
        "creates_sso_logins",
        "replaces_settings",
        "provider_review",
    ] {
        assert!(codes.contains(&code), "{code} in {codes:?}");
    }
    let ldap = plan.json["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "ops_member")
        .unwrap()
        .clone();
    assert_eq!(ldap["auth_source"], "ldap");
    assert_eq!(ldap["is_active"], true);
    assert_eq!(ldap["has_password"], true);
    let result = apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;
    // Providers come back without secrets; settings are replaced.
    let (name, secrets): (String, Option<Vec<u8>>) =
        sqlx::query_as("SELECT name, secrets FROM auth_providers")
            .fetch_one(b.db())
            .await
            .unwrap();
    assert_eq!((name.as_str(), secrets), ("Corp SSO", None));
    let instance_name: Option<String> =
        sqlx::query_scalar("SELECT settings->>'instance_name' FROM instance_settings")
            .fetch_one(b.db())
            .await
            .unwrap();
    assert_eq!(instance_name.as_deref(), Some("Acme Docket"));
    let rows: Vec<(Uuid, bool, bool)> =
        sqlx::query_as("SELECT user_id, mentioned, updated FROM notification_settings")
            .fetch_all(b.db())
            .await
            .unwrap();
    let mut muted: Vec<(String, bool, bool)> = Vec::new();
    for (id, mentioned, updated) in rows {
        let user = oxidocket::users::get(b.db(), &b.state.config.secret_key, id)
            .await
            .unwrap();
        muted.push((user.username, mentioned, updated));
    }
    muted.sort();
    assert_eq!(
        muted,
        [
            ("ops_member".to_owned(), false, false),
            ("root".to_owned(), false, false)
        ]
    );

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
        if name == "auth_providers.ndjson" {
            // Providers are imported disabled, for review (documented).
            text = text.replace("\"enabled\":false", "\"enabled\":true");
        }
        if name == "instance_settings.ndjson" {
            // Local login is never switched off by an import (documented).
            text = text.replace(
                "\"local_login_enabled\":true",
                "\"local_login_enabled\":false",
            );
        }
        if name == "notification_settings.ndjson" {
            // Sorted by user id: root's remapped id moves its line.
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_unstable();
            text = lines.join("\n") + "\n";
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
        let mut ds = Dataset::from_files(files).unwrap();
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
        plan.json["errors"][0]["message"]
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
    future.push(("retrospectives.ndjson".into(), b"{\"id\":1}\n".to_vec()));
    rehash(&mut future);
    let res = upload(&app, &root, "/api/v1/projects/import", repack(&future)).await;
    res.assert_status(201);
    assert!(
        res.json["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["message"]
                .as_str()
                .unwrap()
                .contains("retrospectives.ndjson")),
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

fn bomb_limits() -> Limits {
    Limits {
        max_upload_bytes: 1 << 20,
        max_uncompressed_bytes: 8 << 20,
        max_ratio: 50,
        ratio_floor_bytes: 1 << 20,
        max_records: 1_000_000,
        max_jira_bytes: 1 << 20,
    }
}

/// A manifest listing `files` (hashes are never reached by a bomb).
fn manifest_for(files: &[(&str, u64)]) -> Vec<u8> {
    let entries: serde_json::Map<String, Value> = files
        .iter()
        .map(|(n, size)| {
            (
                (*n).to_owned(),
                json!({ "bytes": size, "records": 0, "sha256": "00" }),
            )
        })
        .collect();
    serde_json::to_vec(&json!({
        "format": "oxidocket-archive", "format_version": 1, "oxidocket_version": "0",
        "scope": { "kind": "project", "project_keys": ["OXI"] },
        "created_at": "2026-01-01T00:00:00Z", "includes": { "emails": false, "password_hashes": false },
        "counts": {}, "files": entries
    }))
    .unwrap()
}

#[test]
fn decompression_bombs_stop_at_the_limits() {
    let limits = bomb_limits();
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
    let err = codec::read(big.as_slice(), &limits, &mut Collect::default()).unwrap_err();
    assert!(err.0.contains("decompression bomb"), "{err}");

    // Many listed members that together exceed the cap: the streaming
    // counter stops reading part-way.
    let line = format!("{}\n", "x".repeat(1023));
    let chunk = line.repeat(2048);
    let names: Vec<String> = (0..10).map(|i| format!("m{i}.ndjson")).collect();
    let listed: Vec<(&str, u64)> = names
        .iter()
        .map(|n| (n.as_str(), chunk.len() as u64))
        .collect();
    let manifest = manifest_for(&listed);
    let mut members: Vec<(&[u8], tar::EntryType, &[u8])> = vec![(
        b"manifest.json",
        tar::EntryType::Regular,
        manifest.as_slice(),
    )];
    members.extend(
        names
            .iter()
            .map(|n| (n.as_bytes(), tar::EntryType::Regular, chunk.as_bytes())),
    );
    let err = codec::read(pack(&members).as_slice(), &limits, &mut Collect::default()).unwrap_err();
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
    let err = run.await.unwrap().unwrap_err();
    assert!(
        !err.permanent(),
        "a lost connection is retried: {}",
        err.message()
    );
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
    // Archives must match the endpoint's scope: refused at once, nothing stored.
    let wrong = upload(&app, &root, "/api/v1/admin/import", project.clone()).await;
    wrong.assert_status(422);
    assert!(
        wrong.text().contains("POST /projects/import"),
        "{}",
        wrong.text()
    );
    let wrong = upload(&app, &root, "/api/v1/projects/import", instance).await;
    wrong.assert_status(422);
    assert!(
        wrong.text().contains("POST /admin/import"),
        "{}",
        wrong.text()
    );
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM portability_archives WHERE kind = 'upload'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(stored, 0);

    // Imports are private to the admin who uploaded them.
    let ok = upload(&app, &root, "/api/v1/projects/import", project.clone()).await;
    ok.assert_status(201);
    let id = ok.json["id"].as_str().unwrap();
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

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn imports_a_jira_project_from_its_json_export(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bobby").await;
    app.set_email(bob.id, Some("bob@corp.example")).await;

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
            .any(|w| w["message"].as_str().unwrap().contains("OTHER-9")),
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
            .contains("[the design doc](https://wiki.example/tokenise) and ask @bobby."),
        "mentions follow the matched account: {}",
        story["description"]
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

/// A copy imported under a new key can get its own name and colour (so it is
/// not mistaken for the original), set by the import itself and part of
/// the reviewed plan.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_copy_gets_its_own_name_and_colour(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let bytes = export(&app, &root, "/api/v1/projects/OXI/export").await;
    let plan = upload(&app, &root, "/api/v1/projects/import", bytes).await;
    plan.assert_status(201);
    let id = plan.json["id"].as_str().unwrap().to_owned();
    let dry = |options: Value| {
        let app = &app;
        let root = &root;
        let id = id.clone();
        async move {
            let res = app
                .post(&format!("/api/v1/imports/{id}/plan"))
                .token(root)
                .json(options)
                .send()
                .await;
            res.assert_status(200);
            res.json.clone()
        }
    };
    let plain = dry(json!({ "project_key": "OXC" })).await;
    let options = json!({ "project_key": "OXC", "project_details": { "OXI": { "name": " OxiDocket (copy) ", "color": "#4f8fd8" } } });
    let named = dry(options.clone()).await;
    assert_eq!(named["ready"], true, "{named}");
    assert_eq!(named["projects"][0]["new_name"], "OxiDocket (copy)");
    assert_eq!(named["projects"][0]["new_color"], "#4f8fd8");
    assert_ne!(
        named["fingerprint"], plain["fingerprint"],
        "the name is part of the plan"
    );

    // Invalid details are findings of the dry run, located at the project.
    let bad = dry(json!({ "project_key": "OXC", "project_details": { "OXI": { "name": "  ", "color": "blue" }, "NOPE": { "name": "x" } } })).await;
    assert_eq!(bad["ready"], false);
    let codes: Vec<_> = bad["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["code"].as_str().unwrap(),
                e["field"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert!(codes.contains(&("invalid_name", "name")), "{codes:?}");
    assert!(codes.contains(&("invalid_color", "color")), "{codes:?}");
    assert!(codes.contains(&("invalid_option", "")), "{codes:?}");

    apply_import(&app, &root, &id, options).await;
    let copy = app.get("/api/v1/projects/OXC").token(&root).send().await;
    copy.assert_status(200);
    assert_eq!(copy.json["name"], "OxiDocket (copy)");
    assert_eq!(copy.json["color"], "#4f8fd8");
    let original = app.get("/api/v1/projects/OXI").token(&root).send().await;
    assert_ne!(original.json["name"], "OxiDocket (copy)");
}
