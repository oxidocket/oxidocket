// SPDX-License-Identifier: MPL-2.0

//! One person cannot run any number of page searches at once. Alone in this
//! file: how many searches everyone may run together is settled once for each
//! process, by the first pool, and must leave room for another person here.
#![allow(clippy::unwrap_used)]

mod common;
mod work_support;

use common::{TestApp, TestUser};
use oxidocket::search::guard::{Class, acquire, settings};
use sqlx::PgPool;
use work_support::team;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn page_searches_at_once_are_limited_for_each_person(pool: PgPool) {
    let per_user = settings().per_user;
    let large = sqlx::postgres::PgPoolOptions::new()
        .max_connections(u32::try_from(per_user * 2 + 4).unwrap())
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let app = TestApp::new(large);
    let t = team(&app, "OXI").await;
    let search = async |by: &TestUser| {
        let path = "/api/v1/search/pages?q=plan";
        app.get(path).token(by).send().await.status.as_u16()
    };
    let mut running = Vec::new();
    for _ in 0..per_user {
        running.push(acquire(app.db(), t.member.id, Class::Search).await.unwrap());
    }
    assert_eq!(search(&t.member).await, 429);
    assert_eq!(search(&t.viewer).await, 200, "others are not held up");
    drop(running);
    assert_eq!(search(&t.member).await, 200);
}
