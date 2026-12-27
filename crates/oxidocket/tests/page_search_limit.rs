// SPDX-License-Identifier: MPL-2.0

//! One person cannot run any number of page searches or bulk updates at once.
//! (Each app has its own limits, for the size of its pool.)
#![allow(clippy::unwrap_used)]

mod common;
mod work_support;

use std::time::Duration;

use common::{TestApp, TestUser};
use futures_util::future::join_all;
use oxidocket::search::guard::{Class, settings};
use serde_json::json;
use sqlx::PgPool;
use work_support::{issue, team};

/// Sooner than anyone gets a connection who waits for a bulk update.
const SOON: Duration = Duration::from_secs(10);

/// The same database, with enough connections that there is room for another person.
async fn large(pool: &PgPool, connections: u32) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(connections)
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn page_searches_at_once_are_limited_for_each_person(pool: PgPool) {
    let per_user = settings().per_user;
    let connections = u32::try_from(per_user * 2 + 4).unwrap();
    let app = TestApp::new(large(&pool, connections).await);
    let t = team(&app, "OXI").await;
    let search = async |by: &TestUser| {
        let path = "/api/v1/search/pages?q=plan";
        app.get(path).token(by).send().await.status.as_u16()
    };
    let mut running = Vec::new();
    for _ in 0..per_user {
        running.push(
            app.state
                .turns
                .acquire(t.member.id, Class::Search)
                .await
                .unwrap(),
        );
    }
    assert_eq!(search(&t.member).await, 429);
    assert_eq!(search(&t.viewer).await, 200, "others are not held up");
    drop(running);
    assert_eq!(search(&t.member).await, 200);
}

/// Many changes of many issues wait for each other, but not with a connection
/// each: everyone else finds one. Who sends too many is told so.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn many_bulk_updates_leave_connections_to_others(pool: PgPool) {
    let app = TestApp::new(large(&pool, 16).await);
    let t = team(&app, "BLK").await;
    issue(&app, &t.member, "BLK", "One").await;
    // Something else holds the project for a while.
    let mut other = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM projects WHERE key = 'BLK' FOR UPDATE")
        .execute(&mut *other)
        .await
        .unwrap();
    let free = team(&app, "FRE").await;
    issue(&app, &free.member, "FRE", "Other").await;
    let bulk_in = |project: &str, by: &TestUser| {
        let issue = format!("{project}-1");
        let body = json!({ "issues": [issue], "changes": { "priority": "high" } });
        let path = format!("/api/v1/projects/{project}/issues/bulk-update");
        app.post(&path).token(by).json(body).send()
    };
    let bulk = || bulk_in("BLK", &t.member);
    let others = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        for _ in 0..5 {
            let asked = app.get("/api/v1/me").token(&t.viewer).send();
            let res = tokio::time::timeout(SOON, asked).await;
            res.expect("a connection").assert_status(200);
        }
        // Another project is not held up.
        let asked = bulk_in("FRE", &free.member);
        let res = tokio::time::timeout(SOON, asked).await;
        res.expect("a turn").assert_status(200);
        // Longer than a bulk update waits for its turn.
        tokio::time::sleep(Duration::from_millis(5500)).await;
        other.rollback().await.unwrap();
    };
    let (done, ()) = tokio::join!(join_all((0..12).map(|_| bulk())), others);
    let count = |status: u16| done.iter().filter(|r| r.status.as_u16() == status).count();
    assert!(count(200) >= 1, "{}", count(200));
    assert_eq!(count(200) + count(429), 12);
    assert!(count(429) >= 10);
    // And then there is room again.
    bulk().await.assert_status(200);
}

/// Each server counts for itself: another one in the same process, whose turns
/// are all taken, holds nobody up here.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_turns_of_another_app_do_not_count(pool: PgPool) {
    let full = TestApp::new(pool.clone());
    let bulk = &full.state.turns.bulk;
    let all = u32::try_from(bulk.available_permits()).unwrap();
    let _taken = bulk.acquire_many(all).await.unwrap();
    let app = TestApp::new(pool);
    let t = team(&app, "TWO").await;
    issue(&app, &t.member, "TWO", "One").await;
    let body = json!({ "issues": ["TWO-1"], "changes": { "priority": "high" } });
    let bulk = app.post("/api/v1/projects/TWO/issues/bulk-update");
    let bulk = bulk.token(&t.member).json(body).send();
    bulk.await.assert_status(200);
}
