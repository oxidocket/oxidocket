//! Identity: local login/logout/signup, rate limiting, /me (profile,
//! preferences, password, tokens, sessions) and user administration.

mod common;

use std::time::Duration;

use common::{TestApp, TestResponse, TestUser};
use oxidocket::{
    auth,
    config::{Config, LoginLimits},
    state::AppState,
};
use serde_json::{Value, json};
use sqlx::PgPool;

const PASSWORD: &str = "password123!";

/// A `TestApp` with a customised configuration.
fn app_with(pool: PgPool, tweak: impl FnOnce(&mut Config)) -> TestApp {
    let mut config = Config::for_tests("postgres://unused");
    tweak(&mut config);
    let state = AppState::new(pool, config);
    let router = oxidocket::app::build(&state);
    TestApp { state, router }
}

async fn login(app: &TestApp, username: &str, password: &str) -> TestResponse {
    app.post("/api/v1/auth/login")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .json(json!({ "username": username, "password": password }))
        .send()
        .await
}

async fn login_from(app: &TestApp, ip: &str, username: &str, password: &str) -> TestResponse {
    app.post("/api/v1/auth/login")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .header("x-forwarded-for", ip)
        .json(json!({ "username": username, "password": password }))
        .send()
        .await
}

/// The session cookie value from a `Set-Cookie` response header.
fn session_cookie(res: &TestResponse) -> String {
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

async fn audit_count(app: &TestApp, action: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
        .bind(action)
        .fetch_one(app.db())
        .await
        .expect("audit count")
}

fn as_token(token: &str) -> TestUser {
    TestUser {
        id: uuid::Uuid::nil(),
        username: String::new(),
        token: token.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Login / logout
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_by_username_or_email_starts_a_session(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;

    let res = login(&app, "Alice", PASSWORD).await;
    res.assert_status(200);
    let user = &res.json["user"];
    assert_eq!(user["id"], alice.id.to_string());
    for field in [
        "id",
        "username",
        "email",
        "display_name",
        "avatar_url",
        "is_admin",
        "is_active",
        "auth_source",
        "created_at",
        "last_login_at",
    ] {
        assert!(user.get(field).is_some(), "User is missing {field}");
    }
    assert!(user.get("password_hash").is_none());
    assert!(!user["last_login_at"].is_null());
    let set_cookie = res.header("set-cookie").unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));

    let cookie = session_cookie(&res);
    let me = app.get("/api/v1/me").session(&cookie).send().await;
    me.assert_status(200);
    assert_eq!(me.json["username"], "alice");

    login(&app, "ALICE@example.com", PASSWORD)
        .await
        .assert_status(200);
    assert_eq!(audit_count(&app, "auth.login").await, 2);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_failures_are_indistinguishable(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let carol = app.user("carol").await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(carol.id)
        .execute(app.db())
        .await
        .unwrap();
    let sso = app.user("sso").await;
    sqlx::query("UPDATE users SET password_hash = NULL, auth_source = 'oidc' WHERE id = $1")
        .bind(sso.id)
        .execute(app.db())
        .await
        .unwrap();

    let unknown = login(&app, "nobody", PASSWORD).await;
    unknown.assert_status(401);
    assert_eq!(unknown.json["detail"], "invalid username or password");
    for res in [
        login(&app, "alice", "wrong password!").await,
        login(&app, "nobody@example.com", PASSWORD).await,
        login(&app, "carol", PASSWORD).await, // inactive, correct password
        login(&app, "sso", PASSWORD).await,   // no local password
    ] {
        res.assert_status(401);
        assert_eq!(res.bytes, unknown.bytes);
        assert_eq!(res.header("content-type"), Some("application/problem+json"));
        assert!(res.header("set-cookie").is_none());
    }
    assert_eq!(audit_count(&app, "auth.login_failed").await, 5);
    let reason: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM audit_log WHERE action = 'auth.login_failed' AND target_id = $1",
    )
    .bind(alice.id.to_string())
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(reason, "wrong_password");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_takes_comparable_time_for_unknown_users(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    login(&app, "warmup", PASSWORD).await; // initialise the dummy hash

    // Fastest of three runs per path, so one contended sample on a busy test
    // machine cannot fail the gate.
    let fastest = |name: &'static str| {
        let app = &app;
        async move {
            let mut best = Duration::MAX;
            for _ in 0..3 {
                let start = std::time::Instant::now();
                login(app, name, "not the password")
                    .await
                    .assert_status(401);
                best = best.min(start.elapsed());
            }
            best
        }
    };
    let known = fastest("alice").await;
    let unknown = fastest("nobody").await;
    // Both paths run a full Argon2 verification; without the dummy hash the
    // unknown-user path would be orders of magnitude faster.
    assert!(
        unknown * 4 > known,
        "unknown user answered suspiciously fast: {unknown:?} vs {known:?}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_requires_csrf_header_and_valid_body(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    let res = app
        .post("/api/v1/auth/login")
        .json(json!({ "username": "alice", "password": PASSWORD }))
        .send()
        .await;
    res.assert_status(403);
    assert!(res.text().contains("CSRF"));
    login(&app, "", PASSWORD).await.assert_status(401);
    login(&app, "alice", &"x".repeat(5000))
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_is_rate_limited_per_username(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.login_limits = LoginLimits {
            per_user: 3,
            per_ip: 100,
            window: Duration::from_mins(15),
        };
    });
    app.user("alice").await;
    app.user("bob").await;

    // A success clears earlier failures.
    for _ in 0..2 {
        login(&app, "alice", "bad password!")
            .await
            .assert_status(401);
    }
    login(&app, "alice", PASSWORD).await.assert_status(200);

    for _ in 0..3 {
        login(&app, "alice", "bad password!")
            .await
            .assert_status(401);
    }
    // Locked out: even the right password is refused, with 429.
    let res = login(&app, "ALICE", PASSWORD).await;
    res.assert_status(429);
    assert_eq!(res.json["type"], "rate_limited");
    // Other accounts are unaffected; unknown names are limited the same way.
    login(&app, "bob", PASSWORD).await.assert_status(200);
    for _ in 0..3 {
        login(&app, "ghost", "x").await.assert_status(401);
    }
    login(&app, "ghost", "x").await.assert_status(429);

    // Rejected attempts are not stored, so the table cannot be flooded.
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM login_attempts")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(rows, 6);

    // Once the failures age out of the window, logins work again.
    sqlx::query("UPDATE login_attempts SET at = at - interval '1 hour'")
        .execute(app.db())
        .await
        .unwrap();
    login(&app, "alice", PASSWORD).await.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn rate_limit_holds_under_a_parallel_burst(pool: PgPool) {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    let app = app_with(pool, |c| {
        c.login_limits = LoginLimits {
            per_user: 3,
            per_ip: 100,
            window: Duration::from_mins(15),
        };
    });
    app.user("alice").await;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let router = app.router.clone();
        set.spawn(async move {
            let req = Request::post("/api/v1/auth/login")
                .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "username": "alice", "password": "bad password!" }).to_string(),
                ))
                .expect("request");
            router
                .oneshot(req)
                .await
                .expect("response")
                .status()
                .as_u16()
        });
    }
    let mut statuses = set.join_all().await;
    statuses.sort_unstable();
    assert_eq!(statuses.iter().filter(|s| **s == 401).count(), 3);
    assert_eq!(statuses.iter().filter(|s| **s == 429).count(), 17);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_is_rate_limited_per_client_ip(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.login_limits = LoginLimits {
            per_user: 100,
            per_ip: 3,
            window: Duration::from_mins(15),
        };
    });
    app.user("alice").await;
    for name in ["a1", "a2", "a3"] {
        login_from(&app, "10.0.0.1", name, "x")
            .await
            .assert_status(401);
    }
    login_from(&app, "10.0.0.1", "alice", PASSWORD)
        .await
        .assert_status(429);
    // A spoofed left-most entry is ignored: the proxy-appended one counts.
    login_from(&app, "1.2.3.4, 10.0.0.1", "alice", PASSWORD)
        .await
        .assert_status(429);
    login_from(&app, "10.0.0.1, 10.0.0.2", "alice", PASSWORD)
        .await
        .assert_status(200);
    let ip: Option<String> =
        sqlx::query_scalar("SELECT ip FROM sessions ORDER BY created_at DESC LIMIT 1")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(ip.as_deref(), Some("10.0.0.2"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn logout_revokes_the_session_and_clears_the_cookie(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    let cookie = session_cookie(&login(&app, "alice", PASSWORD).await);

    app.post("/api/v1/auth/logout")
        .session_without_csrf(&cookie)
        .send()
        .await
        .assert_status(403);
    let res = app
        .post("/api/v1/auth/logout")
        .session(&cookie)
        .send()
        .await;
    res.assert_status(204);
    assert!(res.header("set-cookie").unwrap().contains("Max-Age=0"));
    app.get("/api/v1/me")
        .session(&cookie)
        .send()
        .await
        .assert_status(401);
    assert_eq!(audit_count(&app, "auth.logout").await, 1);
    // Idempotent.
    app.post("/api/v1/auth/logout")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .send()
        .await
        .assert_status(204);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_rotates_an_existing_session(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    let old = session_cookie(&login(&app, "alice", PASSWORD).await);
    let res = app
        .post("/api/v1/auth/login")
        .session(&old)
        .json(json!({ "username": "alice", "password": PASSWORD }))
        .send()
        .await;
    res.assert_status(200);
    assert_ne!(session_cookie(&res), old);
    app.get("/api/v1/me")
        .session(&old)
        .send()
        .await
        .assert_status(401);
}

// ---------------------------------------------------------------------------
// Signup
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn signup_is_off_by_default(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app.get("/api/v1/auth/signup").send().await;
    res.assert_status(200);
    assert_eq!(res.json["enabled"], false);
    app.post("/api/v1/auth/signup")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .json(json!({ "username": "eve", "password": "long enough pass" }))
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn signup_creates_a_regular_user_and_signs_in(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.allow_signup = true;
        c.trusted_proxy_hops = 1;
        c.login_limits.per_user = 3;
    });
    app.user("alice").await;
    assert_eq!(
        app.get("/api/v1/auth/signup").send().await.json["enabled"],
        true
    );
    let signup = |body: Value| {
        app.post("/api/v1/auth/signup")
            .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
            .header("x-forwarded-for", "10.9.9.9")
            .json(body)
            .send()
    };

    let res = signup(json!({ "username": "x@y", "password": "short", "email": "nope" })).await;
    res.assert_status(422);
    for field in ["username", "password", "email"] {
        assert!(res.json["errors"][field].is_array(), "{field}");
    }

    let res = signup(json!({
        "username": "dave", "password": "long enough pass",
        "email": "dave@example.com", "display_name": "Dave", "is_admin": true
    }))
    .await;
    res.assert_status(201);
    assert_eq!(res.json["user"]["is_admin"], false);
    assert_eq!(res.json["user"]["display_name"], "Dave");
    let me = app
        .get("/api/v1/me")
        .session(&session_cookie(&res))
        .send()
        .await;
    assert_eq!(me.json["username"], "dave");
    assert_eq!(audit_count(&app, "user.signup").await, 1);

    let dup = signup(json!({ "username": "ALICE", "password": "long enough pass" })).await;
    dup.assert_status(422);
    assert!(dup.json["errors"]["username"].is_array());
    let dup = signup(
        json!({ "username": "al2", "password": "long enough pass", "email": "Alice@Example.com" }),
    )
    .await;
    dup.assert_status(422);
    assert!(dup.json["errors"]["email"].is_array());

    // Three signup attempts from this address already: the next is refused.
    signup(json!({ "username": "frank", "password": "long enough pass" }))
        .await
        .assert_status(429);
}

// ---------------------------------------------------------------------------
// /me: profile and preferences
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn me_requires_auth_and_includes_preferences(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    app.get("/api/v1/me").send().await.assert_status(401);
    let res = app.get("/api/v1/me").token(&alice).send().await;
    res.assert_status(200);
    assert_eq!(res.json["id"], alice.id.to_string());
    assert_eq!(res.json["email"], "alice@example.com");
    assert_eq!(res.json["preferences"]["theme"], "dark");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn me_profile_updates_validate_and_never_touch_privileges(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    app.user("bob").await;

    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({
            "display_name": "  Alice A.  ",
            "email": "a@new.example",
            "avatar_url": "https://img.example/a.png",
            "is_admin": true,
            "is_active": false
        }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["display_name"], "Alice A.");
    assert_eq!(res.json["email"], "a@new.example");
    assert_eq!(res.json["avatar_url"], "https://img.example/a.png");
    assert_eq!(res.json["is_admin"], false);
    assert_eq!(res.json["is_active"], true);
    assert_eq!(res.json["preferences"]["theme"], "dark");

    // null clears; absent leaves unchanged.
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "avatar_url": null }))
        .send()
        .await;
    res.assert_status(200);
    assert!(res.json["avatar_url"].is_null());
    assert_eq!(res.json["email"], "a@new.example");

    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "display_name": " ", "email": "bad", "avatar_url": "javascript:alert(1)" }))
        .send()
        .await;
    res.assert_status(422);
    for field in ["display_name", "email", "avatar_url"] {
        assert!(res.json["errors"][field].is_array(), "{field}");
    }
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "email": "BOB@example.com" }))
        .send()
        .await;
    res.assert_status(422);
    assert!(res.json["errors"]["email"].is_array());
    assert_eq!(audit_count(&app, "user.update").await, 2);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn preferences_default_to_dark_and_are_validated(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let res = app.get("/api/v1/me/preferences").token(&alice).send().await;
    res.assert_status(200);
    assert_eq!(res.json, json!({ "theme": "dark" }));

    let prefs = json!({ "theme": "light", "sidebar": { "collapsed": true } });
    let res = app
        .put("/api/v1/me/preferences")
        .token(&alice)
        .json(prefs.clone())
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json, prefs);
    let res = app.get("/api/v1/me/preferences").token(&alice).send().await;
    assert_eq!(res.json, prefs);
    assert_eq!(
        app.get("/api/v1/me").token(&alice).send().await.json["preferences"],
        prefs
    );

    // PUT replaces: dropping `theme` falls back to the default.
    let res = app
        .put("/api/v1/me/preferences")
        .token(&alice)
        .json(json!({ "density": "compact" }))
        .send()
        .await;
    assert_eq!(res.json, json!({ "density": "compact", "theme": "dark" }));

    for bad in [
        json!({ "theme": "neon" }),
        json!({ "theme": null }),
        json!(["theme"]),
        json!({ "blob": "x".repeat(20_000) }),
    ] {
        app.put("/api/v1/me/preferences")
            .token(&alice)
            .json(bad)
            .send()
            .await
            .assert_status(422);
    }
    app.put("/api/v1/me/preferences")
        .json(json!({}))
        .send()
        .await
        .assert_status(401);
}

