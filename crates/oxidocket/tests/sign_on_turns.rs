// SPDX-License-Identifier: MPL-2.0

//! Whoever has many passwords hashed at once does not keep others from signing on.
//! Alone in this file: all tests of a process share the turns.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;

use std::time::{Duration, Instant};

use common::{TestApp, TestUser};
use futures_util::future::join_all;
use identity_support::{PASSWORD, app_with, login_from};
use invitation_support::{ADA, accept_from, delivered, setup};
use serde_json::json;
use sqlx::PgPool;

/// Run `flood` until five people have signed on, one after the other, each soon. (Without
/// a flood it takes a third of a second in a debug build.)
async fn others_sign_on_during(app: &TestApp, flood: impl Future<Output = ()>) {
    for n in 0..5 {
        app.user(&format!("other{n}")).await;
    }
    let others = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        for n in 0..5 {
            let start = Instant::now();
            let ip = format!("10.1.0.{n}");
            let signed_on = login_from(app, &ip, &format!("other{n}"), PASSWORD).await;
            signed_on.assert_status(200);
            let waited = start.elapsed();
            assert!(waited < Duration::from_secs(4), "{waited:?}");
        }
    };
    tokio::select! {
        () = flood => panic!("the flood ended"),
        () = others => {}
    }
}

/// `ask` over and over, by 300 clients at once.
async fn flood(ask: impl AsyncFn(usize)) {
    let client = async |n: usize| {
        loop {
            ask(n).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    join_all((0..300).map(client)).await;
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
    let app = app(pool);
    app.user("ada").await;
    let sign_on = flood(async |_| {
        let res = login_from(&app, "10.0.0.1", "ada", PASSWORD).await;
        assert!(matches!(res.status.as_u16(), 200 | 429), "{}", res.status);
    });
    others_sign_on_during(&app, sign_on).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn any_names_from_one_address(pool: PgPool) {
    let app = app(pool);
    let sign_on = flood(async |n| {
        login_from(&app, "10.0.0.1", &format!("nobody{n}"), PASSWORD).await;
    });
    others_sign_on_during(&app, sign_on).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sign_ups_from_one_address(pool: PgPool) {
    let mut app = app(pool);
    app.state.config = {
        let mut config = (*app.state.config).clone();
        config.login_limits.per_user = 1_000_000;
        config.into()
    };
    app.router = oxidocket::app::build(&app.state);
    let sign_up = flood(async |n| {
        let name = format!("new{n}");
        let body = json!({ "username": name, "password": PASSWORD });
        let asked = app.post("/api/v1/auth/signup");
        let asked = asked.header("x-requested-with", "oxidocket");
        asked
            .header("x-forwarded-for", "10.0.0.1")
            .json(body)
            .send()
            .await;
    });
    others_sign_on_during(&app, sign_up).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn invitations_accepted_from_one_address(pool: PgPool) {
    let (mut app, root, stub) = setup(pool).await;
    let mut config = (*app.state.config).clone();
    config.login_limits.per_ip = 1_000_000;
    config.login_limits.per_user = 1_000_000;
    app.state.config = config.into();
    app.router = oxidocket::app::build(&app.state);
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    // The name is taken, so the invitation stays open after each hash.
    let accept = flood(async |_| {
        accept_from(&app, "10.0.0.1", &token, "root").await;
    });
    others_sign_on_during(&app, accept).await;
}

/// People who are signed on have turns of their own: one who resets passwords
/// without end holds up neither those who sign on nor the others who are signed on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn passwords_reset_by_one_person(pool: PgPool) {
    let app = app(pool);
    let (busy, other) = (app.admin("busy").await, app.admin("free").await);
    let ada = app.user("ada").await;
    let path = format!("/api/v1/users/{}/reset-password", ada.id);
    let reset = async |by: &TestUser| {
        let asked = app.post(&path).token(by).json(json!({}));
        asked.send().await
    };
    let resets = flood(async |_| {
        reset(&busy).await;
    });
    others_sign_on_during(&app, resets).await;
    let resets = flood(async |_| {
        reset(&busy).await;
    });
    let soon = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let start = Instant::now();
        reset(&other).await.assert_status(200);
        let waited = start.elapsed();
        assert!(waited < Duration::from_secs(4), "{waited:?}");
    };
    tokio::select! {
        () = resets => panic!("the flood ended"),
        () = soon => {}
    }
}
