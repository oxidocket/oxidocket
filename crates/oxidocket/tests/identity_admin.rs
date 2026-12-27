// SPDX-License-Identifier: MPL-2.0

//! Identity, admin journey: sign-up and first-run discovery, lockout
//! visibility, forced password changes, per-user tokens and projects, and the
//! `create-admin` bootstrap.

mod common;
mod identity_support;
mod work_support;

use common::TestApp;
use identity_support::{PASSWORD, app_with, audit_count, login, login_from, session_cookie};
use oxidocket::bootstrap;
use serde_json::json;
use sqlx::PgPool;

// ---------------------------------------------------------------------------
// Discovery: sign-up policy and first run
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn signup_settings_include_the_password_policy(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app.get("/api/v1/auth/signup").send().await;
    res.assert_status(200);
    assert_eq!(res.json["enabled"], false);
    assert_eq!(
        res.json["password_min_length"],
        oxidocket::auth::password::MIN_LENGTH
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn setup_status_says_only_whether_any_account_exists(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app.get("/api/v1/auth/setup").send().await;
    res.assert_status(200);
    assert_eq!(res.json, json!({ "setup_required": true }));
    assert!(bootstrap::setup_required(app.db()).await.unwrap());

    app.user("alice").await;
    let res = app.get("/api/v1/auth/setup").send().await;
    assert_eq!(res.json, json!({ "setup_required": false }));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn create_admin_makes_an_administrator_and_refuses_bad_input(pool: PgPool) {
    let app = TestApp::new(pool);
    let id = bootstrap::create_admin(
        app.db(),
        &app.state.config.secret_key,
        "root",
        "long enough pass",
    )
    .await
    .unwrap();
    let is_admin: bool = sqlx::query_scalar("SELECT is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(app.db())
        .await
        .unwrap();
    assert!(is_admin);
    login(&app, "root", "long enough pass")
        .await
        .assert_status(200);
    assert_eq!(audit_count(&app, "user.create").await, 1);
    assert!(!bootstrap::setup_required(app.db()).await.unwrap());

    // Taken name, invalid name and weak password are all refused.
    for (name, pw) in [
        ("ROOT", "long enough pass"),
        ("a@b", "long enough pass"),
        ("ops", "short"),
    ] {
        let err = bootstrap::create_admin(app.db(), &app.state.config.secret_key, name, pw)
            .await
            .unwrap_err();
        assert!(!err.to_string().is_empty(), "{name}");
    }
}

// ---------------------------------------------------------------------------
// Lockouts
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_see_lockouts_and_can_filter_by_them(pool: PgPool) {
    let app = app_with(pool, |c| {
        c.trusted_proxy_hops = 1;
        c.login_limits.per_user = 2;
        c.login_limits.per_account = 4;
    });
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let url = format!("/api/v1/users/{}", bob.id);

    let res = app.get(&url).token(&root).send().await;
    assert!(res.json.get("lockout").is_none() || res.json["lockout"].is_null());

    // Locked from one address only.
    for _ in 0..2 {
        login_from(&app, "10.0.0.1", "bob", "guess guess!")
            .await
            .assert_status(401);
    }
    let res = app.get(&url).token(&root).send().await;
    assert_eq!(res.json["lockout"]["everywhere"], false);
    assert_eq!(res.json["lockout"]["failed_attempts"], 2);
    assert!(res.json["lockout"]["until"].is_string());
    // Editing the account answers with the same admin view, lockout included.
    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "display_name": "Bobby" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["lockout"]["failed_attempts"], 2);
    assert!(res.json["sign_in_method"].is_string());
    // Non-admins never see it, nor may they filter by it.
    let res = app.get(&url).token(&alice).send().await;
    assert!(res.json.get("lockout").is_none());
    app.get("/api/v1/users?locked=true")
        .token(&alice)
        .send()
        .await
        .assert_status(403);

    let names = |res: &common::TestResponse| -> Vec<String> {
        res.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };
    let res = app
        .get("/api/v1/users?locked=true")
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(names(&res), ["bob"]);
    assert_eq!(res.json["total"], 1);
    assert_eq!(res.json["items"][0]["lockout"]["everywhere"], false);
    let res = app
        .get("/api/v1/users?locked=false")
        .token(&root)
        .send()
        .await;
    assert_eq!(names(&res), ["alice", "root"]);

    // Locked everywhere once the account ceiling is reached.
    for _ in 0..2 {
        login_from(&app, "10.0.0.2", "bob", "guess guess!")
            .await
            .assert_status(401);
    }
    let res = app.get(&url).token(&root).send().await;
    assert_eq!(res.json["lockout"]["everywhere"], true);
    assert_eq!(res.json["lockout"]["failed_attempts"], 4);

    // Unlocking clears it.
    app.post(&format!("/api/v1/users/{}/unlock", bob.id))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    let res = app.get(&url).token(&root).send().await;
    assert!(res.json.get("lockout").is_none() || res.json["lockout"].is_null());
    let res = app
        .get("/api/v1/users?locked=true")
        .token(&root)
        .send()
        .await;
    assert_eq!(names(&res), Vec::<String>::new());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn rate_limited_logins_explain_themselves_without_enumeration(pool: PgPool) {
    let app = app_with(pool, |c| c.login_limits.per_user = 2);
    app.user("alice").await;
    for name in ["alice", "nobody"] {
        for _ in 0..2 {
            login(&app, name, "guess guess!").await.assert_status(401);
        }
    }
    let known = login(&app, "alice", PASSWORD).await;
    let unknown = login(&app, "nobody", PASSWORD).await;
    known.assert_status(429);
    unknown.assert_status(429);
    assert_eq!(known.bytes, unknown.bytes);
    assert_eq!(known.json["type"], "rate_limited");
    let detail = known.json["detail"].as_str().unwrap();
    assert!(
        detail.contains("Too many failed sign-on attempts"),
        "{detail}"
    );
    assert!(detail.contains("15 minutes"), "{detail}");
    assert!(detail.contains("administrator"), "{detail}");
}

// ---------------------------------------------------------------------------
// Must change password at next sign-in
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn generated_passwords_must_be_changed_at_first_sign_in(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "newbie" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["must_change_password"], true);
    let generated = res.json["generated_password"].as_str().unwrap().to_owned();

    let res = login(&app, "newbie", &generated).await;
    res.assert_status(200);
    assert_eq!(res.json["user"]["must_change_password"], true);
    let cookie = session_cookie(&res);

    // Only the change-password step works until the password is changed.
    let res = app.get("/api/v1/users").session(&cookie).send().await;
    res.assert_status(403);
    assert_eq!(res.json["type"], "password_change_required");
    app.get("/api/v1/me")
        .session(&cookie)
        .send()
        .await
        .assert_status(200);
    app.get("/api/v1/me/preferences")
        .session(&cookie)
        .send()
        .await
        .assert_status(200);
    // Signing out still works (it needs no authentication)...
    let other = session_cookie(&login(&app, "newbie", &generated).await);
    app.post("/api/v1/auth/logout")
        .session(&other)
        .send()
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .session(&other)
        .send()
        .await
        .assert_status(401);
    // ...and so does the change itself.
    app.post("/api/v1/me/password")
        .session(&cookie)
        .json(json!({ "current_password": generated, "new_password": "my own secret" }))
        .send()
        .await
        .assert_status(204);
    let me = app.get("/api/v1/me").session(&cookie).send().await;
    assert_eq!(me.json["must_change_password"], false);
    app.get("/api/v1/users")
        .session(&cookie)
        .send()
        .await
        .assert_status(200);

    // Other people never see the flag.
    let alice = app.user("alice").await;
    let res = app.get("/api/v1/users/newbie").token(&alice).send().await;
    assert!(res.json.get("must_change_password").is_none());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_choose_whether_a_password_must_be_changed(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bob").await;
    let reset = format!("/api/v1/users/{}/reset-password", bob.id);
    let flag = |app: &TestApp| {
        let id = bob.id;
        let db = app.db().clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT must_change_password FROM users WHERE id = $1")
                .bind(id)
                .fetch_one(&db)
                .await
                .unwrap()
        }
    };

    // Chosen password: no change required unless asked for.
    app.post(&reset)
        .token(&root)
        .json(json!({ "new_password": "chosen by admin" }))
        .send()
        .await
        .assert_status(200);
    assert!(!flag(&app).await);
    app.post(&reset)
        .token(&root)
        .json(json!({ "new_password": "chosen by admin", "must_change_password": true }))
        .send()
        .await
        .assert_status(200);
    assert!(flag(&app).await);
    // Generated: required by default, but can be waived.
    app.post(&reset)
        .token(&root)
        .json(json!({ "must_change_password": false }))
        .send()
        .await
        .assert_status(200);
    assert!(!flag(&app).await);
    app.post(&reset)
        .token(&root)
        .send()
        .await
        .assert_status(200);
    assert!(flag(&app).await);
    // Creating with a chosen password, explicitly flagged.
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "carol", "password": "chosen by admin", "must_change_password": true }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["must_change_password"], true);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn generated_passwords_are_grouped_for_reading_aloud(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "newbie" }))
        .send()
        .await;
    let pw = res.json["generated_password"].as_str().unwrap();
    let groups: Vec<&str> = pw.split('-').collect();
    assert_eq!(groups.len(), 6, "{pw}");
    for g in groups {
        assert_eq!(g.len(), 5, "{pw}");
        // Lower-case, no look-alikes (0/o, 1/l/i) and no vowels-only words.
        assert!(
            g.chars()
                .all(|c| "23456789abcdefghjkmnpqrstvwxyz".contains(c)),
            "{pw}"
        );
    }
}

