// SPDX-License-Identifier: MPL-2.0

//! Personal spaces in archives: a backup has them, but shows nothing of what is
//! in them, and brings them back to their owners only.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod portability_support;
mod work_support;

use std::{collections::BTreeMap, time::Duration};

use attachment_support::{comment, count, done, edit, id, link, page, send, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestUser};
use oxidocket::{config::Config, crypto::SecretKey};
use portability_support::{
    apply_import, assert_same, comparable, drop_instance, export, files_of_texts, fresh_instance,
    rehash, repack, run_jobs, unpack, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{add_member, create_issue, team};

const INSTANCE: &str = "/api/v1/admin/export";
/// With what people sign on with.
const WHOLE: &str = "/api/v1/admin/export?include_password_hashes=true";
const RESTORE: &str = "/api/v1/admin/import";
const OWN: &str = "/api/v1/me/space/export";
const IMPORT: &str = "/api/v1/projects/import";
const SEALED: &str = "sealed_spaces.ndjson";

async fn get(app: &TestApp, by: &TestUser, path: &str) -> Value {
    done(app, by, Method::GET, path, Value::Null).await.json
}

async fn space(app: &TestApp, by: &TestUser, new: Value) -> Uuid {
    id(&done(app, by, Method::POST, "/me/space", new).await.json)
}

/// Whether this person can open the page, and as what.
async fn sees(app: &TestApp, who: &TestUser, page: &Value) -> bool {
    let path = format!("/pages/{}", id(page));
    let res = send(app, who, Method::GET, &path, Value::Null).await;
    assert!([200, 404].contains(&res.status.as_u16()), "{}", res.text());
    res.status == 200
}

struct World {
    root: TestUser,
    ada: TestUser,
    bob: TestUser,
    carol: TestUser,
    /// Ada's, shared with Bob, who can write, and Carol, who can read.
    space: Uuid,
    page: Value,
    file: Uuid,
    bytes: Vec<u8>,
    /// Carol's, which everyone can read.
    open: Uuid,
}

const SECRETS: [&str; 6] = [
    "privatename",
    "zq-title",
    "zq-body",
    "zq-old",
    "zq-trash",
    "zq-carol",
];

async fn world(app: &TestApp) -> World {
    let root = app.admin("root").await;
    let [ada, bob, carol, dave] = [
        app.user("ada").await,
        app.user("bob").await,
        app.user("carol").await,
        app.user("dave").await,
    ];
    let space_id = space(app, &ada, json!({ "name": "privatename" })).await;
    let key = space_id.to_string();
    add_member(app, &key, &ada, &bob, "member").await;
    add_member(app, &key, &ada, &carol, "viewer").await;
    let bytes: Vec<u8> = (b"\x89PNG\r\n\x1a\n".iter().copied())
        .chain((0..3_u32 << 19).map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8))
        .collect();
    let file = upload_bytes(app, &ada, &key, bytes.clone()).await;
    let text = format!("zq-old ada@example.com {}", link(file));
    let first = page(app, &ada, &key, &Value::Null, &text).await;
    let short = first["short_id"].as_str().unwrap();
    let mut now = first.clone();
    for n in 0..2 {
        let body = format!("zq-body {n} [self](/p/{short}) {}", link(file));
        now = edit(app, &bob, &now, &body).await;
    }
    let title = json!({ "version": now["version"], "title": "zq-title" });
    let path = format!("/pages/{}", id(&now));
    let now = done(app, &ada, Method::PATCH, &path, title).await.json;
    let gone = page(app, &bob, &key, &now, "zq-trash").await;
    let path = format!("/pages/{}", id(&gone));
    done(app, &ada, Method::DELETE, &path, Value::Null).await;

    // A page of the space goes to a project, with a copy of the file.
    let ops = team(app, "OPS").await;
    add_member(app, "OPS", &ops.admin, &ada, "member").await;
    let guest = page(app, &ada, &key, &Value::Null, &link(file)).await;
    let path = format!("/pages/{}/move", id(&guest));
    let to = json!({ "project": "OPS", "parent_id": null });
    done(app, &ada, Method::POST, &path, to).await;

    let open = space(app, &carol, json!({ "visibility": "internal" })).await;
    page(app, &carol, &open.to_string(), &Value::Null, "zq-carol").await;
    // Dave leaves, and his space stays.
    let left = space(app, &dave, json!({ "name": "leftover" })).await;
    page(app, &dave, &left.to_string(), &Value::Null, "of dave").await;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(dave.id)
        .execute(app.db())
        .await
        .unwrap();
    World {
        root,
        ada,
        bob,
        carol,
        space: space_id,
        page: now,
        file,
        bytes,
        open,
    }
}

fn members(archive: &[u8]) -> BTreeMap<String, Vec<u8>> {
    unpack(archive).into_iter().collect()
}

/// The archive with the lines of a file changed, and right hashes.
fn altered(archive: &[u8], file: &str, change: impl Fn(&mut Vec<Value>)) -> Vec<u8> {
    let mut all = unpack(archive);
    for (name, data) in &mut all {
        if name == file {
            let mut rows: Vec<Value> = (data.split(|b| *b == b'\n'))
                .filter(|l| !l.is_empty())
                .map(|l| serde_json::from_slice(l).unwrap())
                .collect();
            change(&mut rows);
            *data = rows
                .iter()
                .flat_map(|r| format!("{r}\n").into_bytes())
                .collect();
        }
    }
    rehash(&mut all);
    repack(&all)
}

fn codes(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].as_str().unwrap())
        .filter(|c| c.contains("space"))
        .collect()
}

