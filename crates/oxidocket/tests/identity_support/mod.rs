// SPDX-License-Identifier: MPL-2.0

//! Shared helpers for the identity tests: custom-config apps, logins and
//! cookies, audit counts.
#![allow(dead_code)]

use oxidocket::{auth, config::Config, state::AppState};
use serde_json::json;
use sqlx::PgPool;

use crate::common::{TestApp, TestResponse, TestUser};

/// The password `TestApp::user` gives every test account.
pub const PASSWORD: &str = "password123!";

/// A `TestApp` with a customised configuration.
pub fn app_with(pool: PgPool, tweak: impl FnOnce(&mut Config)) -> TestApp {
    let mut config = Config::for_tests("postgres://unused");
    tweak(&mut config);
    let state = AppState::new(pool, config);
    let router = oxidocket::app::build(&state);
    TestApp { state, router }
}

pub async fn login(app: &TestApp, username: &str, password: &str) -> TestResponse {
    app.post("/api/v1/auth/login")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .json(json!({ "username": username, "password": password }))
        .send()
        .await
}

pub async fn login_from(app: &TestApp, ip: &str, username: &str, password: &str) -> TestResponse {
    app.post("/api/v1/auth/login")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .header("x-forwarded-for", ip)
        .json(json!({ "username": username, "password": password }))
        .send()
        .await
}

/// The session cookie value from a `Set-Cookie` response header.
pub fn session_cookie(res: &TestResponse) -> String {
    let header = res
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{}=", auth::SESSION_COOKIE)))
        .expect("session cookie set");
    header
        .split(';')
        .next()
        .and_then(|kv| kv.split_once('='))
        .map(|(_, v)| v.to_owned())
        .expect("cookie value")
}

pub async fn audit_count(app: &TestApp, action: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
        .bind(action)
        .fetch_one(app.db())
        .await
        .expect("audit count")
}

/// A `TestUser` that only carries a raw API token (for token-auth calls).
pub fn as_token(token: &str) -> TestUser {
    TestUser {
        id: uuid::Uuid::nil(),
        username: String::new(),
        token: token.to_owned(),
    }
}