// ---------------------------------------------------------------------------
// Per-user tokens and projects (admin)
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_list_and_revoke_a_users_tokens(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await; // has one token from the harness
    let bob = app.user("bob").await;
    let url = format!("/api/v1/admin/users/{}/tokens", alice.id);

    app.get(&url).token(&bob).send().await.assert_status(403);
    let res = app.get(&url).token(&root).send().await;
    res.assert_status(200);
    let items = res.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].get("token").is_none());
    let token_id = items[0]["id"].as_str().unwrap().to_owned();

    // A token id under the wrong user is not found.
    app.delete(&format!("/api/v1/admin/users/{}/tokens/{token_id}", bob.id))
        .token(&root)
        .send()
        .await
        .assert_status(404);
    app.delete(&format!("{url}/{token_id}"))
        .token(&bob)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("{url}/{token_id}"))
        .token(&root)
        .send()
        .await
        .assert_status(204);
    app.get("/api/v1/me")
        .token(&alice)
        .send()
        .await
        .assert_status(401);
    let res = app.get(&url).token(&root).send().await;
    assert_eq!(res.json["items"], json!([]));
    let actor: String = sqlx::query_scalar(
        "SELECT actor_id::text FROM audit_log WHERE action = 'token.revoke' AND target_id = $1",
    )
    .bind(&token_id)
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(actor, root.id.to_string());
    app.delete(&format!("{url}/{token_id}"))
        .token(&root)
        .send()
        .await
        .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_see_a_users_projects(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    work_support::create_project(&app, &alice, "ZED").await;
    work_support::create_project(&app, &bob, "ABC").await;
    work_support::add_member(&app, "ABC", &bob, &alice, "viewer").await;
    let url = format!("/api/v1/admin/users/{}/projects", alice.id);

    app.get(&url).token(&bob).send().await.assert_status(403);
    let res = app.get(&url).token(&root).send().await;
    res.assert_status(200);
    let got: Vec<(String, String)> = res.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["key"].as_str().unwrap().to_owned(),
                p["role"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("ABC".to_owned(), "viewer".to_owned()),
            ("ZED".to_owned(), "admin".to_owned())
        ]
    );
    assert!(res.json["items"][0]["name"].is_string());
    assert!(res.json["items"][0]["id"].is_string());
    app.get(&format!(
        "/api/v1/admin/users/{}/projects",
        uuid::Uuid::now_v7()
    ))
    .token(&root)
    .send()
    .await
    .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sso_sessions_skip_the_forced_password_change(pool: PgPool) {
    use axum_extra::extract::CookieJar;
    use oxidocket::api::auth::{ClientInfo, finish_login};

    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "newbie" }))
        .send()
        .await;
    let id: uuid::Uuid = res.json["id"].as_str().unwrap().parse().unwrap();
    let generated = res.json["generated_password"].as_str().unwrap().to_owned();

    // An SSO flow (LDAP, OIDC, SAML) ends in finish_login with its provider:
    // that sign-in never used the local password, so nothing is blocked.
    let (jar, body) = finish_login(
        &app.state,
        CookieJar::new(),
        &ClientInfo::default(),
        id,
        "oidc",
        Some(uuid::Uuid::now_v7()),
    )
    .await
    .unwrap();
    assert_eq!(body.user.must_change_password, Some(false));
    let sso = jar
        .get(oxidocket::auth::SESSION_COOKIE)
        .unwrap()
        .value()
        .to_owned();
    app.get("/api/v1/users")
        .session(&sso)
        .send()
        .await
        .assert_status(200);
    let me = app.get("/api/v1/me").session(&sso).send().await;
    assert_eq!(me.json["must_change_password"], false);

    // The temporary password itself still has to be replaced when used.
    let local = session_cookie(&login(&app, "newbie", &generated).await);
    app.get("/api/v1/users")
        .session(&local)
        .send()
        .await
        .assert_status(403);
    let me = app.get("/api/v1/me").session(&local).send().await;
    assert_eq!(me.json["must_change_password"], true);

    // Tokens can't be minted while the change is pending (they would be
    // blocked anyway), even from the SSO session.
    let res = app
        .post("/api/v1/me/tokens")
        .session(&sso)
        .json(json!({ "name": "ci", "scopes": ["read"] }))
        .send()
        .await;
    res.assert_status(409);
    assert!(
        res.text().contains("change your password"),
        "{}",
        res.text()
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_toggle_must_change_and_resets_report_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bob").await;
    let url = format!("/api/v1/users/{}", bob.id);

    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "must_change_password": true }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["must_change_password"], true);
    let data: serde_json::Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'user.update' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(data["changes"]["must_change_password"], true);
    let res = app
        .patch(&url)
        .token(&root)
        .json(json!({ "must_change_password": false }))
        .send()
        .await;
    assert_eq!(res.json["must_change_password"], false);

    let res = app
        .post(&format!("{url}/reset-password"))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["must_change_password"], true);
    let res = app
        .post(&format!("{url}/reset-password"))
        .token(&root)
        .json(json!({ "new_password": "chosen by admin" }))
        .send()
        .await;
    assert_eq!(res.json["must_change_password"], false);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn email_domains_are_stored_in_ascii_form(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // Full-width letters and an internationalised domain.
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "wide", "email": "x@ＡＣＭＥ.com", "password": "long enough pass" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["email"], "x@acme.com");
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "plain", "email": "x@acme.com" }))
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["email"][0], "is already in use");
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "books", "email": "Anna@Bücher.example" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["email"], "Anna@xn--bcher-kva.example");
    // Signing in with any spelling of the domain finds the account.
    login(&app, "x@ａｃｍｅ.com", "long enough pass")
        .await
        .assert_status(200);
}