/// `(owner, whether it is imported)` of each space of a plan.
fn spaces_of(plan: &Value) -> Vec<(Option<&str>, bool)> {
    let mut all: Vec<_> = (plan["spaces"].as_array().unwrap().iter())
        .map(|s| (s["owner"].as_str(), s["imported"].as_bool().unwrap()))
        .collect();
    all.sort_unstable();
    all
}

async fn plan(app: &TestApp, by: &TestUser, path: &str, archive: Vec<u8>) -> Value {
    let res = upload(app, by, path, archive).await;
    res.assert_status(201);
    res.json.clone()
}

/// The messages of a plan never tell more than whose space it is.
#[track_caller]
fn assert_silent(what: &str) {
    for secret in SECRETS {
        assert!(!what.contains(secret), "{secret} in {what}");
    }
}

async fn other_instance(pool: &PgPool, key: u8) -> (TestApp, String) {
    let (b, name) = fresh_instance(pool).await;
    let mut config = Config::for_tests("postgres://unused");
    config.secret_key = SecretKey::from_bytes([key; 32]);
    (TestApp::with_config(b.db().clone(), config), name)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_backup_brings_spaces_back_and_shows_nothing_of_them(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    // With the passwords: a space is bound to how people sign on, and without
    // them, they sign on in another way after the import.
    let first = export(&a, &w.root, WHOLE).await;
    assert_eq!(
        comparable(&first)[SEALED],
        comparable(&export(&a, &w.root, WHOLE).await)[SEALED],
        "exporting twice gives the same"
    );
    // What the administrator can see: whose they are, and how much it is.
    for (name, data) in unpack(&first) {
        assert_silent(&format!("{name} {}", String::from_utf8_lossy(&data)));
        if name != SEALED {
            let text = String::from_utf8_lossy(&data);
            for id in [
                w.space.to_string(),
                w.open.to_string(),
                id(&w.page).to_string(),
            ] {
                assert!(!text.contains(&id), "{id} in {name}");
            }
        }
    }
    let sealed = members(&first).remove(SEALED).unwrap();
    let rows: Vec<Value> = (sealed.split(|b| *b == b'\n'))
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    let fields: Vec<&String> = rows[0].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["data", "last", "owner_id", "seq", "space_id"]);

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let p = plan(&b, &importer, RESTORE, first.clone()).await;
    assert_eq!(p["errors"], json!([]), "{p}");
    assert_silent(&p.to_string());
    let all = [(None, true), (Some("ada"), true), (Some("carol"), true)];
    assert_eq!(spaces_of(&p), all);
    assert_eq!(codes(&p["warnings"]), Vec::<&str>::new());
    let result = apply_import(&b, &importer, p["id"].as_str().unwrap(), json!({})).await;
    assert_silent(&result.to_string());
    assert_eq!(result["spaces"], 3);
    let second = export(&b, &importer, WHOLE).await;
    assert_eq!(
        members(&second)[SEALED],
        sealed,
        "the same bytes come out again"
    );
    for file in [
        "pages.ndjson",
        "attachments.ndjson",
        "attachment_data.ndjson",
    ] {
        assert_eq!(members(&second)[file], members(&first)[file], "{file}");
    }

    assert_eq!(files_of_texts(&b).await, files_of_texts(&a).await);

    // Everything is as before, for everyone.
    let as_b = async |u: &TestUser| b.key_with(u, &[], &["spaces.include"]).await;
    let (ada, bob, carol) = (as_b(&w.ada).await, as_b(&w.bob).await, as_b(&w.carol).await);
    let mine = get(&b, &ada, "/me/space").await;
    assert_eq!(mine["name"], "privatename");
    assert_eq!(mine["visibility"], "private");
    let path = format!("/pages/{}", id(&w.page));
    assert_eq!(get(&b, &ada, &path).await["body"], w.page["body"]);
    assert!(sees(&b, &bob, &w.page).await && sees(&b, &carol, &w.page).await);
    assert!(!sees(&b, &importer, &w.page).await, "not the administrator");
    edit(&b, &bob, &get(&b, &bob, &path).await, "bob can write").await;
    let path = format!("/attachments/{}/content", w.file);
    let file = done(&b, &ada, Method::GET, &path, Value::Null).await;
    assert_eq!(file.bytes, w.bytes);
    assert_eq!(file.header("content-type"), Some("image/png"));
    assert_eq!(
        count(b.db(), "attachment_contents").await,
        1,
        "the project and the space share it"
    );
    assert_eq!(
        count(b.db(), "attachments WHERE media_type = 'image/png'").await,
        count(b.db(), "attachments").await
    );
    let log = "audit_log WHERE action = 'space.import'";
    assert_eq!(count(b.db(), log).await, 3);
    let owned = format!("{log} AND space_owner_id = '{}'", w.ada.id);
    assert_eq!(count(b.db(), &owned).await, 1);
    let log = get(&b, &importer, "/admin/audit?action=space.import").await;
    let said: Vec<&str> = (log["items"].as_array().unwrap().iter())
        .map(|e| e["summary"].as_str().unwrap())
        .collect();
    assert!(
        said.contains(&"importer imported ada's personal project"),
        "{said:?}"
    );
    // Those whose space came back are told who did it, and nobody else.
    assert_eq!(count(b.db(), "notifications").await, 2);
    for who in [&ada, &carol] {
        let inbox = get(&b, who, "/notifications").await;
        assert_eq!(
            inbox["items"][0]["reasons"],
            json!(["space_imported"]),
            "{inbox}"
        );
        assert_eq!(inbox["items"][0]["actor"]["username"], "importer");
    }
    let entries: Vec<String> =
        sqlx::query_scalar("SELECT data::text FROM audit_log UNION ALL SELECT result::text FROM portability_archives WHERE result IS NOT NULL UNION ALL SELECT analysis::text FROM portability_archives WHERE analysis IS NOT NULL")
            .fetch_all(b.db())
            .await
            .unwrap();
    assert_silent(&entries.join("\n"));
    drop_instance(&pool, b, &db_b).await;
}