// ---------------------------------------------------------------------------
// /me/password
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn password_change_verifies_applies_policy_and_revokes_other_sessions(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    let current = session_cookie(&login(&app, "alice", PASSWORD).await);
    let other = session_cookie(&login(&app, "alice", PASSWORD).await);
    let change = |body: Value| {
        app.post("/api/v1/me/password")
            .session(&current)
            .json(body)
            .send()
    };

    let res =
        change(json!({ "current_password": "wrong one!!", "new_password": "a brand new pass" }))
            .await;
    res.assert_status(422);
    assert!(res.json["errors"]["current_password"].is_array());
    let res = change(json!({ "current_password": PASSWORD, "new_password": "short" })).await;
    res.assert_status(422);
    assert!(res.json["errors"]["new_password"].is_array());
    change(json!({ "current_password": PASSWORD, "new_password": PASSWORD }))
        .await
        .assert_status(422);

    change(json!({ "current_password": PASSWORD, "new_password": "a brand new pass" }))
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .session(&current)
        .send()
        .await
        .assert_status(200);
    app.get("/api/v1/me")
        .session(&other)
        .send()
        .await
        .assert_status(401);
    login(&app, "alice", PASSWORD).await.assert_status(401);
    login(&app, "alice", "a brand new pass")
        .await
        .assert_status(200);
    assert_eq!(audit_count(&app, "user.password_change").await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn password_change_is_refused_for_sso_accounts(pool: PgPool) {
    let app = TestApp::new(pool);
    let sso = app.user("sso").await;
    sqlx::query("UPDATE users SET password_hash = NULL, auth_source = 'ldap' WHERE id = $1")
        .bind(sso.id)
        .execute(app.db())
        .await
        .unwrap();
    app.post("/api/v1/me/password")
        .token(&sso)
        .json(json!({ "current_password": "whatever!!", "new_password": "a brand new pass" }))
        .send()
        .await
        .assert_status(409);
}

// ---------------------------------------------------------------------------
// /me/tokens
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn personal_access_tokens_lifecycle(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;

    let res = app
        .post("/api/v1/me/tokens")
        .session(&cookie)
        .json(json!({ "name": "  ci  ", "scopes": ["read"] }))
        .send()
        .await;
    res.assert_status(201);
    let plaintext = res.json["token"].as_str().unwrap().to_owned();
    let id = res.json["id"].as_str().unwrap().to_owned();
    assert!(plaintext.starts_with("odk_"));
    assert_eq!(res.json["name"], "ci");
    assert_eq!(res.json["scopes"], json!(["read"]));
    assert!(plaintext.starts_with(res.json["token_prefix"].as_str().unwrap()));

    // Listed without the secret.
    let list = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    list.assert_status(200);
    assert!(!list.text().contains(&plaintext));
    assert!(
        list.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id)
    );
    assert!(list.json["items"][0].get("token").is_none());

    // The token works for reads only.
    let reader = as_token(&plaintext);
    let me = app.get("/api/v1/me").token(&reader).send().await;
    me.assert_status(200);
    assert_eq!(me.json["username"], "alice");
    app.patch("/api/v1/me")
        .token(&reader)
        .json(json!({ "display_name": "x" }))
        .send()
        .await
        .assert_status(403);

    // Write implies read; stored expanded.
    let res = app
        .post("/api/v1/me/tokens")
        .session(&cookie)
        .json(json!({ "name": "rw", "scopes": ["write"], "expires_at": "2999-01-01T00:00:00Z" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["scopes"], json!(["read", "write"]));
    assert_eq!(res.json["expires_at"], "2999-01-01T00:00:00Z");

    // Someone else cannot revoke it; the owner can, and it stops working.
    let bob = app.user("bob").await;
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .token(&bob)
        .send()
        .await
        .assert_status(404);
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .session(&cookie)
        .send()
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .token(&reader)
        .send()
        .await
        .assert_status(401);
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .session(&cookie)
        .send()
        .await
        .assert_status(404);
    let list = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    assert!(
        !list.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id)
    );

    assert_eq!(audit_count(&app, "token.create").await, 2);
    assert_eq!(audit_count(&app, "token.revoke").await, 1);
    let logged: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE data::text LIKE $1")
        .bind(format!("%{plaintext}%"))
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(logged, 0, "token plaintext leaked into the audit log");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn token_creation_is_validated_and_cannot_escalate(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let root = app.admin("root").await;
    let create =
        |user: &TestUser, body: Value| app.post("/api/v1/me/tokens").token(user).json(body).send();

    for body in [
        json!({ "name": "", "scopes": ["read"] }),
        json!({ "name": "x", "scopes": [] }),
        json!({ "name": "x", "scopes": ["root"] }),
        json!({ "name": "x", "scopes": ["read"], "expires_at": "2000-01-01T00:00:00Z" }),
        json!({ "name": "x", "scopes": ["admin"] }), // not an admin
    ] {
        create(&alice, body).await.assert_status(422);
    }

    // An admin can mint an admin token, and it can call admin write APIs.
    let res = create(&root, json!({ "name": "ops", "scopes": ["admin"] })).await;
    res.assert_status(201);
    assert_eq!(res.json["scopes"], json!(["read", "write", "admin"]));
    let ops = as_token(res.json["token"].as_str().unwrap());
    app.post("/api/v1/users")
        .token(&ops)
        .json(json!({ "username": "made-by-token" }))
        .send()
        .await
        .assert_status(201);

    // A write-only token of an admin cannot mint an admin token.
    let res = create(&root, json!({ "name": "rw", "scopes": ["write"] })).await;
    let rw = as_token(res.json["token"].as_str().unwrap());
    create(&rw, json!({ "name": "esc", "scopes": ["admin"] }))
        .await
        .assert_status(422);
    // ...nor use admin APIs.
    app.post("/api/v1/users")
        .token(&rw)
        .json(json!({ "username": "nope" }))
        .send()
        .await
        .assert_status(403);
}

// ---------------------------------------------------------------------------
// /me/sessions
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sessions_are_listed_and_revocable(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    let bob = app.user("bob").await;
    let bob_cookie = app.session(&bob).await;
    let laptop = session_cookie(&login(&app, "alice", PASSWORD).await);
    let phone = session_cookie(&login(&app, "alice", PASSWORD).await);

    let res = app.get("/api/v1/me/sessions").session(&laptop).send().await;
    res.assert_status(200);
    let items = res.json["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    assert_eq!(items.iter().filter(|s| s["current"] == true).count(), 1);
    assert!(!res.text().contains(&laptop) && !res.text().contains("token_hash"));
    let phone_id = items.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let laptop_id = items.iter().find(|s| s["current"] == true).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Bob can neither see nor revoke Alice's sessions.
    let res = app
        .get("/api/v1/me/sessions")
        .session(&bob_cookie)
        .send()
        .await;
    assert_eq!(res.json["items"].as_array().unwrap().len(), 1);
    app.delete(&format!("/api/v1/me/sessions/{phone_id}"))
        .session(&bob_cookie)
        .send()
        .await
        .assert_status(404);

    app.delete(&format!("/api/v1/me/sessions/{phone_id}"))
        .session(&laptop)
        .send()
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .session(&phone)
        .send()
        .await
        .assert_status(401);

    // Revoking the current session signs out and clears the cookie.
    let res = app
        .delete(&format!("/api/v1/me/sessions/{laptop_id}"))
        .session(&laptop)
        .send()
        .await;
    res.assert_status(204);
    assert!(res.header("set-cookie").unwrap().contains("Max-Age=0"));
    app.get("/api/v1/me")
        .session(&laptop)
        .send()
        .await
        .assert_status(401);
    assert_eq!(audit_count(&app, "auth.session_revoke").await, 2);
}

// ---------------------------------------------------------------------------
// /users directory
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn users_directory_searches_paginates_and_protects_emails(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let root = app.admin("root").await;
    for name in ["bob", "carol", "dave", "erin"] {
        app.user(name).await;
    }
    let gone = app.user("zed").await;
    sqlx::query("UPDATE users SET is_active = false, display_name = 'Gone Person' WHERE id = $1")
        .bind(gone.id)
        .execute(app.db())
        .await
        .unwrap();
    app.get("/api/v1/users").send().await.assert_status(401);

    let names = |res: &TestResponse| -> Vec<String> {
        res.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };

    // Keyset pagination over every active user, in username order.
    let mut seen = Vec::new();
    let mut url = "/api/v1/users?limit=2".to_owned();
    loop {
        let res = app.get(&url).token(&alice).send().await;
        res.assert_status(200);
        seen.extend(names(&res));
        match res.json["next_cursor"].as_str() {
            Some(c) => url = format!("/api/v1/users?limit=2&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(seen, ["alice", "bob", "carol", "dave", "erin", "root"]);

    // Admins also see inactive users.
    let res = app.get("/api/v1/users").token(&root).send().await;
    assert!(names(&res).contains(&"zed".to_owned()));

    // Search: username, display name (case-insensitive), exact email.
    let res = app.get("/api/v1/users?q=CAR").token(&alice).send().await;
    assert_eq!(names(&res), ["carol"]);
    let res = app.get("/api/v1/users?q=DAVE").token(&alice).send().await;
    assert_eq!(names(&res), ["dave"]);
    let res = app
        .get("/api/v1/users?q=erin@example.com")
        .token(&alice)
        .send()
        .await;
    assert_eq!(names(&res), ["erin"]);
    // Partial email matching (enumeration) is for admins only.
    let res = app
        .get("/api/v1/users?q=example.com")
        .token(&alice)
        .send()
        .await;
    assert_eq!(names(&res), Vec::<String>::new());
    let res = app
        .get("/api/v1/users?q=example.com")
        .token(&root)
        .send()
        .await;
    assert_eq!(names(&res).len(), 7);
    // Wildcards are literal.
    let res = app.get("/api/v1/users?q=%25").token(&alice).send().await;
    assert_eq!(names(&res), Vec::<String>::new());
    let res = app.get("/api/v1/users?q=Gone").token(&alice).send().await;
    assert_eq!(names(&res), Vec::<String>::new());

    // Emails are hidden from other non-admin users.
    let res = app.get("/api/v1/users?q=bob").token(&alice).send().await;
    assert!(res.json["items"][0]["email"].is_null());
    let res = app.get("/api/v1/users?q=bob").token(&root).send().await;
    assert_eq!(res.json["items"][0]["email"], "bob@example.com");
    app.get("/api/v1/users?cursor=garbage")
        .token(&alice)
        .send()
        .await
        .assert_status(422);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn get_user_by_id_or_username(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let res = app
        .get(&format!("/api/v1/users/{}", bob.id))
        .token(&alice)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["username"], "bob");
    assert!(res.json["email"].is_null());
    let res = app.get("/api/v1/users/BOB").token(&alice).send().await;
    assert_eq!(res.json["id"], bob.id.to_string());
    let res = app.get("/api/v1/users/alice").token(&alice).send().await;
    assert_eq!(res.json["email"], "alice@example.com");
    app.get("/api/v1/users/nobody")
        .token(&alice)
        .send()
        .await
        .assert_status(404);
    app.get(&format!("/api/v1/users/{}", uuid::Uuid::now_v7()))
        .token(&alice)
        .send()
        .await
        .assert_status(404);
    app.get("/api/v1/users/bob").send().await.assert_status(401);
}

// ---------------------------------------------------------------------------
// User administration
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_create_users(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let root = app.admin("root").await;
    let body =
        json!({ "username": "newbie", "email": "new@example.com", "password": "long enough pass" });

    app.post("/api/v1/users")
        .json(body.clone())
        .send()
        .await
        .assert_status(401);
    app.post("/api/v1/users")
        .token(&alice)
        .json(body.clone())
        .send()
        .await
        .assert_status(403);

    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(body)
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["username"], "newbie");
    assert_eq!(res.json["display_name"], "newbie");
    assert_eq!(res.json["auth_source"], "local");
    assert!(res.json.get("generated_password").is_none());
    login(&app, "newbie", "long enough pass")
        .await
        .assert_status(200);

    // Generated password, shown once, works.
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "ops", "is_admin": true }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["is_admin"], true);
    let generated = res.json["generated_password"].as_str().unwrap();
    login(&app, "ops", generated).await.assert_status(200);

    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "a@b.c", "email": "x", "password": "short", "display_name": "" }))
        .send()
        .await;
    res.assert_status(422);
    for field in ["username", "email", "password", "display_name"] {
        assert!(res.json["errors"][field].is_array(), "{field}");
    }
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "NEWBIE" }))
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["username"][0], "is already taken");
    assert_eq!(audit_count(&app, "user.create").await, 2);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_update_and_deactivate_users(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let root = app.admin("root").await;
    let bob_cookie = app.session(&bob).await;
    let url = format!("/api/v1/users/{}", bob.id);

    app.patch(&url)
        .token(&alice)
        .json(json!({ "display_name": "Hacked" }))
        .send()
        .await
        .assert_status(403);
    app.patch(&format!("/api/v1/users/{}", uuid::Uuid::now_v7()))
        .token(&root)
        .json(json!({ "display_name": "X" }))
        .send()
        .await
        .assert_status(404);
    app.patch(&url)
        .token(&root)
        .json(json!({ "email": "not-an-email" }))
        .send()
        .await
        .assert_status(422);

    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "display_name": "Robert", "email": null, "is_admin": true }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["display_name"], "Robert");
    assert!(res.json["email"].is_null());
    assert_eq!(res.json["is_admin"], true);

    // Deactivation kills sessions and makes tokens inert.
    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "is_active": false }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["is_active"], false);
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(bob.id)
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(sessions, 0);
    app.get("/api/v1/me")
        .session(&bob_cookie)
        .send()
        .await
        .assert_status(401);
    app.get("/api/v1/me")
        .token(&bob)
        .send()
        .await
        .assert_status(401);
    login(&app, "bob", PASSWORD).await.assert_status(401);

    // Reactivation restores access.
    app.patch(&url)
        .token(&root)
        .json(json!({ "is_active": true }))
        .send()
        .await
        .assert_status(200);
    app.get("/api/v1/me")
        .token(&bob)
        .send()
        .await
        .assert_status(200);
    assert_eq!(audit_count(&app, "user.update").await, 3);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_last_active_admin_cannot_be_demoted_or_deactivated(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let url = format!("/api/v1/users/{}", root.id);
    for body in [json!({ "is_admin": false }), json!({ "is_active": false })] {
        let res = app.patch(&url).token(&root).json(body).send().await;
        res.assert_status(409);
        assert!(res.text().contains("last active administrator"));
    }

    // An inactive admin does not count.
    let dormant = app.admin("dormant").await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(dormant.id)
        .execute(app.db())
        .await
        .unwrap();
    app.patch(&url)
        .token(&root)
        .json(json!({ "is_admin": false }))
        .send()
        .await
        .assert_status(409);

    // With a second active admin, demotion is fine, after which the other
    // admin becomes the last one.
    let ops = app.admin("ops").await;
    app.patch(&url)
        .token(&root)
        .json(json!({ "is_admin": false }))
        .send()
        .await
        .assert_status(200);
    app.patch(&format!("/api/v1/users/{}", ops.id))
        .token(&ops)
        .json(json!({ "is_active": false }))
        .send()
        .await
        .assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_reset_passwords(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let root = app.admin("root").await;
    let bob_cookie = app.session(&bob).await;
    let url = format!("/api/v1/users/{}/reset-password", bob.id);

    app.post(&url).token(&alice).send().await.assert_status(403);
    let res = app
        .post(&url)
        .token(&root)
        .json(json!({ "new_password": "short" }))
        .send()
        .await;
    res.assert_status(422);
    assert!(res.json["errors"]["new_password"].is_array());

    // No body: a password is generated and returned once.
    let res = app.post(&url).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json["sessions_revoked"], 1);
    let generated = res.json["generated_password"].as_str().unwrap().to_owned();
    app.get("/api/v1/me")
        .session(&bob_cookie)
        .send()
        .await
        .assert_status(401);
    login(&app, "bob", PASSWORD).await.assert_status(401);
    login(&app, "bob", &generated).await.assert_status(200);

    let res = app
        .post(&url)
        .token(&root)
        .json(json!({ "new_password": "chosen by admin" }))
        .send()
        .await;
    res.assert_status(200);
    assert!(res.json["generated_password"].is_null());
    login(&app, "bob", "chosen by admin")
        .await
        .assert_status(200);
    assert_eq!(audit_count(&app, "user.password_reset").await, 2);

    app.post(&format!(
        "/api/v1/users/{}/reset-password",
        uuid::Uuid::now_v7()
    ))
    .token(&root)
    .send()
    .await
    .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn user_refs_resolve_in_batches(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let refs = oxidocket::users::refs_by_ids(app.db(), &[alice.id, bob.id, uuid::Uuid::nil()])
        .await
        .unwrap();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[&bob.id].display_name, "BOB");
    let one = oxidocket::users::get_ref(app.db(), Some(alice.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(one.username, "alice");
    assert!(
        oxidocket::users::get_ref(app.db(), None)
            .await
            .unwrap()
            .is_none()
    );
    let json = serde_json::to_value(&one).unwrap();
    assert_eq!(
        json.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["avatar_url", "display_name", "id", "username"]
    );
}
