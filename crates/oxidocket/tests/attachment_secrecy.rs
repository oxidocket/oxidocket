// SPDX-License-Identifier: MPL-2.0

//! File names reach no log and no error message. In a file of its own: tests
//! that run beside it in the same process without a log subscriber can switch
//! the log statements off for all of them.
#![allow(clippy::unwrap_used)]

mod common;
mod log_support;
mod work_support;

use common::{TestApp, TestResponse};
use log_support::Logs;
use oxidocket::chunks::CHUNK;
use serde_json::json;
use sqlx::PgPool;
use work_support::team;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn names_reach_no_log_and_no_error(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LOG").await;
    let root = app.admin("root").await;
    app.patch("/api/v1/admin/settings")
        .token(&root)
        .json(json!({ "max_attachment_mib": 1 }))
        .send()
        .await
        .assert_status(200);
    let logs = Logs::default();
    let guard = logs.capture();
    let upload = async |bytes: Vec<u8>| -> TestResponse {
        app.post("/api/v1/projects/LOG/attachments?name=ada@example.com.png")
            .token(&t.member)
            .body("", bytes)
            .send()
            .await
    };
    let file = upload(b"a file".to_vec()).await;
    file.assert_status(201);
    for bytes in [vec![], vec![0; CHUNK + 1]] {
        let res = upload(bytes).await;
        assert!(res.status.is_client_error());
        assert!(!res.text().contains("ada@"));
    }
    let content = file.json["content_url"].as_str().unwrap();
    let path = content.strip_suffix("/content").unwrap();
    app.get(content)
        .token(&t.member)
        .send()
        .await
        .assert_status(200);
    app.delete(path)
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    drop(guard);
    let text = logs.text();
    for logged in ["/api/v1/projects/LOG/attachments", content] {
        assert!(text.contains(logged), "{logged}: {text}");
    }
    assert!(!text.contains("ada@"), "{text}");
}