/// A page can name a file of another project or space, which comes earlier or
/// later in the archive. If the page moves there one day, it uses that file.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_remembers_which_pages_name_files_elsewhere(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let (ada, carol) = (a.user("ada").await, a.user("carol").await);
    let ops = team(&a, "OPS").await;
    let mut homes = vec![("OPS".to_owned(), &ops.admin)];
    for who in [&ada, &carol] {
        add_member(&a, "OPS", &ops.admin, who, "admin").await;
        homes.push((space(&a, who, json!({})).await.to_string(), who));
    }
    // A file that is not there is none of them, neither before nor after.
    let mut text = link(Uuid::now_v7());
    for (home, who) in &homes {
        let file = upload_bytes(&a, who, home, home.clone().into_bytes()).await;
        page(&a, who, home, &Value::Null, &link(file)).await;
        text = format!("{text} {}", link(file));
    }
    let mut pages = Vec::new();
    for (home, who) in &homes {
        let first = page(&a, who, home, &Value::Null, &text).await;
        pages.push(edit(&a, who, &first, &format!("{text}.")).await);
    }
    let what = json!({ "summary": "s", "description": text });
    let issue = create_issue(&a, &ops.admin, "OPS", what).await;
    comment(&a, &ops.admin, &issue, &text).await;
    let before = files_of_texts(&a).await;
    // Each of the pages and its two versions names two files elsewhere.
    let names = |rows: &[String]| rows.iter().filter(|r| r.starts_with("names")).count();
    assert_eq!(names(&before), 3 * 3 * 2);

    let archive = export(&a, &root, WHOLE).await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let p = plan(&b, &importer, RESTORE, archive).await;
    apply_import(&b, &importer, p["id"].as_str().unwrap(), json!({})).await;
    assert_eq!(files_of_texts(&b).await, before);

    let member = b.key_with(&ada, &[], &["spaces.include"]).await;
    let path = format!("/pages/{}/move", id(&pages[0]));
    let to = json!({ "project": homes[1].0, "parent_id": null });
    done(&b, &member, Method::POST, &path, to).await;
    let uses = format!("uses pages {}", id(&pages[0]));
    let rows = files_of_texts(&b).await;
    let used = rows.iter().filter(|r| r.starts_with(&uses)).count();
    assert_eq!(
        used, 2,
        "a copy of the file of OPS, and the one that is there"
    );
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn another_key_does_not_open_them_and_the_dry_run_says_so(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let archive = export(&a, &w.root, INSTANCE).await;
    let (b, db_b) = other_instance(&pool, 77).await;
    let importer = b.admin("importer").await;
    let p = plan(&b, &importer, RESTORE, archive.clone()).await;
    assert_eq!(p["errors"], json!([]), "the rest can be imported");
    let none = [(None, false), (Some("ada"), false), (Some("carol"), false)];
    assert_eq!(spaces_of(&p), none);
    // One warning: how many, why and what to do. Not whose.
    assert_eq!(codes(&p["warnings"]), ["space_other_key"]);
    let warning = (p["warnings"].as_array().unwrap().iter())
        .find(|f| f["code"] == "space_other_key")
        .unwrap();
    assert_eq!(warning["count"], 3);
    let said = warning["message"].as_str().unwrap();
    assert!(
        said.starts_with("3 personal projects are left out"),
        "{said}"
    );
    assert!(said.contains("OXIDOCKET_SECRET_KEY") && said.contains("ask their owners"));
    assert!(!said.contains("ada") && !said.contains("carol"), "{said}");
    // A token that is not told of it has not seen it, and is not told by a refusal.
    let id = p["id"].as_str().unwrap();
    let path = format!("/imports/{id}");
    let plain = b
        .key_with(&importer, &["read", "write", "admin"], &[])
        .await;
    let seen = get(&b, &plain, &path).await;
    assert_eq!(codes(&seen["warnings"]), [] as [&str; 0]);
    let apply = async |by| {
        let apply = b.post(&format!("/api/v1{path}/apply")).token(by);
        apply.json(json!({})).send().await
    };
    let refused = apply(&importer).await;
    refused.assert_status(409);
    let detail = refused.json["detail"].as_str().unwrap();
    assert!(detail.starts_with("There are new warnings"), "{detail}");
    assert_eq!(
        codes(&get(&b, &importer, &path).await["warnings"]),
        ["space_other_key"]
    );
    let result = apply_import(&b, &importer, id, json!({})).await;
    assert_eq!(result["spaces"], 0);
    assert_eq!(count(b.db(), "projects WHERE kind = 'personal'").await, 0);
    assert_eq!(count(b.db(), "projects").await, 1);
    let own = upload(&b, &plain, RESTORE, archive).await;
    let its = own.json["id"].as_str().unwrap();
    apply_import(&b, &plain, its, json!({ "project_key": "NEW" })).await;
    drop_instance(&pool, b, &db_b).await;
}

