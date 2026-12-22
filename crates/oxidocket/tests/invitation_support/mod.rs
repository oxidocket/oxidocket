// SPDX-License-Identifier: MPL-2.0

//! Inviting people in tests: an app that can, the emailed token, accepting.
#![allow(dead_code, clippy::unwrap_used)]

use oxidocket::{auth, coord::jobs};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{
    common::{TestApp, TestResponse, TestUser},
    email_support::{EmailStub, configure_sendgrid},
    identity_support::app_with,
};

pub const PATH: &str = "/api/v1/admin/invitations";
pub const ACCEPT: &str = "/api/v1/auth/invitations/accept";
pub const LOOKUP: &str = "/api/v1/auth/invitations/lookup";
pub const PUBLIC_URL: &str = "https://oxi.example";
pub const ADA: &str = "Ada@example.org";
pub const NEW_PASSWORD: &str = "correct horse battery";

/// An app that can send invitations, its administrator and the email stub.
pub async fn setup(pool: PgPool) -> (TestApp, TestUser, EmailStub) {
    let app = app_with(pool, |c| {
        c.public_url = PUBLIC_URL.into();
        c.trusted_proxy_hops = 1;
    });
    let root = app.admin("root").await;
    let stub = EmailStub::start(&app).await;
    configure_sendgrid(&app, &root).await;
    (app, root, stub)
}

pub async fn create(app: &TestApp, admin: &TestUser, email: &str) -> TestResponse {
    app.post(PATH)
        .token(admin)
        .json(json!({ "email": email }))
        .send()
        .await
}

/// Create an invitation; returns its id.
pub async fn invited(app: &TestApp, admin: &TestUser, email: &str) -> String {
    let res = create(app, admin, email).await;
    res.assert_status(201);
    res.json["id"].as_str().unwrap().to_owned()
}

pub async fn act(app: &TestApp, admin: &TestUser, id: &str, action: &str) -> TestResponse {
    app.post(&format!("{PATH}/{id}/{action}"))
        .token(admin)
        .send()
        .await
}

pub async fn get(app: &TestApp, admin: &TestUser, id: &str) -> Value {
    let res = app.get(&format!("{PATH}/{id}")).token(admin).send().await;
    res.assert_status(200);
    res.json
}

pub async fn run_jobs(app: &TestApp) {
    while jobs::run_once(&app.state, "test").await.unwrap() {}
}

/// Everyone the last message went to (SendGrid or SES).
pub fn recipients(stub: &EmailStub) -> Value {
    let body = stub.last().body;
    if body["Destination"].is_object() {
        return body["Destination"]["ToAddresses"].clone();
    }
    let people = body["personalizations"].as_array().unwrap().iter();
    people
        .flat_map(|p| p["to"].as_array().unwrap())
        .map(|to| to["email"].clone())
        .collect()
}

/// The parts of the last message the provider got (SendGrid or SES).
pub fn text_and_html(stub: &EmailStub) -> (String, String) {
    let body = stub.last().body;
    let part = |value: &Value| value.as_str().unwrap().to_owned();
    if body["Content"].is_object() {
        let parts = &body["Content"]["Simple"]["Body"];
        return (part(&parts["Text"]["Data"]), part(&parts["Html"]["Data"]));
    }
    let content = &body["content"];
    assert_eq!(content[0]["type"], "text/plain");
    assert_eq!(content[1]["type"], "text/html");
    (part(&content[0]["value"]), part(&content[1]["value"]))
}

/// The token in the link of the last message.
pub fn emailed_token(stub: &EmailStub) -> String {
    let (text, html) = text_and_html(stub);
    let link = text
        .split_whitespace()
        .find(|w| w.starts_with(PUBLIC_URL))
        .unwrap();
    assert!(html.contains(&format!("href=\"{link}\"")), "{html}");
    let (page, token) = link.split_once('#').expect("the token is in the fragment");
    assert_eq!(page, format!("{PUBLIC_URL}/invite"));
    token.to_owned()
}

/// Invite `email` and deliver the message; returns the id and the token.
pub async fn delivered(
    app: &TestApp,
    admin: &TestUser,
    stub: &EmailStub,
    email: &str,
) -> (String, String) {
    let id = invited(app, admin, email).await;
    run_jobs(app).await;
    (id, emailed_token(stub))
}

pub async fn post_public(app: &TestApp, path: &str, ip: &str, body: Value) -> TestResponse {
    app.post(path)
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .header("x-forwarded-for", ip)
        .json(body)
        .send()
        .await
}

pub async fn lookup(app: &TestApp, token: &str) -> TestResponse {
    post_public(app, LOOKUP, "198.51.100.1", json!({ "token": token })).await
}

pub async fn accept(app: &TestApp, token: &str, username: &str) -> TestResponse {
    accept_from(app, "198.51.100.1", token, username).await
}

pub async fn accept_from(app: &TestApp, ip: &str, token: &str, username: &str) -> TestResponse {
    let body = json!({
        "token": token, "username": username, "display_name": "Ada L.", "password": NEW_PASSWORD,
    });
    post_public(app, ACCEPT, ip, body).await
}
