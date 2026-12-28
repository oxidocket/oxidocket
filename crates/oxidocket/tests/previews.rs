// SPDX-License-Identifier: MPL-2.0

//! Previews of attachments: who gets one, what a hostile document or a
//! converter that lies, hangs or breaks can do, and that people take turns.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod attachment_support;
mod common;
mod converter_support;
mod log_support;
mod portability_support;
mod scan_support;
mod work_support;

use std::time::Duration;

use attachment_support::{comment, count, done, edit, id, link, page, send, upload_bytes};
use axum::http::Method;
use common::{TestApp, TestResponse, TestUser, own_pool};
use converter_support::{Answer, Fake, docx, ole, open_document, pdf, word, xlsx, zip};
use oxidocket::{
    attachments::{self, previews},
    bootstrap,
    chunks::CHUNK,
    converter,
    coord::jobs,
    pieces::{Pace, Sent},
};
use portability_support::{
    apply_import, drop_instance, export, fresh_instance, run_jobs, unpack, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{Team, add_member, issue, listen, open, team};

fn path(file: Uuid) -> String {
    format!("/attachments/{file}/preview")
}

async fn get(app: &TestApp, by: &TestUser, file: Uuid) -> Value {
    done(app, by, Method::GET, &path(file), Value::Null)
        .await
        .json
}

async fn ask(app: &TestApp, by: &TestUser, file: Uuid) -> Value {
    done(app, by, Method::POST, &path(file), Value::Null)
        .await
        .json
}

async fn content(app: &TestApp, by: &TestUser, file: Uuid) -> TestResponse {
    let path = format!("{}/content", path(file));
    send(app, by, Method::GET, &path, Value::Null).await
}

/// Ask, convert, and look again.
async fn converted(app: &TestApp, by: &TestUser, file: Uuid) -> Value {
    ask(app, by, file).await;
    run_jobs(app).await;
    get(app, by, file).await
}

async fn set(app: &TestApp, settings: Value) {
    let root = app.admin(&format!("root{}", Uuid::now_v7().simple())).await;
    done(app, &root, Method::PATCH, "/admin/settings", settings).await;
}

async fn sql(app: &TestApp, statement: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
        .execute(app.db())
        .await
        .unwrap();
}

/// A file that everyone in the project can read.
async fn shared(app: &TestApp, t: &Team, bytes: Vec<u8>) -> Uuid {
    let file = upload_bytes(app, &t.member, t.key(), bytes).await;
    page(app, &t.member, t.key(), &Value::Null, &link(file)).await;
    file
}

// ------------------------------------------------------------------- states

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn without_a_converter_everything_works(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OFF").await;
    for (bytes, state) in [
        (docx(""), "no_converter"),
        (xlsx(""), "no_converter"),
        (ole(&["WordDocument"]), "no_converter"),
        (b"{\\rtf1 a}".to_vec(), "no_converter"),
        (b"just text".to_vec(), "none"),
        (b"\x89PNG\r\n\x1a\n".to_vec(), "none"),
        (zip(&[("a", b"b", false)]), "none"),
    ] {
        let file = upload_bytes(&app, &t.member, "OFF", bytes).await;
        let expected = json!({
            "state": state, "reason": null, "content_url": null, "size_bytes": null,
            "truncated": false, "incomplete": false, "retry_at": null,
        });
        assert_eq!(get(&app, &t.member, file).await, expected);
        assert_eq!(ask(&app, &t.member, file).await, expected);
        let res = content(&app, &t.member, file).await;
        res.assert_status(404);
        assert_eq!(res.json["type"], "preview_not_ready");
    }
    assert_eq!(count(app.db(), "attachment_previews").await, 0);
    assert_eq!(count(app.db(), "jobs").await, 0);

    // A PDF is its own preview, whatever there is.
    let file = upload_bytes(&app, &t.member, "OFF", pdf(1)).await;
    let own = get(&app, &t.member, file).await;
    assert_eq!(own["state"], "ready");
    assert_eq!(
        own["content_url"],
        format!("/api/v1/attachments/{file}/content")
    );
    assert_eq!(own["size_bytes"], pdf(1).len());
    assert_eq!(ask(&app, &t.member, file).await, own);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_document_is_converted_once_when_somebody_asks(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(own_pool(pool).await);
    let t = team(&app, "DOC").await;
    listen(&app).await;
    let marker = "zz-find-me-in-the-database-zz";
    let file = shared(&app, &t, docx(marker)).await;
    let mut result = pdf(1);
    result.extend(marker.repeat(2 * CHUNK / marker.len()).as_bytes());
    fake.answer(Answer::Now(200, result.clone()));

    assert_eq!(get(&app, &t.viewer, file).await["state"], "available");
    run_jobs(&app).await;
    assert_eq!(fake.received().len(), 0, "not before somebody asks");

    let topic = format!("attachment:{file}");
    let (_, mut stream, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(stream.next().await.0, "ready");
    // Viewers may ask, and asking again changes nothing.
    for by in [&t.viewer, &t.member, &t.viewer] {
        assert_eq!(ask(&app, by, file).await["state"], "waiting");
    }
    assert_eq!(count(app.db(), "jobs WHERE status = 'queued'").await, 1);
    // Administrators read the jobs: who looks at files is not for them.
    assert_eq!(
        count(app.db(), "jobs WHERE created_by IS NOT NULL").await,
        0
    );
    assert_eq!(
        count(
            app.db(),
            "jobs WHERE created_by IS NULL AND caused_by <> '00000000-0000-0000-0000-000000000000'"
        )
        .await,
        1
    );
    run_jobs(&app).await;
    assert_eq!(fake.received().len(), 1);
    for state in ["waiting", "converting", "ready"] {
        let (kind, event) = stream.next().await;
        assert_eq!(kind, "attachment.preview");
        assert_eq!(
            event["data"],
            json!({ "attachment_id": file, "state": state, "reason": null })
        );
    }

    let ready = get(&app, &t.viewer, file).await;
    let url = format!("/api/v1/attachments/{file}/preview/content");
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["content_url"], url);
    assert_eq!(ready["size_bytes"], result.len());
    assert_eq!(ask(&app, &t.member, file).await, ready);
    run_jobs(&app).await;
    assert_eq!(fake.received().len(), 1);

    let res = content(&app, &t.viewer, file).await;
    res.assert_status(200);
    assert!(res.bytes == result);
    for (name, value) in [
        ("content-type", "application/pdf"),
        ("cache-control", "private, no-cache"),
        ("content-security-policy", "sandbox; default-src 'none'"),
        ("x-content-type-options", "nosniff"),
        (
            "content-disposition",
            "attachment; filename=\"a.pdf\"; filename*=UTF-8''a.pdf",
        ),
    ] {
        assert_eq!(res.header(name), Some(value), "{name}");
    }
    let etag = res.header("etag").unwrap().to_owned();
    let with = |name: &'static str, value: String| {
        let request = app.get(&url).token(&t.viewer).header(name, &value);
        request.send()
    };
    with("if-none-match", etag).await.assert_status(304);
    let middle = with("range", format!("bytes={}-{}", CHUNK - 2, CHUNK + 1)).await;
    middle.assert_status(206);
    assert!(middle.bytes == result[CHUNK - 2..CHUNK + 2]);
    // It is read in the same turns as any file.
    let (pieces, soon) = (app.state.answers.pieces.clone(), Duration::from_millis(100));
    let piece = async || {
        let (sent, mut pace) = (Sent::default(), Pace::default());
        let read = async |size: usize| Ok::<_, ()>(vec![0; size].into());
        pieces
            .next(t.viewer.id, &sent, &mut pace, CHUNK, read)
            .await
    };
    let mut unread = Vec::new();
    while let Ok(piece) = tokio::time::timeout(soon, piece()).await {
        unread.push(piece);
    }
    let waiting = content(&app, &t.viewer, file);
    assert!(tokio::time::timeout(soon * 5, waiting).await.is_err());
    drop(unread);
    assert!(content(&app, &t.viewer, file).await.bytes == result);

    // Sealed at rest, and not in the quota.
    assert_eq!(
        scan_support::plaintext_hits(app.db(), marker).await,
        Vec::<String>::new()
    );
    assert_eq!(count(app.db(), "attachment_preview_chunks").await, 3);
    let usage = done(
        &app,
        &t.member,
        Method::GET,
        "/projects/DOC/attachments/usage",
        Value::Null,
    )
    .await;
    assert_eq!(usage.json["bytes"], docx(marker).len());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_long_document_says_that_there_is_more(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "LNG").await;
    for (pages, truncated) in [
        (converter::MAX_PAGES, false),
        (converter::MAX_PAGES + 1, true),
    ] {
        fake.answer(Answer::Now(200, pdf(pages)));
        let file = upload_bytes(&app, &t.member, "LNG", docx(&pages.to_string())).await;
        let ready = converted(&app, &t.member, file).await;
        assert_eq!(ready["state"], "ready");
        assert_eq!(ready["truncated"], truncated, "{pages}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_file_over_the_limit_is_not_converted(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "BIG").await;
    let file = upload_bytes(&app, &t.member, "BIG", docx("")).await;
    let size = |n: u64| format!("UPDATE attachments SET size_bytes = {n}");
    sql(&app, &size(converter::MAX_SOURCE + 1)).await;
    assert_eq!(get(&app, &t.member, file).await["state"], "too_large");
    assert_eq!(ask(&app, &t.member, file).await["state"], "too_large");
    sql(&app, &size(converter::MAX_SOURCE)).await;
    assert_eq!(get(&app, &t.member, file).await["state"], "available");
}

// ------------------------------------------------------------------- access

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn whoever_can_read_the_file_can_read_the_preview(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "ACC").await;
    // Only its uploader reads a file that nothing refers to.
    let file = upload_bytes(&app, &t.member, "ACC", docx("")).await;
    converted(&app, &t.member, file).await;
    let everything = async |by: &TestUser| {
        let mut seen = Vec::new();
        for (method, path) in [
            (Method::GET, path(file)),
            (Method::POST, path(file)),
            (Method::GET, format!("{}/content", path(file))),
        ] {
            seen.push(send(&app, by, method, &path, Value::Null).await.status);
        }
        let (status, _, _) = open(&app, Some(by), &format!("attachment:{file}")).await;
        seen.push(status.try_into().unwrap());
        seen
    };
    assert_eq!(everything(&t.member).await, [200; 4]);
    for by in [&t.admin, &t.viewer, &t.outsider] {
        assert_eq!(everything(by).await, [404; 4]);
    }
    let p = page(&app, &t.member, "ACC", &Value::Null, &link(file)).await;
    for by in [&t.admin, &t.viewer] {
        assert_eq!(everything(by).await, [200; 4]);
    }
    assert_eq!(everything(&t.outsider).await, [404; 4]);
    let trash = format!("/pages/{}", id(&p));
    done(&app, &t.member, Method::DELETE, &trash, Value::Null).await;
    assert_eq!(everything(&t.viewer).await, [404; 4]);
    assert_eq!(everything(&t.member).await, [200; 4]);

    // A key that only reads can look, but not ask.
    let reader = app.user_with_scopes("acc_reader", &["read"]).await;
    add_member(&app, "ACC", &t.admin, &reader, "member").await;
    assert_eq!(everything(&reader).await, [200, 403, 200, 200]);
}

/// What `by` gets for the state, the request, the PDF and the events.
async fn seen(app: &TestApp, by: &TestUser, file: Uuid) -> [u16; 4] {
    let looked = send(app, by, Method::GET, &path(file), Value::Null).await;
    let asked = send(app, by, Method::POST, &path(file), Value::Null).await;
    let read = content(app, by, file).await;
    let (follows, _, _) = open(app, Some(by), &format!("attachment:{file}")).await;
    let [looked, asked, read] = [looked, asked, read].map(|res| res.status.as_u16());
    [looked, asked, read, follows]
}

/// The same rule as for the file in personal spaces, old versions and areas.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn previews_in_spaces_and_old_versions_are_read_like_their_files(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(own_pool(pool).await);
    let mut people = Vec::new();
    for name in ["ada", "vic", "out"] {
        people.push(app.user(name).await);
    }
    let [ada, vic, out] = people.try_into().ok().unwrap();
    let root = app.in_person(&app.admin("boss").await).await;
    listen(&app).await;
    let space = done(&app, &ada, Method::POST, "/me/space", json!({}))
        .await
        .json;
    let space = id(&space).to_string();
    add_member(&app, &space, &ada, &vic, "viewer").await;
    let file = upload_bytes(&app, &ada, &space, docx("")).await;
    let p = page(&app, &ada, &space, &Value::Null, &link(file)).await;
    assert_eq!(converted(&app, &ada, file).await["state"], "ready");
    // Only an old version refers to it now.
    edit(&app, &ada, &p, "nothing").await;
    for by in [&ada, &vic] {
        assert_eq!(seen(&app, by, file).await, [200; 4]);
    }
    for by in [&out, &root] {
        assert_eq!(seen(&app, by, file).await, [404; 4]);
    }

    // An administrator's hour, and its end, about which nothing is said.
    let access = format!("/admin/spaces/{space}/access");
    let why = json!({ "reason": "ticket 7" });
    done(&app, &root, Method::POST, &access, why).await;
    assert_eq!(seen(&app, &root, file).await, [200; 4]);
    sql(
        &app,
        "UPDATE space_access SET expires_at = now() + interval '2 seconds'",
    )
    .await;
    let topic = format!("attachment:{file}");
    let (_, mut stream, _) = open(&app, Some(&root), &topic).await;
    assert_eq!(stream.next().await.0, "ready");
    assert_eq!(stream.next().await.0, "revoked");
    assert_eq!(seen(&app, &root, file).await, [404; 4]);

    // Switched off: the owner still reads.
    let (_, mut stream, _) = open(&app, Some(&vic), &topic).await;
    assert_eq!(stream.next().await.0, "ready");
    set(&app, json!({ "personal_spaces_enabled": false })).await;
    assert_eq!(stream.next().await.0, "revoked");
    assert_eq!(seen(&app, &vic, file).await, [404; 4]);
    assert_eq!(seen(&app, &ada, file).await, [200; 4]);
}

/// A stream about a file ends when the last text that somebody could read it
/// through no longer refers to it, not a minute later.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn events_about_a_preview_end_with_the_last_reference(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let t = team(&app, "END").await;
    listen(&app).await;
    let about = issue(&app, &t.member, "END", "x").await;
    let on_issue = format!("/issues/{}", about["key"].as_str().unwrap());
    for what in ["comment deleted", "comment edited", "description edited"] {
        let file = upload_bytes(&app, &t.member, "END", docx(what)).await;
        let (method, path, body) = if what == "description edited" {
            let text = json!({ "description": link(file) });
            done(&app, &t.member, Method::PATCH, &on_issue, text).await;
            (
                Method::PATCH,
                on_issue.clone(),
                json!({ "description": "" }),
            )
        } else {
            let said = comment(&app, &t.member, &about, &link(file)).await;
            let path = format!("{on_issue}/comments/{said}");
            if what == "comment edited" {
                (Method::PATCH, path, json!({ "body": "x" }))
            } else {
                (Method::DELETE, path, Value::Null)
            }
        };
        work_support::caught_up(&app).await;
        let (_, mut stream, _) = open(&app, Some(&t.viewer), &format!("attachment:{file}")).await;
        assert_eq!(stream.next().await.0, "ready", "{what}");
        done(&app, &t.member, method, &path, body).await;
        assert_eq!(stream.next().await.0, "revoked", "{what}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn copies_share_a_preview_and_the_last_takes_it_along(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(own_pool(pool).await);
    let t = team(&app, "OLD").await;
    work_support::create_project(&app, &t.admin, "NEW").await;
    listen(&app).await;
    let file = shared(&app, &t, docx("")).await;
    let second = page(&app, &t.member, "OLD", &Value::Null, &link(file)).await;
    // The other page keeps the file, so this one takes a copy along.
    let to = json!({ "project": "NEW", "parent_id": null });
    let path = format!("/pages/{}/move", id(&second));
    done(&app, &t.admin, Method::POST, &path, to).await;
    let copy: Uuid = sqlx::query_scalar("SELECT id FROM attachments WHERE id <> $1")
        .bind(file)
        .fetch_one(app.db())
        .await
        .unwrap();

    let (_, mut stream, _) = open(&app, Some(&t.admin), &format!("attachment:{copy}")).await;
    stream.next().await;
    converted(&app, &t.viewer, file).await;
    assert_eq!(stream.next().await.1["data"]["state"], "waiting");
    let ready = get(&app, &t.admin, copy).await;
    assert_eq!(ready["state"], "ready");
    assert_eq!(content(&app, &t.admin, copy).await.bytes, pdf(1));
    assert_eq!(fake.received().len(), 1);

    for (gone, left) in [(file, 1), (copy, 0)] {
        let path = format!("/attachments/{gone}");
        done(&app, &t.admin, Method::DELETE, &path, Value::Null).await;
        for table in ["attachment_previews", "attachment_preview_chunks"] {
            assert_eq!(count(app.db(), table).await, left, "{table}");
        }
    }
}

// --------------------------------------------------- what the converter gets

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_converter_learns_nothing_but_the_document(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "SEC").await;
    let logs = log_support::Logs::default();
    let guard = logs.capture();
    let marker = "the-only-content";
    let res = app
        .post("/api/v1/projects/SEC/attachments?name=ada@example.com%20salary.docx")
        .token(&t.member)
        .body("", docx(marker))
        .send()
        .await;
    let file = id(&res.json);
    assert_eq!(converted(&app, &t.member, file).await["state"], "ready");
    drop(guard);
    assert!(!logs.text().contains("salary"));

    let [sent] = fake.received().try_into().unwrap();
    assert_eq!(sent.path, "/forms/libreoffice/convert");
    let mut names: Vec<_> = sent.headers.keys().map(ToString::to_string).collect();
    names.sort();
    assert_eq!(names, ["accept", "content-length", "content-type", "host"]);
    let body = String::from_utf8_lossy(&sent.body).into_owned();
    let members = sent.members();
    assert!(members["word/document.xml"].contains(marker));
    assert!(body.contains("filename=\"document.docx\""));
    assert!(body.contains("name=\"nativePages\"\r\n\r\n1-201\r\n"));
    // (Not just "ada": the separator is a random number in hexadecimal.)
    for secret in ["ada@", "salary", "SEC", &file.to_string(), t.id()] {
        assert!(!body.contains(secret), "{secret}");
        assert!(!format!("{:?}", sent.headers).contains(secret), "{secret}");
    }
}

/// The separator of the form is new each time, or a document could end its
/// part and add a file of another type.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_document_cannot_break_out_of_the_form(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "FRM").await;
    let mut separators = Vec::new();
    for mark in ["a", "b"] {
        let file = upload_bytes(&app, &t.member, "FRM", docx(mark)).await;
        converted(&app, &t.member, file).await;
        let sent = fake.received().pop().unwrap();
        let kind = sent.headers["content-type"].to_str().unwrap().to_owned();
        separators.push(kind.split_once("boundary=").unwrap().1.to_owned());
    }
    assert_ne!(separators[0], separators[1]);
    assert_eq!(separators[0].len(), 32);
}