/// Nobody but the owner gets a space, however the archive or the options are
/// changed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_is_no_way_into_a_space(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let archive = export(&a, &w.root, INSTANCE).await;
    // Where it comes from, they are all there.
    let p = plan(&a, &w.root, RESTORE, archive.clone()).await;
    assert_eq!(codes(&p["warnings"]), ["space_exists"; 3]);
    assert!(spaces_of(&p).iter().all(|s| !s.1));

    let (b, db_b) = fresh_instance(&pool).await;
    let mallory = b.admin("mallory").await;
    let ada = json!(w.ada.id);
    // The account in the archive gets the administrator's sign-on.
    let changes: [(&str, &str, Value); 4] = [
        ("users.ndjson", "email", json!("mallory@example.com")),
        ("users.ndjson", "username", json!("ada2")),
        (SEALED, "owner_id", json!(w.bob.id)),
        (SEALED, "owner_id", Value::Null),
    ];
    for (file, field, value) in changes {
        let archive = altered(&archive, file, |rows| {
            let of = if file == SEALED { "owner_id" } else { "id" };
            for r in rows.iter_mut().filter(|r| r[of] == ada) {
                r[field] = value.clone();
            }
        });
        let p = plan(&b, &mallory, RESTORE, archive).await;
        assert!(
            codes(&p["errors"]).contains(&"space_damaged"),
            "{file} {field}: {}",
            p["errors"]
        );
        assert_eq!(p["ready"], false);
        assert!(!spaces_of(&p).contains(&(Some("ada"), true)));
        assert_silent(&p.to_string());
    }
    // Someone who can read it, as well.
    let bob_changed = altered(&archive, "users.ndjson", |rows| {
        for r in rows.iter_mut().filter(|r| r["id"] == json!(w.bob.id)) {
            r["email"] = json!("mallory2@example.com");
        }
    });
    let p = plan(&b, &mallory, RESTORE, bob_changed.clone()).await;
    assert_eq!(codes(&p["errors"]), ["space_damaged"]);
    // A token without spaces is told that something is wrong, and not that it is about one.
    let failed = "UPDATE portability_archives SET failure = $1";
    let failure = json!({ "at": "2026-01-02T03:04:05Z", "job_id": null, "permanent": true,
        "message": "history.ndjson: zqx", "file": "zqx", "line": 7, "record": "zqx" });
    sqlx::query(failed)
        .bind(failure)
        .execute(b.db())
        .await
        .unwrap();
    let plain = b.key_with(&mallory, &["read", "write", "admin"], &[]).await;
    let seen = plan(&b, &plain, RESTORE, bob_changed).await;
    assert_eq!(seen["errors"][0]["code"], "not_shown", "{seen}");
    assert_eq!(seen["errors"].as_array().unwrap().len(), 1);
    assert_eq!(seen["ready"], false);
    let told = seen["errors"].to_string().to_lowercase();
    assert!(
        !told.contains("space") && !told.contains("personal"),
        "{told}"
    );
    let path = format!("/imports/{}", p["id"].as_str().unwrap());
    let seen = done(&b, &plain, Method::GET, &path, Value::Null).await.json;
    let failure = &seen["last_failure"];
    assert!(failure["message"].is_string(), "{seen}");
    assert!(!seen.to_string().contains("zqx"), "{seen}");
    let seen = done(&b, &mallory, Method::GET, &path, Value::Null)
        .await
        .json;
    assert_eq!(seen["last_failure"]["record"], "zqx");
    // Blocks moved, repeated or left out.
    let edits: [fn(&mut Vec<Value>); 4] = [
        |rows| rows.swap(0, 1),
        |rows| drop(rows.remove(0)),
        |rows| rows.push(rows[0].clone()),
        |rows| rows.retain(|r| r["last"] == json!(false)),
    ];
    for change in edits {
        let p = plan(&b, &mallory, RESTORE, altered(&archive, SEALED, change)).await;
        assert!(codes(&p["errors"]).contains(&"space_damaged"), "{p}");
    }

    // The owner is mapped to someone else, or merged with them.
    let p = plan(&b, &mallory, RESTORE, archive.clone()).await;
    let import = p["id"].as_str().unwrap();
    let map = json!({ "user_mapping": { w.ada.id.to_string(): mallory.id } });
    let path = format!("/imports/{import}/plan");
    let mapped = done(&b, &mallory, Method::POST, &path, map).await.json;
    assert!(codes(&mapped["warnings"]).contains(&"space_owner_differs"));
    assert!(spaces_of(&mapped).contains(&(Some("ada"), false)));
    // Or one of those it is shared with.
    let map = json!({ "user_mapping": { w.bob.id.to_string(): mallory.id } });
    let mapped = done(&b, &mallory, Method::POST, &path, map.clone()).await;
    assert_eq!(mapped.json["errors"], json!([]));
    assert_eq!(codes(&mapped.json["warnings"]), ["space_unshared"]);
    apply_import(&b, &mallory, import, map).await;
    assert!(!sees(&b, &mallory, &w.page).await);
    let shared = format!("project_members WHERE project_id = '{}'", w.space);
    assert_eq!(count(b.db(), &shared).await, 1, "with Carol only");
    let ada_b = b.key_with(&w.ada, &[], &["spaces.include"]).await;
    assert!(sees(&b, &ada_b, &w.page).await);
    drop_instance(&pool, b, &db_b).await;

    // Plain ones, or sealed ones in other archives, are refused.
    let own = export(&a, &w.ada, OWN).await;
    let line = members(&own).remove("spaces.ndjson").unwrap();
    let plain = altered(&archive, "spaces.ndjson", |rows| {
        rows.push(serde_json::from_slice(&line).unwrap());
    });
    let res = upload(&a, &w.root, RESTORE, plain).await;
    res.assert_status(422);
    assert!(res.text().contains("must be sealed"), "{}", res.text());
    let project = export(&a, &w.root, "/api/v1/projects/OPS/export").await;
    for (file, archive) in [("spaces.ndjson", &own), (SEALED, &archive)] {
        let mut all = unpack(&project);
        all.retain(|m| m.0 != file);
        let data = members(archive)[file].clone();
        // In the order of the format.
        let after = if file == SEALED {
            all.len()
        } else {
            1 + all.iter().position(|m| m.0 == "projects.ndjson").unwrap()
        };
        all.insert(after, (file.to_owned(), data));
        let mut manifest: Value = serde_json::from_slice(&all[0].1).unwrap();
        manifest["files"][file] = json!({ "bytes": 0, "records": 0, "sha256": "" });
        all[0].1 = serde_json::to_vec(&manifest).unwrap();
        rehash(&mut all);
        let res = upload(&a, &w.root, IMPORT, repack(&all)).await;
        res.assert_status(422);
        assert!(res.text().contains("personal projects"), "{}", res.text());
    }
}

