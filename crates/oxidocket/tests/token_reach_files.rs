// SPDX-License-Identifier: MPL-2.0

//! Files, and archives, of personal spaces: a token reaches them only if
//! `spaces.include` was switched on for it (see `token_reach.rs`).
#![allow(clippy::unwrap_used)]

mod attachment_support;
mod common;
mod portability_support;
mod work_support;

use attachment_support::{comment, count, done, edit, id, link, page, send, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestUser};
use portability_support::{export, run_jobs, upload};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{add_member, create_issue, create_project, open};

const SCOPES: [&str; 3] = ["read", "write", "admin"];

/// Someone as they are signed on, and with a token without and with spaces.
struct Ways {
    person: TestUser,
    plain: TestUser,
    full: TestUser,
}

async fn ways(app: &TestApp, user: &TestUser) -> Ways {
    Ways {
        person: app.in_person(user).await,
        plain: app.key_with(user, &SCOPES, &[]).await,
        full: app.key_with(user, &SCOPES, &["spaces.include"]).await,
    }
}

impl Ways {
    /// The status that each of them gets, the plain token first.
    async fn get(&self, app: &TestApp, path: &str) -> [u16; 3] {
        let mut got = [0; 3];
        for (by, status) in [&self.plain, &self.full, &self.person].iter().zip(&mut got) {
            let res = send(app, by, Method::GET, path, Value::Null).await;
            *status = res.status.as_u16();
        }
        got
    }
}

async fn json_of(app: &TestApp, by: &TestUser, path: &str) -> Value {
    done(app, by, Method::GET, path, Value::Null).await.json
}