/// Spreadsheets and the formats before 2007 cannot be made safe, so they have a
/// switch, which is off. The others are made again, whatever it says.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unsafe_formats_have_a_switch_of_their_own(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "XLS").await;
    let mut files = Vec::new();
    for (bytes, sent_as) in [
        (xlsx("a"), "xlsx"),
        (open_document("spreadsheet", "", &[]), "ods"),
        (ole(&["Workbook"]), "xls"),
        // LibreOffice does not mind the case, and neither do we.
        (ole(&["WORKBOOK", "WordDocument"]), "xls"),
        (ole(&["WordDocument"]), "doc"),
        (ole(&["PowerPoint Document"]), "ppt"),
        (b"{\\rtf1 a}".to_vec(), "rtf"),
    ] {
        let file = upload_bytes(&app, &t.member, "XLS", bytes.clone()).await;
        assert_eq!(
            converted(&app, &t.member, file).await["state"],
            "no_converter"
        );
        files.push((file, bytes, sent_as));
    }
    assert_eq!(count(app.db(), "attachment_previews").await, 0);
    assert_eq!(fake.received().len(), 0);

    let switch = async |on: bool| set(&app, json!({ "unsafe_previews_enabled": on })).await;
    switch(true).await;
    for (file, bytes, sent_as) in &files {
        assert_eq!(
            converted(&app, &t.member, *file).await["state"],
            "ready",
            "{sent_as}"
        );
        let sent = fake.received().pop().unwrap().body;
        assert!(sent.windows(bytes.len()).any(|w| w == bytes), "{sent_as}");
        let name = format!("filename=\"document.{sent_as}\"");
        assert!(String::from_utf8_lossy(&sent).contains(&name), "{sent_as}");
    }
    // Protected by a password: not sent at all.
    let before = fake.received().len();
    let protected = ole(&["EncryptionInfo", "EncryptedPackage"]);
    let file = upload_bytes(&app, &t.member, "XLS", protected).await;
    assert_eq!(
        converted(&app, &t.member, file).await["reason"],
        "unreadable"
    );
    assert_eq!(fake.received().len(), before);

    // Previews that are there follow the switch, and come back with it.
    switch(false).await;
    for (file, _, sent_as) in &files {
        assert_eq!(
            get(&app, &t.member, *file).await["state"],
            "no_converter",
            "{sent_as}"
        );
        content(&app, &t.member, *file).await.assert_status(404);
    }
    switch(true).await;
    assert_eq!(get(&app, &t.member, files[0].0).await["state"], "ready");

    // Switched off while it waits.
    let late = upload_bytes(&app, &t.member, "XLS", xlsx("late")).await;
    ask(&app, &t.member, late).await;
    switch(false).await;
    run_jobs(&app).await;
    assert_eq!(get(&app, &t.member, late).await["state"], "no_converter");
    assert_eq!(fake.received().len(), before);
    switch(true).await;
    assert_eq!(get(&app, &t.member, late).await["state"], "available");

    set(&app, json!({ "office_previews_enabled": false })).await;
    for bytes in [docx("off"), xlsx("off")] {
        let file = upload_bytes(&app, &t.member, "XLS", bytes).await;
        assert_eq!(ask(&app, &t.member, file).await["state"], "no_converter");
    }
}