/// The archive without anything but these accounts, after `change`.
fn only_accounts(archive: &[u8], ids: &[Uuid], change: impl Fn(&mut Value)) -> Vec<u8> {
    let mut all = unpack(archive);
    for (name, data) in &mut all {
        if name != "users.ndjson" && name != "manifest.json" {
            data.clear();
        }
    }
    rehash(&mut all);
    altered(&repack(&all), "users.ndjson", |rows| {
        rows.retain(|r| ids.iter().any(|id| r["id"] == json!(id)));
        rows.iter_mut().for_each(&change);
    })
}

/// Whoever writes an archive chooses the ids in it, and the passwords. So an
/// account that came with one is not the owner's because it has their id.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_account_from_another_import_gets_no_space(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let archive = export(&a, &w.root, WHOLE).await;
    let import = async |b: &TestApp, by: &TestUser, archive: Vec<u8>| {
        let p = plan(b, by, RESTORE, archive).await;
        assert_eq!(p["errors"], json!([]), "{p}");
        apply_import(b, by, p["id"].as_str().unwrap(), json!({})).await;
        p
    };
    let ways: [fn(&mut Value); 3] = [
        |u| u["email"] = json!("mallory2@example.com"),
        |u| {
            u["account"]["password_hash"] =
                json!("$argon2id$v=19$m=19456,t=2,p=1$bWFsbG9yeQ$bWFsbG9yeW1hbGxvcnk");
        },
        |u| {
            u["auth_source"] = json!("oidc");
            u["external_id"] = json!("mallory");
        },
    ];
    for (n, change) in ways.into_iter().enumerate() {
        // The owner, or someone it is shared with.
        for reader in [false, true] {
            let who = if reader { &w.bob } else { &w.ada };
            let (b, db_b) = fresh_instance(&pool).await;
            let mallory = b.admin("mallory").await;
            let forged = only_accounts(&archive, &[who.id], change);
            import(&b, &mallory, forged).await;
            let p = import(&b, &mallory, archive.clone()).await;
            let why = if reader {
                "space_unshared"
            } else {
                "space_account_differs"
            };
            let mut about = codes(&p["warnings"]);
            about.retain(|c| c.starts_with("space"));
            assert_eq!(about, [why], "{n}: {p}");
            assert!(spaces_of(&p).contains(&(Some("ada"), reader)));
            assert!(spaces_of(&p).contains(&(Some("carol"), true)));
            assert_silent(&p.to_string());
            let theirs = b.key_with(who, &[], &["spaces.include"]).await;
            assert!(!sees(&b, &theirs, &w.page).await, "{n}");
            let carol = b.key_with(&w.carol, &[], &["spaces.include"]).await;
            assert_eq!(sees(&b, &carol, &w.page).await, reader);
            drop_instance(&pool, b, &db_b).await;
        }
    }

    // The accounts as they were, imported first: the spaces are theirs.
    let (b, db_b) = fresh_instance(&pool).await;
    let root = b.admin("importer").await;
    let everyone = [w.ada.id, w.bob.id, w.carol.id];
    import(&b, &root, only_accounts(&archive, &everyone, |_| ())).await;
    let p = import(&b, &root, archive.clone()).await;
    let left_out = codes(&p["warnings"]).iter().any(|c| c.starts_with("space"));
    assert!(!left_out, "{p}");
    for who in [&w.ada, &w.bob, &w.carol] {
        let who = b.key_with(who, &[], &["spaces.include"]).await;
        assert!(sees(&b, &who, &w.page).await);
    }
    drop_instance(&pool, b, &db_b).await;

    // Where the accounts were made, a new password changes nothing.
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(w.space)
        .execute(a.db())
        .await
        .unwrap();
    sqlx::query("UPDATE users SET password_hash = 'another' WHERE id = ANY($1)")
        .bind(&everyone[..])
        .execute(a.db())
        .await
        .unwrap();
    let map = json!({ "project_keys": { "OPS": "OPS2" } });
    let p = plan(&a, &w.root, RESTORE, archive.clone()).await;
    assert!(spaces_of(&p).contains(&(Some("ada"), true)), "{p}");
    apply_import(&a, &w.root, p["id"].as_str().unwrap(), map).await;
    assert!(sees(&a, &w.ada, &w.page).await && sees(&a, &w.bob, &w.page).await);

    // But not once the account is gone, and an import brings it back.
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(w.space)
        .execute(a.db())
        .await
        .unwrap();
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(w.ada.id)
        .execute(a.db())
        .await
        .unwrap();
    import(&a, &w.root, only_accounts(&archive, &[w.ada.id], ways[1])).await;
    let map = json!({ "project_keys": { "OPS": "OPS3" } });
    let p = plan(&a, &w.root, RESTORE, archive).await;
    assert!(
        codes(&p["warnings"]).contains(&"space_account_differs"),
        "{p}"
    );
    apply_import(&a, &w.root, p["id"].as_str().unwrap(), map).await;
    let ada = a.key_with(&w.ada, &[], &["spaces.include"]).await;
    assert!(!sees(&a, &ada, &w.page).await);
}