async fn space_of(app: &TestApp, by: &TestUser) -> String {
    let name = json!({ "name": format!("den-{}", by.username) });
    let new = done(app, by, Method::POST, "/me/space", name).await;
    id(&new.json).to_string()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn files_of_a_space_need_the_grant(pool: PgPool) {
    let app = TestApp::new(pool);
    let (ada, bob) = (app.user("ada").await, app.user("bob").await);
    create_project(&app, &ada, "DOC").await;
    add_member(&app, "DOC", &ada, &bob, "member").await;
    let space = space_of(&app, &ada).await;
    let by = ways(&app, &ada).await;
    let mut n = 0_u8;
    let mut file = async |whose: &TestUser, home: &str| {
        n += 1;
        upload_bytes(&app, whose, home, vec![n]).await
    };
    // One for each kind of text, and one that nothing refers to.
    let mut there = Vec::new();
    for home in ["DOC", space.as_str()] {
        let old = file(&ada, home).await;
        let first = page(&app, &ada, home, &Value::Null, &link(old)).await;
        let now = file(&ada, home).await;
        edit(&app, &ada, &first, &link(now)).await;
        there.extend([(home, old), (home, now), (home, file(&ada, home).await)]);
    }
    let (described, said) = (file(&bob, "DOC").await, file(&bob, "DOC").await);
    let what = json!({ "summary": "s", "description": link(described) });
    let issue = create_issue(&app, &bob, "DOC", what).await;
    comment(&app, &bob, &issue, &link(said)).await;
    there.extend([("DOC", described), ("DOC", said)]);
    for (home, file) in &there {
        let expected = if *home == "DOC" { 200 } else { 404 };
        for path in [
            format!("/attachments/{file}"),
            format!("/attachments/{file}/content"),
            format!("/attachments/{file}/preview"),
        ] {
            let got = by.get(&app, &path).await;
            assert_eq!(got, [expected, 200, 200], "{home}");
        }
        let path = format!("/attachments/{file}/preview");
        for (by, expected) in [(&by.plain, expected), (&by.full, 200)] {
            let res = send(&app, by, Method::POST, &path, Value::Null).await;
            res.assert_status(expected);
            let topic = format!("attachment:{file}");
            assert_eq!(open(&app, Some(by), &topic).await.0, expected);
        }
        // There is none of such a file, which only its readers are told.
        let res = send(
            &app,
            &by.plain,
            Method::GET,
            &format!("{path}/content"),
            Value::Null,
        )
        .await;
        res.assert_status(404);
        assert_eq!(res.json["type"] == "preview_not_ready", expected == 200);
    }
    let read = app.key_with(&ada, &["read"], &["spaces.include"]).await;
    let path = format!("/attachments/{}/preview", there[3].1);
    let res = send(&app, &read, Method::POST, &path, Value::Null).await;
    res.assert_status(403);
    for list in ["usage", "unused"] {
        let path = format!("/projects/{space}/attachments/{list}");
        assert_eq!(by.get(&app, &path).await, [404, 200, 200], "{list}");
    }

    // To delete one, they must know of it.
    let delete = async |by: &TestUser, file: Uuid| {
        let path = format!("/attachments/{file}");
        let res = send(&app, by, Method::DELETE, &path, Value::Null).await;
        res.status.as_u16()
    };
    let unused = there[5].1;
    for (_, file) in &there[3..6] {
        assert_eq!(delete(&by.plain, *file).await, 404);
    }
    let left = format!("attachments WHERE id = '{unused}'");
    assert_eq!(count(app.db(), &left).await, 1);
    assert_eq!(delete(&by.full, unused).await, 204);
    // An administrator of a project also deletes what others left there.
    let theirs = file(&bob, "DOC").await;
    let path = format!("/attachments/{theirs}");
    assert_eq!(by.get(&app, &path).await, [404; 3]);
    assert_eq!(delete(&by.plain, theirs).await, 204);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn how_many_files_there_are_leaves_out_spaces(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    create_project(&app, &root, "DOC").await;
    let space = space_of(&app, &root).await;
    for (n, home) in [(1, "DOC"), (2, space.as_str()), (3, space.as_str())] {
        upload_bytes(&app, &root, home, vec![n]).await;
    }
    let by = ways(&app, &root).await;
    for path in ["/admin/pi/find", "/admin/pi/erase"] {
        for (by, files) in [(&by.plain, 1), (&by.full, 3), (&by.person, 3)] {
            let body = json!({ "email": "ada@example.com" });
            let res = done(&app, by, Method::POST, path, body).await;
            assert_eq!(res.json["attachments_not_searched"], files, "{path}");
        }
    }
}

/// Whoever made the export knows which space it is of, and nobody else, not even
/// an administrator who is signed on. A token without spaces is not told of it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_export_of_a_space_needs_the_grant(pool: PgPool) {
    let app = TestApp::new(pool);
    let (ada, root) = (app.user("ada").await, app.admin("root").await);
    let space = space_of(&app, &ada).await;
    let (by, admin) = (ways(&app, &ada).await, ways(&app, &root).await);
    let own = "/me/space/export";
    let refused = send(&app, &by.plain, Method::POST, own, Value::Null).await;
    refused.assert_status(403);
    let started = done(&app, &by.full, Method::POST, own, Value::Null).await;
    let job = started.json["job_id"].as_str().unwrap().to_owned();

    let (path, console) = (format!("/jobs/{job}"), format!("/admin/jobs/{job}"));
    let archive = format!("/exports/{job}/download");
    let seen = async || {
        assert_eq!(by.get(&app, &path).await, [404, 200, 200]);
        for path in [&path, &console] {
            assert_eq!(admin.get(&app, path).await, [404, 200, 200]);
            for by in [&admin.full, &admin.person] {
                let job = json_of(&app, by, path).await;
                assert_eq!(job["payload"]["scope"], "space");
                assert!(!job.to_string().contains(&space), "{job}");
            }
        }
        let own = json_of(&app, &by.full, &path).await;
        assert_eq!(own["payload"]["space_id"], space);
        for (by, jobs) in [(&admin.plain, 0), (&admin.full, 1), (&admin.person, 1)] {
            let list = json_of(&app, by, "/admin/jobs?kind=portability.export").await;
            assert_eq!(list["items"].as_array().unwrap().len(), jobs);
            assert_eq!(list["total"], jobs);
            assert!(!list.to_string().contains(&space), "{list}");
        }
        assert_eq!(admin.get(&app, &archive).await, [404; 3]);
    };
    seen().await;
    assert_eq!(by.get(&app, &archive).await, [404, 409, 409]);
    for (by, path) in [
        (&by.plain, format!("{path}/cancel")),
        (&admin.plain, format!("{path}/cancel")),
        (&admin.plain, format!("{console}/cancel")),
        (&admin.plain, format!("{console}/retry")),
    ] {
        let res = send(&app, by, Method::POST, &path, Value::Null).await;
        res.assert_status(404);
    }
    let status = json_of(&app, &by.full, &path).await["status"].clone();
    assert_eq!(status, "queued");
    run_jobs(&app).await;
    seen().await;
    assert_eq!(by.get(&app, &archive).await, [404, 200, 200]);

    // The log says so to those who may know.
    let log = async |by: &TestUser| {
        let list = json_of(&app, by, "/admin/audit?action=export.").await;
        list["items"].as_array().unwrap().len()
    };
    // Asked for once, and downloaded twice.
    assert_eq!((log(&admin.plain).await, log(&admin.full).await), (0, 3));
    let settings = json!({ "personal_spaces_enabled": false });
    let path = "/admin/settings";
    done(&app, &admin.person, Method::PATCH, path, settings).await;
    // Whoever has a space keeps the way to what is in it.
    for by in [&by.full, &by.person] {
        done(&app, by, Method::POST, own, Value::Null).await;
    }
    let refused = send(&app, &by.plain, Method::POST, own, Value::Null).await;
    refused.assert_status(403);
    assert_eq!((log(&admin.plain).await, log(&admin.full).await), (0, 5));
}

/// Jobs about a space leave no trace in what a token without them reads of others: not in
/// the numbers, not in what a job waits for, and not in what went wrong.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn jobs_about_spaces_leave_no_trace(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let admin = ways(&app, &root).await;
    let numbers = async |by: &TestUser| {
        let mut all = json_of(&app, by, "/admin/jobs/stats").await;
        let system = json_of(&app, by, "/admin/system").await;
        assert_eq!(system["jobs"]["total"], all["total"]);
        assert_eq!(system["jobs"]["by_kind"], all["by_kind"]);
        let mut checks = json_of(&app, by, "/admin/system/health-checks").await;
        checks["checked_at"] = Value::Null;
        let waited = all["oldest_queued_age_seconds"].as_f64().unwrap();
        all["oldest_queued_age_seconds"] = (waited > 60.0).into();
        json!([all, checks])
    };
    let job = async |kind: &str, status: &str, payload: Value, error: Option<&str>| {
        let id = uuid::Uuid::now_v7();
        let sql = "INSERT INTO jobs (id, kind, status, payload, last_error, created_by, attempts,
                                     run_at, locked_until, finished_at)
                   VALUES ($1, $2, $3, $4, $5, $6, 5, now() - interval '1 hour',
                           CASE $3 WHEN 'running' THEN now() - interval '1 minute' END,
                           CASE $3 WHEN 'failed' THEN now() END)";
        let insert = sqlx::query(sql).bind(id).bind(kind).bind(status);
        let insert = insert.bind(payload).bind(error).bind(root.id);
        insert.execute(app.db()).await.unwrap();
        id
    };
    let (export, import) = ("portability.export", "portability.import");
    let before = (numbers(&admin.plain).await, numbers(&admin.full).await);
    let of_space = json!({ "scope": "space", "space_id": uuid::Uuid::now_v7() });
    job(export, "queued", of_space.clone(), None).await;
    let running = job(export, "running", of_space.clone(), None).await;
    let failed = job(export, "failed", of_space, Some("zqx")).await;
    assert_eq!(numbers(&admin.plain).await, before.0);
    for by in [&admin.full, &admin.person] {
        let seen = numbers(by).await;
        assert_ne!(seen, before.1);
        let numbers = [&seen[0]["total"], &seen[0]["failed_last_24h"]];
        assert_eq!(numbers, [3, 1]);
        assert_eq!(seen[0]["expired_leases"], 1);
        assert_eq!(seen[0]["oldest_queued_age_seconds"], true);
    }

    // It waits for the export of a space, and then for one of the instance too.
    let whole = json!({ "scope": "instance" });
    let waits = job(export, "queued", whole.clone(), None).await;
    let path = format!("/jobs/{waits}");
    let waiting = async |by: &TestUser| json_of(&app, by, &path).await["waiting_for"].clone();
    assert_eq!(waiting(&admin.plain).await, Value::Null);
    let all = waiting(&admin.full).await;
    assert!(all.as_str().unwrap().contains(&running.to_string()));
    let other = job(export, "running", whole.clone(), None).await;
    let named = format!("{export} {other} (0% done)");
    assert_eq!(waiting(&admin.plain).await, named);

    // Why a job failed is not shown if it could be about a space, whatever it was.
    let shown = async |by: &TestUser, id: uuid::Uuid| {
        let one = json_of(&app, by, &format!("/jobs/{id}")).await;
        let console = json_of(&app, by, &format!("/admin/jobs/{id}")).await;
        assert_eq!(one["last_error"], console["last_error"]);
        let list = json_of(&app, by, "/admin/jobs?status=failed").await;
        let items = list["items"].as_array().unwrap();
        let listed = items.iter().find(|j| j["id"] == id.to_string()).unwrap();
        assert_eq!(listed, &console);
        console.to_string()
    };
    let project = json!({ "scope": "project", "project_ids": [] });
    for (kind, payload, hidden) in [
        (export, &whole, true),
        (
            import,
            &json!({ "import_id": Uuid::now_v7(), "scope": "project" }),
            true,
        ),
        (
            import,
            &json!({ "import_id": Uuid::now_v7(), "scope": "instance" }),
            true,
        ),
        (export, &project, false),
        ("test.other", &json!({}), false),
    ] {
        let mut told = Vec::new();
        for error in ["zqx: disk full", "zqx: the personal project of ada"] {
            let id = job(kind, "failed", payload.clone(), Some(error)).await;
            assert!(shown(&admin.full, id).await.contains(error));
            assert!(shown(&admin.person, id).await.contains(error));
            let seen = shown(&admin.plain, id).await;
            assert_eq!(!seen.contains("zqx"), hidden, "{kind}: {seen}");
            // (Times differ, also in how many digits they have.)
            let mut seen: Value = serde_json::from_str(&seen).unwrap();
            for its_own in ["id", "created_at", "run_at", "finished_at"] {
                assert!(seen[its_own].take().is_string(), "{its_own}");
            }
            told.push(seen);
            if hidden {
                let retry = format!("/admin/jobs/{id}/retry");
                done(&app, &admin.person, Method::POST, &retry, Value::Null).await;
            }
        }
        assert!(!hidden || told[0] == told[1], "{kind}: {told:?}");
    }

    // Nor does the log tell more. (Of the export of a space there is no entry for them.)
    for (id, action) in [(failed, "retry"), (failed, "cancel")] {
        let path = format!("/admin/jobs/{id}/{action}");
        done(&app, &admin.person, Method::POST, &path, Value::Null).await;
    }
    for (by, entries) in [(&admin.plain, 6), (&admin.full, 8)] {
        let log = json_of(&app, by, "/admin/audit?action=job.").await;
        assert_eq!(log["items"].as_array().unwrap().len(), entries, "{log}");
        assert_eq!(log.to_string().contains("zqx"), entries == 8, "{log}");
    }
}