/// What is sent is the document we made, with the switch off and on. How it is
/// made is in `tests/documents.rs`.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn documents_are_made_again(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "NEW").await;
    for on in [false, true] {
        set(&app, json!({ "unsafe_previews_enabled": on })).await;
        let hidden = xlsx("in-the-workbook");
        let body = format!("<w:p><w:r><w:t>seen {on}</w:t></w:r></w:p>");
        for bytes in [
            word(&body, &[("word/embeddings/a.xlsx", &hidden)]),
            open_document(
                "text",
                &format!("<text:p>seen {on}</text:p>"),
                &[("Object 1", &hidden)],
            ),
        ] {
            let file = upload_bytes(&app, &t.member, "NEW", bytes).await;
            assert_eq!(converted(&app, &t.member, file).await["state"], "ready");
            let sent = fake.received().pop().unwrap();
            assert!(!String::from_utf8_lossy(&sent.body).contains("in-the-workbook"));
            let all = sent.members();
            assert!(all.values().any(|m| m.contains(&format!("seen {on}"))));
            assert!(!all.values().any(|m| m.contains("in-the-workbook")));
            assert!(
                !all.keys()
                    .any(|name| name.contains("embed") || name.contains("Object"))
            );
        }
    }
    // The answer says whether something is missing.
    let hidden = xlsx("");
    let chart = "<draw:frame><draw:object xlink:href=\"Object 1\"/></draw:frame>";
    for (body, incomplete) in [(chart, true), ("<text:p/>", false)] {
        let bytes = open_document("text", body, &[("Object 1", &hidden)]);
        let file = upload_bytes(&app, &t.member, "NEW", bytes).await;
        assert_eq!(get(&app, &t.member, file).await["incomplete"], false);
        let ready = converted(&app, &t.member, file).await;
        assert_eq!(ready["incomplete"], incomplete, "{ready}");
    }
    // One without a main part is not sent.
    let before = fake.received().len();
    let nothing = zip(&[("word/document.xml", b"<w:document/>", true)]);
    let file = upload_bytes(&app, &t.member, "NEW", nothing).await;
    let failed = converted(&app, &t.member, file).await;
    assert_eq!(failed["reason"], "unreadable");
    assert_eq!(fake.received().len(), before);
}

