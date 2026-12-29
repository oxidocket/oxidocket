// SPDX-License-Identifier: MPL-2.0

//! Pages and attachments in archives: nothing is lost, ids follow, and an
//! archive that lies is refused.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod portability_support;
mod work_support;

use std::collections::BTreeMap;

use attachment_support::{comment, count, done, edit, id, link, page, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestUser};
use portability_support::{
    apply_import, assert_same, comparable, drop_instance, export, files_of_texts, fresh_instance,
    rehash, repack, unpack, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{Team, create_issue, team};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Bytes that do not repeat, starting like a picture.
fn picture(len: usize) -> Vec<u8> {
    let mut x = 88_172_645_463_325_252_u64;
    let noise = std::iter::repeat_with(move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()[0]
    });
    PNG.iter().copied().chain(noise).take(len).collect()
}

async fn change(app: &TestApp, by: &TestUser, page: &Value, what: Value) -> Value {
    done(
        app,
        by,
        Method::PATCH,
        &format!("/pages/{}", id(page)),
        what,
    )
    .await
    .json
}

struct Seeded {
    t: Team,
    top: Value,
    below: Value,
    /// On the page and on the issue.
    file: Uuid,
    bytes: Vec<u8>,
}

/// Pages in the tree and in the trash, old versions with a gap, files on pages,
/// versions, an issue and a comment, and links in every direction.
async fn seed(app: &TestApp, key: &str) -> Seeded {
    let t = team(app, key).await;
    let bytes = picture((5 << 20) / 2);
    let file = upload_bytes(app, &t.member, key, bytes.clone()).await;
    let old_file = upload_bytes(app, &t.member, key, b"an old text".to_vec()).await;
    let unused = upload_bytes(app, &t.member, key, b"nobody uses this".to_vec()).await;
    let first = format!(
        "# Hello ada@example.com\n\n{}\n\nSee {key}-1.",
        link(old_file)
    );
    let top = page(app, &t.member, key, &Value::Null, &first).await;
    let short = top["short_id"].as_str().unwrap().to_owned();
    let below = page(app, &t.admin, key, &top, &format!("[up](/p/{short})")).await;
    let below_short = below["short_id"].as_str().unwrap();
    let mut now = top.clone();
    for n in 0..3 {
        let body = format!(
            "Draft {n} of {key}-1 with [below](/p/{below_short}) and {}\n\n`{file}`",
            link(file)
        );
        now = edit(app, &t.member, &now, &body).await;
    }
    sqlx::query("DELETE FROM page_versions WHERE page_id = $1 AND version = 2")
        .bind(id(&top))
        .execute(app.db())
        .await
        .unwrap();
    let renamed =
        json!({ "version": now["version"], "title": "Guide for ada@example.com", "slug": "guide" });
    let top = change(app, &t.admin, &now, renamed).await;
    // In the trash: one with a page below it, and one that went before it.
    let gone = page(app, &t.member, key, &Value::Null, &link(old_file)).await;
    let with = page(app, &t.member, key, &gone, "goes along").await;
    let alone = page(app, &t.member, key, &with, "went before").await;
    for p in [&alone, &gone] {
        let path = format!("/pages/{}", id(p));
        done(app, &t.member, Method::DELETE, &path, Value::Null).await;
    }
    let described =
        json!({ "summary": "s", "description": format!("{} [p](/p/{short})", link(file)) });
    let issue = create_issue(app, &t.member, key, described).await;
    comment(
        app,
        &t.member,
        &issue,
        &format!("[p](/p/{below_short}) {}", link(old_file)),
    )
    .await;
    // It stays a secret of whoever uploaded it.
    let _ = unused;
    Seeded {
        t,
        top,
        below,
        file,
        bytes,
    }
}