/// Right after signing in with the temporary password, the forced change does
/// not ask for it again: that fresh password session proves it. Everywhere
/// else the current password is still required.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_fresh_temporary_password_session_needs_no_current_password(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "newbie" }))
        .send()
        .await;
    let generated = res.json["generated_password"].as_str().unwrap().to_owned();
    let change = |cookie: String, body: serde_json::Value| {
        let app = &app;
        async move {
            app.post("/api/v1/me/password")
                .session(&cookie)
                .json(body)
                .send()
                .await
        }
    };
    let new_pw = json!({ "new_password": "my own new password" });

    // A session that is too old does not prove the password any more.
    let stale = session_cookie(&login(&app, "newbie", &generated).await);
    sqlx::query("UPDATE sessions SET created_at = now() - interval '1 hour'")
        .execute(app.db())
        .await
        .unwrap();
    let res = change(stale, new_pw.clone()).await;
    res.assert_status(422);
    assert!(res.json["errors"]["current_password"].is_array());

    // The temporary password can't be kept as the "new" one.
    let fresh = session_cookie(&login(&app, "newbie", &generated).await);
    let res = change(fresh.clone(), json!({ "new_password": generated })).await;
    res.assert_status(422);
    assert!(res.json["errors"]["new_password"].is_array());

    change(fresh.clone(), new_pw.clone())
        .await
        .assert_status(204);
    login(&app, "newbie", "my own new password")
        .await
        .assert_status(200);

    // Without a pending change, the current password is required as usual.
    let res = change(fresh, json!({ "new_password": "yet another password" })).await;
    res.assert_status(422);
    assert!(res.json["errors"]["current_password"].is_array());

    // An SSO session never proved the local password either.
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "ssouser" }))
        .send()
        .await;
    let sso_id: uuid::Uuid = res.json["id"].as_str().unwrap().parse().unwrap();
    let (jar, _) = oxidocket::api::auth::finish_login(
        &app.state,
        axum_extra::extract::CookieJar::new(),
        &oxidocket::api::auth::ClientInfo::default(),
        sso_id,
        "oidc",
        Some(uuid::Uuid::now_v7()),
    )
    .await
    .unwrap();
    let sso = jar
        .get(oxidocket::auth::SESSION_COOKIE)
        .unwrap()
        .value()
        .to_owned();
    let res = change(sso, new_pw).await;
    res.assert_status(422);
    assert!(res.json["errors"]["current_password"].is_array());
}