// ------------------------------------------------ what the converter answers

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failure_because_of_the_document_is_final(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool.clone());
    let hurried = fake.app_with(pool, |c| c.timeout = Duration::from_millis(300));
    let t = team(&app, "BAD").await;
    let late = Duration::from_millis(150);
    let large = [pdf(1), vec![b' '; converter::MAX_RESULT]].concat();
    for (what, answer, reason, tries) in [
        (
            "unreadable",
            Answer::Now(400, b"ada@example.com".to_vec()),
            "unreadable",
            1,
        ),
        ("memory", Answer::Now(422, vec![]), "out_of_memory", 1),
        (
            "its time limit",
            Answer::After(late, 503, vec![]),
            "timeout",
            1,
        ),
        (
            "too slow",
            Answer::After(Duration::from_secs(9), 200, pdf(1)),
            "timeout",
            1,
        ),
        ("dripping", Answer::Drip, "timeout", 1),
        ("too large", Answer::Now(200, large), "result_too_large", 1),
        // These can be chance: they are tried again, but not forever.
        ("a crash", Answer::Now(500, vec![]), "unreadable", 3),
        ("half an answer", Answer::HangUp, "unreadable", 3),
        (
            "not a PDF",
            Answer::Now(200, b"<script>".to_vec()),
            "unreadable",
            3,
        ),
        ("nothing", Answer::Now(200, vec![]), "unreadable", 3),
        (
            "almost",
            Answer::Now(200, b"%PDF".to_vec()),
            "unreadable",
            3,
        ),
    ] {
        let app = if reason == "timeout" { &hurried } else { &app };
        let before = fake.received().len();
        fake.answer(answer);
        let file = upload_bytes(app, &t.member, "BAD", docx(what)).await;
        let failed = converted(app, &t.member, file).await;
        assert_eq!(failed["state"], "failed", "{what}");
        assert_eq!(failed["reason"], reason, "{what}");
        assert_eq!(failed["retry_at"], Value::Null, "{what}");
        assert_eq!(fake.received().len() - before, tries, "{what}");
        // Asking again is no use, now or later.
        fake.answer(Answer::Now(200, pdf(1)));
        assert_eq!(converted(app, &t.member, file).await, failed, "{what}");
        content(app, &t.member, file).await.assert_status(404);
    }
    assert_eq!(count(app.db(), "attachment_preview_chunks").await, 0);
    // A document that cannot be converted is no failed job, and what the
    // converter says about it is not kept.
    assert_eq!(count(app.db(), "jobs WHERE status <> 'succeeded'").await, 0);
    let kept = scan_support::plaintext_hits(app.db(), "ada@example.com").await;
    assert_eq!(kept, Vec::<String>::new());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_converter_that_is_away_can_be_asked_again_later(pool: PgPool) {
    let (fake, elsewhere) = (Fake::start().await, Fake::start().await);
    let app = fake.app(pool);
    let t = team(&app, "AWY").await;
    let file = upload_bytes(&app, &t.member, "AWY", docx("")).await;
    for answer in [
        // At once: a proxy without a converter behind it.
        Answer::Now(503, vec![]),
        Answer::Now(502, vec![]),
        Answer::Now(404, vec![]),
        Answer::Now(401, vec![]),
        // Never followed.
        Answer::Redirect(format!("{}/forms/libreoffice/convert", elsewhere.url)),
    ] {
        let before = fake.received().len();
        fake.answer(answer);
        let failed = converted(&app, &t.member, file).await;
        assert_eq!(failed["reason"], "unavailable");
        assert!(failed["retry_at"].is_string());
        assert_eq!(fake.received().len() - before, 1);
        // Not before its time, and never by itself.
        assert_eq!(converted(&app, &t.member, file).await, failed);
        previews::housekeeping(&app.state).await.unwrap();
        run_jobs(&app).await;
        assert_eq!(fake.received().len() - before, 1);
        sql(&app, "UPDATE attachment_previews SET retry_at = now()").await;
    }
    assert_eq!(elsewhere.received().len(), 0);
    // However often it was away: that is not the fault of the document.
    fake.answer(Answer::Now(500, vec![]));
    ask(&app, &t.member, file).await;
    jobs::run_once(&app.state, "one").await.unwrap();
    assert_eq!(get(&app, &t.member, file).await["state"], "waiting");
    fake.answer(Answer::Now(200, pdf(1)));
    run_jobs(&app).await;
    assert_eq!(get(&app, &t.member, file).await["state"], "ready");
}

