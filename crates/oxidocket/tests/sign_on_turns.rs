// SPDX-License-Identifier: MPL-2.0

//! Whoever has many passwords hashed at once does not keep others from signing on.
//! `auth::password` tests the rule. Here: each way to have one hashed says whose it is.
//! Each test has its own connections: a flood takes all that there are.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;
mod log_support;

use std::{
    sync::atomic::{AtomicU8, Ordering},
    time::Duration,
};

use common::{TestApp, TestResponse, TestUser, own_pool};
use futures_util::future::join_all;
use identity_support::{PASSWORD, app_with, login_from};
use invitation_support::{ADA, accept_from, delivered, setup};
use log_support::Logs;
use oxidocket::{
    auth::password::{HAS_TURN, WAITS},
    config::LoginLimits,
};
use serde_json::json;
use sqlx::PgPool;

/// How many hashes of a flood go ahead of someone else's, at most: the two of its
/// address that stand in the queue, and the two that take their places before the
/// other one notices that it is their turn.
///
/// Only the queue is looked at. How many are made during the whole request depends on
/// the computer: the requests of the flood wait for the database, too, and all others
/// among them.
const FEW: usize = 4;
/// So many of a flood wait before others come. Without places of their own in the
/// queue, all of these would go first.
const MANY: usize = 100;

/// An address that nobody else has, in the other tests neither.
fn address() -> String {
    static LAST: AtomicU8 = AtomicU8::new(0);
    format!("10.0.0.{}", LAST.fetch_add(1, Ordering::Relaxed))
}

/// Do `ask` over and over, by 300 clients at once, until `others` are done.
async fn during_flood(ask: impl AsyncFn(usize) -> TestResponse, others: impl AsyncFnOnce(&Logs)) {
    let logs = Logs::default();
    let _guard = logs.capture_only("oxidocket::app=info,oxidocket::auth::password=trace");
    let client = async |n: usize| {
        loop {
            ask(n).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let others = async {
        while logs.text().matches(WAITS).count() < MANY {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        others(&logs).await;
    };
    tokio::select! {
        _ = join_all((0..300).map(client)) => panic!("the flood ended"),
        () = others => {}
    }
}

/// `ask` succeeds, and only a few of the flood go ahead of it in the queue.
async fn soon(logs: &Logs, ask: impl Future<Output = TestResponse>) {
    let res = ask.await;
    res.assert_status(200);
    let id = res.header("x-request-id").unwrap();
    let text = logs.text();
    let mut lines = text.lines();
    let mut until = |what: &str| {
        let mut others = 0;
        for line in lines.by_ref() {
            if line.contains(id) && line.contains(what) {
                return others;
            }
            others += usize::from(line.contains(HAS_TURN));
        }
        panic!("{id} never {what}");
    };
    until(WAITS);
    let first = until(HAS_TURN);
    assert!(first <= FEW, "{first} went first");
}

/// Three people sign on from `address`, one after the other, each soon.
async fn others_sign_on_during(
    app: &TestApp,
    address: &str,
    ask: impl AsyncFn(usize) -> TestResponse,
) {
    let name = |n: usize| format!("other{n}");
    for n in 0..3 {
        app.user(&name(n)).await;
    }
    during_flood(ask, async |logs| {
        for n in 0..3 {
            soon(logs, login_from(app, address, &name(n), PASSWORD)).await;
        }
    })
    .await;
}

/// So that only the turns keep anyone from filling the queue.
fn no_limits() -> LoginLimits {
    LoginLimits {
        per_user: 1_000_000,
        per_ip: 1_000_000,
        per_account: 1_000_000,
        ..LoginLimits::default()
    }
}

fn app(pool: PgPool) -> TestApp {
    app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.allow_signup = true;
        c.login_limits = no_limits();
    })
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn right_passwords_of_one_account(pool: PgPool) {
    let app = app(own_pool(pool).await);
    app.user("ada").await;
    let from = address();
    // The others are in the same office.
    others_sign_on_during(&app, &from, async |_| {
        login_from(&app, &from, "ada", PASSWORD).await
    })
    .await;
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn any_names_from_one_address(pool: PgPool) {
    let app = app(own_pool(pool).await);
    let from = address();
    others_sign_on_during(&app, &address(), async |n| {
        login_from(&app, &from, &format!("nobody{n}"), PASSWORD).await
    })
    .await;
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sign_ups_from_one_address(pool: PgPool) {
    let app = app(own_pool(pool).await);
    let from = address();
    others_sign_on_during(&app, &address(), async |n| {
        let name = format!("new{n}");
        let body = json!({ "username": name, "password": PASSWORD });
        let asked = app.post("/api/v1/auth/signup");
        let asked = asked.header("x-requested-with", "oxidocket");
        asked
            .header("x-forwarded-for", &from)
            .json(body)
            .send()
            .await
    })
    .await;
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn invitations_accepted_from_one_address(pool: PgPool) {
    let (mut app, root, stub) = setup(own_pool(pool).await).await;
    let mut config = (*app.state.config).clone();
    config.login_limits = no_limits();
    app.state.config = config.into();
    app.router = oxidocket::app::build(&app.state);
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    // The name is taken, so the invitation stays open after each hash.
    let from = address();
    others_sign_on_during(&app, &from, async |_| {
        accept_from(&app, &from, &token, "root").await
    })
    .await;
    app.db().close().await;
}

/// People who are signed on have turns of their own: one who resets passwords
/// without end holds up neither those who sign on nor the others who are signed on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn passwords_reset_by_one_person(pool: PgPool) {
    let app = app(own_pool(pool).await);
    let (busy, other) = (app.admin("busy").await, app.admin("free").await);
    let ada = app.user("ada").await;
    let path = format!("/api/v1/users/{}/reset-password", ada.id);
    let reset = async |by: &TestUser| {
        let asked = app.post(&path).token(by).json(json!({}));
        asked.send().await
    };
    others_sign_on_during(&app, &address(), async |_| reset(&busy).await).await;
    let others = async |logs: &Logs| soon(logs, reset(&other)).await;
    during_flood(async |_| reset(&busy).await, others).await;
    app.db().close().await;
}
