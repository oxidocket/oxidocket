//! `GET /api/v1/auth/session`: a public "who am I, if anyone?" probe. The web
//! UI calls it on every page load; answering 200 for anonymous visitors keeps
//! a 401 out of the browser console, and the signed-in answer carries the same
//! body as `GET /me`, saving a round trip.

mod common;

use common::TestApp;
use sqlx::PgPool;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn anonymous_visitors_get_200_signed_out(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app.get("/api/v1/auth/session").send().await;
    res.assert_status(200);
    assert_eq!(res.json["signed_in"], false);
    assert!(
        res.json.get("me").is_none(),
        "no user data for anonymous callers"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_unknown_or_expired_session_cookie_is_signed_out_not_an_error(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app
        .get("/api/v1/auth/session")
        .session("not-a-real-session")
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["signed_in"], false);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_session_gets_the_same_body_as_get_me(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let cookie = app.session(&ada).await;

    let probe = app
        .get("/api/v1/auth/session")
        .session(&cookie)
        .send()
        .await;
    probe.assert_status(200);
    assert_eq!(probe.json["signed_in"], true);

    let me = app.get("/api/v1/me").session(&cookie).send().await;
    me.assert_status(200);
    assert_eq!(probe.json["me"], me.json);
    assert_eq!(probe.json["me"]["username"], "ada");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn api_tokens_work_and_bad_tokens_are_still_rejected(pool: PgPool) {
    let app = TestApp::new(pool);
    let ada = app.user("ada").await;
    let ok = app.get("/api/v1/auth/session").token(&ada).send().await;
    ok.assert_status(200);
    assert_eq!(ok.json["me"]["username"], "ada");

    // A presented-but-invalid token is an error everywhere, never anonymous.
    let bad = app
        .get("/api/v1/auth/session")
        .header("authorization", "Bearer odk_nope")
        .send()
        .await;
    bad.assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_probe_is_documented_as_public(pool: PgPool) {
    let app = TestApp::new(pool);
    let doc = app.get("/api/v1/openapi.json").send().await;
    let op = &doc.json["paths"]["/api/v1/auth/session"]["get"];
    assert_eq!(op["operationId"], "getSession");
    assert_eq!(op["security"], serde_json::json!([{}]));
}
