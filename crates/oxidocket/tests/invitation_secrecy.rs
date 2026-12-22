// SPDX-License-Identifier: MPL-2.0

//! The address and the token of an invitation are neither stored in plain
//! text nor logged. Alone in its binary: `tracing` decides once per process
//! which events are of interest, so tests that do not capture would disturb it.
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;
mod log_support;
mod scan_support;

use invitation_support::{ACCEPT, ADA, accept, delivered, emailed_token, lookup, run_jobs, setup};
use log_support::Logs;
use scan_support::plaintext_hits;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn neither_the_address_nor_the_token_is_stored_or_logged(pool: PgPool) {
    let logs = Logs::default();
    let guard = logs.capture();
    let (app, root, stub) = setup(pool.clone()).await;
    stub.answer(
        429,
        json!({ "errors": [{ "message": "slow down, ada@example.org" }] }),
    );
    let (_, first) = delivered(&app, &root, &stub, ADA).await;
    stub.answer(202, json!({}));
    sqlx::query("UPDATE jobs SET run_at = now()")
        .execute(app.db())
        .await
        .unwrap();
    run_jobs(&app).await;
    let token = emailed_token(&stub);
    assert_eq!(first, token, "a retry sends the same link");
    lookup(&app, &token).await.assert_status(200);
    accept(&app, &token, "ada").await.assert_status(201);
    drop(guard);

    let logs = logs.text();
    assert!(logs.contains(ACCEPT), "captured");
    for needle in [token.as_str(), "ada@example.org", "invited to"] {
        assert_eq!(
            plaintext_hits(&pool, needle).await,
            Vec::<String>::new(),
            "{needle}"
        );
        assert!(!logs.contains(needle), "{needle} is logged");
    }
}
