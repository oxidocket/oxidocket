// SPDX-License-Identifier: MPL-2.0

//! Whoever has many passwords hashed at once does not keep others from signing on.
//! Alone in this file: all tests of a process share the turns.
//! Each test has its own connections: a flood takes all that there are.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;

use std::{
    sync::atomic::{AtomicU8, AtomicUsize, Ordering},
    time::Duration,
};

use common::{TestApp, TestResponse, TestUser, own_pool};
use futures_util::future::join_all;
use identity_support::{PASSWORD, app_with, login_from};
use invitation_support::{ADA, accept_from, delivered, setup};
use serde_json::json;
use sqlx::PgPool;

/// So many hashes of a flood may be made while someone else waits for theirs. That is
/// counted, not timed, so it holds on a slow machine too. (The turns let a few go first.
/// Without them it would be all 300.)
const FEW: usize = 30;

/// An address that nobody else has, in the other tests neither.
fn address() -> String {
    static LAST: AtomicU8 = AtomicU8::new(0);
    format!("10.0.0.{}", LAST.fetch_add(1, Ordering::Relaxed))
}

/// Do `ask` over and over, by 300 clients at once, until `others` are done. They get
/// the number of hashes that were made for the clients so far.
async fn during_flood(
    ask: impl AsyncFn(usize) -> TestResponse,
    others: impl AsyncFnOnce(&AtomicUsize),
) {
    let made = AtomicUsize::new(0);
    let client = async |n: usize| {
        loop {
            let status = ask(n).await.status.as_u16();
            if !matches!(status, 429 | 503) {
                made.fetch_add(1, Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let others = async {
        while made.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        others(&made).await;
    };
    tokio::select! {
        _ = join_all((0..300).map(client)) => panic!("the flood ended"),
        () = others => {}
    }
}

/// `ask` succeeds, and only a few of the flood go first.
async fn soon(made: &AtomicUsize, ask: impl Future<Output = TestResponse>) {
    let before = made.load(Ordering::Relaxed);
    ask.await.assert_status(200);
    let first = made.load(Ordering::Relaxed) - before;
    assert!(first <= FEW, "{first} went first");
}

/// Five people sign on, one after the other, each soon.
async fn others_sign_on_during(app: &TestApp, ask: impl AsyncFn(usize) -> TestResponse) {
    let name = |n: usize| format!("other{n}");
    for n in 0..5 {
        app.user(&name(n)).await;
    }
    during_flood(ask, async |made| {
        for n in 0..5 {
            soon(made, login_from(app, &address(), &name(n), PASSWORD)).await;
        }
    })
    .await;
}

fn app(pool: PgPool) -> TestApp {
    app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.allow_signup = true;
        // So that only the turns keep one address from filling the queue.
        c.login_limits.per_ip = 1_000_000;
    })
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn right_passwords_of_one_account(pool: PgPool) {
    let app = app(own_pool(pool).await);
    app.user("ada").await;
    let from = address();
    others_sign_on_during(&app, async |_| {
        let res = login_from(&app, &from, "ada", PASSWORD).await;
        assert!(
            matches!(res.status.as_u16(), 200 | 429 | 503),
            "{}",
            res.status
        );
        res
    })
    .await;
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn any_names_from_one_address(pool: PgPool) {
    let app = app(own_pool(pool).await);
    let from = address();
    others_sign_on_during(&app, async |n| {
        login_from(&app, &from, &format!("nobody{n}"), PASSWORD).await
    })
    .await;
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sign_ups_from_one_address(pool: PgPool) {
    let mut app = app(own_pool(pool).await);
    app.state.config = {
        let mut config = (*app.state.config).clone();
        config.login_limits.per_user = 1_000_000;
        config.into()
    };
    app.router = oxidocket::app::build(&app.state);
    let from = address();
    others_sign_on_during(&app, async |n| {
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
    config.login_limits.per_ip = 1_000_000;
    config.login_limits.per_user = 1_000_000;
    app.state.config = config.into();
    app.router = oxidocket::app::build(&app.state);
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    // The name is taken, so the invitation stays open after each hash.
    let from = address();
    others_sign_on_during(&app, async |_| {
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
    others_sign_on_during(&app, async |_| reset(&busy).await).await;
    let others = async |made: &AtomicUsize| soon(made, reset(&other)).await;
    during_flood(async |_| reset(&busy).await, others).await;
    app.db().close().await;
}
