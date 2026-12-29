// SPDX-License-Identifier: MPL-2.0

//! Identity: local login/logout/signup, rate limiting, /me (profile,
//! preferences, password, tokens, sessions) and user administration.

mod common;
mod identity_support;

use std::time::Duration;

use common::{TestApp, TestResponse};
use identity_support::{
    PASSWORD, app_with, as_token, audit_count, login, login_from, session_cookie,
};
use oxidocket::{auth, config::LoginLimits};
use serde_json::{Value, json};
use sqlx::PgPool;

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
async fn login_takes_comparable_time_on_every_failure_path(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    let inactive = app.user("carol").await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(inactive.id)
        .execute(app.db())
        .await
        .unwrap();
    let sso = app.user("sso").await;
    sqlx::query("UPDATE users SET password_hash = NULL WHERE id = $1")
        .bind(sso.id)
        .execute(app.db())
        .await
        .unwrap();

    // Interleave the paths and keep the fastest of three runs each, so load
    // on a busy test machine affects all of them alike and one contended
    // sample cannot fail the gate. The dummy hash is a constant, so even the
    // very first request pays full price.
    let paths = ["nobody", "alice", "carol", "sso", "nobody@example.com"];
    let mut best = [Duration::MAX; 5];
    for _ in 0..3 {
        for (i, name) in paths.iter().enumerate() {
            let start = std::time::Instant::now();
            login(&app, name, "not the password")
                .await
                .assert_status(401);
            best[i] = best[i].min(start.elapsed());
        }
    }
    let known = best[1];
    for (name, t) in paths.iter().zip(best) {
        // Without a dummy verification the other paths would be orders of
        // magnitude faster than a real Argon2 check.
        assert!(
            t * 3 > known,
            "{name} answered suspiciously fast: {t:?} vs {known:?} for a wrong password"
        );
    }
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
    // NUL bytes are refused before they reach Postgres (which cannot store them).
    login(&app, "ali\0ce", PASSWORD).await.assert_status(401);
    login(&app, "alice", "pass\0word").await.assert_status(401);

    // Malformed JSON gets a readable problem+json error, not a plain-text one,
    // also for clients that accept compressed responses (browsers, curl).
    for encoding in ["identity", "gzip"] {
        let res = app
            .post("/api/v1/auth/login")
            .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
            .header("accept-encoding", encoding)
            .body("application/json", "{\"username\":")
            .send()
            .await;
        assert!(res.status.is_client_error(), "{}", res.status);
        assert_eq!(res.header("content-type"), Some("application/problem+json"));
        if encoding == "gzip" {
            // The problem body is built from the uncompressed rejection and
            // compressed afterwards (it used to embed gzip bytes in `detail`).
            assert_eq!(res.header("content-encoding"), Some("gzip"));
        } else {
            let detail = res.json["detail"].as_str().unwrap_or_default();
            assert!(detail.contains("JSON"), "unreadable detail {detail:?}");
        }
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_is_rate_limited_per_account(pool: PgPool) {
    let app = app_with(pool, |c| c.login_limits.per_user = 3);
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
    // Locked out (from this address): even the right password gets 429,
    // and the email address shares the account's bucket.
    let res = login(&app, "ALICE", PASSWORD).await;
    res.assert_status(429);
    assert_eq!(res.json["type"], "rate_limited");
    login(&app, "alice@example.com", PASSWORD)
        .await
        .assert_status(429);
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
async fn username_and_email_share_one_bucket(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    for i in 0..10 {
        let who = if i % 2 == 0 {
            "alice"
        } else {
            "alice@example.com"
        };
        login(&app, who, "bad password!").await.assert_status(401);
    }
    login(&app, "alice@example.com", PASSWORD)
        .await
        .assert_status(429);
    login(&app, "alice", PASSWORD).await.assert_status(429);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_anonymous_attacker_cannot_lock_a_user_out(pool: PgPool) {
    let app = app_with(pool, |c| c.trusted_proxy_hops = 1);
    let root = app.admin("root").await;
    let root_cookie = app.session(&root).await;

    // Ten wrong passwords from the attacker's address lock only that address.
    for _ in 0..10 {
        login_from(&app, "198.51.100.66", "root", "guess guess!")
            .await
            .assert_status(401);
    }
    login_from(&app, "198.51.100.66", "root", PASSWORD)
        .await
        .assert_status(429);
    // The real admin, elsewhere, still signs in (after a short slow-down).
    let start = std::time::Instant::now();
    login_from(&app, "203.0.113.5", "root", PASSWORD)
        .await
        .assert_status(200);
    assert!(start.elapsed() >= Duration::from_millis(250));
    // ...and that success does not reset the attacker's lockout.
    login_from(&app, "198.51.100.66", "root", "guess again!")
        .await
        .assert_status(429);
    let counted: i64 = sqlx::query_scalar("SELECT count(*) FROM login_attempts")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(counted, 10);
    // A signed-in user's password change has its own bucket.
    app.post("/api/v1/me/password")
        .session(&root_cookie)
        .json(json!({ "current_password": PASSWORD, "new_password": "a brand new pass" }))
        .send()
        .await
        .assert_status(204);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ipv6_clients_are_limited_per_64(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.login_limits.per_user = 3;
    });
    app.user("alice").await;
    // Rotating addresses inside one /64 does not escape the limit...
    for host in ["2001:db8::1", "2001:db8::2", "2001:db8::ffff:3"] {
        login_from(&app, host, "alice", "guess guess!")
            .await
            .assert_status(401);
    }
    login_from(&app, "2001:db8::9:9", "alice", PASSWORD)
        .await
        .assert_status(429);
    // ...while a different /64 is a different client.
    login_from(&app, "2001:db8:0:1::1", "alice", PASSWORD)
        .await
        .assert_status(200);
    // Sessions still record the client's real address.
    let ip = app.latest_session_ip().await;
    assert_eq!(ip.as_deref(), Some("2001:db8:0:1::1"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn distributed_attacks_hit_the_account_ceiling_and_admins_unlock(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.login_limits.per_user = 2;
        c.login_limits.per_account = 4;
    });
    let root = app.admin("root").await;
    let victim = app.user("victim").await;
    for ip in ["10.1.0.1", "10.1.0.2"] {
        for _ in 0..2 {
            login_from(&app, ip, "victim", "guess guess!")
                .await
                .assert_status(401);
        }
    }
    // Four failures from all addresses together: the account is locked.
    login_from(&app, "10.1.0.3", "victim", PASSWORD)
        .await
        .assert_status(429);

    let unlock = format!("/api/v1/users/{}/unlock", victim.id);
    app.post(&unlock)
        .token(&victim)
        .send()
        .await
        .assert_status(403);
    app.post(&format!("/api/v1/users/{}/unlock", uuid::Uuid::now_v7()))
        .token(&root)
        .send()
        .await
        .assert_status(404);
    app.post(&unlock)
        .token(&root)
        .send()
        .await
        .assert_status(204);
    assert_eq!(audit_count(&app, "user.unlock").await, 1);
    login_from(&app, "10.1.0.3", "victim", PASSWORD)
        .await
        .assert_status(200);

    // An admin password reset also clears the lockout.
    for ip in ["10.1.0.1", "10.1.0.2"] {
        for _ in 0..2 {
            login_from(&app, ip, "victim", "guess guess!")
                .await
                .assert_status(401);
        }
    }
    let res = app
        .post(&format!("/api/v1/users/{}/reset-password", victim.id))
        .token(&root)
        .json(json!({ "new_password": "reset by the admin" }))
        .send()
        .await;
    res.assert_status(200);
    login_from(&app, "10.1.0.4", "victim", "reset by the admin")
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn rate_limit_holds_under_a_parallel_burst(pool: PgPool) {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    let app = app_with(pool, |c| c.login_limits.per_user = 3);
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

/// Many wrong sign-ons at once from several addresses: all are tried, a few at a
/// time, and someone else gets in meanwhile.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn wrong_sign_ons_do_not_keep_others_out(pool: PgPool) {
    let app = app_with(pool, |c| c.trusted_proxy_hops = 1);
    app.user("alice").await;
    let wrong = (0..12).map(|n| {
        let app = &app;
        async move {
            let (ip, name) = (format!("10.0.0.{}", n % 4), format!("nobody{n}"));
            login_from(app, &ip, &name, "x").await.status.as_u16()
        }
    });
    let right = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        login_from(&app, "10.0.1.1", "alice", PASSWORD).await
    };
    let (wrong, right) = tokio::join!(futures_util::future::join_all(wrong), right);
    assert_eq!(wrong, [401; 12]);
    right.assert_status(200);
}

/// Who was not even tried, as the server was busy, has made no attempt.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_attempts_that_were_tried_count(pool: PgPool) {
    use oxidocket::{
        api::auth::limiter::{self, Kind},
        error::ApiError,
    };

    let app = TestApp::new(pool);
    let limits = LoginLimits {
        per_user: 1,
        ..LoginLimits::default()
    };
    let admit = async || {
        let key = &app.state.config.secret_key;
        let admitted = limiter::admit(app.db(), key, &limits, Kind::Login, "name:x", None);
        admitted.await.unwrap()
    };
    let busy: Result<bool, _> = Err(ApiError::Overloaded);
    let attempt = admit().await.unwrap();
    assert!(attempt.counted(app.db(), busy).await.is_err());
    let attempt = admit().await.expect("nothing was counted");
    assert!(!attempt.counted(app.db(), Ok(false)).await.unwrap());
    assert!(admit().await.is_none());
}

/// Whoever knows the password cannot have any number of attempts at once.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn success_clears_no_attempt_that_still_runs(pool: PgPool) {
    use oxidocket::api::auth::limiter::{self, Kind};

    let app = TestApp::new(pool);
    let limits = LoginLimits {
        per_user: 3,
        ..LoginLimits::default()
    };
    let admit = async || {
        let key = &app.state.config.secret_key;
        let admitted = limiter::admit(app.db(), key, &limits, Kind::Login, "name:x", None);
        admitted.await.unwrap()
    };
    let (_failed, right) = (admit().await.unwrap(), admit().await.unwrap());
    let _runs = admit().await.unwrap();
    right.succeeded(app.db()).await.unwrap();
    assert!(admit().await.is_some());
    assert!(admit().await.is_some());
    assert!(admit().await.is_none(), "one still runs, and two more");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_is_rate_limited_per_client_ip(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.login_limits = LoginLimits {
            per_ip: 3,
            ..LoginLimits::default()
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
    let ip = app.latest_session_ip().await;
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

    let mut dave = json!({
        "username": "dave", "password": "long enough pass",
        "email": "dave@example.com", "display_name": "Dave", "is_admin": true
    });
    let res = signup(dave.clone()).await;
    res.assert_status(422);
    assert!(res.json["errors"]["is_admin"].is_array(), "{}", res.json);
    dave.as_object_mut().unwrap().remove("is_admin");
    let res = signup(dave).await;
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
            "avatar_url": "https://img.example/a.png"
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

    for (field, value) in [("is_admin", true), ("is_active", false)] {
        let res = app
            .patch("/api/v1/me")
            .token(&alice)
            .json(json!({ "display_name": "Root", field: value }))
            .send()
            .await;
        res.assert_status(422);
        assert!(res.json["errors"][field].is_array(), "{}", res.json);
    }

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
    assert_eq!(res.json["display_name"], "Alice A.");
    assert_eq!(res.json["is_admin"], false);
    assert_eq!(res.json["is_active"], true);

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
    // NUL bytes and backslash "paths" (`/\host` is protocol-relative) are 422s.
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "display_name": "A\u{0}B", "email": "a\u{0}@b.co", "avatar_url": "/\\evil.test/x.png" }))
        .send()
        .await;
    res.assert_status(422);
    for field in ["display_name", "email", "avatar_url"] {
        assert!(res.json["errors"][field].is_array(), "{field}");
    }
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "display_name": "Zoë 🚀 管理者" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["display_name"], "Zoë 🚀 管理者");
    let res = app
        .patch("/api/v1/me")
        .token(&alice)
        .json(json!({ "email": "BOB@example.com" }))
        .send()
        .await;
    res.assert_status(422);
    assert!(res.json["errors"]["email"].is_array());
    assert_eq!(audit_count(&app, "user.update").await, 3);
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
        json!({ "theme": "dark", "x": "a\u{0}b" }),
        json!({ "theme": "dark", "k\u{0}": 1 }),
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
    let alice = app.user("alice").await;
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
    assert_eq!(audit_count(&app, "user.password_change_failed").await, 1);
    let res = change(json!({ "current_password": PASSWORD, "new_password": "short" })).await;
    res.assert_status(422);
    assert!(res.json["errors"]["new_password"].is_array());
    change(json!({ "current_password": PASSWORD, "new_password": PASSWORD }))
        .await
        .assert_status(422);
    change(json!({ "current_password": PASSWORD, "new_password": "nul\0in the middle" }))
        .await
        .assert_status(422);

    // API tokens survive a password change unless asked otherwise.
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
    app.get("/api/v1/me")
        .token(&alice)
        .send()
        .await
        .assert_status(200);
    login(&app, "alice", PASSWORD).await.assert_status(401);
    login(&app, "alice", "a brand new pass")
        .await
        .assert_status(200);
    assert_eq!(audit_count(&app, "user.password_change").await, 1);

    change(json!({
        "current_password": "a brand new pass",
        "new_password": "and another one",
        "revoke_tokens": true
    }))
    .await
    .assert_status(204);
    app.get("/api/v1/me")
        .token(&alice)
        .send()
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn password_change_guesses_are_limited_per_account(pool: PgPool) {
    let app = app_with(pool, |c| c.login_limits.per_user = 2);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;
    let change = |current: &str| {
        app.post("/api/v1/me/password")
            .session(&cookie)
            .json(json!({ "current_password": current, "new_password": "a brand new pass" }))
            .send()
    };
    change("wrong one!!").await.assert_status(422);
    change("wrong two!!").await.assert_status(422);
    change(PASSWORD).await.assert_status(429);
    // Anonymous logins are a separate bucket and unaffected.
    login(&app, "alice", PASSWORD).await.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn password_change_is_refused_for_sso_accounts(pool: PgPool) {
    let app = TestApp::new(pool);
    let sso = app.user("sso").await;
    let cookie = app.session(&sso).await;
    sqlx::query("UPDATE users SET password_hash = NULL, auth_source = 'ldap' WHERE id = $1")
        .bind(sso.id)
        .execute(app.db())
        .await
        .unwrap();
    app.post("/api/v1/me/password")
        .session(&cookie)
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
    let writer = as_token(res.json["token"].as_str().unwrap());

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

    // Revoke all at once (session only).
    app.delete("/api/v1/me/tokens")
        .token(&writer)
        .send()
        .await
        .assert_status(403);
    app.delete("/api/v1/me/tokens")
        .session(&cookie)
        .send()
        .await
        .assert_status(204);
    for t in [&writer, &alice] {
        app.get("/api/v1/me")
            .token(t)
            .send()
            .await
            .assert_status(401);
    }
    let list = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    assert_eq!(list.json["items"], json!([]));

    assert_eq!(audit_count(&app, "token.create").await, 2);
    assert_eq!(audit_count(&app, "token.revoke").await, 1);
    assert_eq!(audit_count(&app, "token.revoke_all").await, 1);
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
    let alice_cookie = app.session(&alice).await;
    let root_cookie = app.session(&root).await;
    let create = |cookie: &str, body: Value| {
        app.post("/api/v1/me/tokens")
            .session(cookie)
            .json(body)
            .send()
    };

    for body in [
        json!({ "name": "", "scopes": ["read"] }),
        json!({ "name": "t\0", "scopes": ["read"] }),
        json!({ "name": "x", "scopes": [] }),
        json!({ "name": "x", "scopes": ["root"] }),
        json!({ "name": "x", "scopes": ["read"], "expires_at": "2000-01-01T00:00:00Z" }),
        json!({ "name": "x", "scopes": ["admin"] }), // not an admin
    ] {
        create(&alice_cookie, body).await.assert_status(422);
    }

    // An admin can mint an admin token, and it can call admin write APIs.
    let res = create(&root_cookie, json!({ "name": "ops", "scopes": ["admin"] })).await;
    res.assert_status(201);
    assert_eq!(res.json["scopes"], json!(["read", "write", "admin"]));
    let ops = as_token(res.json["token"].as_str().unwrap());
    app.post("/api/v1/users")
        .token(&ops)
        .json(json!({ "username": "made-by-token" }))
        .send()
        .await
        .assert_status(201);

    // A write-only token of an admin cannot use admin APIs.
    let res = create(&root_cookie, json!({ "name": "rw", "scopes": ["write"] })).await;
    let rw = as_token(res.json["token"].as_str().unwrap());
    app.post("/api/v1/users")
        .token(&rw)
        .json(json!({ "username": "nope" }))
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_token_can_revoke_only_itself(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;
    let mint = |name: &'static str| {
        let app = &app;
        let cookie = cookie.clone();
        async move {
            let res = app
                .post("/api/v1/me/tokens")
                .session(&cookie)
                .json(json!({ "name": name, "scopes": ["write"] }))
                .send()
                .await;
            res.assert_status(201);
            (
                res.json["id"].as_str().unwrap().to_owned(),
                as_token(res.json["token"].as_str().unwrap()),
            )
        }
    };
    let (a_id, a) = mint("a").await;
    let (b_id, b) = mint("b").await;

    // A token cannot revoke a sibling...
    let res = app
        .delete(&format!("/api/v1/me/tokens/{b_id}"))
        .token(&a)
        .send()
        .await;
    res.assert_status(403);
    assert!(res.text().contains("can only revoke itself"));
    app.get("/api/v1/me")
        .token(&b)
        .send()
        .await
        .assert_status(200);
    // ...but can revoke itself.
    app.delete(&format!("/api/v1/me/tokens/{a_id}"))
        .token(&a)
        .send()
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .token(&a)
        .send()
        .await
        .assert_status(401);
    // A session can revoke any of the user's tokens.
    app.delete(&format!("/api/v1/me/tokens/{b_id}"))
        .session(&cookie)
        .send()
        .await
        .assert_status(204);
}

/// Tokens never manage credentials: no minting (so a short-lived or revoked
/// token cannot leave a long-lived child behind), no password change, no
/// session management.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn api_tokens_cannot_manage_credentials(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await; // full-access (empty-scope) admin token
    let cookie = app.session(&root).await;
    let session_id = app
        .get("/api/v1/me/sessions")
        .session(&cookie)
        .send()
        .await
        .json["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let res = app
        .post("/api/v1/me/tokens")
        .token(&root)
        .json(json!({ "name": "child", "scopes": ["write"] }))
        .send()
        .await;
    res.assert_status(403);
    assert!(res.text().contains("API tokens cannot manage credentials"));
    app.post("/api/v1/me/password")
        .token(&root)
        .json(json!({ "current_password": PASSWORD, "new_password": "a brand new pass" }))
        .send()
        .await
        .assert_status(403);
    app.get("/api/v1/me/sessions")
        .token(&root)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("/api/v1/me/sessions/{session_id}"))
        .token(&root)
        .send()
        .await
        .assert_status(403);
    app.delete("/api/v1/me/tokens")
        .token(&root)
        .send()
        .await
        .assert_status(403);
    // The browser session is untouched.
    app.get("/api/v1/me")
        .session(&cookie)
        .send()
        .await
        .assert_status(200);
    // Listing token metadata with a token is fine.
    app.get("/api/v1/me/tokens")
        .token(&root)
        .send()
        .await
        .assert_status(200);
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
    app.set_names(gone.id, "zed", "Gone Person").await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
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

    // Keyset pagination over every user, in username order. Deactivated
    // users are listed for everyone (history refers to them), flagged.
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
    assert_eq!(
        seen,
        ["alice", "bob", "carol", "dave", "erin", "root", "zed"]
    );
    let res = app.get("/api/v1/users?q=zed").token(&alice).send().await;
    assert_eq!(res.json["items"][0]["is_active"], false);
    // Pickers ask for active users only.
    let res = app
        .get("/api/v1/users?is_active=true")
        .token(&alice)
        .send()
        .await;
    assert_eq!(
        names(&res),
        ["alice", "bob", "carol", "dave", "erin", "root"]
    );
    let res = app
        .get("/api/v1/users?is_active=false")
        .token(&alice)
        .send()
        .await;
    assert_eq!(names(&res), ["zed"]);

    // Search: username and display name, case-insensitive.
    let res = app.get("/api/v1/users?q=CAR").token(&alice).send().await;
    assert_eq!(names(&res), ["carol"]);
    let res = app.get("/api/v1/users?q=DAVE").token(&alice).send().await;
    assert_eq!(names(&res), ["dave"]);
    let res = app.get("/api/v1/users?q=Gone").token(&alice).send().await;
    assert_eq!(names(&res), ["zed"]);
    // Email search (even exact: it would confirm an address) is admin-only.
    for q in ["erin@example.com", "example.com"] {
        let res = app
            .get(&format!("/api/v1/users?q={q}"))
            .token(&alice)
            .send()
            .await;
        assert_eq!(names(&res), Vec::<String>::new(), "{q}");
    }
    let res = app
        .get("/api/v1/users?q=erin@example.com")
        .token(&root)
        .send()
        .await;
    assert_eq!(names(&res), ["erin"]);
    let res = app
        .get("/api/v1/users?q=example.com")
        .token(&root)
        .send()
        .await;
    assert_eq!(names(&res).len(), 7);
    // Wildcards are literal; NUL is refused.
    let res = app.get("/api/v1/users?q=%25").token(&alice).send().await;
    assert_eq!(names(&res), Vec::<String>::new());
    app.get("/api/v1/users?q=a%00b")
        .token(&alice)
        .send()
        .await
        .assert_status(422);
    // A hand-crafted cursor carrying NUL is malformed, not a server error.
    let cursor = oxidocket::api::pagination::encode_cursor(&("a\0", uuid::Uuid::nil()));
    app.get(&format!("/api/v1/users?cursor={cursor}"))
        .token(&alice)
        .send()
        .await
        .assert_status(422);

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
    // Keys that cannot be a username (NUL, '@', ...) are simply not found.
    for key in ["a%00b", "a@b.co", "%20"] {
        app.get(&format!("/api/v1/users/{key}"))
            .token(&alice)
            .send()
            .await
            .assert_status(404);
    }

    // Deactivated users stay resolvable (as in the list), flagged inactive.
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(bob.id)
        .execute(app.db())
        .await
        .unwrap();
    let res = app.get("/api/v1/users/bob").token(&alice).send().await;
    res.assert_status(200);
    assert_eq!(res.json["is_active"], false);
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
        .json(json!({ "username": "nul1", "email": "a\u{0}@b.co", "display_name": "x\u{0}" }))
        .send()
        .await;
    res.assert_status(422);
    for field in ["email", "display_name"] {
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

    // Deactivation deletes sessions and revokes tokens.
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

    let (sessions_revoked, tokens_revoked): (i64, i64) = sqlx::query_as(
        "SELECT (data->>'sessions_revoked')::bigint, (data->>'tokens_revoked')::bigint
           FROM audit_log WHERE action = 'user.update' AND data ? 'tokens_revoked'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!((sessions_revoked, tokens_revoked), (1, 1));

    // Reactivation lets the user sign in again, but revoked credentials stay
    // revoked.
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
        .assert_status(401);
    login(&app, "bob", PASSWORD).await.assert_status(200);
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
async fn promoting_an_unknown_user_changes_and_records_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    app.patch(&format!("/api/v1/users/{}", uuid::Uuid::now_v7()))
        .token(&root)
        .json(json!({ "is_admin": true }))
        .send()
        .await
        .assert_status(404);
    assert_eq!(audit_count(&app, "user.update").await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn promoting_a_deactivated_user_does_not_reactivate_them(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bob").await;
    let change = async |body: Value| {
        let path = format!("/api/v1/users/{}", bob.id);
        let res = app.patch(&path).token(&root).json(body).send().await;
        res.assert_status(200);
        res.json
    };
    change(json!({ "is_active": false })).await;
    let promoted = change(json!({ "is_admin": true })).await;
    assert_eq!(promoted["is_admin"], true);
    assert_eq!(promoted["is_active"], false);
    login(&app, "bob", PASSWORD).await.assert_status(401);

    // Once someone reactivates the account, it has the rights.
    change(json!({ "is_active": true })).await;
    let signed_on = login(&app, "bob", PASSWORD).await;
    signed_on.assert_status(200);
    assert_eq!(signed_on.json["user"]["is_admin"], true);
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
    assert_eq!(res.json["tokens_revoked"], 1);
    let generated = res.json["generated_password"].as_str().unwrap().to_owned();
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
    let refs = oxidocket::users::refs_by_ids(
        app.db(),
        &app.state.config.secret_key,
        &[alice.id, bob.id, uuid::Uuid::nil()],
    )
    .await
    .unwrap();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[&bob.id].display_name, "BOB");
    let one = oxidocket::users::get_ref(app.db(), &app.state.config.secret_key, Some(alice.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(one.username, "alice");
    assert!(
        oxidocket::users::get_ref(app.db(), &app.state.config.secret_key, None)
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