/// The accounts are compared when the archive is applied, whatever the plan said.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_account_imported_after_the_plan_gets_no_space(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let archive = export(&a, &w.root, WHOLE).await;
    let forged = only_accounts(&archive, &[w.ada.id], |u| {
        u["account"]["password_hash"] = json!("another");
    });
    let (b, db_b) = fresh_instance(&pool).await;
    let mallory = b.admin("mallory").await;
    let genuine = plan(&b, &mallory, RESTORE, archive).await;
    assert!(spaces_of(&genuine).contains(&(Some("ada"), true)));
    let p = plan(&b, &mallory, RESTORE, forged).await;
    for p in [p, genuine] {
        let path = format!("/api/v1/imports/{}/apply", p["id"].as_str().unwrap());
        b.post(&path).token(&mallory).json(json!({})).send().await;
        run_jobs(&b).await;
    }
    let here = format!("users WHERE id = '{}' AND imported", w.ada.id);
    assert_eq!(count(b.db(), &here).await, 1);
    let ada = b.key_with(&w.ada, &[], &["spaces.include"]).await;
    assert!(!sees(&b, &ada, &w.page).await);
    drop_instance(&pool, b, &db_b).await;
}

/// What a space holds is nowhere else in the archive: it would be written twice.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_plan_notices_the_id_of_a_space_elsewhere(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let archive = export(&a, &w.root, INSTANCE).await;
    let twice = altered(&archive, "projects.ndjson", |rows| {
        let mut row = rows[0].clone();
        row["id"] = json!(w.space);
        row["key"] = json!("TWICE");
        rows.push(row);
    });
    let (b, db_b) = fresh_instance(&pool).await;
    let root = b.admin("importer").await;
    let p = plan(&b, &root, RESTORE, twice).await;
    assert!(codes(&p["errors"]).contains(&"space_damaged"), "{p}");
    assert_eq!(p["ready"], false);
    drop_instance(&pool, b, &db_b).await;
}

/// The visibility and members of all spaces.
async fn access_of(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT concat_ws(' ', p.id, p.owner_id, p.visibility, m.user_id, m.role)
           FROM projects p LEFT JOIN project_members m ON m.project_id = p.id
          WHERE p.kind = 'personal' ORDER BY 1",
    )
    .fetch_all(app.db())
    .await
    .unwrap()
}

/// The archive of a project cannot name members of a project or a space that is
/// here already.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_archive_adds_nobody_to_what_is_here(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let other = team(&app, "SEC").await;
    let sec: Uuid = sqlx::query_scalar("SELECT id FROM projects WHERE key = 'SEC'")
        .fetch_one(app.db())
        .await
        .unwrap();
    let archive = export(&app, &w.root, "/api/v1/projects/OPS/export").await;
    let all = "SELECT concat_ws(' ', project_id, user_id, role) FROM project_members ORDER BY 1";
    let members_now =
        async || -> Vec<String> { sqlx::query_scalar(all).fetch_all(app.db()).await.unwrap() };
    let before = members_now().await;
    for there in [sec, w.space] {
        // One more member, for a project that the archive does not have.
        let named = altered(&archive, "members.ndjson", |rows| {
            let mut more = rows[0].clone();
            more["project_id"] = json!(there);
            rows.push(more);
        });
        let res = upload(&app, &w.root, IMPORT, named).await;
        assert!(
            res.status == 422 || res.json["errors"] != json!([]),
            "{}",
            res.text()
        );
        // The project itself claims to be the one that is here.
        let mut posing = archive.clone();
        for (name, _) in unpack(&archive) {
            let field = if name == "projects.ndjson" {
                "id"
            } else {
                "project_id"
            };
            if name.ends_with(".ndjson") {
                posing = altered(&posing, &name, |rows| {
                    for r in rows.iter_mut().filter(|r| r.get(field).is_some()) {
                        r[field] = json!(there);
                    }
                });
            }
        }
        let p = plan(&app, &w.root, IMPORT, posing).await;
        let key = if there == sec { "COPYA" } else { "COPYB" };
        let options = json!({ "project_key": key });
        apply_import(&app, &w.root, p["id"].as_str().unwrap(), options).await;
    }
    let after = members_now().await;
    let here = |all: &[String]| -> Vec<String> {
        let ids = [sec.to_string(), w.space.to_string()];
        (all.iter()
            .filter(|m| ids.iter().any(|id| m.starts_with(id))))
        .cloned()
        .collect()
    };
    assert_eq!(here(&before), here(&after));
    assert!(after.len() > before.len(), "the copies have members");
    let _ = other;
}