/// Nor does the import of a space: every entry and the job say that it is one.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_import_of_a_space_leaves_no_trace(pool: PgPool) {
    let app = TestApp::new(pool);
    let (root, ada) = (app.admin("root").await, app.user("ada").await);
    space_of(&app, &ada).await;
    let own = export(&app, &ada, "/api/v1/me/space/export").await;
    let gone = sqlx::query("DELETE FROM projects WHERE kind = 'personal'");
    gone.execute(app.db()).await.unwrap();
    let admin = ways(&app, &root).await;
    let import = "/api/v1/projects/import";
    let numbers = async |by: &TestUser| {
        let log = json_of(&app, by, "/admin/audit?action=import.").await;
        let mut actions: Vec<_> = (log["items"].as_array().unwrap().iter())
            .map(|entry| entry["action"].as_str().unwrap().to_owned())
            .collect();
        actions.sort();
        let jobs = json_of(&app, by, "/admin/jobs?kind=portability.import").await;
        (actions, jobs["total"].as_u64().unwrap())
    };
    let start = async |id: Uuid| {
        let path = format!("/imports/{id}/apply");
        let started = send(&app, &admin.full, Method::POST, &path, json!({})).await;
        started.assert_status(202);
        started.json["job_id"].as_str().unwrap().to_owned()
    };
    let plan = upload(&app, &admin.full, import, own.clone()).await;
    let job = start(id(&plan.json)).await;
    let (path, console) = (format!("/jobs/{job}"), format!("/admin/jobs/{job}"));
    for action in ["cancel", "retry"] {
        let path = format!("{console}/{action}");
        let refused = send(&app, &admin.plain, Method::POST, &path, Value::Null).await;
        refused.assert_status(404);
        done(&app, &admin.full, Method::POST, &path, Value::Null).await;
    }
    run_jobs(&app).await;
    for path in [&path, &console] {
        assert_eq!(admin.get(&app, path).await, [404, 200, 200], "{path}");
    }
    assert_eq!(
        json_of(&app, &admin.full, &path).await["status"],
        "succeeded"
    );
    let other = upload(&app, &admin.full, import, own).await;
    let discard = format!("/imports/{}", id(&other.json));
    done(&app, &admin.full, Method::DELETE, &discard, Value::Null).await;

    assert_eq!(numbers(&admin.plain).await, (vec![], 0));
    let all = ["apply", "delete", "start", "upload", "upload"].map(|a| format!("import.{a}"));
    assert_eq!(numbers(&admin.full).await, (all.to_vec(), 1));
    for (by, entries) in [(&admin.plain, 0), (&admin.full, 2)] {
        let log = json_of(&app, by, "/admin/audit?action=job.").await;
        assert_eq!(log["items"].as_array().unwrap().len(), entries, "{log}");
    }

    // Of a project they read all of it.
    create_project(&app, &root, "DOC").await;
    let project = export(&app, &root, "/api/v1/projects/DOC/export").await;
    let plan = upload(&app, &admin.plain, import, project).await;
    let options = json!({ "project_key": "TWO", "user_mapping": { root.id.to_string(): root.id } });
    let path = format!("/imports/{}/apply", id(&plan.json));
    let started = send(&app, &admin.plain, Method::POST, &path, options).await;
    started.assert_status(202);
    let all = ["start", "upload"].map(|a| format!("import.{a}"));
    assert_eq!(numbers(&admin.plain).await, (all.to_vec(), 1));
}