/// A converter that has another document refuses this one at once. So nobody's
/// document runs out of time because of someone else's.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_busy_converter_is_asked_again_for_a_while(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool.clone());
    let t = team(&app, "BSY").await;
    fake.answer(Answer::Busy(2));
    let file = upload_bytes(&app, &t.member, "BSY", docx("")).await;
    assert_eq!(converted(&app, &t.member, file).await["state"], "ready");
    assert_eq!(fake.received().len(), 3);

    // (A pause is half a second: after one, a third of this is over.)
    let app = fake.app_with(pool, |c| c.timeout = Duration::from_millis(1_450));
    fake.answer(Answer::Now(429, vec![]));
    let file = upload_bytes(&app, &t.member, "BSY", docx("other")).await;
    let failed = converted(&app, &t.member, file).await;
    assert_eq!(failed["reason"], "unavailable");
    assert!(failed["retry_at"].is_string());
    assert_eq!(fake.received().len(), 5);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_address_without_a_converter_is_reported(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app_with(pool.clone(), |c| {
        // Nothing listens there.
        *c = converter::Converter::new("http://127.0.0.1:9", 1).unwrap();
    });
    let t = team(&app, "NIL").await;
    let file = upload_bytes(&app, &t.member, "NIL", docx("")).await;
    assert_eq!(
        converted(&app, &t.member, file).await["reason"],
        "unavailable"
    );
    let root = app.admin("root").await;
    for (app, status) in [(&app, "warn"), (&fake.app(pool), "ok")] {
        let report = done(
            app,
            &root,
            Method::GET,
            "/admin/system/health-checks",
            Value::Null,
        )
        .await;
        let checks = report.json["checks"].as_array().unwrap().clone();
        let check = checks.iter().find(|c| c["id"] == "converter").unwrap();
        assert_eq!(check["status"], status, "{check}");
        assert!(!check.to_string().contains("127.0.0.1"));
        let system = done(app, &root, Method::GET, "/admin/system", Value::Null).await;
        assert_eq!(system.json["subsystems"]["converter_configured"], true);
    }
}