async fn password_hash(app: &TestApp, id: uuid::Uuid) -> String {
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(app.db())
        .await
        .expect("password hash")
}

async fn session_count(app: &TestApp, id: uuid::Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(id)
        .fetch_one(app.db())
        .await
        .expect("session count")
}

/// A login verified against the old password that only reaches session
/// creation after an admin reset (or deactivation) gets no session: the
/// session is created under a lock on the user row, re-checking the hash.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_login_that_loses_the_race_with_a_reset_gets_no_session(pool: PgPool) {
    use axum_extra::extract::CookieJar;
    use oxidocket::api::auth::{ClientInfo, finish_login_checked};

    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let bob = app.user("bob").await;
    let old = password_hash(&app, bob.id).await;

    // The current hash: a session, which carries the one-shot proof marker.
    let ok = finish_login_checked(
        &app.state,
        CookieJar::new(),
        &ClientInfo::default(),
        bob.id,
        &old,
    )
    .await
    .unwrap();
    assert!(ok.is_some());
    let marked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions WHERE user_id = $1 AND proves_password IS NOT NULL",
    )
    .bind(bob.id)
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(marked, 1);

    // The admin resets the password; the late login with the old hash loses.
    app.post(&format!("/api/v1/users/{}/reset-password", bob.id))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    assert_eq!(session_count(&app, bob.id).await, 0);
    let late = finish_login_checked(
        &app.state,
        CookieJar::new(),
        &ClientInfo::default(),
        bob.id,
        &old,
    )
    .await
    .unwrap();
    assert!(late.is_none());
    assert_eq!(session_count(&app, bob.id).await, 0);

    // Same for a deactivated account, even with the current hash.
    let current = password_hash(&app, bob.id).await;
    app.patch(&format!("/api/v1/users/{}", bob.id))
        .token(&root)
        .json(json!({ "is_active": false }))
        .send()
        .await
        .assert_status(200);
    let gone = finish_login_checked(
        &app.state,
        CookieJar::new(),
        &ClientInfo::default(),
        bob.id,
        &current,
    )
    .await
    .unwrap();
    assert!(gone.is_none());
    assert_eq!(session_count(&app, bob.id).await, 0);
}