/// An account that is here is never given a second space, or that of another.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn spaces_that_are_here_stay_as_they_are(pool: PgPool) {
    let app = TestApp::new(pool);
    let w = world(&app).await;
    let archive = export(&app, &w.root, INSTANCE).await;
    // The project is imported under another key; the space of Ada is gone, and
    // she has a new one.
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(w.space)
        .execute(app.db())
        .await
        .unwrap();
    let new = space(&app, &w.ada, json!({ "name": "fresh" })).await;
    let before = access_of(&app).await;
    let p = plan(&app, &w.root, RESTORE, archive.clone()).await;
    let options = json!({ "project_key": "FIRST" });
    apply_import(&app, &w.root, p["id"].as_str().unwrap(), options).await;
    assert_eq!(
        access_of(&app).await,
        before,
        "nobody gained or lost access"
    );
    let mut found = codes(&p["warnings"]);
    found.sort_unstable();
    assert_eq!(
        found,
        ["space_exists", "space_exists", "space_owner_has_one"]
    );
    // Without a new one, she gets the old one back.
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(new)
        .execute(app.db())
        .await
        .unwrap();
    let p = plan(&app, &w.root, RESTORE, archive).await;
    assert!(spaces_of(&p).contains(&(Some("ada"), true)));
    let options = json!({ "project_key": "COPY" });
    apply_import(&app, &w.root, p["id"].as_str().unwrap(), options).await;
    assert_eq!(get(&app, &w.ada, "/me/space").await["name"], "privatename");
    assert!(sees(&app, &w.ada, &w.page).await && !sees(&app, &w.root, &w.page).await);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn owners_export_their_own_space(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let none = a.user("erin").await;
    let res = a.post(OWN).token(&none).send().await;
    res.assert_status(404);
    assert_eq!(res.json["type"], "no_space");
    // Also while they are switched off.
    let off = json!({ "personal_spaces_enabled": false });
    done(&a, &w.root, Method::PATCH, "/admin/settings", off).await;
    let first = export(&a, &w.ada, OWN).await;
    let on = json!({ "personal_spaces_enabled": true });
    done(&a, &w.root, Method::PATCH, "/admin/settings", on).await;

    let files = members(&first);
    let text = String::from_utf8_lossy(&files["page_versions.ndjson"]);
    assert!(text.contains("zq-body 1") && text.contains("zq-trash"));
    assert!(!text.contains("zq-carol") && !text.contains("of dave"));
    let people = String::from_utf8_lossy(&files["users.ndjson"]);
    assert_eq!(people.lines().count(), 3, "{people}");
    assert!(!people.contains("@example.com") && !people.contains("password"));
    let internal: Vec<String> = sqlx::query_scalar("SELECT key FROM projects WHERE key LIKE '~%'")
        .fetch_all(a.db())
        .await
        .unwrap();
    for (name, data) in &files {
        let text = String::from_utf8_lossy(data);
        assert!(internal.iter().all(|k| !text.contains(k)), "{name}");
    }

    // An administrator sees that there was an export, and not of what.
    let res = a.post(OWN).token(&w.ada).send().await;
    run_jobs(&a).await;
    let job = res.json["job_id"].as_str().unwrap();
    let seen = get(&a, &w.root, &format!("/jobs/{job}")).await;
    assert_silent(&seen.to_string());
    assert_eq!(seen["result"]["counts"], Value::Null);
    let url = format!("/exports/{job}/download");
    let by_root = send(&a, &w.root, Method::GET, &url, Value::Null).await;
    by_root.assert_status(404);
    // Once it is another's, the archive of before is not for the former owner.
    sqlx::query("UPDATE projects SET owner_id = $2 WHERE id = $1")
        .bind(w.space)
        .bind(none.id)
        .execute(a.db())
        .await
        .unwrap();
    let late = send(&a, &w.ada, Method::GET, &url, Value::Null).await;
    late.assert_status(404);
    // Nor with a new one of their own.
    let new = space(&a, &w.ada, json!({})).await;
    let late = send(&a, &w.ada, Method::GET, &url, Value::Null).await;
    late.assert_status(404);
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(new)
        .execute(a.db())
        .await
        .unwrap();
    sqlx::query("UPDATE projects SET owner_id = $2 WHERE id = $1")
        .bind(w.space)
        .bind(w.ada.id)
        .execute(a.db())
        .await
        .unwrap();

    // Here, it can go to nobody: Ada has one, and it is not for anyone else.
    let p = plan(&a, &w.root, IMPORT, first.clone()).await;
    assert_eq!(codes(&p["errors"]), ["space_owner_has_one"]);
    let map = json!({ "user_mapping": { w.ada.id.to_string(): w.root.id } });
    let path = format!("/imports/{}/plan", p["id"].as_str().unwrap());
    let p = done(&a, &w.root, Method::POST, &path, map).await.json;
    assert_eq!(codes(&p["errors"]), ["space_owner_differs"]);

    // On another instance with another key, for an account that is there.
    let (b, db_b) = other_instance(&pool, 78).await;
    let importer = b.admin("importer").await;
    let ada = b.user("ada").await;
    let p = plan(&b, &importer, IMPORT, first.clone()).await;
    assert_eq!(p["errors"], json!([]), "{p}");
    assert_eq!(p["scope"], "space");
    assert_eq!(spaces_of(&p), [(Some("ada"), true)]);
    assert_eq!(p["counts"]["members"], Value::Null, "it adds nobody");
    // With a file that nothing refers to, which nobody could find or delete.
    let spare = Uuid::now_v7();
    let more = altered(&first, "attachments.ndjson", |rows| {
        let mut row = rows[0].clone();
        row["id"] = json!(spare);
        rows.push(row);
    });
    let p = plan(&b, &importer, IMPORT, more).await;
    assert_eq!(p["errors"], json!([]), "{p}");
    let result = apply_import(&b, &importer, p["id"].as_str().unwrap(), json!({})).await;
    assert_eq!(result["counts"]["members"], Value::Null);
    assert!(result["counts"]["pages"].as_i64() > Some(0), "{result}");
    let spare = format!("attachments WHERE id = '{spare}'");
    assert_eq!(count(b.db(), &spare).await, 0);
    assert!(sees(&b, &ada, &w.page).await && !sees(&b, &importer, &w.page).await);
    let path = format!("/attachments/{}/content", w.file);
    let file = done(&b, &ada, Method::GET, &path, Value::Null).await;
    assert_eq!(file.bytes, w.bytes);
    let second = export(&b, &ada, OWN).await;
    let but_people = |archive: &[u8]| {
        let ids = |text: String| text.replace(&ada.id.to_string(), &w.ada.id.to_string());
        let mut all = comparable(archive);
        all.remove("manifest.json");
        all.remove("users.ndjson");
        // Whom to share it with is for its owner to say again.
        all.remove("members.ndjson");
        all.into_iter()
            .map(|(name, data)| (name, ids(String::from_utf8(data).unwrap()).into_bytes()))
            .collect()
    };
    assert_same(&but_people(&first), &but_people(&second));
    // Again: that account has one now.
    let p = plan(&b, &importer, IMPORT, first.clone()).await;
    assert_eq!(codes(&p["errors"]), ["space_owner_has_one"]);
    let off = json!({ "personal_spaces_enabled": false });
    done(&b, &importer, Method::PATCH, "/admin/settings", off).await;
    let p = plan(&b, &importer, IMPORT, first).await;
    assert_eq!(codes(&p["errors"]), ["personal_spaces_off"]);
    drop_instance(&pool, b, &db_b).await;
}