/// A backup is imported with its spaces, whoever does it, but only those who may
/// know of them read whose they are.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_plan_of_an_import_says_that_it_leaves_out_spaces(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let ada = app.user("ada").await;
    space_of(&app, &ada).await;
    create_project(&app, &root, "DOC").await;
    let by = ways(&app, &root).await;
    let backup = export(&app, &by.person, "/api/v1/admin/export").await;
    for (by, included) in [(&by.plain, false), (&by.full, true)] {
        let list = json_of(&app, by, "/admin/jobs?kind=portability.export").await;
        let counts = &list["items"][0]["result"]["counts"];
        assert_eq!(counts["projects"], 1, "{list}");
        assert_eq!(counts["sealed_spaces"].is_number(), included, "{list}");
    }
    // The space is here already, which is a warning.
    let import = "/api/v1/admin/import";
    let plan = upload(&app, &by.plain, import, backup).await;
    plan.assert_status(201);
    let about = |text: &str| text.contains("space_") || text.contains("the personal project");
    let path = format!("/imports/{}", id(&plan.json));
    let again = json_of(&app, &by.plain, &path).await;
    for plan in [&plan.json, &again] {
        assert_eq!(plan["personal_spaces_included"], false);
        assert_eq!(plan["spaces"], json!([]));
        assert!(!about(&plan.to_string()), "{plan}");
        assert!(plan["counts"].get("sealed_spaces").is_none(), "{plan}");
    }
    let all = json_of(&app, &by.full, &path).await;
    assert_eq!(all["personal_spaces_included"], true);
    assert_eq!(all["spaces"][0]["owner"], "ada");
    assert!(about(&all["warnings"].to_string()), "{all}");

    let options = json!({ "project_key": "NEW" });
    let path = format!("{path}/apply");
    let started = send(&app, &by.plain, Method::POST, &path, options).await;
    started.assert_status(202);
    run_jobs(&app).await;
    let path = format!("/jobs/{}", started.json["job_id"].as_str().unwrap());
    let result = json_of(&app, &by.plain, &path).await["result"].clone();
    assert_eq!(result["personal_spaces_included"], false);
    assert!(result.get("spaces").is_none() && !about(&result.to_string()));
    let result = json_of(&app, &by.full, &path).await["result"].clone();
    assert_eq!(result["spaces"], 0);
    assert!(about(&result.to_string()), "{result}");
    let log = "/admin/audit?action=import.apply";
    let seen = json_of(&app, &by.plain, log).await["items"][0]["data"].clone();
    let told = seen.to_string().to_lowercase();
    assert!(
        !told.contains("space") && !told.contains("personal"),
        "{told}"
    );
    let seen = json_of(&app, &by.full, log).await["items"][0]["data"].clone();
    assert_eq!(seen["in_personal_spaces"], json!({ "imported": 0 }));

    // The archive of one space is not for such a token at all.
    let own = export(&app, &ada, "/api/v1/me/space/export").await;
    let import = "/api/v1/projects/import";
    let refused = upload(&app, &by.plain, import, own.clone()).await;
    refused.assert_status(403);
    let taken = upload(&app, &by.full, import, own).await;
    taken.assert_status(201);
    let path = format!("/imports/{}", id(&taken.json));
    assert_eq!(by.get(&app, &path).await, [403, 200, 200]);
    // Nor can it throw away what it cannot read.
    let refused = send(&app, &by.plain, Method::DELETE, &path, Value::Null).await;
    refused.assert_status(403);
    assert_eq!(by.get(&app, &path).await, [403, 200, 200]);
    for (by, uploads) in [(&by.plain, 1), (&by.full, 2)] {
        let log = json_of(&app, by, "/admin/audit?action=import.upload").await;
        assert_eq!(log["items"].as_array().unwrap().len(), uploads);
    }
}