async fn import(app: &TestApp, by: &TestUser, archive: Vec<u8>, options: Value) -> Value {
    let plan = upload(app, by, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    assert_eq!(
        plan.json["errors"].as_array().unwrap().len(),
        errors_that_options_fix(&options),
        "{}",
        plan.json
    );
    apply_import(app, by, plan.json["id"].as_str().unwrap(), options).await
}

/// A copy needs another key.
fn errors_that_options_fix(options: &Value) -> usize {
    usize::from(options.get("project_key").is_some())
}

async fn download(app: &TestApp, by: &TestUser, file: Uuid) -> common::TestResponse {
    let path = format!("/attachments/{file}/content");
    done(app, by, Method::GET, &path, Value::Null).await
}

/// The files that `text` links to.
fn files_in(text: &str) -> Vec<Uuid> {
    text.split("/api/v1/attachments/")
        .skip(1)
        .map(|rest| rest[..36].parse().unwrap())
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pages_and_files_come_back_the_same(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let s = seed(&a, "OXI").await;
    // The other project has a copy of the file, which shares its content.
    let ops = team(&a, "OPS").await;
    work_support::add_member(&a, "OPS", &ops.admin, &s.t.admin, "admin").await;
    let guest = page(&a, &s.t.admin, "OXI", &Value::Null, &link(s.file)).await;
    let path = format!("/pages/{}/move", id(&guest));
    done(
        &a,
        &s.t.admin,
        Method::POST,
        &path,
        json!({ "project": "OPS", "parent_id": null }),
    )
    .await;
    let areas = json!({ "tickets_enabled": false });
    done(&a, &ops.admin, Method::PATCH, "/projects/OPS", areas).await;
    sqlx::query("UPDATE projects SET pages_public = true WHERE key = 'OPS'")
        .execute(a.db())
        .await
        .unwrap();

    let both = json!({ "projects": ["OXI", "OPS"] });
    let path = "/api/v1/projects/export";
    let res = a.post(path).token(&root).json(both).send().await;
    res.assert_status(202);
    portability_support::run_jobs(&a).await;
    let url = res.json["download_url"].as_str().unwrap();
    let first = a.get(url).token(&root).send().await.bytes.clone();
    let members: BTreeMap<String, Vec<u8>> = unpack(&first).into_iter().collect();
    let lines = |file: &str| members[file].split(|b| *b == b'\n').count() - 1;
    assert_eq!(lines("pages.ndjson"), 6);
    assert_eq!(
        lines("attachments.ndjson"),
        3,
        "not the one that nothing uses"
    );
    assert_eq!(
        lines("attachment_data.ndjson"),
        4,
        "the shared content is there once"
    );

    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = import(&b, &importer, first.clone(), json!({})).await;
    let open: Vec<&Value> = plan["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == "project_public")
        .map(|w| &w["message"])
        .collect();
    assert_eq!(open.len(), 1, "{plan}");
    let message = open[0].as_str().unwrap();
    assert!(
        message.starts_with("project OPS: its pages are public"),
        "{message}"
    );
    let public: Vec<String> =
        sqlx::query_scalar("SELECT key FROM projects WHERE pages_public AND NOT tickets_public")
            .fetch_all(b.db())
            .await
            .unwrap();
    assert_eq!(public, ["OPS"]);
    assert_eq!(files_of_texts(&b).await, files_of_texts(&a).await);
    let res = b
        .post(path)
        .token(&importer)
        .json(json!({ "projects": ["OXI", "OPS"] }))
        .send()
        .await;
    portability_support::run_jobs(&b).await;
    let url = res.json["download_url"].as_str().unwrap();
    let second = b.get(url).token(&importer).send().await.bytes.clone();
    assert_same(&comparable(&first), &comparable(&second));

    // It works, and is not only stored.
    let file = download(&b, &importer, s.file).await;
    assert_eq!(file.bytes, s.bytes);
    assert_eq!(file.header("content-type"), Some("image/png"));
    let got = done(
        &b,
        &importer,
        Method::GET,
        &format!("/pages/{}", id(&s.top)),
        Value::Null,
    )
    .await;
    assert_eq!(got.json["title"], "Guide for ada@example.com");
    assert_eq!(got.json["body"], s.top["body"]);
    assert_eq!(got.json["path"], s.top["path"]);
    let links = format!("/pages/{}/backlinks", id(&s.top));
    let from = done(&b, &importer, Method::GET, &links, Value::Null).await;
    assert_eq!(
        from.json["items"].as_array().unwrap().len(),
        2,
        "{}",
        from.json
    );
    for table in [
        "page_words",
        "text_links",
        "attachment_refs",
        "attachment_contents",
        "page_versions",
    ] {
        assert_eq!(
            count(b.db(), table).await,
            count(a.db(), table).await - i64::from(table == "attachment_contents"),
            "{table}"
        );
    }
    let usage = "SELECT string_agg(bytes::text, ',' ORDER BY project_id) FROM page_text_usage";
    let usage = async |app: &TestApp| -> String {
        sqlx::query_scalar(usage).fetch_one(app.db()).await.unwrap()
    };
    assert_eq!(usage(&b).await, usage(&a).await);
    assert_eq!(count(b.db(), "notifications").await, 0, "nobody is told");
    let plain =
        "page_versions WHERE body LIKE '%ada@example.com%' OR title LIKE '%ada@example.com%'";
    assert_eq!(count(b.db(), plain).await, 0, "addresses are stored sealed");
    drop_instance(&pool, b, &db_b).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_copy_refers_to_its_own_pages_and_files(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let s = seed(&app, "OXI").await;
    let archive = export(&app, &root, "/api/v1/projects/OXI/export").await;
    let before = count(app.db(), "attachment_chunks").await;
    let result = import(
        &app,
        &root,
        archive.clone(),
        json!({ "project_key": "COPY" }),
    )
    .await;
    let project = result["projects"][0]["id"].as_str().unwrap();
    assert_eq!(
        count(app.db(), "attachment_chunks").await,
        2 * before - 1,
        "bytes of its own"
    );

    let tree = done(
        &app,
        &root,
        Method::GET,
        "/projects/COPY/pages",
        Value::Null,
    )
    .await;
    let nodes = tree
        .json
        .as_array()
        .or(tree.json["items"].as_array())
        .unwrap()
        .clone();
    let find = |slug: &str| nodes.iter().find(|n| n["slug"] == slug).unwrap().clone();
    let (top, below) = (find("guide"), find("t"));
    assert_ne!(top["short_id"], s.top["short_id"]);
    let got = done(
        &app,
        &root,
        Method::GET,
        &format!("/pages/{}", id(&top)),
        Value::Null,
    )
    .await;
    let body = got.json["body"].as_str().unwrap();
    assert!(body.contains("COPY-1"), "{body}");
    assert!(
        body.contains(&format!("(/p/{})", below["short_id"].as_str().unwrap())),
        "{body}"
    );
    assert!(
        !body.contains(&s.file.to_string()),
        "in code neither: {body}"
    );
    let [file] = files_in(body)[..] else {
        panic!("{body}")
    };
    assert_eq!(download(&app, &root, file).await.bytes, s.bytes);

    // Old versions, issues and comments as well.
    let texts: Vec<String> = sqlx::query_scalar(
        "SELECT v.body FROM page_versions v JOIN pages g ON g.id = v.page_id WHERE g.project_id = $1::uuid
         UNION ALL SELECT description FROM issues WHERE project_id = $1::uuid
         UNION ALL SELECT c.body FROM comments c JOIN issues i ON i.id = c.issue_id WHERE i.project_id = $1::uuid",
    )
    .bind(project)
    .fetch_all(app.db())
    .await
    .unwrap();
    let ours: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM attachments WHERE project_id = $1::uuid")
            .bind(project)
            .fetch_all(app.db())
            .await
            .unwrap();
    let mut linked = 0;
    for text in &texts {
        assert!(!text.contains("OXI-1"), "{text}");
        for old in [&s.top, &s.below] {
            assert!(!text.contains(old["short_id"].as_str().unwrap()), "{text}");
        }
        for file in files_in(text) {
            assert!(ours.contains(&file), "{text}");
            linked += 1;
        }
    }
    assert_eq!(linked, 7);

    // The original is as it was.
    let again = export(&app, &root, "/api/v1/projects/OXI/export").await;
    assert_same(&comparable(&archive), &comparable(&again));
}

/// A new key is written into every text. All else in it stays, to the byte.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_copy_has_the_same_tables(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let t = team(&app, "OXI").await;
    let table = |of: &str| {
        format!(
            "Of {of}:\n\n| A | OXI-1 |\n| - | - |\n| a\\|b | OXI-1 | \n| | |\nx | y\n\n\
             > | A | B |\t\n> |---|:-:|\n> | OXI-1 | |\n\n- | A | B |\r\n  | - | - |\r\n  | 1 | OXI-1 ||\r\n\nEnd"
        )
    };
    let first = page(
        &app,
        &t.member,
        "OXI",
        &Value::Null,
        &table("an old version"),
    )
    .await;
    edit(&app, &t.member, &first, &table("a page")).await;
    let issue = json!({ "summary": "s", "description": table("an issue") });
    let issue = create_issue(&app, &t.member, "OXI", issue).await;
    comment(&app, &t.member, &issue, &table("a comment")).await;
    let archive = export(&app, &root, "/api/v1/projects/OXI/export").await;
    import(&app, &root, archive, json!({ "project_key": "COPY" })).await;
    let texts = async |key: &str| -> Vec<String> {
        sqlx::query_scalar(
            "WITH p AS (SELECT id FROM projects WHERE key = $1)
             SELECT body FROM pages WHERE project_id = (TABLE p)
             UNION ALL SELECT v.body FROM page_versions v JOIN pages g ON g.id = v.page_id
                        WHERE g.project_id = (TABLE p)
             UNION ALL SELECT description FROM issues WHERE project_id = (TABLE p)
             UNION ALL SELECT c.body FROM comments c JOIN issues i ON i.id = c.issue_id
                        WHERE i.project_id = (TABLE p)
             ORDER BY 1",
        )
        .bind(key)
        .fetch_all(app.db())
        .await
        .unwrap()
    };
    let before = texts("OXI").await;
    for of in ["an old version", "a page", "an issue", "a comment"] {
        assert!(before.contains(&table(of)), "{of}: {before:?}");
    }
    let expected: Vec<String> = before
        .iter()
        .map(|t| t.replace("OXI-1", "COPY-1"))
        .collect();
    assert_eq!(texts("COPY").await, expected);
}

/// The archive with the records of `file` changed.
fn altered(archive: &[u8], file: &str, change: impl Fn(&mut Vec<Value>)) -> Vec<u8> {
    let mut members = unpack(archive);
    let member = members.iter_mut().find(|(n, _)| n == file).unwrap();
    let mut records: Vec<Value> = String::from_utf8(member.1.clone())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    change(&mut records);
    member.1 = records
        .iter()
        .flat_map(|r| format!("{r}\n").into_bytes())
        .collect();
    rehash(&mut members);
    repack(&members)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_archive_that_lies_is_refused(pool: PgPool) {
    type Change = Box<dyn Fn(&mut Vec<Value>)>;
    fn set(line: usize, field: &'static str, value: Value) -> Change {
        Box::new(move |r| r[line][field] = value.clone())
    }
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    seed(&a, "OXI").await;
    let archive = export(&a, &root, "/api/v1/projects/OXI/export").await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let (files, data) = ("attachments.ndjson", "attachment_data.ndjson");
    let (pages, versions) = ("pages.ndjson", "page_versions.ndjson");
    let root_of = |r: &Vec<Value>, trashed: bool| {
        (r.iter()
            .position(|p| p["parent_id"].is_null() && p["deleted_at"].is_null() != trashed))
        .unwrap()
    };
    let cases: Vec<(&str, Change, &str)> = vec![
        (
            files,
            set(0, "size_bytes", json!(1)),
            "another size or hash",
        ),
        (
            files,
            set(0, "size_bytes", json!(-1)),
            "size_bytes must be at least 1",
        ),
        (
            files,
            set(0, "size_bytes", json!(i64::MAX)),
            "another size or hash",
        ),
        (
            files,
            set(0, "sha256", json!("0".repeat(64))),
            "another size or hash",
        ),
        (
            files,
            set(0, "content_id", json!(Uuid::nil())),
            "belongs to no file",
        ),
        (
            files,
            set(0, "project_id", json!(Uuid::nil())),
            "refers to project",
        ),
        (
            files,
            Box::new(|r| r.push(r[0].clone())),
            "appears more than once",
        ),
        (files, Box::new(Vec::clear), "belongs to no file"),
        (data, set(0, "seq", json!(1)), "is not the next number"),
        (data, set(0, "data", json!("")), "must be 1 byte to 1 MiB"),
        (
            data,
            Box::new(|r| r.push(r[0].clone())),
            "belongs to no file in attachments.ndjson, or is not in order",
        ),
        (data, Box::new(Vec::clear), "has no bytes"),
        (
            pages,
            set(0, "short_id", json!("../../x")),
            "is not a short id",
        ),
        (
            pages,
            set(0, "slug", json!("a/b")),
            "cannot be part of an address",
        ),
        (pages, set(0, "rank", json!("x")), "is not a valid rank"),
        (
            pages,
            set(0, "version", json!(99)),
            "is not in page_versions.ndjson",
        ),
        (pages, set(0, "version", json!(0)), "must be at least 1"),
        (
            pages,
            set(0, "parent_id", json!(Uuid::nil())),
            "is not a page of the same project",
        ),
        (
            pages,
            Box::new(|r| r[1]["short_id"] = r[0]["short_id"].clone()),
            "short_id another page has the same",
        ),
        (
            pages,
            Box::new(move |r| {
                let (live, gone) = (root_of(r, false), root_of(r, true));
                r[live]["parent_id"] = r[gone]["id"].clone();
            }),
            "is in the trash, but the page is not",
        ),
        (
            pages,
            Box::new(move |r| {
                let (live, gone) = (root_of(r, false), root_of(r, true));
                r[gone]["trash_root_id"] = r[live]["id"].clone();
            }),
            "is neither the page nor one above it",
        ),
        (
            pages,
            Box::new(move |r| {
                let live = root_of(r, false);
                r[live]["parent_id"] = r[live]["id"].clone();
            }),
            "makes a circle",
        ),
        (
            pages,
            Box::new(move |r| {
                let live = root_of(r, false);
                r[live]["deleted_at"] = json!("2026-01-01T00:00:00Z");
            }),
            "must be set together",
        ),
        (
            versions,
            set(0, "page_id", json!(Uuid::nil())),
            "refers to a page that is not",
        ),
        (versions, set(0, "version", json!(0)), "is not between 1"),
        (versions, set(0, "title", json!("")), "title is required"),
        (
            versions,
            set(0, "body", json!("x".repeat(200_001))),
            "at most 200000 characters",
        ),
        (
            versions,
            set(0, "author_id", json!(Uuid::nil())),
            "refers to user",
        ),
        (
            versions,
            Box::new(|r| r.insert(0, r[0].clone())),
            "appears twice",
        ),
        (
            versions,
            Box::new(Vec::clear),
            "is not in page_versions.ndjson",
        ),
    ];
    for (file, change, expected) in cases {
        let bad = altered(&archive, file, change);
        let res = upload(&b, &importer, "/api/v1/projects/import", bad).await;
        res.assert_status(201);
        assert_eq!(res.json["ready"], false, "{expected}");
        let errors = res.json["errors"].to_string();
        assert!(errors.contains(expected), "{expected}: {errors}");
        assert!(!errors.contains("Guide for"), "no title: {errors}");
        let id = res.json["id"].as_str().unwrap();
        let apply = format!("/imports/{id}/apply");
        let refused =
            attachment_support::send(&b, &importer, Method::POST, &apply, json!({})).await;
        refused.assert_status(422);
    }
    let broken = altered(&archive, data, |r| r[0]["data"] = json!("not base64!"));
    let res = upload(&b, &importer, "/api/v1/projects/import", broken).await;
    res.assert_status(422);
    drop_instance(&pool, b, &db_b).await;
}

/// A project may take the space here that any project may; what an instance had
/// is restored.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn attachments_need_their_space(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    seed(&app, "OXI").await;
    let archive = export(&app, &root, "/api/v1/projects/OXI/export").await;
    let small = json!({ "max_attachment_mib": 1, "max_project_attachments_mib": 2 });
    done(&app, &root, Method::PATCH, "/admin/settings", small).await;
    let plan = upload(&app, &root, "/api/v1/projects/import", archive).await;
    let path = format!("/imports/{}/plan", plan.json["id"].as_str().unwrap());
    let copy = json!({ "project_key": "COPY" });
    let plan = done(&app, &root, Method::POST, &path, copy).await;
    assert_eq!(plan.json["ready"], false);
    assert_eq!(plan.json["errors"][0]["code"], "too_many_attachments");
    assert_eq!(plan.json["projects"][0]["pages"], 5);
    let bytes = plan.json["projects"][0]["attachment_bytes"].as_u64();
    assert_eq!(bytes, Some((5 << 19) + 11));
}

/// The id of a file that is here already means nothing in an archive.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_archive_gets_no_file_that_was_here_before(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let secret = team(&app, "SEC").await;
    let hidden = upload_bytes(&app, &secret.member, "SEC", b"hidden".to_vec()).await;
    page(&app, &secret.member, "SEC", &Value::Null, &link(hidden)).await;
    seed(&app, "OXI").await;
    let archive = export(&app, &root, "/api/v1/projects/OXI/export").await;
    // One text names the file, and one file of the archive takes its ids.
    let planted = altered(&archive, "page_versions.ndjson", |r| {
        for v in r.iter_mut() {
            v["body"] = json!(link(hidden));
        }
    });
    import(&app, &root, planted, json!({ "project_key": "NAMED" })).await;
    let refs = format!("attachment_refs WHERE attachment_id = '{hidden}'");
    assert_eq!(count(app.db(), &refs).await, 2, "its page and version only");

    let taken = altered(&archive, "attachments.ndjson", |r| {
        r[1]["content_id"] = json!(hidden);
        r[1]["id"] = json!(hidden);
    });
    let taken = altered(&taken, "attachment_data.ndjson", |r| {
        let last = r.len() - 1;
        r[last]["content_id"] = json!(hidden);
        r.sort_by_key(|d| {
            (
                d["content_id"].as_str().unwrap().to_owned(),
                d["seq"].as_i64(),
            )
        });
    });
    let plan = upload(&app, &root, "/api/v1/projects/import", taken).await;
    plan.assert_status(201);
    let options = json!({ "project_key": "TAKEN" });
    apply_import(&app, &root, plan.json["id"].as_str().unwrap(), options).await;
    let bytes = download(&app, &secret.member, hidden).await.bytes;
    assert_eq!(bytes, b"hidden");
    let content = format!("attachments WHERE content_id = '{hidden}'");
    assert_eq!(count(app.db(), &content).await, 1);
}
