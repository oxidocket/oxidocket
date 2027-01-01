// SPDX-License-Identifier: MPL-2.0

//! Portability, round 3: project archives cannot smuggle instance-wide data,
//! SSO providers arrive disabled with their risks named, settings imports
//! are validated and shown as a diff, colliding ids are regenerated, failed
//! plans are not re-applied unchanged, and boards, sprints and saved filters
//! travel.

// Test helpers panic on malformed responses by design.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;
mod log_support;
mod portability_support;
mod work_support;

use common::{TestApp, TestUser};
use log_support::Logs;
use oxidocket::portability::codec::sha256_hex;
use portability_support::{
    apply_import, drop_instance, export, fresh_instance, rehash, repack, run_jobs, seed_project,
    unpack, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

fn member<'a>(files: &'a mut [(String, Vec<u8>)], name: &str) -> &'a mut Vec<u8> {
    &mut files.iter_mut().find(|(n, _)| n == name).unwrap().1
}

fn codes(plan: &Value, list: &str) -> Vec<String> {
    plan[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].as_str().unwrap().to_owned())
        .collect()
}

/// A project archive of OXI from a fresh source instance.
async fn project_archive(app: &TestApp, root: &TestUser) -> Vec<(String, Vec<u8>)> {
    seed_project(app, "OXI").await;
    unpack(&export(app, root, "/api/v1/projects/OXI/export?include_emails=true").await)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn project_archives_cannot_carry_instance_wide_data(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let good = project_archive(&app, &root).await;
    let users_line = String::from_utf8(
        good.iter()
            .find(|(n, _)| n == "users.ndjson")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap()
    .lines()
    .next()
    .unwrap()
    .to_owned();
    let user: Value = serde_json::from_str(&users_line).unwrap();
    let with = |extra: &dyn Fn(&mut Value)| {
        let mut u = user.clone();
        extra(&mut u);
        format!("{u}\n")
    };
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "instance_settings.ndjson",
            "{\"settings\":{\"instance_name\":\"Pwned\",\"signup\":{\"mode\":\"open\"}},\"local_login_enabled\":true}\n".into(),
            "instance settings",
        ),
        (
            "auth_providers.ndjson",
            format!(
                "{{\"id\":\"{}\",\"kind\":\"saml\",\"name\":\"Evil\",\"enabled\":true,\"position\":0,\"config\":{{}},\"created_at\":\"2026-01-01T00:00:00Z\",\"updated_at\":\"2026-01-01T00:00:00Z\"}}\n",
                Uuid::now_v7()
            ),
            "single sign-on providers",
        ),
        ("users.ndjson", with(&|u| u["account"] = json!({ "is_admin": true, "is_active": true, "preferences": {}, "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z", "last_login_at": null })), "account state"),
        ("users.ndjson", with(&|u| u["auth_source"] = json!("saml")), "sign-on identities"),
        ("users.ndjson", with(&|u| u["external_id"] = json!("admin@idp")), "sign-on identities"),
        (
            "saved_filters.ndjson",
            format!(
                "{{\"id\":\"{}\",\"owner_id\":\"{}\",\"name\":\"x\",\"description\":\"\",\"oql\":\"priority = high\",\"visibility\":\"public\",\"project_id\":null,\"created_at\":\"2026-01-01T00:00:00Z\",\"updated_at\":\"2026-01-01T00:00:00Z\"}}\n",
                Uuid::now_v7(),
                user["id"].as_str().unwrap()
            ),
            "private and public saved filters",
        ),
        (
            "notification_settings.ndjson",
            format!(
                "{{\"user_id\":\"{}\",\"mentioned\":false,\"assigned\":false,\"commented\":false,\"updated\":false,\"resolved\":false,\"updated_at\":\"2026-01-01T00:00:00Z\"}}\n",
                user["id"].as_str().unwrap()
            ),
            "notification settings",
        ),
    ];
    // Project archives do not even carry an empty notification settings file.
    assert!(
        !good
            .iter()
            .any(|(n, _)| n == "notification_settings.ndjson")
    );
    for (file, line, what) in cases {
        let mut files = good.clone();
        if !files.iter().any(|(n, _)| n == file) {
            // In archive order.
            let at = files.iter().position(|(n, _)| n == "page_versions.ndjson");
            files.insert(at.unwrap(), (file.to_owned(), Vec::new()));
        }
        let target = member(&mut files, file);
        if file == "users.ndjson" {
            let text = String::from_utf8(target.clone()).unwrap();
            let rest = text.split_once('\n').map_or("", |(_, r)| r);
            *target = format!("{line}{rest}").into_bytes();
        } else {
            target.extend_from_slice(line.as_bytes());
        }
        rehash(&mut files);
        let res = upload(&app, &root, "/api/v1/projects/import", repack(&files)).await;
        res.assert_status(422);
        assert!(
            res.text().contains(what) && res.text().contains("full-instance archive"),
            "{file}: {}",
            res.text()
        );
    }

    // Even if such an archive got stored, the apply refuses it.
    let ok = upload(&app, &root, "/api/v1/projects/import", repack(&good)).await;
    ok.assert_status(201);
    let id = ok.json["id"].as_str().unwrap().to_owned();
    let mut smuggled = good.clone();
    member(&mut smuggled, "instance_settings.ndjson").extend_from_slice(
        b"{\"settings\":{\"instance_name\":\"Pwned\"},\"local_login_enabled\":true}\n",
    );
    rehash(&mut smuggled);
    let bytes = repack(&smuggled);
    sqlx::query("DELETE FROM portability_chunks WHERE archive_id = $1")
        .bind(Uuid::parse_str(&id).unwrap())
        .execute(app.db())
        .await
        .unwrap();
    // Stored sealed, as the application would (the swap is of the content).
    let mut conn = app.db().acquire().await.unwrap();
    oxidocket::portability::store::put_chunk(
        &mut conn,
        &app.state.config.secret_key,
        Uuid::parse_str(&id).unwrap(),
        0,
        &bytes,
    )
    .await
    .unwrap();
    let started = app
        .post(&format!("/api/v1/imports/{id}/apply"))
        .token(&root)
        .json(json!({ "project_key": "OXI2" }))
        .send()
        .await;
    started.assert_status(202);
    run_jobs(&app).await;
    let shown = app
        .get(&format!("/api/v1/imports/{id}"))
        .token(&root)
        .send()
        .await
        .json
        .clone();
    assert!(
        shown["last_failure"]["message"]
            .as_str()
            .unwrap()
            .contains("full-instance archive"),
        "{shown}"
    );
    let name: Option<String> =
        sqlx::query_scalar("SELECT settings->>'instance_name' FROM instance_settings")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_ne!(name.as_deref(), Some("Pwned"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn providers_arrive_disabled_with_their_risks_named_and_settings_as_a_diff(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    sqlx::query(
        r#"INSERT INTO auth_providers (id, kind, name, enabled, position, config)
           VALUES ($1, 'ldap', 'Corp LDAP', true, 0,
                   '{"url": "ldaps://ldap.example", "user_base_dn": "dc=example", "bind_dn": "cn=svc,dc=example",
                     "mapping": {"admin_groups": ["staff"], "auto_create": true}}'),
                  ($2, 'oidc', 'Plain OIDC', true, 1, '{"issuer_url": "https://id.example", "client_id": "oxi", "mapping": {"auto_create": false}}')"#,
    )
    .bind(Uuid::now_v7())
    .bind(Uuid::now_v7())
    .execute(a.db())
    .await
    .unwrap();
    sqlx::query(
        r#"UPDATE instance_settings SET settings = '{"instance_name": "Acme", "signup": {"mode": "open"},
               "session_ttl_hours": 2000, "unsafe_previews_enabled": true, "public_access_enabled": true, "banner": {"message": "Hello **all**", "severity": "info"},
               "maintenance": {"enabled": true, "message": "Back soon"}}'"#,
    )
    .execute(a.db())
    .await
    .unwrap();
    let bytes = export(&a, &root, "/api/v1/admin/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let plan = upload(&b, &root_b, "/api/v1/admin/import", bytes.clone()).await;
    plan.assert_status(201);
    let plan = plan.json;
    assert_eq!(plan["ready"], true, "{plan}");
    let warnings = plan["warnings"].as_array().unwrap();
    let ldap = warnings
        .iter()
        .find(|w| w["record"] == "Corp LDAP")
        .unwrap()["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(ldap.contains("imported disabled"), "{ldap}");
    assert!(
        ldap.contains("grants administrator rights to members of staff"),
        "{ldap}"
    );
    assert!(ldap.contains("creates an account for anyone"), "{ldap}");
    assert!(ldap.contains("bind password"), "{ldap}");
    let oidc = warnings
        .iter()
        .find(|w| w["record"] == "Plain OIDC")
        .unwrap()
        .clone();
    assert_eq!(oidc["code"], "provider_disabled", "{oidc}");
    assert!(
        oidc["message"]
            .as_str()
            .unwrap()
            .ends_with("enter its client secret again, if the identity provider requires one (secrets are never exported)"),
        "{oidc}"
    );
    for code in [
        "signup_open",
        "public_access_on",
        "long_sessions",
        "unsafe_previews_on",
        "banner",
        "maintenance_on",
        "replaces_settings",
    ] {
        assert!(
            codes(&plan, "warnings").contains(&code.to_owned()),
            "{code} in {plan}"
        );
    }
    let banner = plan["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "banner")
        .unwrap()["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        banner.contains("an info banner") && banner.contains("“Hello **all**”"),
        "{banner}"
    );
    assert!(!banner.contains('{'), "no raw JSON: {banner}");
    // Notes are for people: no API field names or "(s)" plurals.
    for w in plan["warnings"].as_array().unwrap() {
        let m = w["message"].as_str().unwrap();
        for jargon in ["(s)", "is_admin", "local-login switch"] {
            assert!(!m.contains(jargon), "{jargon} in {m}");
        }
    }
    assert_eq!(
        plan["settings_changes"]["instance_name"]["after"], "Acme",
        "{plan}"
    );
    assert_eq!(plan["settings_changes"]["signup"]["before"], Value::Null);
    apply_import(&b, &root_b, plan["id"].as_str().unwrap(), json!({})).await;
    let enabled: Vec<bool> = sqlx::query_scalar("SELECT enabled FROM auth_providers")
        .fetch_all(b.db())
        .await
        .unwrap();
    assert_eq!(enabled, [false, false]);

    // Invalid settings are errors, never silently reset.
    let mut files = unpack(&bytes);
    let settings = member(&mut files, "instance_settings.ndjson");
    *settings = String::from_utf8(settings.clone())
        .unwrap()
        .replace(
            "\"session_ttl_hours\":2000",
            "\"session_ttl_hours\":\"forever\"",
        )
        .into_bytes();
    rehash(&mut files);
    let bad = upload(&b, &root_b, "/api/v1/admin/import", repack(&files)).await;
    bad.assert_status(201);
    let error = bad.json["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["code"] == "invalid_setting")
        .unwrap()
        .clone();
    assert_eq!(error["field"], "settings.session_ttl_hours", "{error}");
    drop_instance(&pool, b, &db_b).await;
}

/// Unsafe formats go to the converter only if both switches are on. The dry run
/// warns exactly if they do after the import and did not before.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_warns_if_it_starts_previews_of_unsafe_formats(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let mut files = unpack(&export(&app, &root, "/api/v1/admin/export").await);
    let mut warned = Vec::new();
    let switches = [(false, false), (false, true), (true, false), (true, true)];
    let both = |(office, unsafe_too): (bool, bool)| json!({ "office_previews_enabled": office, "unsafe_previews_enabled": unsafe_too });
    for before in switches {
        sqlx::query("UPDATE instance_settings SET settings = settings || $1")
            .bind(both(before))
            .execute(app.db())
            .await
            .unwrap();
        for after in switches {
            let settings = member(&mut files, "instance_settings.ndjson");
            let mut record: Value = serde_json::from_slice(settings).unwrap();
            let changed = both(after);
            for (key, on) in changed.as_object().unwrap() {
                record["settings"][key] = on.clone();
            }
            *settings = format!("{record}\n").into_bytes();
            rehash(&mut files);
            let plan = upload(&app, &root, "/api/v1/admin/import", repack(&files)).await;
            plan.assert_status(201);
            if codes(&plan.json, "warnings").contains(&"unsafe_previews_on".to_owned()) {
                warned.push((before, after));
            }
        }
    }
    let on = (true, true);
    assert_eq!(
        warned,
        switches[..3].iter().map(|b| (*b, on)).collect::<Vec<_>>()
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn colliding_ids_are_regenerated(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let files = project_archive(&a, &root).await;
    let first = |name: &str| -> Value {
        serde_json::from_slice(
            files
                .iter()
                .find(|(n, _)| n == name)
                .unwrap()
                .1
                .split(|b| *b == b'\n')
                .next()
                .unwrap(),
        )
        .unwrap()
    };
    let (issue, comment, link) = (
        first("issues.ndjson"),
        first("comments.ndjson"),
        first("links.ndjson"),
    );

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    // Another project here happens to use the same issue, comment and link ids.
    b.post("/api/v1/projects")
        .token(&importer)
        .json(json!({ "key": "ZZZ", "name": "Other" }))
        .send()
        .await
        .assert_status(201);
    let x = work_support::create_issue(&b, &importer, "ZZZ", json!({ "summary": "x" })).await;
    let y = work_support::create_issue(&b, &importer, "ZZZ", json!({ "summary": "y" })).await;
    let id = |v: &Value| Uuid::parse_str(v["id"].as_str().unwrap()).unwrap();
    sqlx::query(
        "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, rank)
         SELECT $1, project_id, 99, type_id, status_id, 'same id', 'zzzzzzzzzzzz' FROM issues WHERE id = $2",
    )
    .bind(id(&issue))
    .bind(id(&x))
    .execute(b.db())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body) VALUES ($1, $2, $3, 'same id')",
    )
    .bind(id(&comment))
    .bind(id(&issue))
    .bind(importer.id)
    .execute(b.db())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO issue_links (id, source_id, target_id, kind) VALUES ($1, $2, $3, 'relates')",
    )
    .bind(id(&link))
    .bind(id(&issue))
    .bind(id(&y))
    .execute(b.db())
    .await
    .unwrap();

    let plan = upload(&b, &importer, "/api/v1/projects/import", repack(&files))
        .await
        .json
        .clone();
    assert_eq!(plan["ready"], true, "{plan}");
    let result = apply_import(&b, &importer, plan["id"].as_str().unwrap(), json!({})).await;
    assert!(result["ids_regenerated"].as_u64().unwrap() >= 3, "{result}");
    let copy = b.get("/api/v1/issues/OXI-1").token(&importer).send().await;
    copy.assert_status(200);
    assert_ne!(copy.json["id"], issue["id"]);
    let comments = b
        .get("/api/v1/issues/OXI-2/comments")
        .token(&importer)
        .send()
        .await
        .json
        .clone();
    assert_eq!(comments["items"].as_array().unwrap().len(), 2);
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nul_characters_are_located_errors_not_crashes(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let mut files = project_archive(&app, &root).await;
    let users = member(&mut files, "users.ndjson");
    *users = String::from_utf8(users.clone())
        .unwrap()
        .replacen("\"display_name\":\"", "\"display_name\":\"\\u0000", 1)
        .into_bytes();
    let history = member(&mut files, "history.ndjson");
    *history = String::from_utf8(history.clone())
        .unwrap()
        .replacen("\"new_value\":{", "\"new_value\":{\"x\":\"\\u0000\",", 1)
        .into_bytes();
    rehash(&mut files);
    let res = upload(&app, &root, "/api/v1/projects/import", repack(&files)).await;
    res.assert_status(201);
    let errors: Vec<(String, u64)> = res.json["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["code"] == "invalid_text")
        .map(|e| {
            (
                e["file"].as_str().unwrap().to_owned(),
                e["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert!(
        errors.iter().any(|(f, _)| f == "users.ndjson"),
        "{}",
        res.json
    );
    assert!(
        errors.iter().any(|(f, _)| f == "history.ndjson"),
        "{}",
        res.json
    );
    assert_eq!(res.json["ready"], false);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn self_parents_and_admin_matches_are_explained(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let mut files = project_archive(&a, &root).await;
    let issues = member(&mut files, "issues.ndjson");
    let text = String::from_utf8(issues.clone()).unwrap();
    let first: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    *issues = text
        .replacen(
            "\"parent_id\":null",
            &format!("\"parent_id\":\"{}\"", first["id"].as_str().unwrap()),
            1,
        )
        .into_bytes();
    rehash(&mut files);

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    // An administrator here shares an archived member's email.
    let boss = b.admin("boss").await;
    b.set_email(boss.id, Some("oxi_member@example.com")).await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", repack(&files))
        .await
        .json
        .clone();
    let errors = plan["errors"].as_array().unwrap();
    assert!(
        errors.iter().any(|e| e["message"]
            .as_str()
            .unwrap()
            .contains("cannot be its own parent")),
        "{plan}"
    );
    let admin = errors
        .iter()
        .find(|e| e["code"] == "matches_admin")
        .unwrap_or_else(|| panic!("{plan}"));
    assert!(
        admin["message"].as_str().unwrap().contains("boss"),
        "{admin}"
    );
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_plan_is_not_applied_again_unchanged(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let files = project_archive(&a, &root).await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", repack(&files))
        .await
        .json
        .clone();
    let id = plan["id"].as_str().unwrap().to_owned();
    // Something the dry run cannot foresee: the database refuses history.
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_history() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'history is frozen' USING ERRCODE = '23514'; END $$;
         CREATE TRIGGER refuse_history BEFORE INSERT ON issue_history FOR EACH ROW EXECUTE FUNCTION refuse_history();",
    )
    .execute(b.db())
    .await
    .unwrap();
    b.post(&format!("/api/v1/imports/{id}/apply"))
        .token(&importer)
        .json(json!({}))
        .send()
        .await
        .assert_status(202);
    run_jobs(&b).await;
    let shown = b
        .get(&format!("/api/v1/imports/{id}"))
        .token(&importer)
        .send()
        .await
        .json
        .clone();
    assert_eq!(shown["ready"], false);
    assert!(
        shown["last_failure"]["message"]
            .as_str()
            .unwrap()
            .contains("history.ndjson"),
        "{shown}"
    );
    // The same plan stays not ready, and is refused...
    let same = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(json!({}))
        .send()
        .await
        .json
        .clone();
    assert_eq!(same["ready"], false);
    assert!(same["last_failure"].is_object());
    b.post(&format!("/api/v1/imports/{id}/apply"))
        .token(&importer)
        .json(json!({}))
        .send()
        .await
        .assert_status(409);
    // ...unless the plan changes, or the retry is explicit.
    let changed = b
        .post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(json!({ "project_key": "OXI2" }))
        .send()
        .await
        .json
        .clone();
    assert_eq!(changed["ready"], true, "{changed}");
    sqlx::raw_sql("DROP TRIGGER refuse_history ON issue_history")
        .execute(b.db())
        .await
        .unwrap();
    apply_import(&b, &importer, &id, json!({ "retry": true })).await;
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn queued_portability_jobs_say_what_they_wait_for(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed_project(&app, "OXI").await;
    let first = app
        .post("/api/v1/projects/OXI/export")
        .token(&root)
        .send()
        .await
        .json["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = app
        .post("/api/v1/projects/OXI/export")
        .token(&root)
        .send()
        .await
        .json["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    sqlx::query("UPDATE jobs SET status = 'running', progress = 0.42 WHERE id = $1")
        .bind(Uuid::parse_str(&first).unwrap())
        .execute(app.db())
        .await
        .unwrap();
    let job = app
        .get(&format!("/api/v1/jobs/{second}"))
        .token(&root)
        .send()
        .await
        .json
        .clone();
    let waiting = job["waiting_for"].as_str().unwrap();
    assert!(
        waiting.contains(&first) && waiting.contains("42% done"),
        "{waiting}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn boards_sprints_and_filters_travel_and_follow_a_new_key(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let files = project_archive(&app, &root).await;
    let manifest: Value = serde_json::from_slice(&files[0].1).unwrap();
    for (name, n) in [
        ("boards", 1),
        ("board_columns", 4),
        ("sprints", 1),
        ("sprint_issues", 2),
        ("saved_filters", 1),
        ("filter_stars", 1),
    ] {
        assert_eq!(manifest["counts"][name], n, "{name}: {manifest}");
    }
    // Copy under a new key: boards, sprints and the filter follow it.
    let plan = upload(&app, &root, "/api/v1/projects/import", repack(&files))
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
    let (boards, sprints): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM boards b JOIN projects p ON p.id = b.project_id WHERE p.key = 'OXI2'),
                (SELECT count(*) FROM sprints s JOIN projects p ON p.id = s.project_id WHERE p.key = 'OXI2')",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!((boards, sprints), (1, 1));
    let oql: String = sqlx::query_scalar(
        "SELECT f.oql FROM saved_filters f JOIN projects p ON p.id = f.project_id WHERE p.key = 'OXI2'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(oql, "project = OXI2 AND priority = highest");
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM saved_filters ORDER BY name")
        .fetch_all(app.db())
        .await
        .unwrap();
    assert!(names.iter().any(|n| n == "OXI hot (imported)"), "{names:?}");
}

async fn set_settings(app: &TestApp, settings: Value) {
    sqlx::query("UPDATE instance_settings SET settings = $1")
        .bind(settings)
        .execute(app.db())
        .await
        .unwrap();
}

/// What an administrator reviewed is what is imported: if the settings changed
/// since, they look again.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_is_refused_when_the_settings_changed_since_the_review(pool: PgPool) {
    const CHANGED: &str = "The settings changed since you looked. Review the import again.";
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    set_settings(&app, json!({ "signup": { "mode": "open" } })).await;
    let bytes = export(&app, &root, "/api/v1/admin/export").await;
    let first = upload(&app, &root, "/api/v1/admin/import", bytes).await;
    first.assert_status(201);
    let id = first.json["id"].as_str().unwrap();
    let seen = |plan: &Value| json!({ "fingerprint": plan["fingerprint"] });
    let apply = async |options: Value| {
        app.post(&format!("/api/v1/imports/{id}/apply"))
            .token(&root)
            .json(options)
            .send()
            .await
    };
    let look = async || {
        let plan = app.get(&format!("/api/v1/imports/{id}")).token(&root);
        plan.send().await.json
    };
    assert_eq!(first.json["settings_changes"], json!({}));

    set_settings(&app, json!({})).await;
    let refused = apply(seen(&first.json)).await;
    refused.assert_status(409);
    assert_eq!(refused.json["detail"], CHANGED);
    let second = look().await;
    assert_eq!(second["ready"], true, "{second}");
    assert!(second["settings_changes"]["signup"].is_object(), "{second}");

    // Also while the job waits for its turn.
    apply(seen(&second)).await.assert_status(202);
    set_settings(&app, json!({ "instance_name": "New" })).await;
    run_jobs(&app).await;
    let third = look().await;
    assert_eq!(third["last_failure"]["message"], CHANGED, "{third}");
    assert_eq!(third["applied_at"], Value::Null);
    assert_eq!(third["ready"], true, "{third}");
    apply_import(&app, &root, id, seen(&third)).await;
}

/// A client that does not say what it saw is refused if there is a warning now
/// that the last dry run did not have.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_without_a_fingerprint_is_refused_at_a_new_high_risk(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let mut files = unpack(&export(&app, &root, "/api/v1/admin/export").await);
    // From an instance without this setting: it stays as it is here.
    let settings = member(&mut files, "instance_settings.ndjson");
    let mut record: Value = serde_json::from_slice(settings).unwrap();
    record["settings"].as_object_mut().unwrap().remove("signup");
    *settings = format!("{record}\n").into_bytes();
    rehash(&mut files);
    let bytes = repack(&files);
    let review = async || {
        let plan = upload(&app, &root, "/api/v1/admin/import", bytes.clone()).await;
        plan.assert_status(201);
        assert!(!codes(&plan.json, "warnings").contains(&"signup_open".to_owned()));
        plan.json["id"].as_str().unwrap().to_owned()
    };
    // Any other change is no reason.
    let id = review().await;
    set_settings(&app, json!({ "instance_name": "New" })).await;
    apply_import(&app, &root, &id, json!({})).await;

    let id = review().await;
    set_settings(&app, json!({ "signup": { "mode": "open" } })).await;
    let refused = app
        .post(&format!("/api/v1/imports/{id}/apply"))
        .token(&root)
        .json(json!({}))
        .send()
        .await;
    refused.assert_status(409);
    assert_eq!(
        refused.json["detail"],
        "There are new warnings since you looked. Review the import again."
    );
    let plan = app.get(&format!("/api/v1/imports/{id}")).token(&root);
    let plan = plan.send().await.json;
    assert!(codes(&plan, "warnings").contains(&"signup_open".to_owned()));
    apply_import(&app, &root, &id, json!({})).await;
}

/// Else nobody could apply what they reviewed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_same_plan_has_the_same_fingerprint(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bytes = export(&app, &root, "/api/v1/admin/export").await;
    let plan = upload(&app, &root, "/api/v1/admin/import", bytes).await;
    let id = plan.json["id"].as_str().unwrap();
    let user = plan.json["users"][0]["archive_id"].as_str().unwrap();
    // A new account for someone whose id is taken here gets a new id each time.
    let mut found = Vec::new();
    for _ in 0..2 {
        let path = format!("/api/v1/imports/{id}/plan");
        let options = json!({ "user_mapping": { user: "create" } });
        let plan = app.post(&path).token(&root).json(options).send().await;
        found.push(plan.json["fingerprint"].clone());
    }
    assert!(found[0].is_string());
    assert_eq!(found[0], found[1]);
}

/// Both can cover names, and are stored: a plain hash of a known sentence with
/// a name in it could be guessed by whoever reads the database.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn what_was_reviewed_is_kept_under_the_key_of_the_instance(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    set_settings(&app, json!({ "signup": { "mode": "open" } })).await;
    let bytes = export(&app, &root, "/api/v1/admin/export").await;
    let mut kept = Vec::new();
    for _ in 0..2 {
        let plan = upload(&app, &root, "/api/v1/admin/import", bytes.clone()).await;
        plan.assert_status(201);
        let warnings = plan.json["warnings"].as_array().unwrap();
        let open = warnings.iter().find(|w| w["code"] == "signup_open");
        let sentence = format!("signup_open {}", open.unwrap()["message"].as_str().unwrap());
        let id = Uuid::parse_str(plan.json["id"].as_str().unwrap()).unwrap();
        let risks: Vec<String> =
            sqlx::query_scalar("SELECT seen_risks FROM portability_archives WHERE id = $1")
                .bind(id)
                .fetch_one(app.db())
                .await
                .unwrap();
        let hash = |context: &str, text: &str| {
            let message = [id.as_bytes(), text.as_bytes()].concat();
            hex::encode(app.state.config.secret_key.mac(context, &message))
        };
        assert_eq!(risks, [hash("portability.risk.v1", &sentence)]);
        assert_ne!(risks, [sha256_hex(sentence.as_bytes())]);
        // Nothing changes in the settings.
        let fingerprint = plan.json["fingerprint"].as_str().unwrap().to_owned();
        let (settings, decisions) = fingerprint.split_once('-').unwrap();
        assert_eq!(settings, hash("portability.plan.settings.v1", "{}"));
        kept.push((risks, decisions.to_owned()));
    }
    // Nor does it tell that two uploads are alike.
    assert_ne!(kept[0].0, kept[1].0);
    assert_ne!(kept[0].1, kept[1].1);
}

/// Ask to apply an import, which may be refused.
async fn ask(app: &TestApp, by: &TestUser, id: &str, options: &Value) -> common::TestResponse {
    let path = format!("/api/v1/imports/{id}/apply");
    app.post(&path).token(by).json(options.clone()).send().await
}

/// The plan of an import with these options.
async fn review(app: &TestApp, by: &TestUser, id: &str, options: &Value) -> Value {
    let path = format!("/api/v1/imports/{id}/plan");
    let plan = app.post(&path).token(by).json(options.clone()).send().await;
    plan.assert_status(200);
    plan.json
}

const CHANGED: &str = "Something changed since you looked. Review the import again.";

/// The names that the accounts get are part of what was reviewed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_is_refused_when_a_name_was_taken_since_the_review(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let files = project_archive(&a, &root).await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", repack(&files)).await;
    let id = plan.json["id"].as_str().unwrap();
    let member = a.id_of("oxi_member").await;
    let mut options = json!({ "user_mapping": { member.to_string(): "create" } });
    let name_of = |plan: &Value| {
        let users = plan["users"].as_array().unwrap();
        let user = users.iter().find(|u| u["archive_id"] == json!(member));
        user.unwrap()["local_username"].clone()
    };
    let first = review(&b, &importer, id, &options).await;
    assert_eq!(name_of(&first), "oxi_member");
    let again = review(&b, &importer, id, &options).await;
    assert_eq!(first["fingerprint"], again["fingerprint"]);

    b.user("oxi_member").await;
    options["fingerprint"] = first["fingerprint"].clone();
    let refused = ask(&b, &importer, id, &options).await;
    refused.assert_status(409);
    assert_eq!(refused.json["detail"], CHANGED);
    let second = review(&b, &importer, id, &options).await;
    assert_eq!(name_of(&second), "oxi_member-imported");

    // Also while the job waits for its turn.
    options["fingerprint"] = second["fingerprint"].clone();
    ask(&b, &importer, id, &options).await.assert_status(202);
    b.user("oxi_member-imported").await;
    run_jobs(&b).await;
    let third = review(&b, &importer, id, &options).await;
    assert_eq!(third["last_failure"]["message"], CHANGED, "{third}");
    assert_eq!(third["applied_at"], Value::Null);
    assert_eq!(name_of(&third), "oxi_member-imported-2");

    // So is a new error. The plan did not fail: it can be applied without the error.
    options["fingerprint"] = third["fingerprint"].clone();
    ask(&b, &importer, id, &options).await.assert_status(202);
    work_support::create_project(&b, &importer, "OXI").await;
    run_jobs(&b).await;
    let fourth = review(&b, &importer, id, &options).await;
    assert_eq!(codes(&fourth, "errors"), ["key_taken"]);
    assert_eq!(fourth["last_failure"]["message"], CHANGED, "{fourth}");
    sqlx::query("UPDATE projects SET key = 'OTHER' WHERE key = 'OXI'")
        .execute(b.db())
        .await
        .unwrap();
    apply_import(&b, &importer, id, options).await;
    drop_instance(&pool, b, &db_b).await;
}

/// Nothing was tried with the plan that was reviewed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_plan_can_be_applied_when_everything_is_as_reviewed_again(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let before = json!({ "instance_name": "Before" });
    set_settings(&app, before.clone()).await;
    let bytes = export(&app, &root, "/api/v1/admin/export").await;
    let first = upload(&app, &root, "/api/v1/admin/import", bytes)
        .await
        .json;
    let id = first["id"].as_str().unwrap();
    let seen = json!({ "fingerprint": first["fingerprint"] });
    ask(&app, &root, id, &seen).await.assert_status(202);
    set_settings(&app, json!({ "instance_name": "New" })).await;
    run_jobs(&app).await;
    set_settings(&app, before).await;
    let again = review(&app, &root, id, &json!({})).await;
    assert_eq!(again["fingerprint"], first["fingerprint"]);
    assert!(again["last_failure"].is_object());
    assert_eq!(again["ready"], true, "{again}");
    apply_import(&app, &root, id, seen).await;
}

/// Whom a failure is about is for the administrator who imports: it is stored
/// sealed, and not in the log.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_import_names_people_only_to_the_administrator(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let files = project_archive(&a, &root).await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", repack(&files)).await;
    let id = plan.json["id"].as_str().unwrap();
    // What is wrong with the archive itself names people, too.
    let mut twice = files.clone();
    let users = member(&mut twice, "users.ndjson");
    users.extend_from_within(..);
    rehash(&mut twice);
    let wrong = upload(&b, &importer, "/api/v1/projects/import", repack(&twice)).await;
    let errors = wrong.json["errors"].to_string();
    assert!(errors.contains("oxi_member"), "{}", wrong.text());
    let logs = Logs::default();
    let fail = async || {
        let plan = review(&b, &importer, id, &json!({})).await;
        let options = json!({ "fingerprint": plan["fingerprint"], "retry": true });
        let started = ask(&b, &importer, id, &options).await;
        started.assert_status(202);
        started.json["job_id"].as_str().unwrap().to_owned()
    };
    let shown = async || {
        let plan = b.get(&format!("/api/v1/imports/{id}")).token(&importer);
        plan.send().await.json
    };
    // The database refuses an account, and quotes it.
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_users() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'not oxi_quoted' USING ERRCODE = '23514'; END $$;
         CREATE TRIGGER refuse_users BEFORE INSERT ON users FOR EACH ROW EXECUTE FUNCTION refuse_users();",
    )
    .execute(b.db())
    .await
    .unwrap();
    let job = fail().await;
    {
        let _guard = logs.capture();
        run_jobs(&b).await;
    }
    let failure = shown().await["last_failure"].clone();
    assert_eq!(failure["file"], "users.ndjson", "{failure}");
    assert!(
        failure["record"].as_str().unwrap().starts_with("oxi_"),
        "{failure}"
    );
    let message = failure["message"].as_str().unwrap();
    assert!(message.contains("oxi_quoted"), "{failure}");
    let status = b.get(&format!("/api/v1/jobs/{job}")).token(&importer);
    let error = status.send().await.json["last_error"].clone();
    let error = error.as_str().unwrap();
    assert!(
        error.contains("users.ndjson line") && error.contains("breaks a data rule"),
        "{error}"
    );
    // The error goes into the audit log when someone retries the job.
    b.post(&format!("/api/v1/admin/jobs/{job}/retry"))
        .token(&importer)
        .send()
        .await
        .assert_status(200);
    {
        let _guard = logs.capture();
        run_jobs(&b).await;
    }
    sqlx::raw_sql("DROP TRIGGER refuse_users ON users")
        .execute(b.db())
        .await
        .unwrap();

    // Someone else takes a name while the job waits.
    fail().await;
    let other = b.user("oxi_member").await;
    b.set_email(other.id, Some("someone.else@example.com"))
        .await;
    {
        let _guard = logs.capture();
        run_jobs(&b).await;
    }
    let now = shown().await;
    assert_eq!(now["last_failure"]["message"], CHANGED);
    assert!(now["errors"].to_string().contains("oxi_member"), "{now}");

    let logged = logs.text();
    assert!(logged.contains("job failed"));
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT to_jsonb(j)::text FROM jobs j
         UNION ALL SELECT failure::text FROM portability_archives WHERE failure IS NOT NULL
         UNION ALL SELECT analysis::text FROM portability_archives
         UNION ALL SELECT data::text FROM audit_log",
    )
    .fetch_all(b.db())
    .await
    .unwrap();
    for text in stored.iter().chain([&logged]) {
        for name in ["oxi_member", "oxi_admin", "oxi_viewer", "oxi_quoted"] {
            assert!(!text.contains(name), "{name}: {text}");
        }
    }
    drop_instance(&pool, b, &db_b).await;
}
