// SPDX-License-Identifier: MPL-2.0

//! An API key's secret exists in one place: the response that created it.
//! Afterwards the database, exports, logs and error responses hold at most
//! its SHA-256 digest and the short prefix that is shown in lists.
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

mod common;
mod identity_support;
mod log_support;
mod mcp_support;
mod portability_support;
mod scan_support;
mod work_support;

use common::{TestApp, TestResponse, TestUser};
use identity_support::as_token;
use log_support::Logs;
use mcp_support::{call, rpc};
use oxidocket::auth::token::API_TOKEN_PREFIX;
use portability_support::{export, unpack};
use scan_support::plaintext_hits;
use serde_json::{Value, json};
use sqlx::PgPool;

/// How many characters of the secret a list may show: 48 of its 256 bits.
const MAX_SHOWN: usize = 8;

async fn create(app: &TestApp, cookie: &str, body: Value) -> (TestUser, TestResponse) {
    let res = app
        .post("/api/v1/me/tokens")
        .session(cookie)
        .json(body)
        .send()
        .await;
    res.assert_status(201);
    (as_token(res.json["token"].as_str().unwrap()), res)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_raw_key_is_only_in_the_response_that_created_it(pool: PgPool) {
    let logs = Logs::default();
    let _guard = logs.capture();
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let cookie = app.session(&root).await;

    // Both kinds of key: they are stored under different digests.
    let (rest, rest_res) =
        create(&app, &cookie, json!({ "name": "ci", "scopes": ["admin"] })).await;
    let (mcp, mcp_res) = create(
        &app,
        &cookie,
        json!({ "name": "agent", "mcp_grants": ["issues.search"] }),
    )
    .await;

    // Use them where rows, jobs and an archive are written.
    app.post("/api/v1/projects")
        .token(&rest)
        .json(json!({ "key": "OXI", "name": "Oxi" }))
        .send()
        .await
        .assert_status(201);
    let archive = unpack(&export(&app, &rest, "/api/v1/admin/export").await);
    call(&app, &mcp, "search_issues", json!({})).await.ok();

    // A mistyped key is refused without being repeated.
    let mut typo = rest.token.clone();
    let last = typo.pop().unwrap();
    typo.push(if last == 'A' { 'B' } else { 'A' });
    let typo = as_token(&typo);
    let refused = [
        app.get("/api/v1/me").token(&typo).send().await,
        rpc(&app, &typo, "tools/list", json!({})).await,
        app.get("/api/v1/me").token(&mcp).send().await,
    ];
    assert_eq!(
        refused.each_ref().map(|r| r.status.as_u16()),
        [401, 401, 403],
        "unknown on REST, unknown on /mcp, no REST access"
    );
    let listed = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    listed.assert_status(200);

    // Revoke one with itself and the other from the session.
    let id = rest_res.json["id"].as_str().unwrap();
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .token(&rest)
        .send()
        .await
        .assert_status(204);
    app.delete("/api/v1/me/tokens")
        .session(&cookie)
        .send()
        .await
        .assert_status(204);

    let logged = logs.text();
    assert!(
        logged.contains("/api/v1/me/tokens"),
        "the logs were captured"
    );
    for (key, res) in [(&rest, &rest_res), (&mcp, &mcp_res)] {
        let shown = res.json["token_prefix"].as_str().unwrap();
        assert!(shown.len() <= API_TOKEN_PREFIX.len() + MAX_SHOWN, "{shown}");
        // Also proves that the scan finds what is there.
        assert_eq!(
            plaintext_hits(app.db(), shown).await,
            ["api_tokens.token_prefix"]
        );
        // The part that is never shown: stricter than looking for the whole key.
        let secret = key.token.strip_prefix(shown).unwrap();
        let hits = plaintext_hits(app.db(), secret).await;
        assert!(hits.is_empty(), "the key is in {hits:?}");
        assert!(!logged.contains(secret), "the key is in the logs");
        assert!(!listed.text().contains(secret), "the key is in the list");
        for r in &refused {
            assert!(!r.text().contains(secret), "{}", r.text());
        }
        for (name, bytes) in &archive {
            let text = String::from_utf8_lossy(bytes);
            assert!(
                !text.contains(shown),
                "the key's prefix is in the export: {name}"
            );
        }
    }
    let typed = &typo.token[API_TOKEN_PREFIX.len()..];
    assert!(refused.iter().all(|r| !r.text().contains(typed)));
    assert!(!logged.contains(typed), "a refused key is in the logs");
    assert!(plaintext_hits(app.db(), typed).await.is_empty());
}
