//! Open SSE streams end on shutdown, so they cannot hold up a graceful stop.
//! Its own test binary: the shutdown flag is process-wide.

mod common;
mod work_support;

use common::TestApp;
use sqlx::PgPool;
use work_support::{open, team};

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn streams_end_with_a_shutdown_event(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "BYE").await;
    let topic = format!("project:{}", t.id());
    let (_, mut sse, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(sse.next().await.0, "ready");

    oxidocket::api::events::begin_shutdown();
    assert_eq!(sse.next().await.0, "shutdown");
    assert!(sse.ended().await, "the stream should end after shutdown");

    // Streams opened during shutdown end straight away.
    let (status, mut late, _) = open(&app, Some(&t.viewer), &topic).await;
    assert_eq!(status, 200);
    assert_eq!(late.next().await.0, "ready");
    assert_eq!(late.next().await.0, "shutdown");
}
