// SPDX-License-Identifier: MPL-2.0

//! `503` means that nothing was changed. So a change must not need another
//! connection for its answer once it is saved: others can take the last one.
#![allow(clippy::unwrap_used)]

mod attachment_support;
mod common;
mod email_support;
mod identity_support;
mod invitation_support;
mod work_support;

use std::{pin::pin, time::Duration};

use attachment_support::{comment, count, edit, id, link, page, slow_body, upload};
use axum::{body::Bytes, http::Method};
use common::{TestApp, TestResponse, TestUser, own_pool};
use futures_util::poll;
use invitation_support::invited;
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{issue, team};

/// A server with one connection, beside `app` on the same database.
async fn tight(app: &TestApp) -> TestApp {
    let one = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(2))
        .connect_with(app.db().connect_options().as_ref().clone())
        .await
        .unwrap();
    TestApp::with_config(one, (*app.state.config).clone())
}

/// The answer of `tight` to `change`, which writes to `table`. Someone else asks for
/// the only connection while the change has it, and keeps it from then on.
async fn squeezed(
    app: &TestApp,
    tight: &TestApp,
    table: &str,
    change: impl Future<Output = TestResponse>,
) -> TestResponse {
    let mut lock = app.db().begin().await.unwrap();
    let sql = format!("LOCK TABLE {table} IN EXCLUSIVE MODE");
    let sql = sqlx::AssertSqlSafe(sql);
    sqlx::query(sql).execute(&mut *lock).await.unwrap();
    let mut next = pin!(tight.db().acquire());
    let (answer, _taken) = tokio::join!(change, async {
        app.someone_waits_for_a_lock().await;
        assert!(poll!(next.as_mut()).is_pending(), "the change has it");
        lock.rollback().await.unwrap();
        next.await.unwrap()
    });
    answer
}