/// The files of a text: those that the reader cannot open are named, and no more.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_text_comes_with_the_files_that_its_reader_can_open(pool: PgPool) {
    let app = TestApp::new(pool);
    let (ada, bob) = (app.user("ada").await, app.user("bob").await);
    create_project(&app, &ada, "DOC").await;
    add_member(&app, "DOC", &ada, &bob, "member").await;
    let space = space_of(&app, &ada).await;
    let by = ways(&app, &ada).await;
    let plan = upload_bytes(&app, &ada, "DOC", b"plan".to_vec()).await;
    let private = upload_bytes(&app, &ada, &space, b"private".to_vec()).await;
    page(&app, &ada, &space, &Value::Null, &link(private)).await;
    let gone = Uuid::from_u128(7);
    let text = [plan, private, gone, plan].map(link).join("\n");
    let there = |id: Uuid, size: usize| {
        json!({ "id": id, "available": true, "name": "a", "media_type": "text/plain",
            "size_bytes": size, "inline": false, "content_url": format!("/api/v1/attachments/{id}/content") })
    };
    let missing = |id: Uuid| json!({ "id": id, "available": false });
    let full = json!([there(plan, 4), there(private, 7), missing(gone)]);
    let limited = json!([there(plan, 4), missing(private), missing(gone)]);
    let check = |answer: &Value, expected: &Value, what: &str| {
        assert_eq!(answer["attachments"], *expected, "{what}: {answer}");
        assert_eq!(answer["attachments_complete"], true, "{what}");
    };

    // In what is made and changed, and in the version that came too late.
    let first = page(&app, &ada, "DOC", &Value::Null, "").await;
    check(&first, &json!([]), "none");
    let doc = edit(&app, &ada, &first, &text).await;
    check(&doc, &full, "edit");
    let stale = json!({ "version": 1, "body": "x" });
    let path = format!("/pages/{}", id(&doc));
    let late = send(&app, &ada, Method::PATCH, &path, stale).await;
    late.assert_status(409);
    check(&late.json["current"], &full, "conflict");
    let what = json!({ "summary": "s", "description": text });
    let issue = create_issue(&app, &ada, "DOC", what).await;
    check(&issue, &full, "issue");
    let ticket = format!("/issues/{}", issue["key"].as_str().unwrap());
    let change = json!({ "priority": "high" });
    let changed = done(&app, &by.plain, Method::PATCH, &ticket, change).await;
    check(&changed.json, &limited, "a change of something else");
    let stale = json!({ "summary": "t", "expected_updated_at": issue["created_at"] });
    let late = send(&app, &ada, Method::PATCH, &ticket, stale).await;
    late.assert_status(409);
    check(&late.json["current"], &full, "conflict of a ticket");
    let comments = format!("{ticket}/comments");
    let new = json!({ "body": text });
    let said = done(&app, &ada, Method::POST, &comments, new).await.json;
    check(&said, &full, "comment");
    let change = json!({ "body": format!("{text} ") });
    let one = format!("{comments}/{}", id(&said));
    let changed = done(&app, &ada, Method::PATCH, &one, change).await;
    check(&changed.json, &full, "comment changed");

    // Reading, each way.
    let resolve = format!(
        "/pages/resolve?path=/p/{}",
        doc["short_id"].as_str().unwrap()
    );
    let version = format!("{path}/versions/2");
    let activity = format!("{ticket}/activity");
    for path in [&path, &resolve, &version, &ticket, &comments, &activity] {
        for (by, expected) in [
            (&by.plain, &limited),
            (&by.full, &full),
            (&by.person, &full),
            (&bob, &limited),
        ] {
            let answer = json_of(&app, by, path).await;
            // (The comment is the last that happened.)
            let items = answer["items"].as_array();
            let answer = items.and_then(|all| all.last()).unwrap_or(&answer);
            check(answer, expected, path);
        }
    }
    // Lists of tickets do not say anything about files.
    for query in ["", "?include=description"] {
        let list = json_of(&app, &ada, &format!("/projects/DOC/issues{query}")).await;
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert!(!list.to_string().contains("attachments_complete"), "{list}");
    }
}

