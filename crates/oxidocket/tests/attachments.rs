// SPDX-License-Identifier: MPL-2.0

//! Attachments: who can upload, read and delete them, what a hostile file or
//! name can do, and that slow, parallel or broken uploads cost little.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod portability_support;
mod scan_support;
mod work_support;

use std::time::Duration;

use attachment_support::count;
use axum::{body::Bytes, http::Method};
use common::{RequestBuilder, TestApp, TestResponse, TestUser, own_pool};
use futures_util::{FutureExt, StreamExt, future::join_all};
use oxidocket::{
    attachments,
    auth::Viewer,
    bootstrap,
    chunks::{CHUNK, Turns},
    pieces::Sent,
    portability::codec::sha256_hex,
};
use portability_support::{
    apply_import, drop_instance, export, fresh_instance, run_jobs, upload as upload_archive,
};
use scan_support::{Scan, plaintext_hits_in};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::mpsc;
use uuid::Uuid;
use work_support::{Team, add_member, create_issue, create_project, meanwhile, set_role, team};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n not really a picture";

fn uploading<'a>(app: &'a TestApp, user: &TestUser, key: &str) -> RequestBuilder<'a> {
    app.post(&format!("/api/v1/projects/{key}/attachments"))
        .token(user)
}

/// Upload `bytes` and return the attachment.
async fn upload(app: &TestApp, user: &TestUser, key: &str, name: &str, bytes: &[u8]) -> Value {
    let res = uploading(app, user, key)
        .header(
            "content-disposition",
            attachments::name::disposition(false, name)
                .to_str()
                .unwrap(),
        )
        .header("content-length", &bytes.len().to_string())
        .body("application/octet-stream", bytes.to_vec())
        .send()
        .await;
    res.assert_status(201);
    res.json
}

fn id(file: &Value) -> &str {
    file["id"].as_str().unwrap()
}

fn url(file: &Value) -> String {
    file["content_url"].as_str().unwrap().to_owned()
}

fn image(file: &Value) -> String {
    format!("before ![a picture]({}) after", url(file))
}

async fn status(app: &TestApp, user: &TestUser, file: &Value) -> u16 {
    let content = app.get(&url(file)).token(user).send().await.status;
    let about = app
        .get(&format!("/api/v1/attachments/{}", id(file)))
        .token(user)
        .send()
        .await
        .status;
    assert_eq!(content, about, "both endpoints decide alike");
    content.as_u16()
}

async fn comment(app: &TestApp, user: &TestUser, issue: &str, body: &str) -> String {
    let res = app
        .post(&format!("/api/v1/issues/{issue}/comments"))
        .token(user)
        .json(json!({ "body": body }))
        .send()
        .await;
    res.assert_status(201);
    res.json["id"].as_str().unwrap().to_owned()
}

async fn usage(app: &TestApp, user: &TestUser, key: &str) -> Value {
    let res = app
        .get(&format!("/api/v1/projects/{key}/attachments/usage"))
        .token(user)
        .send()
        .await;
    res.assert_status(200);
    res.json
}

/// Wait until no upload is in progress.
async fn settled(app: &TestApp) {
    let gone = async {
        while count(app.db(), "attachments WHERE state = 'uploading'").await > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .expect("an unfinished upload was not removed");
}

async fn set(app: &TestApp, admin: &TestUser, settings: Value) {
    app.patch("/api/v1/admin/settings")
        .token(admin)
        .json(settings)
        .send()
        .await
        .assert_status(200);
}

/// A body whose pieces the test sends itself.
fn slow_body() -> (
    mpsc::Sender<Result<Bytes, std::io::Error>>,
    axum::body::Body,
) {
    let (tx, rx) = mpsc::channel(1);
    let pieces = futures_util::stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|piece| (piece, rx))
    });
    (tx, axum::body::Body::from_stream(pieces))
}