/// Such an archive can be written by hand, for someone who knows nothing of it.
/// So nobody but the owner can read what they will write there.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_owners_archive_shares_nothing(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let own = export(&a, &w.ada, OWN).await;
    let (b, db_b) = other_instance(&pool, 79).await;
    let importer = b.admin("importer").await;
    let (vic, eve) = (b.user("vic").await, b.user("eve").await);
    let open = altered(&own, "spaces.ndjson", |r| {
        r[0]["visibility"] = json!("internal");
    });
    let p = plan(&b, &importer, IMPORT, open).await;
    let who = json!({ "user_mapping": {
        w.ada.id.to_string(): vic.id,
        w.bob.id.to_string(): importer.id,
    } });
    let path = format!("/imports/{}/plan", p["id"].as_str().unwrap());
    let p = done(&b, &importer, Method::POST, &path, who.clone())
        .await
        .json;
    assert_eq!(p["errors"], json!([]));
    assert!(codes(&p["warnings"]).contains(&"space_unshared"), "{p}");
    let result = apply_import(&b, &importer, p["id"].as_str().unwrap(), who).await;
    let said = result["warnings"].to_string();
    assert!(
        said.contains("private and shared with nobody") && said.contains("share it again"),
        "{said}"
    );
    let inbox = get(&b, &vic, "/notifications").await;
    assert_eq!(inbox["items"][0]["reasons"], json!(["space_imported"]));
    assert_eq!(inbox["items"][0]["actor"]["username"], "importer");
    assert!(inbox["items"][0]["space"]["id"].is_string());
    assert!(sees(&b, &vic, &w.page).await);
    assert!(!sees(&b, &importer, &w.page).await && !sees(&b, &eve, &w.page).await);
    assert_eq!(get(&b, &vic, "/me/space").await["visibility"], "private");
    let space = get(&b, &vic, "/me/space").await;
    let path = format!("/projects/{}/members", space["id"].as_str().unwrap());
    assert_eq!(get(&b, &vic, &path).await, json!([]));
    drop_instance(&pool, b, &db_b).await;
}

/// Names of the archive that are not free here. An import waits for one that is
/// being taken, also longer than a request does (`spaces::names::Wait`).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_with_a_taken_name_is_named_after_its_owner(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let w = world(&a).await;
    let archive = export(&a, &w.root, INSTANCE).await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let first = plan(&b, &importer, RESTORE, archive).await;
    assert!(codes(&first["warnings"]).is_empty(), "{first}");
    let taken = [b.user("privatename").await, b.user("space-2").await];
    b.user("leftover").await;
    // Whoever saw the plan before is asked to look again.
    let path = format!("/imports/{}", first["id"].as_str().unwrap());
    let seen = json!({ "fingerprint": first["fingerprint"] });
    let apply = format!("{path}/apply");
    let refused = send(&b, &importer, Method::POST, &apply, seen).await;
    refused.assert_status(409);
    let p = get(&b, &importer, &path).await;
    assert_eq!(codes(&p["warnings"]), ["space_renamed"; 2]);
    assert_silent(&p.to_string());
    // Others are busy with both names: the one in the archive, and the next one.
    let mut others = Vec::new();
    for user in &taken {
        let mut tx = b.db().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM space_names WHERE user_id = $1 FOR UPDATE")
            .bind(user.id)
            .execute(&mut *tx)
            .await
            .unwrap();
        others.push(tx);
    }
    let release = async {
        for other in others {
            b.someone_waits_for_a_lock().await;
            tokio::time::sleep(Duration::from_millis(700)).await;
            other.rollback().await.unwrap();
        }
    };
    let import = p["id"].as_str().unwrap();
    tokio::join!(apply_import(&b, &importer, import, json!({})), release);
    let ada = b.key_with(&w.ada, &[], &["spaces.include"]).await;
    assert_eq!(get(&b, &ada, "/me/space").await["name"], "ada");
    let all = get(&b, &importer, "/admin/spaces").await;
    let names: Vec<&str> = (all["items"].as_array().unwrap().iter())
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"space-3"), "{names:?}");
    drop_instance(&pool, b, &db_b).await;
}