/// No answer has a list without an end, and one that ends early says so.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_list_of_files_has_an_end(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    create_project(&app, &ada, "DOC").await;
    let many = |n: u128| {
        (1..=n)
            .map(|n| link(Uuid::from_u128(n)))
            .collect::<String>()
    };
    let listed = |answer: &Value| {
        let files = answer["attachments"].as_array().unwrap().len();
        (files, answer["attachments_complete"].as_bool().unwrap())
    };
    for (files, expected) in [(200, (200, true)), (201, (200, false))] {
        let page = page(&app, &ada, "DOC", &Value::Null, &many(files)).await;
        assert_eq!(listed(&page), expected);
        assert_eq!(page["attachments"][199]["id"], json!(Uuid::from_u128(200)));
    }
    let issue = create_issue(&app, &ada, "DOC", json!({ "summary": "s" })).await;
    for files in [200, 200, 200, 200, 150, 100, 0, 1] {
        comment(&app, &ada, &issue, &format!("x{}", many(files))).await;
    }
    let path = format!("/issues/{}/comments", issue["key"].as_str().unwrap());
    let list = json_of(&app, &ada, &path).await;
    let all: Vec<_> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(listed)
        .collect();
    let full = (200, true);
    let last = [(150, true), (50, false), (0, true), (0, false)];
    assert_eq!(all, [&[full; 4][..], &last].concat());
}