/// Squeeze `method path body` by `by`, which must be answered with success.
async fn saved(
    (app, tight): (&TestApp, &TestApp),
    table: &str,
    by: &TestUser,
    (method, path, body): (Method, &str, Value),
) -> Value {
    let what = format!("{method} {path}");
    let change = attachment_support::send(tight, by, method, path, body);
    let res = squeezed(app, tight, table, change).await;
    assert!(res.status.is_success(), "{what}: {}", res.text());
    res.json
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_saved_text_is_answered_with_its_files(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let tight = tight(&app).await;
    let t = team(&app, "OXI").await;
    let other = team(&app, "OTH").await;
    work_support::add_member(&app, "OTH", &other.admin, &t.admin, "member").await;
    let by = &t.admin;
    let first = issue(&app, by, "OXI", "first").await;
    let second = issue(&app, by, "OXI", "second").await;
    let commented = comment(&app, by, &first, "text").await;
    let file = upload(&app, by, "OXI").await;
    let text = link(file);
    let old = page(&app, by, "OXI", &Value::Null, &text).await;
    let old = edit(&app, by, &old, &format!("{text} again")).await;
    let on_page = |rest: &str| format!("/pages/{}{rest}", id(&old));
    let of_issue = format!("/issues/{}", id(&first));
    let second = second["key"].as_str().unwrap();

    let changes = [
        (
            "issues",
            Method::POST,
            "/projects/OXI/issues".into(),
            json!({ "summary": "s", "description": text }),
        ),
        (
            "issues",
            Method::PATCH,
            of_issue.clone(),
            json!({ "description": text }),
        ),
        (
            "issues",
            Method::POST,
            format!("{of_issue}/rank"),
            json!({ "after": second }),
        ),
        (
            "comments",
            Method::POST,
            format!("{of_issue}/comments"),
            json!({ "body": text }),
        ),
        (
            "comments",
            Method::PATCH,
            format!("{of_issue}/comments/{commented}"),
            json!({ "body": text }),
        ),
        (
            "pages",
            Method::POST,
            "/projects/OXI/pages".into(),
            json!({ "title": "p", "body": text }),
        ),
        (
            "pages",
            Method::PATCH,
            on_page(""),
            json!({ "version": old["version"], "body": format!("{text}!") }),
        ),
        (
            "pages",
            Method::POST,
            on_page("/versions/1/restore"),
            Value::Null,
        ),
    ];
    for (table, method, path, body) in changes {
        let what = format!("{method} {path}");
        let answer = saved((&app, &tight), table, by, (method, &path, body)).await;
        assert_eq!(answer["attachments"][0]["id"], json!(file), "{what}");
        assert_eq!(answer["attachments"][0]["available"], true, "{what}");
    }

    // The trash, and a move that takes a copy of the file along.
    attachment_support::done(&app, by, Method::DELETE, &on_page(""), Value::Null).await;
    let restore = (Method::POST, &*on_page("/restore"), Value::Null);
    let answer = saved((&app, &tight), "pages", by, restore).await;
    assert_eq!(answer["attachments"][0]["id"], json!(file));
    let to = (
        Method::POST,
        &*on_page("/move"),
        json!({ "project": "OTH", "parent_id": null }),
    );
    let answer = saved((&app, &tight), "pages", by, to).await;
    assert_ne!(answer["attachments"][0]["id"], json!(file));
    assert_eq!(answer["attachments"][0]["available"], true);

    tight.db().close().await;
    app.db().close().await;
}

/// Sent again, this would leave a second file.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_saved_upload_is_answered(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let tight = tight(&app).await;
    let t = team(&app, "OXI").await;
    let (send, body) = slow_body();
    let path = "/api/v1/projects/OXI/attachments?name=a";
    let upload = tight.post(path).token(&t.member).body("", body).send();
    let mut upload = pin!(upload);
    let begun = async {
        while count(app.db(), "attachments").await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        res = &mut upload => panic!("{}", res.text()),
        () = begun => {}
    }
    send.send(Ok(Bytes::from_static(b"a file"))).await.unwrap();
    drop(send);
    let res = squeezed(&app, &tight, "attachments", upload).await;
    res.assert_status(201);
    tight.db().close().await;
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn other_saved_changes_are_answered(pool: PgPool) {
    let (app, root, _stub) = invitation_support::setup(own_pool(pool).await).await;
    let tight = tight(&app).await;
    let ada = app.user("ada").await;
    let again = invited(&app, &root, "again@example.org").await;
    let provider = json!({
        "kind": "ldap", "name": "Directory",
        "config": {
            "url": "ldap://127.0.0.1:1", "user_base_dn": "ou=people,dc=example,dc=org",
            "bind_dn": "cn=admin,dc=example,dc=org",
        },
        "secrets": { "bind_password": "secret" },
    });
    let both = (&app, &tight);

    let new = json!({ "username": "grace", "password": "correct horse battery" });
    saved(both, "users", &root, (Method::POST, "/users", new)).await;
    let path = format!("/users/{}", ada.id);
    let name = json!({ "display_name": "Ada L" });
    saved(both, "users", &root, (Method::PATCH, &path, name.clone())).await;
    saved(both, "users", &ada, (Method::PATCH, "/me", name)).await;

    let new = json!({ "email": "new@example.org" });
    saved(
        both,
        "invitations",
        &root,
        (Method::POST, "/admin/invitations", new),
    )
    .await;
    for action in ["resend", "revoke"] {
        let path = format!("/admin/invitations/{again}/{action}");
        saved(
            both,
            "invitations",
            &root,
            (Method::POST, &path, Value::Null),
        )
        .await;
    }

    let path = "/admin/auth-providers";
    let made = saved(
        both,
        "auth_providers",
        &root,
        (Method::POST, path, provider),
    )
    .await;
    let path = format!("{path}/{}", id(&made));
    let name = json!({ "name": "Other" });
    saved(both, "auth_providers", &root, (Method::PATCH, &path, name)).await;
    let on = json!({ "local_login_enabled": true });
    saved(
        both,
        "auth_settings",
        &root,
        (Method::PATCH, "/admin/auth-settings", on),
    )
    .await;

    let name = json!({ "from_name": "Other" });
    saved(
        both,
        "audit_log",
        &root,
        (Method::PATCH, "/admin/email", name),
    )
    .await;
    let theme = json!({ "default_theme": "light" });
    saved(
        both,
        "audit_log",
        &root,
        (Method::PATCH, "/admin/settings", theme),
    )
    .await;

    let filter = json!({ "name": "Mine", "oql": "project = NONE" });
    let made = saved(
        both,
        "saved_filters",
        &ada,
        (Method::POST, "/filters", filter),
    )
    .await;
    assert_ne!(made["validation"]["warnings"], json!([]));
    let path = format!("/filters/{}", id(&made));
    let name = json!({ "name": "Yours" });
    saved(both, "saved_filters", &ada, (Method::PATCH, &path, name)).await;
    let star = (Method::PUT, &*format!("{path}/star"), Value::Null);
    saved(both, "saved_filter_stars", &ada, star).await;

    let job: String =
        sqlx::query_scalar("SELECT send_job_id::text FROM invitations WHERE revoked_at IS NULL")
            .fetch_one(app.db())
            .await
            .unwrap();
    for action in ["cancel", "retry"] {
        let path = format!("/admin/jobs/{job}/{action}");
        saved(both, "jobs", &root, (Method::POST, &path, Value::Null)).await;
    }
    work_support::create_project(&app, &ada, "ADA").await;
    let export = (Method::POST, "/projects/ADA/export", json!({}));
    let export = attachment_support::done(&app, &ada, export.0, export.1, export.2).await;
    let path = format!("/jobs/{}/cancel", export.json["job_id"].as_str().unwrap());
    saved(both, "jobs", &ada, (Method::POST, &path, Value::Null)).await;

    // The number is extra: they are marked in any case.
    let read = json!({ "ids": [ada.id] });
    let read = (Method::POST, "/notifications/read", read);
    let answer = saved(both, "notifications", &ada, read).await;
    assert_eq!(answer["unread"], Value::Null);

    let signing_on = identity_support::login(&tight, "ada", "password123!");
    let answer = squeezed(&app, &tight, "sessions", signing_on).await;
    answer.assert_status(200);

    tight.db().close().await;
    app.db().close().await;
}
