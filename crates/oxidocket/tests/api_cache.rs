// SPDX-License-Identifier: MPL-2.0

//! API responses are personal (they depend on the session cookie or token),
//! so nothing under /api may be stored by browsers or shared caches unless a
//! handler opts into its own policy.

mod common;

use common::TestApp;
use sqlx::PgPool;

fn assert_varies_by_credentials(res: &common::TestResponse) {
    // Several layers may each add a Vary header (compression adds accept-encoding).
    let vary = res
        .headers
        .get_all("vary")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect::<Vec<_>>()
        .join(", ")
        .to_ascii_lowercase();
    assert!(
        vary.contains("cookie"),
        "Vary must include Cookie, got {vary:?}"
    );
    assert!(
        vary.contains("authorization"),
        "Vary must include Authorization, got {vary:?}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn session_probe_and_me_are_never_stored(pool: PgPool) {
    let app = TestApp::new(pool);
    let anon = app.get("/api/v1/auth/session").send().await;
    anon.assert_status(200);
    assert_eq!(anon.header("cache-control"), Some("no-store"));
    assert_varies_by_credentials(&anon);

    let ada = app.user("ada").await;
    let cookie = app.session(&ada).await;
    for path in ["/api/v1/auth/session", "/api/v1/me", "/api/v1/me/tokens"] {
        let res = app.get(path).session(&cookie).send().await;
        res.assert_status(200);
        assert_eq!(res.header("cache-control"), Some("no-store"), "{path}");
        assert_varies_by_credentials(&res);
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn errors_and_token_requests_are_not_stored_either(pool: PgPool) {
    let app = TestApp::new(pool);
    let missing = app.get("/api/v1/nope").send().await;
    missing.assert_status(404);
    assert_eq!(missing.header("cache-control"), Some("no-store"));

    let unauthenticated = app.get("/api/v1/me").send().await;
    unauthenticated.assert_status(401);
    assert_eq!(unauthenticated.header("cache-control"), Some("no-store"));

    let ada = app.user("ada").await;
    let res = app.get("/api/v1/me").token(&ada).send().await;
    assert_eq!(res.header("cache-control"), Some("no-store"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn etagged_responses_revalidate_privately_instead(pool: PgPool) {
    let app = TestApp::new(pool);
    let admin = app.admin("root").await;
    let res = app.get("/api/v1/admin/settings").token(&admin).send().await;
    res.assert_status(200);
    assert!(res.header("etag").is_some());
    // Conditional requests (If-Match / If-None-Match) keep working; shared caches never store it.
    assert_eq!(res.header("cache-control"), Some("private, no-cache"));
    assert_varies_by_credentials(&res);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn public_meta_and_openapi_are_covered_too(pool: PgPool) {
    let app = TestApp::new(pool);
    for path in ["/api/v1/meta", "/api/v1/openapi.json"] {
        let res = app.get(path).send().await;
        res.assert_status(200);
        assert_eq!(res.header("cache-control"), Some("no-store"), "{path}");
    }
}
