// SPDX-License-Identifier: MPL-2.0

//! One person cannot run any number of page searches or bulk updates at once.
//! (Each app has its own limits, for the size of its pool.)
#![allow(clippy::unwrap_used)]

mod common;
mod work_support;

use std::cell::Cell;

use common::{TestApp, TestUser};
use futures_util::{FutureExt, future::join_all};
use oxidocket::search::guard::{Class, settings};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{issue, team};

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
    const MANY: usize = 24; // more than there are connections
    // (So two can have a turn at once: whoever has this project, and one elsewhere.)
    let app = TestApp::new(large(&pool, 8).await);
    let t = team(&app, "BLK").await;
    issue(&app, &t.member, "BLK", "One").await;
    let free = team(&app, "FRE").await;
    issue(&app, &free.member, "FRE", "Other").await;
    let bulk_in = |project: &str, by: &TestUser| {
        let issue = format!("{project}-1");
        let body = json!({ "issues": [issue], "changes": { "priority": "high" } });
        let path = format!("/api/v1/projects/{project}/issues/bulk-update");
        app.post(&path).token(by).json(body).send()
    };
    // Something else has the turn of the project until all have given up.
    let project = t.id().parse().unwrap();
    let turn = app.state.turns.acquire_project(Uuid::now_v7(), project);
    let turn = turn.await.unwrap();
    let ended = Cell::new(0);
    let waiting = (0..MANY).map(|_| {
        let bulk = bulk_in("BLK", &t.member);
        bulk.inspect(|_| ended.set(ended.get() + 1))
    });
    let others = async {
        // Another project is not held up.
        bulk_in("FRE", &free.member).await.assert_status(200);
        while ended.get() < MANY {
            let me = app.get("/api/v1/me").token(&t.viewer).send();
            me.await.assert_status(200);
            // Who has begun a transaction has a connection, and nobody may yet.
            let begun: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity
                  WHERE datname = current_database() AND state = 'idle in transaction'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(begun, 0, "they wait with a connection");
        }
    };
    let (done, ()) = tokio::join!(join_all(waiting), others);
    for res in done {
        res.assert_status(429);
    }
    drop(turn);
    // And then there is room again.
    bulk_in("BLK", &t.member).await.assert_status(200);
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