/// Parallel sign-ins to one account serialise on the user row instead of
/// deadlocking (each also updates `last_login_at`).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn parallel_sign_ins_to_one_account_all_succeed(pool: PgPool) {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    let app = TestApp::new(pool);
    app.user("alice").await;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..10 {
        let router = app.router.clone();
        set.spawn(async move {
            loop {
                let req = Request::post("/api/v1/auth/login")
                    .header(oxidocket::auth::CSRF_HEADER, oxidocket::auth::CSRF_VALUE)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "username": "alice", "password": PASSWORD }).to_string(),
                    ))
                    .expect("request");
                let res = router.clone().oneshot(req).await.expect("response");
                // They hash one after another, and give up after 10 seconds.
                if res.status() != 503 {
                    return res.status().as_u16();
                }
            }
        });
    }
    let statuses = set.join_all().await;
    assert!(statuses.iter().all(|s| *s == 200), "{statuses:?}");
}

/// Skipping the current password needs the one-shot marker that only a
/// password sign-in with the *current* hash sets.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn skipping_the_current_password_needs_a_matching_one_shot_marker(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "newbie" }))
        .send()
        .await;
    let id: uuid::Uuid = res.json["id"].as_str().unwrap().parse().unwrap();
    let generated = res.json["generated_password"].as_str().unwrap().to_owned();
    let change = |cookie: String, new: &'static str| {
        let app = &app;
        async move {
            app.post("/api/v1/me/password")
                .session(&cookie)
                .json(json!({ "new_password": new }))
                .send()
                .await
        }
    };

    // A fresh session without the marker (a stolen cookie, or a session
    // created behind the login path's back): the current password is needed.
    let unmarked = app
        .session(&common::TestUser {
            id,
            username: "newbie".into(),
            token: String::new(),
        })
        .await;
    let res = change(unmarked, "my own new password").await;
    res.assert_status(422);
    assert!(res.json["errors"]["current_password"].is_array());

    // A real sign-in carries the marker; it works once and is used up.
    let fresh = session_cookie(&login(&app, "newbie", &generated).await);
    change(fresh.clone(), "my own new password")
        .await
        .assert_status(204);
    let how: String = sqlx::query_scalar(
        "SELECT data->>'current_password' FROM audit_log WHERE action = 'user.password_change'",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(how, "session");
    app.patch(&format!("/api/v1/users/{id}"))
        .token(&root)
        .json(json!({ "must_change_password": true }))
        .send()
        .await
        .assert_status(200);
    let res = change(fresh.clone(), "another new password").await;
    res.assert_status(422);
    assert!(res.json["errors"]["current_password"].is_array());

    // With the current password the change is audited as verified.
    app.post("/api/v1/me/password")
        .session(&fresh)
        .json(json!({ "current_password": "my own new password", "new_password": "another new password" }))
        .send()
        .await
        .assert_status(204);
    let how: String = sqlx::query_scalar(
        "SELECT data->>'current_password' FROM audit_log WHERE action = 'user.password_change' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(app.db())
    .await
    .unwrap();
    assert_eq!(how, "verified");
}