// ------------------------------------------------------------ store and read

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_comes_back_as_it_was_and_is_sealed_at_rest(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "FIL").await;
    let marker = b"zz-find-me-in-the-database-zz";
    let mut bytes = PNG.to_vec();
    while bytes.len() < 2 * CHUNK + 77 {
        bytes.extend_from_slice(marker);
    }
    let name = "Größe \u{202E}for ada@example.com.png";
    let file = upload(&app, &t.member, "fil", name, &bytes).await;
    assert_eq!(file["name"], "Größe for ada@example.com.png");
    assert_eq!(file["media_type"], "image/png");
    assert_eq!(file["size_bytes"], bytes.len());
    assert_eq!(file["sha256"], sha256_hex(&bytes));
    assert_eq!(file["inline"], true);
    assert_eq!(file["project_id"], t.id());
    assert_eq!(file["uploaded_by"]["id"], json!(t.member.id));
    assert_eq!(
        url(&file),
        format!("/api/v1/attachments/{}/content", id(&file))
    );

    let res = app.get(&url(&file)).token(&t.member).send().await;
    res.assert_status(200);
    assert!(res.bytes == bytes);
    let length = bytes.len().to_string();
    let etag = format!("\"{}\"", sha256_hex(&bytes));
    for (header, expected) in [
        ("content-type", "image/png"),
        ("content-length", length.as_str()),
        (
            "content-disposition",
            "inline; filename=\"Gr__e for ada@example.com.png\"; filename*=UTF-8''Gr%C3%B6%C3%9Fe%20for%20ada%40example.com.png",
        ),
        ("x-content-type-options", "nosniff"),
        ("content-security-policy", "sandbox; default-src 'none'"),
        ("cache-control", "private, no-cache"),
        ("etag", etag.as_str()),
        ("accept-ranges", "bytes"),
    ] {
        assert_eq!(res.header(header), Some(expected), "{header}");
    }

    let sizes: Vec<i32> =
        sqlx::query_scalar("SELECT length(data) FROM attachment_chunks ORDER BY seq")
            .fetch_all(app.db())
            .await
            .unwrap();
    let sealed = |n: usize| i32::try_from(n + 41).unwrap();
    assert_eq!(
        sizes,
        [
            sealed(CHUNK),
            sealed(CHUNK),
            sealed(bytes.len() - 2 * CHUNK)
        ]
    );
    for needle in ["zz-find-me", "ada@example.com"] {
        let hits = plaintext_hits_in(app.db(), needle, |_, _| Scan::All).await;
        assert_eq!(hits, Vec::<String>::new(), "{needle}");
    }
    // A chunk moved to another place does not open.
    for swap in [
        "seq = 11 - seq WHERE seq < 2",
        "seq = seq - 10 WHERE seq > 9",
    ] {
        let sql = format!("UPDATE attachment_chunks SET {swap}");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(app.db())
            .await
            .unwrap();
    }
    let key = app.state.config.secret_key.clone();
    let (db, reader) = (app.db().clone(), Viewer::in_person(t.member.id));
    let id = id(&file).parse().unwrap();
    let file = attachments::store::readable(&db, &key, reader, id).await;
    let file = file.unwrap();
    let turns = Turns {
        pieces: app.state.answers.pieces.clone(),
        person: t.member.id,
        sent: Sent::default(),
    };
    let stream = attachments::store::stream(db, key, &file, 0..9, turns);
    assert!(Box::pin(stream).next().await.unwrap().is_err());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn uploads_may_be_larger_than_other_bodies(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BIG").await;
    let bytes = vec![7u8; oxidocket::app::MAX_BODY_BYTES + 1];
    let file = upload(&app, &t.member, "BIG", "big.bin", &bytes).await;
    let res = app.get(&url(&file)).token(&t.member).send().await;
    assert!(res.bytes == bytes);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn active_content_is_only_ever_a_download(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "TYP").await;
    for (name, bytes, media_type, inline) in [
        (
            "a.png",
            &b"<html><script>alert(1)</script>"[..],
            "text/plain",
            false,
        ),
        (
            "a.png",
            b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>",
            "text/plain",
            false,
        ),
        ("a.pdf", b"%PDF-1.7 <script>", "application/pdf", false),
        (
            "a.html",
            b"\x89PNG\r\n\x1a\n<html><script>alert(1)</script>",
            "image/png",
            true,
        ),
        ("a.html", b"GIF89a/*<script>*/=1", "image/gif", true),
    ] {
        let res = uploading(&app, &t.member, "TYP")
            .header("content-disposition", &format!("inline; filename={name}"))
            .body("text/html", bytes)
            .send()
            .await;
        res.assert_status(201);
        assert_eq!(res.json["media_type"], media_type);
        assert_eq!(res.json["inline"], inline);
        let res = app.get(&url(&res.json)).token(&t.member).send().await;
        assert_eq!(res.header("content-type"), Some(media_type));
        let kind = if inline { "inline; " } else { "attachment; " };
        assert!(res.header("content-disposition").unwrap().starts_with(kind));
        assert_eq!(res.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(
            res.header("content-security-policy"),
            Some("sandbox; default-src 'none'")
        );
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn content_is_never_compressed_or_buffered(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ZIP").await;
    let bytes = b"compress me ".repeat(1000);
    let file = upload(&app, &t.member, "ZIP", "a.txt", &bytes).await;
    let res = app
        .get(&url(&file))
        .token(&t.member)
        .header("accept-encoding", "gzip, br")
        .send()
        .await;
    assert_eq!(res.header("content-length"), Some("12000"));
    assert!(res.bytes == bytes);
    // The same middleware does compress other answers.
    let json = app
        .get("/api/v1/openapi.json")
        .header("accept-encoding", "gzip")
        .send()
        .await;
    assert_eq!(json.header("content-encoding"), Some("gzip"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn conditional_partial_and_head_requests(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RNG").await;
    let bytes: Vec<u8> = PNG.iter().copied().cycle().take(2 * CHUNK + 9).collect();
    let file = upload(&app, &t.member, "RNG", "a.png", &bytes).await;
    let url = url(&file);
    let etag = format!("\"{}\"", sha256_hex(&bytes));
    let get = |user: &TestUser, header: &str, value: &str| {
        app.get(&url).token(user).header(header, value).send()
    };

    let res = get(&t.member, "if-none-match", &etag).await;
    res.assert_status(304);
    assert_eq!(res.bytes, b"");
    assert_eq!(res.header("etag"), Some(etag.as_str()));
    // Nobody learns from these that the file exists.
    for (header, value) in [
        ("if-none-match", etag.as_str()),
        ("if-none-match", "*"),
        ("range", "bytes=0-1"),
        ("range", "bytes=99999999999-"),
    ] {
        get(&t.viewer, header, value).await.assert_status(404);
        get(&t.outsider, header, value).await.assert_status(404);
    }

    for (range, start, end) in [
        ("bytes=0-3", 0, 4),
        ("bytes=1048570-1048580", 1_048_570, 1_048_581),
        ("bytes=1048576-", CHUNK, bytes.len()),
        ("bytes=-12", bytes.len() - 12, bytes.len()),
        ("bytes=5-99999999", 5, bytes.len()),
    ] {
        let res = get(&t.member, "range", range).await;
        res.assert_status(206);
        assert!(res.bytes == bytes[start..end], "{range}");
        assert_eq!(
            res.header("content-range"),
            Some(format!("bytes {start}-{}/{}", end - 1, bytes.len()).as_str())
        );
        assert_eq!(
            res.header("content-length"),
            Some((end - start).to_string().as_str())
        );
    }
    for (version, expected) in [(etag.as_str(), 206), ("\"other\"", 200)] {
        let res = app
            .get(&url)
            .token(&t.member)
            .header("range", "bytes=0-3")
            .header("if-range", version)
            .send()
            .await;
        res.assert_status(expected);
    }
    let res = get(&t.member, "range", "bytes=99999999-").await;
    res.assert_status(416);
    assert_eq!(
        res.header("content-range"),
        Some(format!("bytes */{}", bytes.len()).as_str())
    );
    assert_eq!(res.json["type"], "range_not_satisfiable");

    let res = app
        .request(Method::HEAD, &url)
        .token(&t.member)
        .header("range", "bytes=0-3")
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.bytes, b"");
    assert_eq!(
        res.header("content-length"),
        Some(bytes.len().to_string().as_str())
    );
    assert_eq!(res.header("content-type"), Some("image/png"));
}

// ------------------------------------------------------------------- upload

async fn send(req: RequestBuilder<'_>) -> TestResponse {
    req.header("content-disposition", "a; filename=a")
        .body("", PNG)
        .send()
        .await
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_members_upload_and_only_to_active_projects(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "UPL").await;
    let root = app.admin("root").await;
    let to = "/api/v1/projects/UPL/attachments";

    send(app.post(to)).await.assert_status(401);
    send(app.post(to).token(&t.outsider))
        .await
        .assert_status(404);
    send(app.post(to).token(&t.viewer)).await.assert_status(403);
    for user in [&t.member, &t.admin, &root] {
        send(app.post(to).token(user)).await.assert_status(201);
    }
    let read_only = app.key_with(&t.member, &["read"], &[]).await;
    let agent = app.mcp_key(&t.member, &["issues.search"]).await;
    for key in [&read_only, &agent] {
        send(app.post(to).token(key)).await.assert_status(403);
    }
    let cookie = app.session(&t.member).await;
    send(app.post(to).session_without_csrf(&cookie))
        .await
        .assert_status(403);
    send(app.post(to).session(&cookie)).await.assert_status(201);
    assert_eq!(count(app.db(), "attachments").await, 4);

    set(&app, &root, json!({ "maintenance": { "enabled": true } })).await;
    send(app.post(to).token(&t.member)).await.assert_status(503);
    set(&app, &root, json!({ "maintenance": { "enabled": false } })).await;
    app.patch("/api/v1/projects/UPL")
        .token(&t.admin)
        .json(json!({ "is_archived": true }))
        .send()
        .await
        .assert_status(200);
    send(app.post(to).token(&t.member)).await.assert_status(409);
    assert_eq!(count(app.db(), "attachments").await, 4);
}

/// Files belong to the project, not to its tickets or its pages.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_with_either_area_has_files(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ARE").await;
    for (tickets, pages) in [(true, false), (false, true)] {
        let areas = json!({ "tickets_enabled": tickets, "pages_enabled": pages });
        app.patch("/api/v1/projects/ARE")
            .token(&t.admin)
            .json(areas)
            .send()
            .await
            .assert_status(200);
        let file = upload(&app, &t.member, "ARE", "a", b"a file").await;
        assert_eq!(usage(&app, &t.viewer, "ARE").await["files"], 1);
        app.get("/api/v1/projects/ARE/attachments/unused")
            .token(&t.member)
            .send()
            .await
            .assert_status(200);
        assert_eq!(status(&app, &t.member, &file).await, 200);
        app.delete(&format!("/api/v1/attachments/{}", id(&file)))
            .token(&t.member)
            .send()
            .await
            .assert_status(204);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_needs_a_name_and_content(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "NAM").await;
    let to = |query: &str| {
        app.post(&format!("/api/v1/projects/NAM/attachments{query}"))
            .token(&t.member)
    };
    let res = to("").body("", PNG).send().await;
    work_support::assert_invalid(&res, "name");
    let res = to("?name=a.png").send().await;
    work_support::assert_invalid(&res, "file");
    let res = to("?name=a.png")
        .body("multipart/form-data; boundary=x", "--x--")
        .send()
        .await;
    work_support::assert_invalid(&res, "file");
    settled(&app).await;
    assert_eq!(count(app.db(), "attachments").await, 0);

    let res = to("?name=C:%5Cdir%5C%C3%A9%0D%0Aa.png")
        .body("", PNG)
        .send()
        .await;
    assert_eq!(res.json["name"], "éa.png");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_limits_are_settings(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LIM").await;
    let root = app.admin("root").await;
    let fresh = usage(&app, &t.viewer, "LIM").await;
    assert_eq!(
        fresh,
        json!({ "files": 0, "bytes": 0, "max_bytes": 5u64 << 30, "max_file_bytes": 25 << 20 })
    );
    app.get("/api/v1/projects/LIM/attachments/usage")
        .token(&t.outsider)
        .send()
        .await
        .assert_status(404);
    set(
        &app,
        &root,
        json!({ "max_attachment_mib": 1, "max_project_attachments_mib": 2 }),
    )
    .await;

    let exact = vec![1u8; CHUNK];
    let over = vec![1u8; CHUNK + 1];
    let declared = |bytes: &[u8]| {
        uploading(&app, &t.member, "LIM")
            .header("content-disposition", "a; filename=a")
            .header("content-length", &bytes.len().to_string())
            .body("", bytes.to_vec())
            .send()
    };
    let res = declared(&over).await;
    res.assert_status(413);
    assert_eq!(res.json["type"], "payload_too_large");
    // Without a length the limit holds while the file arrives.
    let res = uploading(&app, &t.member, "LIM")
        .header("content-disposition", "a; filename=a")
        .body("", over.clone())
        .send()
        .await;
    res.assert_status(413);
    settled(&app).await;
    assert_eq!(usage(&app, &t.member, "LIM").await["bytes"], 0);

    declared(&exact).await.assert_status(201);
    let kept = declared(&exact).await;
    kept.assert_status(201);
    let res = declared(b"x").await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "attachment_quota_exceeded");
    let full = usage(&app, &t.member, "LIM").await;
    assert_eq!(
        (&full["files"], &full["bytes"]),
        (&json!(2), &json!(2 * CHUNK))
    );

    // Another project has its own space, and deleting a file frees its own.
    create_project(&app, &t.member, "OTH").await;
    upload(&app, &t.member, "OTH", "a", b"x").await;
    app.delete(&format!("/api/v1/attachments/{}", id(&kept.json)))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    declared(b"x").await.assert_status(201);
    let after = usage(&app, &t.member, "LIM").await;
    assert_eq!(
        (&after["files"], &after["bytes"]),
        (&json!(2), &json!(CHUNK + 1))
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_quota_holds_for_uploads_at_the_same_time(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RAC").await;
    let root = app.admin("root").await;
    set(
        &app,
        &root,
        json!({ "max_attachment_mib": 1, "max_project_attachments_mib": 3 }),
    )
    .await;
    // Each sends half its file, then all wait until everyone was let in or not.
    let mut uploads = Vec::new();
    let mut senders = Vec::new();
    for user in [&t.member, &t.admin, &root] {
        for _ in 0..3 {
            let (tx, body) = slow_body();
            senders.push(tx);
            uploads.push(
                uploading(&app, user, "RAC")
                    .header("content-disposition", "a; filename=a")
                    .header("content-length", &CHUNK.to_string())
                    .body("", body)
                    .send(),
            );
        }
    }
    let half = Bytes::from(vec![1u8; CHUNK / 2]);
    let feeding = join_all(senders.into_iter().map(|tx| async {
        let tx = tx;
        for _ in 0..2 {
            let _ = tx.send(Ok(half.clone())).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }));
    let (results, _) = tokio::join!(join_all(uploads), feeding);
    let with = |s: u16| results.iter().filter(|r| r.status == s).count();
    assert_eq!((with(201), with(409)), (3, 6));
    assert_eq!(usage(&app, &root, "RAC").await["bytes"], 3 * CHUNK);
    assert_eq!(count(app.db(), "attachments").await, 3);
}

/// Make every upload that starts pause between the checks and its commit, so
/// that uploads at the same time meet there.
async fn widen_the_race(app: &TestApp) {
    sqlx::raw_sql(
        "CREATE FUNCTION pause() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN PERFORM pg_sleep(0.1); RETURN NEW; END $$;
         CREATE TRIGGER pause BEFORE INSERT ON attachments FOR EACH ROW EXECUTE FUNCTION pause();",
    )
    .execute(app.db())
    .await
    .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nobody_gets_more_than_four_uploads_by_starting_them_at_once(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "FOU").await;
    widen_the_race(&app).await;
    let (mut senders, mut uploads) = (Vec::new(), Vec::new());
    let refused = std::cell::Cell::new(0);
    for _ in 0..8 {
        let (tx, body) = slow_body();
        senders.push(tx);
        uploads.push(
            uploading(&app, &t.member, "FOU")
                .header("content-disposition", "a; filename=a")
                .header("content-length", "1")
                .body("", body)
                .send()
                .inspect(|_| refused.set(refused.get() + 1)),
        );
    }
    // Nobody finishes before all have been let in or refused.
    let feeding = async {
        while count(app.db(), "attachments").await + refused.get() < 8 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for tx in senders {
            let _ = tx.send(Ok(Bytes::from_static(b"x"))).await;
        }
    };
    let (results, ()) = tokio::join!(join_all(uploads), feeding);
    let with = |s: u16| results.iter().filter(|r| r.status == s).count();
    assert_eq!((with(201), with(429)), (4, 4));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unused_files_cannot_fill_a_project(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SQU").await;
    let root = app.admin("root").await;
    set(&app, &root, json!({ "max_attachment_mib": 1 })).await;
    let whole = vec![1u8; CHUNK];
    let send = |user: &TestUser, key: &str| {
        uploading(&app, user, key)
            .header("content-disposition", "a; filename=a")
            .header("content-length", &CHUNK.to_string())
            .body("", whole.clone())
            .send()
    };
    let mut files = Vec::new();
    for _ in 0..8 {
        files.push(upload(&app, &t.member, "SQU", "a", &whole).await);
    }
    // Room for two more, for four that start at the same moment.
    widen_the_race(&app).await;
    let results = join_all((0..4).map(|_| send(&t.member, "SQU"))).await;
    let with = |s: u16| results.iter().filter(|r| r.status == s).count();
    assert_eq!((with(201), with(409)), (2, 2));
    let refused = results.iter().find(|r| r.status == 409).unwrap();
    assert_eq!(refused.json["type"], "unused_quota_exceeded");

    // It is one person's limit in one project.
    send(&t.admin, "SQU").await.assert_status(201);
    create_project(&app, &t.member, "SQV").await;
    send(&t.member, "SQV").await.assert_status(201);
    // A file that is used does not count, and neither does a deleted one.
    send(&t.member, "SQU").await.assert_status(409);
    let issue = work_support::issue(&app, &t.member, "SQU", "x").await;
    let key = issue["key"].as_str().unwrap();
    let text = comment(&app, &t.member, key, &image(&files[0])).await;
    // It never counts again, also once the cleanup job has noted that nothing
    // refers to it: others cannot block a person with an edit.
    app.delete(&format!("/api/v1/issues/{key}/comments/{text}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let mut conn = app.db().acquire().await.unwrap();
    attachments::housekeeping(&mut conn).await.unwrap();
    drop(conn);
    run_jobs(&app).await;
    let noted = "attachments WHERE was_used AND unused_since IS NOT NULL";
    assert_eq!(count(app.db(), noted).await, 1);
    send(&t.member, "SQU").await.assert_status(201);
    send(&t.member, "SQU").await.assert_status(409);
    app.delete(&format!("/api/v1/attachments/{}", id(&files[1])))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    send(&t.member, "SQU").await.assert_status(201);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn slow_uploads_hold_no_connection_and_no_lock(pool: PgPool) {
    let options = pool.connect_options().as_ref().clone();
    let one = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await
        .unwrap();
    let app = TestApp::new(one.clone());
    let t = team(&app, "SLO").await;
    let mut senders = Vec::new();
    let mut stalled = Vec::new();
    for _ in 0..attachments::store::MAX_PARALLEL {
        let (tx, body) = slow_body();
        tx.send(Ok(Bytes::from(vec![1u8; 100]))).await.unwrap();
        senders.push(tx);
        stalled.push(
            uploading(&app, &t.member, "SLO")
                .header("content-disposition", "a; filename=a")
                .body("", body)
                .send(),
        );
    }
    let others = async {
        while count(app.db(), "attachments").await < attachments::store::MAX_PARALLEL.into() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The project, its quota and the only connection are free.
        upload(&app, &t.admin, "SLO", "b", PNG).await;
        work_support::issue(&app, &t.member, "SLO", "meanwhile").await;
        // But nobody gets more than their share.
        let res = uploading(&app, &t.member, "SLO")
            .header("content-disposition", "a; filename=a")
            .body("", PNG)
            .send()
            .await;
        res.assert_status(429);
        drop(senders);
    };
    let (results, ()) = tokio::join!(join_all(stalled), others);
    assert!(results.iter().all(|r| r.status == 201));
    upload(&app, &t.member, "SLO", "c", PNG).await;
    drop(app);
    one.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unfinished_uploads_leave_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "GON").await;
    let start = |body: axum::body::Body| {
        uploading(&app, &t.member, "GON")
            .header("content-disposition", "a; filename=a")
            .body("", body)
            .send()
    };
    let chunk = || Ok(Bytes::from(vec![1u8; CHUNK]));

    // The connection breaks after the first chunk.
    let (tx, body) = slow_body();
    let sending = async {
        tx.send(chunk()).await.unwrap();
        tx.send(Err(std::io::Error::other("reset"))).await.unwrap();
    };
    let (res, ()) = tokio::join!(start(body), sending);
    res.assert_status(400);
    settled(&app).await;

    // The client goes away: the server drops the request.
    let (tx, body) = slow_body();
    let stored = async {
        tx.send(chunk()).await.unwrap();
        while count(app.db(), "attachment_chunks").await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = start(body) => panic!("it cannot finish"),
        () = stored => {}
    }
    settled(&app).await;
    assert_eq!(count(app.db(), "attachment_chunks").await, 0);
    assert_eq!(usage(&app, &t.member, "GON").await["bytes"], 0);

    // The pod died: housekeeping finds what is older than an upload can take.
    for age in ["15 minutes", "17 minutes"] {
        sqlx::query(
            "WITH c AS (INSERT INTO attachment_contents VALUES (gen_random_uuid()) RETURNING id)
             INSERT INTO attachments (id, content_id, project_id, uploaded_by, name_ct, media_type, size_bytes, created_at)
             SELECT id, id, $1::uuid, $2, '', '', 5, now() - $3::interval FROM c",
        )
        .bind(t.id())
        .bind(t.member.id)
        .bind(age)
        .execute(app.db())
        .await
        .unwrap();
    }
    let task = bootstrap::spawn_housekeeping_every(app.state.clone(), Duration::from_mins(1));
    let swept = async {
        while count(app.db(), "attachments").await > 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), swept)
        .await
        .unwrap();
    task.abort();
    assert_eq!(usage(&app, &t.member, "GON").await["bytes"], 5);
}

/// A request can be cut off just when its upload became a file: cleaning up
/// after the request must leave the file alone.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_upload_that_became_a_file_is_not_removed(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "CUT").await;
    let quota = attachments::store::Quota {
        project: 100,
        unused: 100,
    };
    let key = &app.state.config.secret_key;
    let project = t.id().parse().unwrap();
    let upload = attachments::store::begin(app.db(), key, project, t.member.id, "a", 5, quota)
        .await
        .unwrap();
    let mut finishing = app.db().begin().await.unwrap();
    sqlx::query("UPDATE attachments SET state = 'ready' WHERE id = $1")
        .bind(upload.id)
        .execute(&mut *finishing)
        .await
        .unwrap();
    drop(upload);
    app.someone_waits_for_a_lock().await;
    finishing.commit().await.unwrap();
    let removing = "pg_stat_activity WHERE datname = current_database() AND state = 'active'
                        AND query LIKE 'DELETE FROM attachments%'";
    while count(app.db(), removing).await > 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(count(app.db(), "attachments").await, 1);
    drop(app);
    own.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn access_lost_during_an_upload_ends_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LOS").await;
    let member = format!("/api/v1/projects/LOS/members/{}", t.member.id);
    lose_access(
        &app,
        &t,
        403,
        app.patch(&member).json(json!({ "role": "viewer" })),
    )
    .await;
    app.patch(&member)
        .token(&t.admin)
        .json(json!({ "role": "member" }))
        .send()
        .await
        .assert_status(200);
    lose_access(&app, &t, 404, app.delete(&member)).await;
}

/// `change` happens while the member uploads: the upload ends with `status`.
async fn lose_access(app: &TestApp, t: &Team, status: u16, change: RequestBuilder<'_>) {
    let (tx, body) = slow_body();
    let sending = uploading(app, &t.member, "LOS")
        .header("content-disposition", "a; filename=a")
        .body("", body)
        .send();
    let removed = async {
        tx.send(Ok(Bytes::from_static(PNG))).await.unwrap();
        while count(app.db(), "attachments").await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let changed = change.token(&t.admin).send().await;
        assert!(changed.status.is_success(), "{}", changed.text());
        drop(tx);
    };
    let (res, ()) = tokio::join!(sending, removed);
    res.assert_status(status);
    settled(app).await;
    assert_eq!(count(app.db(), "attachments").await, 0);
}

// ------------------------------------------------------------------- access

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_is_read_by_whoever_reads_what_refers_to_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ACC").await;
    let root = app.admin("root").await;
    let file = upload(&app, &t.member, "ACC", "a.png", PNG).await;
    let who = async || {
        let mut can = Vec::new();
        for user in [&t.member, &t.admin, &t.viewer, &t.outsider, &root] {
            can.push(status(&app, user, &file).await == 200);
        }
        can
    };
    let uploader = [true, false, false, false, false];
    let project = [true, true, true, false, true];
    assert_eq!(who().await, uploader);

    let issue = create_issue(
        &app,
        &t.member,
        "ACC",
        json!({ "summary": "s", "description": image(&file) }),
    )
    .await;
    let key = issue["key"].as_str().unwrap();
    assert_eq!(who().await, project);
    let edit = |body: Value| {
        app.patch(&format!("/api/v1/issues/{key}"))
            .token(&t.member)
            .json(body)
            .send()
    };
    // An edit of something else keeps it, one that removes it ends access.
    edit(json!({ "summary": "t" })).await.assert_status(200);
    assert_eq!(who().await, project);
    // Someone else's edit keeps a picture they did not upload.
    app.patch(&format!("/api/v1/issues/{key}"))
        .token(&t.admin)
        .json(json!({ "description": format!("{} more", image(&file)) }))
        .send()
        .await
        .assert_status(200);
    assert_eq!(who().await, project);
    edit(json!({ "description": "no picture" }))
        .await
        .assert_status(200);
    assert_eq!(who().await, uploader);

    let text = comment(&app, &t.member, key, &image(&file)).await;
    assert_eq!(who().await, project);
    let path = format!("/api/v1/issues/{key}/comments/{text}");
    for (body, expected) in [("gone".to_owned(), uploader), (image(&file), project)] {
        app.patch(&path)
            .token(&t.member)
            .json(json!({ "body": body }))
            .send()
            .await
            .assert_status(200);
        assert_eq!(who().await, expected);
    }
    // Deleting the comment, and an issue with its comments, ends it too.
    app.delete(&path)
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    assert_eq!(who().await, uploader);
    comment(&app, &t.member, key, &image(&file)).await;
    edit(json!({ "description": image(&file) }))
        .await
        .assert_status(200);
    assert_eq!(count(app.db(), "attachment_refs").await, 2);
    app.delete(&format!("/api/v1/issues/{key}"))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    assert_eq!(count(app.db(), "attachment_refs").await, 0);
    assert_eq!(who().await, uploader);

    // The uploader needs the project as well.
    app.delete(&format!("/api/v1/projects/ACC/members/{}", t.member.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    assert_eq!(status(&app, &t.member, &file).await, 404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_without_access_looks_like_no_file(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "SEC").await;
    let file = upload(&app, &t.member, "SEC", "a.png", PNG).await;
    sqlx::query(
        "WITH c AS (INSERT INTO attachment_contents VALUES ($1))
         INSERT INTO attachments (id, content_id, project_id, uploaded_by, name_ct, media_type, size_bytes)
         VALUES ($1, $1, $2::uuid, $3, '', '', 5)",
    )
    .bind(Uuid::nil())
    .bind(t.id())
    .bind(t.member.id)
    .execute(app.db())
    .await
    .unwrap();
    let unknown = Uuid::now_v7().to_string();
    let unfinished = Uuid::nil().to_string();
    let comparable = |mut res: TestResponse| {
        res.headers.remove("x-request-id");
        (res.status, res.headers, res.bytes)
    };
    for suffix in ["", "/content"] {
        for method in [Method::GET, Method::HEAD, Method::DELETE] {
            if method == Method::DELETE && !suffix.is_empty() {
                continue;
            }
            let ask = |user: &TestUser, id: &str| {
                app.request(method.clone(), &format!("/api/v1/attachments/{id}{suffix}"))
                    .token(user)
                    .send()
            };
            let missing = comparable(ask(&t.outsider, &unknown).await);
            assert_eq!(missing.0, 404);
            for (user, id) in [
                (&t.outsider, id(&file)),
                (&t.viewer, id(&file)),
                (&t.admin, id(&file)),
                (&t.member, &unfinished),
            ] {
                // Administrators may delete a file they cannot read.
                if method == Method::DELETE && user.id == t.admin.id {
                    continue;
                }
                assert_eq!(
                    comparable(ask(user, id).await),
                    missing,
                    "{method} {suffix}"
                );
            }
        }
    }
    app.get(&url(&file)).send().await.assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_id_alone_gives_no_access_and_keeps_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "HIJ").await;
    let file = upload(&app, &t.admin, "HIJ", "a.png", PNG).await;
    let issue = work_support::issue(&app, &t.member, "HIJ", "x").await;
    let key = issue["key"].as_str().unwrap();
    comment(&app, &t.member, key, &image(&file)).await;
    create_issue(
        &app,
        &t.member,
        "HIJ",
        json!({ "summary": "s", "description": image(&file) }),
    )
    .await;
    assert_eq!(status(&app, &t.member, &file).await, 404);
    assert_eq!(count(app.db(), "attachment_refs").await, 0);
    assert_eq!(
        count(app.db(), "attachments WHERE unused_since IS NULL").await,
        0
    );

    // From another project, neither a member of both nor the uploader can
    // open it to that project's readers.
    create_project(&app, &t.outsider, "PUB").await;
    add_member(&app, "PUB", &t.outsider, &t.admin, "member").await;
    let public = work_support::issue(&app, &t.outsider, "PUB", "public").await;
    let public = public["key"].as_str().unwrap();
    comment(&app, &t.admin, public, &image(&file)).await;
    comment(&app, &t.outsider, public, &image(&file)).await;
    assert_eq!(status(&app, &t.outsider, &file).await, 404);
    assert_eq!(count(app.db(), "attachment_refs").await, 0);

    // Once its uploader shows it, everyone who reads it can use it as well.
    comment(&app, &t.admin, key, &image(&file)).await;
    assert_eq!(status(&app, &t.member, &file).await, 200);
    assert_eq!(status(&app, &t.outsider, &file).await, 404);
    comment(&app, &t.member, key, &image(&file)).await;
    assert_eq!(count(app.db(), "attachment_refs").await, 2);
    assert_eq!(
        count(app.db(), "attachments WHERE unused_since IS NULL").await,
        1
    );
}

// ------------------------------------------------------------------- delete

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_a_file(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "DEL").await;
    let other = app.user("other").await;
    add_member(&app, "DEL", &t.admin, &other, "member").await;
    let delete = |user: &TestUser, file: &Value| {
        app.delete(&format!("/api/v1/attachments/{}", id(file)))
            .token(user)
            .send()
    };
    let unused = upload(&app, &t.member, "DEL", "a.png", PNG).await;
    delete(&t.member, &unused).await.assert_status(204);
    assert_eq!(status(&app, &t.member, &unused).await, 404);

    let used = upload(&app, &t.member, "DEL", "secret ada@example.com.png", PNG).await;
    let issue = work_support::issue(&app, &t.member, "DEL", "x").await;
    comment(
        &app,
        &t.member,
        issue["key"].as_str().unwrap(),
        &image(&used),
    )
    .await;
    let res = delete(&t.member, &used).await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "attachment_in_use");
    delete(&other, &used).await.assert_status(403);
    delete(&t.viewer, &used).await.assert_status(403);
    delete(&t.outsider, &used).await.assert_status(404);
    let archive = |archived: bool| {
        app.patch("/api/v1/projects/DEL")
            .token(&t.admin)
            .json(json!({ "is_archived": archived }))
            .send()
    };
    archive(true).await.assert_status(200);
    delete(&t.admin, &used).await.assert_status(409);
    archive(false).await.assert_status(200);
    assert_eq!(count(app.db(), "attachments").await, 1);

    delete(&t.admin, &used).await.assert_status(204);
    for table in ["attachments", "attachment_chunks", "attachment_refs"] {
        assert_eq!(count(app.db(), table).await, 0, "{table}");
    }
    let logged: Vec<(Uuid, Option<Uuid>, Value)> = sqlx::query_as(
        "SELECT actor_id, project_id, data FROM audit_log WHERE action = 'attachment.delete' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(logged.len(), 2);
    assert_eq!(logged[1].0, t.admin.id);
    assert_eq!(logged[1].1.map(|p| p.to_string()).as_deref(), Some(t.id()));
    assert_eq!(
        logged[1].2,
        json!({ "uploaded_by": t.member.id, "media_type": "image/png", "size_bytes": PNG.len(), "in_use": true })
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_text_saved_while_its_file_is_deleted_is_still_saved(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "TWO").await;
    let file = upload(&app, &t.member, "TWO", "a.png", PNG).await;
    let issue = work_support::issue(&app, &t.member, "TWO", "x").await;
    let mut deleting = app.db().begin().await.unwrap();
    let file_id: Uuid = id(&file).parse().unwrap();
    assert!(
        !attachments::store::lock(&mut deleting, t.id().parse().unwrap(), file_id)
            .await
            .unwrap()
    );
    let body = image(&file);
    let saving = comment(&app, &t.member, issue["key"].as_str().unwrap(), &body);
    let finish = async {
        app.someone_waits_for_a_lock().await;
        attachments::store::remove(&mut deleting, file_id)
            .await
            .unwrap();
        deleting.commit().await.unwrap();
    };
    tokio::join!(saving, finish);
    assert_eq!(count(app.db(), "comments").await, 1);
    assert_eq!(count(app.db(), "attachment_refs").await, 0);
    drop(app);
    own.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unused_files_are_deleted_after_thirty_days(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OLD").await;
    let old = upload(&app, &t.member, "OLD", "old", PNG).await;
    let young = upload(&app, &t.member, "OLD", "young", PNG).await;
    let used = upload(&app, &t.member, "OLD", "used", PNG).await;
    let lost = upload(&app, &t.member, "OLD", "lost", PNG).await;
    let issue = work_support::issue(&app, &t.member, "OLD", "x").await;
    let key = issue["key"].as_str().unwrap();
    comment(&app, &t.member, key, &image(&used)).await;
    let text = comment(&app, &t.member, key, &image(&lost)).await;
    app.delete(&format!("/api/v1/issues/{key}/comments/{text}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    // `used` looks unused since long, as after a race: its reference counts.
    for (file, age) in [(&old, "31 days"), (&young, "29 days"), (&used, "31 days")] {
        sqlx::query(
            "UPDATE attachments SET unused_since = now() - $2::interval WHERE id = $1::uuid",
        )
        .bind(id(file))
        .bind(age)
        .execute(app.db())
        .await
        .unwrap();
    }
    let queue = async || {
        let mut conn = app.db().acquire().await.unwrap();
        attachments::housekeeping(&mut conn).await.unwrap();
    };
    queue().await;
    queue().await;
    assert_eq!(
        count(app.db(), "jobs WHERE kind = 'attachments.cleanup'").await,
        1
    );
    run_jobs(&app).await;
    let result: Value =
        sqlx::query_scalar("SELECT result FROM jobs WHERE kind = 'attachments.cleanup'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(result, json!({ "deleted": 1, "previews": 0 }));
    for (file, expected) in [(&old, 404), (&young, 200), (&used, 200), (&lost, 200)] {
        assert_eq!(status(&app, &t.member, file).await, expected);
    }
    let unused_since = async |file: &Value| -> Option<chrono::DateTime<chrono::Utc>> {
        sqlx::query_scalar("SELECT unused_since FROM attachments WHERE id = $1::uuid")
            .bind(id(file))
            .fetch_one(app.db())
            .await
            .unwrap()
    };
    assert_eq!(unused_since(&used).await, None);
    let lost_at = unused_since(&lost).await.expect("counts from now");
    assert!(chrono::Utc::now() - lost_at < chrono::TimeDelta::minutes(1));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_used_again_during_its_cleanup_is_kept(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "KEP").await;
    let project: Uuid = t.id().parse().unwrap();
    let file = upload(&app, &t.member, "KEP", "a.png", PNG).await;
    sqlx::query("UPDATE attachments SET unused_since = now() - interval '31 days'")
        .execute(app.db())
        .await
        .unwrap();
    let mut conn = app.db().acquire().await.unwrap();
    attachments::housekeeping(&mut conn).await.unwrap();
    drop(conn);
    // The job finds the file and waits for the text that is being saved.
    let mut saving = app.db().begin().await.unwrap();
    let owner = attachments::Owner::Comment(Uuid::now_v7());
    let by = attachments::By::User(t.member.id);
    attachments::sync_refs(&mut saving, project, owner, by, &[], &image(&file))
        .await
        .unwrap();
    let saved = async {
        app.someone_waits_for_a_lock().await;
        saving.commit().await.unwrap();
    };
    tokio::join!(run_jobs(&app), saved);
    let left = "attachments WHERE unused_since IS NULL";
    assert_eq!(count(app.db(), left).await, 1);
    assert_eq!(count(app.db(), "attachment_chunks").await, 1);
    assert_eq!(count(app.db(), "attachment_refs").await, 1);
    drop(app);
    own.close().await;
}

/// What someone may do is what they may under the lock of the project, not when they asked.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn who_loses_access_meanwhile_deletes_no_file(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "RCE").await;
    let file = upload(&app, &t.member, "RCE", "a", PNG).await;
    let path = format!("/api/v1/attachments/{}", id(&file));
    let delete = |by: &TestUser| app.delete(&path).token(by).send();
    let used = upload(&app, &t.member, "RCE", "b", PNG).await;
    let issue = work_support::issue(&app, &t.member, "RCE", "x").await;
    comment(
        &app,
        &t.member,
        issue["key"].as_str().unwrap(),
        &image(&used),
    )
    .await;
    let delete_used = app.delete(&format!("/api/v1/attachments/{}", id(&used)));
    let delete_used = delete_used.token(&t.admin).send();

    let (admin, member) = (t.admin.id, t.member.id);
    let res = meanwhile(&app, &t, admin, Some("member"), delete_used).await;
    res.assert_status(403);
    // They no longer know of a file of someone else that nothing uses.
    set_role(app.db(), &t, admin, Some("admin")).await;
    let res = meanwhile(&app, &t, admin, Some("member"), delete(&t.admin)).await;
    res.assert_status(404);
    let res = meanwhile(&app, &t, member, Some("viewer"), delete(&t.member)).await;
    res.assert_status(403);
    assert_eq!(
        count(app.db(), "attachments WHERE state = 'ready'").await,
        2
    );
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unused_files_are_listed_and_deleted_without_reading_them(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "UNU").await;
    let path = "/api/v1/projects/UNU/attachments/unused";
    let mut files = Vec::new();
    for _ in 0..4 {
        files.push(upload(&app, &t.member, "UNU", "ada@example.com.png", PNG).await);
    }
    let issue = work_support::issue(&app, &t.member, "UNU", "x").await;
    let key = issue["key"].as_str().unwrap();
    comment(&app, &t.member, key, &image(&files[0])).await;
    sqlx::query("UPDATE attachments SET state = 'uploading' WHERE id = $1::uuid")
        .bind(id(&files[1]))
        .execute(app.db())
        .await
        .unwrap();
    create_project(&app, &t.admin, "UNV").await;
    upload(&app, &t.admin, "UNV", "elsewhere", PNG).await;
    let own = upload(&app, &t.admin, "UNU", "own", PNG).await;

    let list = |user: &TestUser, query: &str| app.get(&format!("{path}{query}")).token(user).send();
    list(&t.outsider, "").await.assert_status(404);
    let res = list(&t.admin, "").await;
    res.assert_status(200);
    files.push(own);
    let expected: Vec<Value> = files[2..]
        .iter()
        .map(|f| {
            json!({ "id": f["id"], "size_bytes": f["size_bytes"],
                "uploaded_by": f["uploaded_by"], "created_at": f["created_at"] })
        })
        .collect();
    assert_eq!(
        res.json["items"],
        json!(expected),
        "nothing but these fields"
    );
    // Everyone else sees their own.
    let theirs = list(&t.member, "").await;
    assert_eq!(theirs.json["items"], json!(expected[..2]));
    assert_eq!(list(&t.viewer, "").await.json["items"], json!([]));
    let first = list(&t.admin, "?limit=1").await;
    assert_eq!(first.json["items"], json!(expected[..1]));
    let cursor = first.json["next_cursor"].as_str().unwrap();
    let second = list(&t.admin, &format!("?limit=2&cursor={cursor}")).await;
    assert_eq!(second.json["items"], json!(expected[1..]));
    assert_eq!(second.json["next_cursor"], Value::Null);

    // The administrator may delete it, but still not read it.
    let unused = &files[2];
    assert_eq!(status(&app, &t.admin, unused).await, 404);
    let other = app.user("other").await;
    add_member(&app, "UNU", &t.admin, &other, "member").await;
    let elsewhere = app.user("elsewhere").await;
    create_project(&app, &elsewhere, "UNW").await;
    let delete = |user: &TestUser| {
        app.delete(&format!("/api/v1/attachments/{}", id(unused)))
            .token(user)
            .send()
    };
    for user in [&other, &t.viewer, &t.outsider, &elsewhere] {
        delete(user).await.assert_status(404);
    }
    delete(&t.admin).await.assert_status(204);
    let left = list(&t.admin, "").await;
    assert_eq!(left.json["items"], json!(expected[1..]));

    // What refers to this one is not live: neither unused nor readable.
    sqlx::query("INSERT INTO attachment_refs VALUES ($1::uuid, 'comments', $2)")
        .bind(id(&files[3]))
        .bind(Uuid::now_v7())
        .execute(app.db())
        .await
        .unwrap();
    app.delete(&format!("/api/v1/attachments/{}", id(&files[3])))
        .token(&t.admin)
        .send()
        .await
        .assert_status(404);
    let left = list(&t.admin, "").await;
    assert_eq!(left.json["items"], json!(expected[2..]));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_an_unused_file_spares_one_that_is_used_by_now(pool: PgPool) {
    let own = own_pool(pool).await;
    let app = TestApp::new(own.clone());
    let t = team(&app, "NOW").await;
    let project: Uuid = t.id().parse().unwrap();
    // The administrator's own file they can read, so they have to say it.
    for (uploader, query) in [(&t.member, ""), (&t.admin, "?unused_only=true")] {
        let file = upload(&app, uploader, "NOW", "a.png", PNG).await;
        let path = format!("/api/v1/attachments/{}{query}", id(&file));
        let mut saving = app.db().begin().await.unwrap();
        let issue = work_support::issue(&app, uploader, "NOW", "x").await;
        let owner = attachments::Owner::Issue(id(&issue).parse().unwrap());
        let by = attachments::By::User(uploader.id);
        attachments::sync_refs(&mut saving, project, owner, by, &[], &image(&file))
            .await
            .unwrap();
        let saved = async {
            app.someone_waits_for_a_lock().await;
            saving.commit().await.unwrap();
        };
        let (res, ()) = tokio::join!(app.delete(&path).token(&t.admin).send(), saved);
        res.assert_status(409);
        assert_eq!(res.json["type"], "attachment_in_use");
        assert_eq!(status(&app, &t.member, &file).await, 200);

        // They read it now, and may delete it, but not as an unused one.
        let path = format!("/api/v1/attachments/{}", id(&file));
        for (query, expected) in [("?unused_only=true", 409), ("", 204)] {
            app.delete(&format!("{path}{query}"))
                .token(&t.admin)
                .send()
                .await
                .assert_status(expected);
        }
    }
    let unused = upload(&app, &t.member, "NOW", "a.png", PNG).await;
    app.delete(&format!(
        "/api/v1/attachments/{}?unused_only=true",
        id(&unused)
    ))
    .token(&t.member)
    .send()
    .await
    .assert_status(204);
    drop(app);
    own.close().await;
}

// ------------------------------------------------------- privacy and imports

/// Finding and erasing an address does not reach into files. It says so.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn erasing_an_address_reports_the_files_it_leaves(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "ERA").await;
    let root = app.in_person(&app.admin("root").await).await;
    let address = "ada@example.com";
    for _ in 0..2 {
        upload(&app, &t.member, "ERA", address, address.as_bytes()).await;
    }
    for (what, found) in [("find", "count"), ("erase", "erased")] {
        let res = app
            .post(&format!("/api/v1/admin/pi/{what}"))
            .token(&root)
            .json(json!({ "email": address }))
            .send()
            .await;
        res.assert_status(200);
        assert_eq!(res.json[found], 0);
        assert_eq!(res.json["attachments_not_searched"], 2, "{what}");
    }
}

/// Archives do not carry files yet, so the files of the imported project are
/// put there by a trigger, as an import will do before it writes the texts.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn imported_texts_refer_to_the_files_of_their_project(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let t: Team = team(&app, "IMP").await;
    let root = app.admin("root").await;
    let file = upload(&app, &t.member, "IMP", "a.png", PNG).await;
    let issue = create_issue(
        &app,
        &t.member,
        "IMP",
        json!({ "summary": "s", "description": image(&file) }),
    )
    .await;
    comment(
        &app,
        &t.member,
        issue["key"].as_str().unwrap(),
        &image(&file),
    )
    .await;
    let archive = export(&app, &root, "/api/v1/projects/IMP/export").await;

    let (target, name) = fresh_instance(&pool).await;
    let boss = target.admin("boss").await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION bring_file() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
             INSERT INTO attachment_contents VALUES ('{0}');
             INSERT INTO attachments (id, content_id, project_id, name_ct, media_type, size_bytes, state)
             VALUES ('{0}', '{0}', NEW.id, '', 'image/png', 5, 'ready');
             RETURN NULL; END $$;
         CREATE TRIGGER bring_file AFTER INSERT ON projects
             FOR EACH ROW EXECUTE FUNCTION bring_file();",
        id(&file)
    )))
    .execute(target.db())
    .await
    .unwrap();
    let plan = upload_archive(&target, &boss, "/api/v1/projects/import", archive).await;
    plan.assert_status(201);
    apply_import(&target, &boss, plan.json["id"].as_str().unwrap(), json!({})).await;
    let mut owners: Vec<String> = sqlx::query_scalar("SELECT owner_table FROM attachment_refs")
        .fetch_all(target.db())
        .await
        .unwrap();
    owners.sort();
    assert_eq!(owners, ["comments", "issues"]);
    assert_eq!(
        count(target.db(), "attachments WHERE unused_since IS NULL").await,
        1
    );
    drop_instance(&pool, target, &name).await;
}
