// SPDX-License-Identifier: MPL-2.0

//! From an empty instance to its first administrator with nothing but the
//! master admin API key: set up email, invite, accept, promote. The details of
//! each step are tested in `email.rs`, `invitations.rs` and `master_key.rs`.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;

use common::{TestApp, TestResponse, TestUser, app_with_key};
use email_support::{EmailStub, configure_sendgrid, patch_email, ses, test_message};
use identity_support::{as_token, login, session_cookie};
use invitation_support::{
    ADA, NEW_PASSWORD, accept, emailed_token, get, invited, recipients, run_jobs, text_and_html,
};
use serde_json::{Value, json};
use sqlx::PgPool;

const ADMIN_ROUTE: &str = "/api/v1/admin/settings";

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn from_an_empty_instance_to_an_administrator_with_sendgrid(pool: PgPool) {
    let (app, master) = empty_instance(pool).await;
    let stub = EmailStub::start(&app).await;
    configure_sendgrid(&app, &master).await;
    onboard_the_first_administrator(&app, &master, &stub, "/v3/mail/send").await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn from_an_empty_instance_to_an_administrator_with_ses(pool: PgPool) {
    let (app, master) = empty_instance(pool).await;
    let stub = EmailStub::start(&app).await;
    patch_email(&app, &master, ses()).await.assert_status(200);
    onboard_the_first_administrator(&app, &master, &stub, "/v2/email/outbound-emails").await;
}

/// An app without any user, and the master key as a caller.
async fn empty_instance(pool: PgPool) -> (TestApp, TestUser) {
    let (app, key) = app_with_key(pool);
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(users, 0);
    (app, as_token(&key))
}

/// Everything after setting up the provider, whose send endpoint is `endpoint`.
async fn onboard_the_first_administrator(
    app: &TestApp,
    master: &TestUser,
    stub: &EmailStub,
    endpoint: &str,
) {
    // A test message shows that the settings work.
    let tested = test_message(app, master).await;
    tested.assert_status(200);
    assert_eq!(tested.json["ok"], true, "{}", tested.text());
    assert_eq!(stub.received().len(), 1);

    // Invite. The background job sends the message, through the same provider.
    let invitation = invited(app, master, ADA).await;
    assert_eq!(stub.received().len(), 1, "sent by the job, not the request");
    run_jobs(app).await;
    let paths: Vec<String> = stub.received().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, [endpoint, endpoint]);
    assert_eq!(recipients(stub), json!([ADA]));
    assert!(text_and_html(stub).0.contains("/invite#"));

    // Ada follows the link and gets an ordinary account.
    let accepted = accept(app, &emailed_token(stub), "ada").await;
    accepted.assert_status(201);
    let browser = session_cookie(&accepted);
    admin_route(app, &browser).await.assert_status(403);

    // The operator finds the account through the invitation and promotes it.
    let invitation = get(app, master, &invitation).await;
    assert_eq!(invitation["invited_by"], Value::Null, "the key is nobody");
    let ada = invitation["accepted_user_id"].as_str().unwrap().to_owned();
    set_admin(app, master, &ada, true).await.assert_status(200);

    // Both the browser that was already signed on and a new sign-on have the
    // rights at once.
    admin_route(app, &browser).await.assert_status(200);
    let signed_on = login(app, "ada", NEW_PASSWORD).await;
    signed_on.assert_status(200);
    admin_route(app, &session_cookie(&signed_on))
        .await
        .assert_status(200);

    // The key cannot leave the instance without its only administrator.
    set_admin(app, master, &ada, false).await.assert_status(409);
    admin_route(app, &browser).await.assert_status(200);

    the_audit_log_tells_the_story(app, master, &browser, &ada).await;
}

async fn admin_route(app: &TestApp, cookie: &str) -> TestResponse {
    app.get(ADMIN_ROUTE).session(cookie).send().await
}

async fn set_admin(app: &TestApp, master: &TestUser, id: &str, is_admin: bool) -> TestResponse {
    app.patch(&format!("/api/v1/users/{id}"))
        .token(master)
        .json(json!({ "is_admin": is_admin }))
        .send()
        .await
}

/// Read as the new administrator would, oldest entry first.
async fn the_audit_log_tells_the_story(app: &TestApp, master: &TestUser, browser: &str, ada: &str) {
    let log = app.get("/api/v1/admin/audit").session(browser).send().await;
    log.assert_status(200);
    let mut entries = log.json["items"].as_array().unwrap().clone();
    entries.reverse();
    let story: Vec<&str> = entries
        .iter()
        .map(|e| e["summary"].as_str().unwrap())
        .collect();
    assert_eq!(
        story,
        [
            "The master admin API key changed the email settings",
            "The master admin API key sent a test email",
            "The master admin API key invited someone by email",
            "ada accepted an invitation",
            // Accepting also signs the person on.
            "ada signed on",
            "The master admin API key made ada an administrator",
            "ada signed on",
        ]
    );
    for entry in &entries {
        let by_the_key = entry["summary"].as_str().unwrap().starts_with("The master");
        let (actor, via) = if by_the_key {
            (Value::Null, json!("master_key"))
        } else {
            (json!(ada), Value::Null)
        };
        assert_eq!(entry["actor_id"], actor, "{entry}");
        assert_eq!(entry["data"]["via"], via, "{entry}");
    }
    for secret in [master.token.as_str(), ADA] {
        assert!(!log.text().contains(secret), "{}", log.text());
    }
}
