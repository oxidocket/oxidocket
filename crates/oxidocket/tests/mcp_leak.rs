// SPDX-License-Identifier: MPL-2.0

//! Building the application must not leak it: the router `/mcp` calls into
//! must not hold the router that holds it (a reference cycle kept every
//! router, `AppState` and database pool alive for the life of the process).
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use common::TestApp;
use sqlx::PgPool;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn dropping_the_router_frees_the_state(pool: PgPool) {
    let app = TestApp::new(pool);
    let config = Arc::downgrade(&app.state.config);
    let db = app.state.db.clone();
    let TestApp { state, router } = app;
    assert!(config.upgrade().is_some());
    drop(router);
    drop(state);
    // Only our own pool handle is left; nothing else holds the state.
    assert!(
        config.upgrade().is_none(),
        "something still holds the application state after the router is dropped"
    );
    drop(db);
}
