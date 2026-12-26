// SPDX-License-Identifier: MPL-2.0

//! The second lock: even if the `/mcp` layer let a call through, the normal
//! `authenticate` of the REST handlers honours the internal `McpGrant` only for
//! the very token, a grant it still holds and a route that grant covers.
//!
//! The extension cannot be created by an HTTP client (it is not a header), and
//! outside this crate's tests its constructor is not public. These tests send
//! requests straight to the router with the extension attached, as the MCP
//! layer does, to check each condition on its own.
#![allow(clippy::unwrap_used)]

mod common;
mod work_support;

use axum::{
    body::Body,
    http::{Method, Request, header},
};
use common::{TestApp, TestUser};
use http_body_util::BodyExt;
use oxidocket::auth::{
    grants::{Grant, McpGrant},
    token,
};
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;
use work_support::{issue, team};

async fn token_id(app: &TestApp, key: &TestUser) -> Uuid {
    sqlx::query_scalar("SELECT id FROM api_tokens WHERE token_hash = ANY($1)")
        .bind(token::lookup_hashes(&key.token))
        .fetch_one(app.db())
        .await
        .unwrap()
}

/// Send `method path` with `bearer` and an `McpGrant` extension; the status.
async fn send(
    app: &TestApp,
    bearer: &TestUser,
    grant: Option<(Uuid, Grant)>,
    method: Method,
    path: &str,
) -> u16 {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {}", bearer.token))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some((id, g)) = grant {
        req = req.extension(McpGrant::for_tests(id, g));
    }
    let res = app
        .router
        .clone()
        .oneshot(req.body(Body::from(json!({}).to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let _ = res.into_body().collect().await;
    status
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_extension_opens_exactly_one_route_for_exactly_one_token(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.member, "OXI", "x").await;
    let key = app.mcp_key(&t.member, &["issues.read"]).await;
    let other = app
        .mcp_key(&t.member, &["issues.read", "issues.delete"])
        .await;
    let id = token_id(&app, &key).await;
    let other_id = token_id(&app, &other).await;
    let read = Grant::IssuesRead;
    let get = Method::GET;
    let path = "/api/v1/issues/OXI-1";

    // Without it the key is refused everywhere on REST; with it, it reads.
    assert_eq!(send(&app, &key, None, get.clone(), path).await, 403);
    assert_eq!(
        send(&app, &key, Some((id, read)), get.clone(), path).await,
        200
    );
    // A grant the extension names but that is for another token's id.
    assert_eq!(
        send(&app, &key, Some((other_id, read)), get.clone(), path).await,
        403,
        "the token id must be the bearer's own"
    );
    // A grant the token does not hold, even though another of the owner's keys does.
    assert_eq!(
        send(
            &app,
            &key,
            Some((id, Grant::IssuesDelete)),
            Method::DELETE,
            path
        )
        .await,
        403,
        "the grant must be on the token"
    );
    assert_eq!(
        send(
            &app,
            &other,
            Some((other_id, Grant::IssuesDelete)),
            Method::DELETE,
            path
        )
        .await,
        204,
        "and with it, the delete goes through"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_grant_reaches_nothing_outside_its_routes(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.member, "OXI", "x").await;
    // Every grant, on a key whose owner may do a lot (an administrator).
    let root = app.admin("root").await;
    let key = app.mcp_key(&root, &mcp_grants()).await;
    let id = token_id(&app, &key).await;
    for grant in Grant::ALL {
        for (method, path) in [
            (Method::GET, "/api/v1/me"),
            (Method::GET, "/api/v1/users"),
            (Method::GET, "/api/v1/admin/settings"),
            (Method::GET, "/api/v1/projects"),
            (Method::POST, "/api/v1/me/tokens"),
            (Method::PATCH, "/api/v1/me"),
            (Method::POST, "/api/v1/issues/OXI-1/rank"),
            (Method::GET, "/api/v1/issues/OXI-1/activity"),
            (Method::DELETE, "/api/v1/projects/OXI"),
            (Method::POST, "/api/v1/search/issues"),
            // These show tickets and pages together.
            (Method::GET, "/api/v1/search?q=oxi&kinds=pages"),
            (Method::GET, "/api/v1/issues/OXI-1/pages"),
            (Method::GET, "/api/v1/pages/k7m2qx9a/backlinks"),
            (Method::GET, "/api/v1/references?issues=OXI-1"),
            (Method::GET, "/api/v1/search/recent"),
            // And these more of the pages than a tool is for.
            (Method::GET, "/api/v1/projects/OXI/pages/trash"),
            (Method::GET, "/api/v1/pages/k7m2qx9a/versions"),
            (Method::POST, "/api/v1/pages/k7m2qx9a/restore"),
            (Method::GET, "/api/v1/me/space"),
            (Method::GET, "/api/v1/spaces"),
        ] {
            let status = send(&app, &key, Some((id, grant)), method.clone(), path).await;
            assert_eq!(status, 403, "{grant:?} must not reach {method} {path}");
        }
    }
}

/// The table of routes cannot tell a move from one to another project, nor the
/// trash from the end: the handlers do, for a tool, whoever its owner is.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_tool_neither_deletes_for_good_nor_moves_away(pool: PgPool) {
    let app = TestApp::new(pool);
    team(&app, "OXI").await;
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/projects/OXI/pages")
        .token(&root)
        .json(json!({ "title": "Kept" }))
        .send()
        .await;
    let path = format!("/api/v1/pages/{}", res.json["id"].as_str().unwrap());
    let key = app.mcp_key(&root, &mcp_grants()).await;
    let id = token_id(&app, &key).await;
    let call = |grant, method, path: String, body| {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {}", key.token))
            .header(header::CONTENT_TYPE, "application/json")
            .extension(McpGrant::for_tests(id, grant))
            .body(Body::from(body))
            .unwrap();
        async {
            app.router
                .clone()
                .oneshot(req)
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    let away = json!({ "project": "OXI", "parent_id": null }).to_string();
    let to = format!("{path}/move");
    assert_eq!(call(Grant::PagesUpdate, Method::POST, to, away).await, 403);
    let trash = || {
        call(
            Grant::PagesDelete,
            Method::DELETE,
            path.clone(),
            String::new(),
        )
    };
    assert_eq!(trash().await, 204);
    let forever = format!("{path}?permanent=true");
    let status = call(Grant::PagesDelete, Method::DELETE, forever, String::new()).await;
    assert_eq!(status, 403);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM pages")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(left, 1);
}

fn mcp_grants() -> Vec<&'static str> {
    Grant::ALL.iter().map(|g| g.as_str()).collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_token_is_validated_again_for_the_inner_request(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.member, "OXI", "x").await;
    let key = app.mcp_key(&t.member, &["issues.read"]).await;
    let id = token_id(&app, &key).await;
    let read = || {
        send(
            &app,
            &key,
            Some((id, Grant::IssuesRead)),
            Method::GET,
            "/api/v1/issues/OXI-1",
        )
    };
    assert_eq!(read().await, 200);
    sqlx::query("UPDATE api_tokens SET revoked_at = now() WHERE id = $1")
        .bind(id)
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(read().await, 401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_owner_who_must_change_their_password_is_refused_inside_too(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.member, "OXI", "x").await;
    let key = app.mcp_key(&t.member, &["issues.read"]).await;
    let id = token_id(&app, &key).await;
    sqlx::query("UPDATE users SET must_change_password = true WHERE id = $1")
        .bind(t.member.id)
        .execute(app.db())
        .await
        .unwrap();
    let status = send(
        &app,
        &key,
        Some((id, Grant::IssuesRead)),
        Method::GET,
        "/api/v1/issues/OXI-1",
    )
    .await;
    assert_eq!(status, 403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_outside_client_cannot_grant_itself_anything(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.member, "OXI", "x").await;
    let key = app
        .mcp_key(&t.member, &["issues.read", "issues.delete"])
        .await;
    // The only inputs a client controls are the URL, the method, the headers
    // and the body. None of these can stand in for the internal extension.
    for header_name in [
        "x-mcp-grant",
        "x-oxidocket-grant",
        "mcp-grant",
        "x-forwarded-grant",
    ] {
        let res = app
            .get("/api/v1/issues/OXI-1")
            .token(&key)
            .header(header_name, "issues.read")
            .send()
            .await;
        res.assert_status(403);
    }
    // Nor can the other credential types: a cookie, or a key without the
    // grants, even with the `/mcp` marker spelled into a header.
    let cookie = app.session(&t.member).await;
    app.get("/api/v1/issues/OXI-1")
        .session(&cookie)
        .header("x-mcp-grant", "issues.delete")
        .send()
        .await
        .assert_status(200); // a session is just a session: no extra, no less
    app.delete("/api/v1/issues/OXI-1")
        .token(&key)
        .header("x-mcp-grant", "issues.delete")
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_deactivated_owner_is_refused_inside_too(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.member, "OXI", "x").await;
    let key = app.mcp_key(&t.member, &["issues.read"]).await;
    let id = token_id(&app, &key).await;
    let path = "/api/v1/issues/OXI-1";
    assert_eq!(
        send(&app, &key, Some((id, Grant::IssuesRead)), Method::GET, path).await,
        200
    );
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(t.member.id)
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(
        send(&app, &key, Some((id, Grant::IssuesRead)), Method::GET, path).await,
        401
    );
}