// -------------------------------------------------------------------- queue

/// The order in which the documents (`docx(mark)`) reached the converter.
fn order(fake: &Fake, marks: &[&str]) -> Vec<String> {
    fake.received()
        .iter()
        .map(|r| {
            let body = &r.members()["word/document.xml"];
            let found = marks.iter().find(|m| body.contains(&format!(">{m}<")));
            (*found.unwrap()).to_owned()
        })
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn people_take_turns(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "TRN").await;
    let marks = ["m1", "m2", "m3", "m4", "a1", "a2"];
    for mark in marks {
        let by = if mark.starts_with('m') {
            &t.member
        } else {
            &t.admin
        };
        let file = upload_bytes(&app, by, "TRN", docx(mark)).await;
        ask(&app, by, file).await;
    }
    run_jobs(&app).await;
    assert_eq!(order(&fake, &marks), ["m1", "a1", "m2", "a2", "m3", "m4"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_converter_never_gets_more_than_it_can_do(pool: PgPool) {
    let pool = own_pool(pool).await;
    let fake = Fake::start().await;
    fake.answer(Answer::Wait);
    // Two pods, each of which could run two.
    let pods = [fake.app(pool.clone()), fake.app(pool)];
    let t = team(&pods[0], "CAP").await;
    let mut files = Vec::new();
    for i in 0..3 {
        let file = upload_bytes(&pods[0], &t.member, "CAP", docx(&i.to_string())).await;
        ask(&pods[0], &t.member, file).await;
        files.push(file);
    }
    let first = tokio::spawn({
        let state = pods[0].state.clone();
        async move { jobs::run_once(&state, "one").await.unwrap() }
    });
    fake.has_received(1).await;
    // The others find it busy, and give up their jobs.
    for pod in &pods {
        run_jobs(pod).await;
    }
    assert_eq!(fake.received().len(), 1);
    assert_eq!(count(pods[0].db(), "jobs WHERE status = 'queued'").await, 0);
    // Whoever is done sees to the next.
    fake.go_on(3);
    first.await.unwrap();
    run_jobs(&pods[1]).await;
    assert_eq!(fake.received().len(), 3);
    for file in files {
        assert_eq!(get(&pods[0], &t.member, file).await["state"], "ready");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn what_a_dead_worker_had_is_done_by_another(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "DED").await;
    let file = upload_bytes(&app, &t.member, "DED", docx("")).await;
    let die = |attempts: i32| {
        format!(
            "DELETE FROM jobs; UPDATE attachment_previews SET state = 'converting',
                    attempts = {attempts}, claim = gen_random_uuid(), reason = NULL,
                    lease_until = now() - interval '1 second'"
        )
    };
    ask(&app, &t.member, file).await;
    sql(&app, &die(1)).await;
    previews::housekeeping(&app.state).await.unwrap();
    assert_eq!(get(&app, &t.member, file).await["state"], "waiting");
    // After a second one nothing is tried again by itself, nor today. But it
    // can be chance: a day later somebody can ask once more.
    sql(&app, &die(2)).await;
    previews::housekeeping(&app.state).await.unwrap();
    let failed = get(&app, &t.member, file).await;
    assert_eq!(failed["reason"], "unavailable");
    let retry_at: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(failed["retry_at"].clone()).unwrap();
    let hours = (retry_at - chrono::Utc::now()).num_hours();
    assert!((22..=24).contains(&hours), "{hours}");
    assert_eq!(ask(&app, &t.member, file).await, failed);
    previews::housekeeping(&app.state).await.unwrap();
    assert_eq!(count(app.db(), "jobs").await, 0);
    let day = "UPDATE attachment_previews SET retry_at = now()";
    sql(&app, day).await;
    previews::housekeeping(&app.state).await.unwrap();
    assert_eq!(count(app.db(), "jobs").await, 0);
    assert_eq!(ask(&app, &t.member, file).await["state"], "waiting");
    // The attempts are not forgotten: a third crash is the last.
    let sql_attempts = "attachment_previews WHERE attempts = 2";
    assert_eq!(count(app.db(), sql_attempts).await, 1);
    sql(&app, &die(3)).await;
    previews::housekeeping(&app.state).await.unwrap();
    let failed = get(&app, &t.member, file).await;
    assert_eq!(failed["reason"], "unreadable");
    assert_eq!(failed["retry_at"], Value::Null);
    assert_eq!(ask(&app, &t.member, file).await, failed);
    assert_eq!(count(app.db(), "jobs").await, 0);
    sql(
        &app,
        "UPDATE attachment_previews SET state = 'waiting', reason = NULL, attempts = 0",
    )
    .await;
    // The housekeeping of the server does it.
    let task = bootstrap::spawn_housekeeping_every(app.state.clone(), Duration::from_millis(50));
    let queued = async {
        while count(app.db(), "jobs WHERE kind = 'attachments.convert'").await == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), queued)
        .await
        .unwrap();
    task.abort();
    run_jobs(&app).await;
    assert_eq!(get(&app, &t.member, file).await["state"], "ready");
}

/// The result of a worker that was taken for dead, or of a file that is gone.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_late_result_is_dropped(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(own_pool(pool).await);
    let t = team(&app, "LAT").await;
    for (i, meanwhile) in [
        "UPDATE attachment_previews SET claim = gen_random_uuid()",
        "DELETE FROM attachments",
    ]
    .into_iter()
    .enumerate()
    {
        fake.answer(Answer::Wait);
        let file = upload_bytes(&app, &t.member, "LAT", docx(&i.to_string())).await;
        ask(&app, &t.member, file).await;
        let worker = tokio::spawn({
            let state = app.state.clone();
            async move { jobs::run_once(&state, "one").await.unwrap() }
        });
        fake.has_received(i + 1).await;
        // Nothing is locked while the converter works.
        sql(&app, meanwhile).await;
        fake.go_on(1);
        worker.await.unwrap();
        assert_eq!(count(app.db(), "attachment_preview_chunks").await, 0);
        assert_eq!(
            count(app.db(), "attachment_previews WHERE state = 'ready'").await,
            0
        );
        assert_eq!(count(app.db(), "jobs WHERE status <> 'succeeded'").await, 0);
        sql(&app, "DELETE FROM attachments").await;
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_pod_that_stops_gives_its_document_back(pool: PgPool) {
    let fake = Fake::start().await;
    fake.answer(Answer::Wait);
    let app = fake.app(own_pool(pool).await);
    let t = team(&app, "STP").await;
    let file = upload_bytes(&app, &t.member, "STP", docx("")).await;
    ask(&app, &t.member, file).await;
    let worker = tokio::spawn({
        let state = app.state.clone();
        async move { jobs::run_once(&state, "one").await.unwrap() }
    });
    fake.has_received(1).await;
    assert_eq!(get(&app, &t.member, file).await["state"], "converting");
    app.state.shutdown.begin();
    worker.await.unwrap();
    assert_eq!(get(&app, &t.member, file).await["state"], "waiting");
    let sql = "attachment_previews WHERE attempts = 0";
    assert_eq!(count(app.db(), sql).await, 1);
}

// ----------------------------------------------------------------- archives

/// Previews stay out of archives. An import starts no conversion, however many
/// files it brings: those that somebody looks at get theirs again.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_brings_files_without_previews_and_asks_for_none(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool.clone());
    let root = app.admin("root").await;
    let t = team(&app, "ARC").await;
    let mut links = String::new();
    let mut files = Vec::new();
    for n in 0..30 {
        let file = upload_bytes(&app, &t.member, "ARC", docx(&n.to_string())).await;
        links = format!("{links}{}\n", link(file));
        files.push(file);
    }
    page(&app, &t.member, "ARC", &Value::Null, &links).await;
    let without = export(&app, &root, "/api/v1/admin/export").await;
    assert_eq!(converted(&app, &t.member, files[0]).await["state"], "ready");
    let with = export(&app, &root, "/api/v1/admin/export").await;
    let sizes = |archive: &[u8]| -> Vec<(String, usize)> {
        let members = unpack(archive).into_iter().skip(1);
        members.map(|(name, data)| (name, data.len())).collect()
    };
    assert_eq!(sizes(&with), sizes(&without));

    let (b, name) = fresh_instance(&pool).await;
    let there = fake.app(b.db().clone());
    let root = there.admin("root").await;
    let plan = upload(&there, &root, "/api/v1/admin/import", with).await;
    plan.assert_status(201);
    apply_import(&there, &root, plan.json["id"].as_str().unwrap(), json!({})).await;
    previews::housekeeping(&there.state).await.unwrap();
    run_jobs(&there).await;
    assert_eq!(count(there.db(), "attachments").await, 30);
    assert_eq!(count(there.db(), "attachment_previews").await, 0);
    let asked = "jobs WHERE kind = 'attachments.convert'";
    assert_eq!(count(there.db(), asked).await, 0);
    assert_eq!(fake.received().len(), 1);
    // The administrator of the instance reads every project.
    assert_eq!(get(&there, &root, files[0]).await["state"], "available");
    assert_eq!(converted(&there, &root, files[0]).await["state"], "ready");
    assert_eq!(content(&there, &root, files[0]).await.bytes, pdf(1));
    assert_eq!(fake.received().len(), 2);
    drop(there);
    drop_instance(&pool, b, &name).await;
}

// ------------------------------------------------------------------ cleanup

/// Whoever has a preview waits for nothing that comes before it: not for the
/// file, its content or the space counter. So a deletion can wait for it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_conversion_waits_for_no_file(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(own_pool(pool).await);
    let t = team(&app, "LCK").await;
    let file = upload_bytes(&app, &t.member, "LCK", docx("")).await;
    ask(&app, &t.member, file).await;
    let mut tx = app.db().begin().await.unwrap();
    for table in [
        "projects",
        "attachments",
        "attachment_contents",
        "attachment_usage",
    ] {
        let lock = format!("SELECT 1 FROM {table} FOR UPDATE");
        sqlx::query(sqlx::AssertSqlSafe(lock))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(20), run_jobs(&app))
        .await
        .expect("it waits for a file");
    previews::housekeeping(&app.state).await.unwrap();
    previews::remove_unused(app.db()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(get(&app, &t.member, file).await["state"], "ready");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn previews_that_nobody_opens_are_deleted(pool: PgPool) {
    let fake = Fake::start().await;
    let app = fake.app(pool);
    let t = team(&app, "OLD").await;
    let (used, unused) = (
        shared(&app, &t, docx("used")).await,
        shared(&app, &t, docx("unused")).await,
    );
    for file in [used, unused] {
        converted(&app, &t.member, file).await;
    }
    sql(
        &app,
        "UPDATE attachment_previews SET last_used_at = now() - interval '31 days'",
    )
    .await;
    content(&app, &t.viewer, used).await.assert_status(200);
    jobs::enqueue(app.db(), attachments::CLEANUP_JOB, json!({}), None)
        .await
        .unwrap();
    run_jobs(&app).await;
    assert_eq!(get(&app, &t.member, used).await["state"], "ready");
    // The file is still there, and the preview can be made again.
    assert_eq!(get(&app, &t.member, unused).await["state"], "available");
    assert_eq!(count(app.db(), "attachment_preview_chunks").await, 1);
    assert_eq!(converted(&app, &t.member, unused).await["state"], "ready");
}
