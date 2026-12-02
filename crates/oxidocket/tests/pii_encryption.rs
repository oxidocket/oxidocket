//! Personal information beyond email addresses (usernames, display names,
//! avatar URLs, session addresses and user agents, the login limiter, audit
//! payloads) is encrypted by the application. These tests look at the raw
//! database, not at the API.
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::too_many_lines)]

mod common;
mod identity_support;
mod portability_support;
mod work_support;

use std::collections::BTreeSet;

use common::TestApp;
use futures_util::future::join_all;
use identity_support::{PASSWORD, app_with, login, login_from};
use oxidocket::{
    auth,
    crypto::SecretKey,
    pii::{self, Class},
    users::{
        self, backfill,
        name::{self, AVATAR_URL, DISPLAY_NAME, USERNAME},
    },
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const NAME: &str = "quuxbert_zz";
const DISPLAY: &str = "Quuxbert Zedcastle";
const AVATAR: &str = "https://avatars.distinct-pii.example/q.png";
const IP: &str = "203.0.113.77";
const AGENT: &str = "PiiTestBrowser/9.9";

fn signup_app(pool: PgPool) -> TestApp {
    app_with(pool, |c| {
        c.allow_signup = true;
        c.login_limits.per_user = 50;
        c.login_limits.per_ip = 500;
        c.trusted_proxy_hops = 1;
    })
}

/// Every cell of every column that can hold text that contains `needle`
/// (any case; as text, jsonb or raw bytes), as `table.column`, except columns
/// classified as free text: those wait for the PI tokenisation item.
async fn plaintext_hits(pool: &PgPool, needle: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for (table, column, kind) in schema_columns(pool).await {
        // Free text waits for tokenisation, but what is structured in it (the
        // people in issue history) must not hold a name.
        let structured = match (pii::class_of(&table, &column), table.as_str()) {
            (Some(Class::FreeTextPending), "issue_history") => " AND field = 'assignee'",
            (Some(Class::FreeTextPending), _) => continue,
            _ => "",
        };
        let sql = if kind == "bytea" {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE position(convert_to($1, 'UTF8') in \"{column}\") > 0"
            )
        } else {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE \"{column}\"::text ILIKE '%' || $1 || '%'{structured}"
            )
        };
        let mut n = 0;
        for candidate in [needle.to_owned(), needle.to_lowercase()] {
            n += sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql.clone()))
                .bind(candidate)
                .fetch_one(pool)
                .await
                .unwrap();
        }
        if n > 0 {
            hits.push(format!("{table}.{column}"));
        }
    }
    hits
}

async fn schema_columns(pool: &PgPool) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text
           FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name <> '_sqlx_migrations'
            AND data_type IN ('text', 'character varying', 'jsonb', 'json', 'inet', 'bytea', 'ARRAY')
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn signup(app: &TestApp, username: &str) -> common::TestResponse {
    app.post("/api/v1/auth/signup")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .header("x-forwarded-for", IP)
        .header("user-agent", AGENT)
        .json(json!({ "username": username, "password": "long enough pass", "display_name": DISPLAY }))
        .send()
        .await
}

// ---------------------------------------------------------------------------
// Classification
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_text_column_is_classified_and_nothing_stale_is_listed(pool: PgPool) {
    let live: BTreeSet<(String, String)> = schema_columns(&pool)
        .await
        .into_iter()
        .map(|(t, c, _)| (t, c))
        .collect();
    let unclassified: Vec<_> = live
        .iter()
        .filter(|(t, c)| pii::class_of(t, c).is_none())
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify these columns in src/pii.rs: {unclassified:?}"
    );
    let stale: Vec<_> = pii::COLUMNS
        .iter()
        .filter(|(t, c, _)| !live.contains(&((*t).to_owned(), (*c).to_owned())))
        .collect();
    assert!(stale.is_empty(), "no such column any more: {stale:?}");
}

// ---------------------------------------------------------------------------
// The raw database holds none of it
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn no_table_holds_names_addresses_or_agents_in_plaintext(pool: PgPool) {
    let app = signup_app(pool.clone());
    backfill::run(app.db(), &app.state.config.secret_key)
        .await
        .unwrap();
    let root = app.admin("root").await;

    // Signup (from an address, with a user agent), then a profile with an avatar.
    let res = signup(&app, NAME).await;
    res.assert_status(201);
    let me: Uuid = res.json["user"]["id"].as_str().unwrap().parse().unwrap();
    let cookie = identity_support::session_cookie(&res);
    app.patch("/api/v1/me")
        .session(&cookie)
        .json(json!({ "avatar_url": AVATAR }))
        .send()
        .await
        .assert_status(200);
    // A login (a session), and failed logins by the username, known and unknown.
    app.post("/api/v1/auth/login")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .header("x-forwarded-for", IP)
        .header("user-agent", AGENT)
        .json(json!({ "username": NAME, "password": "long enough pass" }))
        .send()
        .await
        .assert_status(200);
    login_from(&app, IP, NAME, "wrong wrong wrong")
        .await
        .assert_status(401);
    login_from(&app, IP, "quuxbert_unknown", "x")
        .await
        .assert_status(401);
    // An administrator renames the display name and edits the profile.
    app.patch(&format!("/api/v1/users/{me}"))
        .token(&root)
        .json(json!({ "display_name": "Quuxbert Renamed Zedcastle" }))
        .send()
        .await
        .assert_status(200);
    // A mention and its notification (the mention text itself is free text).
    let project = app
        .post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "PII", "name": "Pii", "visibility": "internal" }))
        .send()
        .await;
    project.assert_status(201);
    let issue = app
        .post("/api/v1/projects/PII/issues")
        .token(&root)
        .json(json!({ "summary": "mentions", "description": format!("hello @{NAME}") }))
        .send()
        .await;
    issue.assert_status(201);
    // SSO provisioning with a name and an address, then a rename through SSO.
    let provider = app
        .post("/api/v1/admin/auth-providers")
        .token(&root)
        .json(json!({
            "kind": "ldap", "name": "Corp", "enabled": true,
            "config": {"url": "ldap://127.0.0.1:1", "user_base_dn": "ou=p,dc=e,dc=o", "bind_dn": "cn=a,dc=e,dc=o"},
            "secrets": {"bind_password": "pw"}
        }))
        .send()
        .await;
    provider.assert_status(201);
    let provider = oxidocket::sso::get_provider(
        app.db(),
        provider.json["id"].as_str().unwrap().parse().unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    for display in ["Sso Zedcastle", "Sso Zedcastle Moved"] {
        let ident = oxidocket::sso::ExternalIdentity {
            subject: "sso-zz".into(),
            username: Some("sso_quuxbert".into()),
            display_name: Some(display.into()),
            ..Default::default()
        };
        let mut tx = app.db().begin().await.unwrap();
        oxidocket::sso::provision::resolve_user(
            &mut tx,
            &app.state.config.secret_key,
            &provider,
            &ident,
        )
        .await
        .unwrap()
        .unwrap();
        tx.commit().await.unwrap();
    }

    let needles = [
        NAME,
        "quuxbert_unknown",
        "Zedcastle",
        "avatars.distinct-pii.example",
        IP,
        "PiiTestBrowser",
        "sso_quuxbert",
    ];
    for needle in needles {
        let hits = plaintext_hits(&pool, needle).await;
        assert!(
            hits.is_empty(),
            "{needle:?} is stored in plaintext in {hits:?}"
        );
    }
    // The application still reads it all back.
    let user = users::get(app.db(), &app.state.config.secret_key, me)
        .await
        .unwrap();
    assert_eq!(
        (user.username.as_str(), user.avatar_url.as_deref()),
        (NAME, Some(AVATAR))
    );
    let sessions = app.get("/api/v1/me/sessions").session(&cookie).send().await;
    sessions.assert_status(200);
    let shown = sessions.json["items"][0].clone();
    assert_eq!(shown["ip"], IP, "{shown}");
    assert_eq!(shown["user_agent"], AGENT, "{shown}");
    // The audit log keeps the sealed address for administrators.
    let log = app
        .get("/api/v1/admin/audit?action=auth.login")
        .token(&root)
        .send()
        .await;
    log.assert_status(200);
    assert!(log.text().contains(IP), "{}", log.text());
}

// ---------------------------------------------------------------------------
// Tampering
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_tampered_or_moved_ciphertext_does_not_open(pool: PgPool) {
    let app = signup_app(pool);
    let key = &app.state.config.secret_key;
    let (a, b) = (app.user("alice").await, app.user("bob").await);
    let res = signup(&app, "carol").await;
    res.assert_status(201);
    let carol: Uuid = res.json["user"]["id"].as_str().unwrap().parse().unwrap();
    app.patch("/api/v1/me")
        .session(&identity_support::session_cookie(&res))
        .json(json!({ "avatar_url": AVATAR }))
        .send()
        .await
        .assert_status(200);
    let ct = |column: &str, id: Uuid| {
        let sql = format!("SELECT {column} FROM users WHERE id = $1");
        let pool = app.db().clone();
        async move {
            sqlx::query_scalar::<_, Option<Vec<u8>>>(sqlx::AssertSqlSafe(sql))
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
                .unwrap()
        }
    };
    for (position, (column, kind)) in [
        ("username_ct", USERNAME.column()),
        ("display_name_ct", DISPLAY_NAME),
        ("avatar_url_ct", AVATAR_URL),
    ]
    .into_iter()
    .enumerate()
    {
        let id = if column == "avatar_url_ct" {
            carol
        } else {
            a.id
        };
        let sealed = ct(column, id).await;
        kind.open(key, id, &sealed).unwrap();
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(kind.open(key, id, &bad).is_err(), "{column}: flipped bit");
        assert!(
            kind.open(key, b.id, &sealed).is_err(),
            "{column}: other row"
        );
        // Every other column, whatever it is called: tell them apart by position.
        for (n, other) in [USERNAME.column(), DISPLAY_NAME, AVATAR_URL]
            .into_iter()
            .enumerate()
        {
            if n != position {
                assert!(
                    other.open(key, id, &sealed).is_err(),
                    "{column}: other column"
                );
            }
        }
    }
    // A session's address and user agent.
    let (session_id, ip_ct, ua_ct): (Uuid, Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT id, ip_ct, user_agent_ct FROM sessions LIMIT 1")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert!(auth::session::IP.open(key, session_id, &ip_ct).is_ok());
    assert!(auth::session::IP.open(key, Uuid::now_v7(), &ip_ct).is_err());
    assert!(
        auth::session::USER_AGENT
            .open(key, session_id, &ip_ct)
            .is_err()
    );
    assert!(
        auth::session::USER_AGENT
            .open(key, session_id, &ua_ct)
            .is_ok()
    );
}

// ---------------------------------------------------------------------------
// Usernames
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn usernames_are_unique_in_any_case_and_log_in_in_any_case(pool: PgPool) {
    let app = signup_app(pool);
    signup(&app, "Ada.Lovelace").await.assert_status(201);
    for variant in ["ada.lovelace", "ADA.LOVELACE", "Ada.lovelace"] {
        let dup = signup(&app, variant).await;
        dup.assert_status(422);
        assert!(dup.text().contains("already taken"), "{}", dup.text());
        login(&app, variant, "long enough pass")
            .await
            .assert_status(200);
    }
    // The administrator's endpoint and the lookup agree.
    let root = app.admin("root").await;
    app.post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "ADA.LOVELACE" }))
        .send()
        .await
        .assert_status(422);
    app.get("/api/v1/users/ADA.lovelace")
        .token(&root)
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_duplicate_signups_give_exactly_one_201(pool: PgPool) {
    let app = signup_app(pool);
    let attempts = (0..8).map(|n| {
        let app = &app;
        let name = if n % 2 == 0 { "RaceCar" } else { "racecar" };
        async move { signup(app, name).await.status.as_u16() }
    });
    let codes = join_all(attempts).await;
    assert_eq!(codes.iter().filter(|c| **c == 201).count(), 1, "{codes:?}");
    assert!(
        codes.iter().all(|c| matches!(c, 201 | 422 | 429)),
        "{codes:?}"
    );
}

// ---------------------------------------------------------------------------
// Fragment search and sorting
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn names_are_searched_and_ordered_through_the_directory(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("Root").await;
    let names = [
        "bob",
        "Alice",
        "carol",
        "Dave",
        "alex",
        "Zed",
        "mallory.x",
        "Mallory-y",
    ];
    let mut ids = Vec::new();
    for n in names {
        ids.push(app.user(n).await.id);
    }
    let list = app.get("/api/v1/users?limit=100").token(&root).send().await;
    list.assert_status(200);
    let got: Vec<String> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap().to_owned())
        .collect();
    let mut expected: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
    expected.push("Root".into());
    expected.sort_by_key(|s| s.to_lowercase());
    assert_eq!(got, expected, "ordered by lower(username)");
    // Pages follow the same order.
    let first = app.get("/api/v1/users?limit=3").token(&root).send().await;
    let cursor = first.json["next_cursor"].as_str().unwrap().to_owned();
    let second = app
        .get(&format!("/api/v1/users?limit=3&cursor={cursor}"))
        .token(&root)
        .send()
        .await;
    let page2: Vec<&str> = second.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap())
        .collect();
    assert_eq!(
        page2,
        expected[3..6]
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    // Fragments of usernames and display names (display names are upper-cased).
    let found = |res: &common::TestResponse| -> Vec<String> {
        res.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };
    let by_name = app.get("/api/v1/users?q=ALE").token(&root).send().await;
    assert_eq!(found(&by_name), ["alex"]);
    let two = app.get("/api/v1/users?q=al").token(&root).send().await;
    assert_eq!(found(&two), ["alex", "Alice", "Mallory-y", "mallory.x"]);
    assert_eq!(two.json["total"], 4);
    let by_display = app.get("/api/v1/users?q=MALLORY").token(&root).send().await;
    assert_eq!(found(&by_display), ["Mallory-y", "mallory.x"]);
    // Email fragments: administrators only.
    let by_email = app
        .get("/api/v1/users?q=dave@exa")
        .token(&root)
        .send()
        .await;
    assert_eq!(found(&by_email), ["Dave"]);
    // The state filters count what they list.
    app.patch(&format!("/api/v1/users/{}", ids[0]))
        .token(&root)
        .json(json!({ "is_active": false }))
        .send()
        .await
        .assert_status(200);
    let active = app
        .get("/api/v1/users?is_active=true&limit=100")
        .token(&root)
        .send()
        .await;
    assert_eq!(
        active.json["total"],
        names.len(),
        "all but one of the {} users",
        names.len() + 1
    );
    let gone = app
        .get("/api/v1/users?is_active=false")
        .token(&root)
        .send()
        .await;
    assert_eq!(gone.json["total"], 1);
    let member = app.user("plain").await;
    let nosy = app
        .get("/api/v1/users?q=dave@exa")
        .token(&member)
        .send()
        .await;
    assert_eq!(
        found(&nosy),
        Vec::<String>::new(),
        "no email match for others"
    );
}

// ---------------------------------------------------------------------------
// Login limiter
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_limiter_still_counts_by_address_and_account_and_stores_only_digests(pool: PgPool) {
    let app = app_with(pool.clone(), |c| {
        c.login_limits.per_user = 3;
        c.login_limits.per_account = 100;
        c.login_limits.per_ip = 100;
        c.trusted_proxy_hops = 1;
    });
    app.user("limited").await;
    for _ in 0..3 {
        login_from(&app, "198.51.100.9", "limited", "wrong password")
            .await
            .assert_status(401);
    }
    // Same account and address: refused. Another address: not (per address bucket).
    login_from(&app, "198.51.100.9", "limited", PASSWORD)
        .await
        .assert_status(429);
    login_from(&app, "198.51.100.10", "limited", PASSWORD)
        .await
        .assert_status(200);
    // Unknown names count too, by what was typed (case-insensitively).
    for typed in ["Ghost.User", "ghost.user", "GHOST.USER"] {
        login_from(&app, "198.51.100.11", typed, "x")
            .await
            .assert_status(401);
    }
    login_from(&app, "198.51.100.11", "ghost.user", "x")
        .await
        .assert_status(429);
    let rows: Vec<(Option<String>, String)> = sqlx::query_as("SELECT ip, key FROM login_attempts")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(!rows.is_empty());
    for (ip, key) in rows {
        assert!(
            ip.as_ref()
                .is_none_or(|ip| ip.starts_with("h1:") && !ip.contains("198.51")),
            "{ip:?}"
        );
        assert!(
            key.starts_with("user:") || key.starts_with("name:h1:"),
            "{key}"
        );
        assert!(!key.to_lowercase().contains("ghost"), "{key}");
    }
}

// ---------------------------------------------------------------------------
// Backfill, old pods, key check
// ---------------------------------------------------------------------------

/// A row as the previous release wrote it: plaintext names, no sealed columns.
async fn old_pod_user(pool: &PgPool, username: &str, display: &str, avatar: Option<&str>) -> Uuid {
    // Once the names are sealed the database refuses what an old pod would
    // insert; these tests stand in for the rows it wrote before that.
    sqlx::query("ALTER TABLE users DROP CONSTRAINT IF EXISTS users_username_sealed")
        .execute(pool)
        .await
        .unwrap();
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO users (id, username, display_name, avatar_url, password_hash)
         VALUES ($1, $2, $3, $4, 'x')",
    )
    .bind(id)
    .bind(username)
    .bind(display)
    .bind(avatar)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_backfill_seals_names_is_idempotent_and_resumes(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let a = old_pod_user(
        &pool,
        "Legacy.One",
        "Legacy One",
        Some("https://x.test/a.png"),
    )
    .await;
    let b = old_pod_user(&pool, "legacy.two", "Legacy Two", None).await;
    backfill::run(&pool, key).await.unwrap();
    for (id, username) in [(a, "Legacy.One"), (b, "legacy.two")] {
        let user = users::get(&pool, key, id).await.unwrap();
        assert_eq!(user.username, username);
        let (plain_name, plain_display, plain_avatar): (String, String, Option<String>) =
            sqlx::query_as("SELECT username, display_name, avatar_url FROM users WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(plain_name, name::placeholder_username(id));
        assert_eq!(plain_display, name::PLACEHOLDER_DISPLAY_NAME);
        assert_eq!(plain_avatar, None);
    }
    assert_eq!(
        users::get(&pool, key, a)
            .await
            .unwrap()
            .avatar_url
            .as_deref(),
        Some("https://x.test/a.png")
    );
    // Idempotent: nothing left, nothing changes.
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT username_ct FROM users WHERE id = $1")
        .bind(a)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        backfill::seal_names(
            &mut pool.acquire().await.unwrap(),
            key,
            backfill::Collisions::Fail
        )
        .await
        .unwrap(),
        0
    );
    backfill::run(&pool, key).await.unwrap();
    let again: Vec<u8> = sqlx::query_scalar("SELECT username_ct FROM users WHERE id = $1")
        .bind(a)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(sealed, again);
    // Resumes: a user an old pod adds later is sealed by the next pass, and an
    // old pod's rename of a sealed user replaces the sealed value.
    let c = old_pod_user(&pool, "late.comer", "Late", None).await;
    sqlx::query("UPDATE users SET display_name = 'Renamed By Old Pod' WHERE id = $1")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    assert_eq!(
        users::get(&pool, key, c).await.unwrap().username,
        "late.comer"
    );
    assert_eq!(
        users::get(&pool, key, a).await.unwrap().display_name,
        "Renamed By Old Pod"
    );
    assert_eq!(backfill::plaintext_personal(&pool).await.unwrap(), 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_username_collision_never_stops_a_start_and_leaves_the_others_sealed(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    // One is sealed already; an old pod then lets another claim it in another case.
    let a = old_pod_user(&pool, "twin", "One", None).await;
    backfill::run(&pool, key).await.unwrap();
    let b = old_pod_user(&pool, "Twin", "Two", None).await;
    let c = old_pod_user(&pool, "fine", "Fine", None).await;
    // The start-up step, the migrate command's step and the housekeeping all
    // go on; the colliding row is skipped and counted as plaintext.
    backfill::run(&pool, key).await.unwrap();
    oxidocket::db::prepare(&pool, key).await.unwrap();
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    assert_eq!(users::get(&pool, key, c).await.unwrap().username, "fine");
    assert_eq!(users::get(&pool, key, a).await.unwrap().username, "twin");
    assert_eq!(backfill::plaintext_personal(&pool).await.unwrap(), 1);
    // Called directly, the pass says which users clash (ids, never the name).
    let err = backfill::seal_names(
        &mut pool.acquire().await.unwrap(),
        key,
        backfill::Collisions::Fail,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err.contains(&a.to_string()) && err.contains(&b.to_string()),
        "{err}"
    );
    assert!(
        !err.to_lowercase().contains("twin"),
        "never the name: {err}"
    );
}

/// An older pod can no longer create an account (it would claim a name the
/// sealed accounts do not show it); its other work goes on.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_old_pod_cannot_create_an_account_after_the_upgrade(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let admin = app.admin("admin").await;
    backfill::run(&pool, key).await.unwrap();
    let impostor = sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash) VALUES ($1, 'admin', 'Admin', 'x')",
    )
    .bind(Uuid::now_v7())
    .execute(&pool)
    .await;
    let err = impostor.unwrap_err().to_string();
    assert!(err.contains("users_username_sealed"), "{err}");
    // Logging in and sessions are untouched.
    login(&app, "admin", PASSWORD).await.assert_status(200);
    let _ = admin;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn what_an_old_pod_writes_is_cleaned_up_by_the_housekeeping(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let user = app.user("alice").await;
    // Old-pod rows: a session with a plain address, limiter rows, audit entries.
    let sid = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sessions (id, token_hash, user_id, expires_at, ip, user_agent)
         VALUES ($1, '\\x01', $2, now() + interval '1 day', '192.0.2.55', 'OldPodBrowser/1')",
    )
    .bind(sid)
    .bind(user.id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO login_attempts (kind, key, ip) VALUES ('login', 'name:oldpodname', '192.0.2.55')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO audit_log (action, target_type, target_id, data) VALUES
           ('user.signup', 'user', 'x', '{\"username\": \"oldpodname\", \"ip\": \"192.0.2.55\"}'),
           ('auth.login_failed', 'login', 'typed.by.someone', '{\"provider_id\": null}'),
           ('user.update', 'user', 'x', '{\"changes\": {\"display_name\": \"Old Pod Name\", \"avatar_url\": \"https://x.test/a\"}}')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO issue_history (issue_id, field, old_value, new_value)
         SELECT i.id, 'assignee', NULL, jsonb_build_object('id', gen_random_uuid(), 'username', 'oldpodname', 'display_name', 'Old Pod')
           FROM (SELECT gen_random_uuid() AS id) i WHERE false",
    )
    .execute(&pool)
    .await
    .unwrap();
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    for needle in [
        "192.0.2.55",
        "OldPodBrowser",
        "oldpodname",
        "typed.by.someone",
        "Old Pod Name",
    ] {
        let hits = plaintext_hits(&pool, needle).await;
        assert!(hits.is_empty(), "{needle}: {hits:?}");
    }
    // The session still shows its address to its owner, the audit entry to admins.
    let cookie = app.session(&user).await;
    let list = app.get("/api/v1/me/sessions").session(&cookie).send().await;
    list.assert_status(200);
    let shown: Vec<&str> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["ip"].as_str())
        .collect();
    assert!(shown.contains(&"192.0.2.55"), "{shown:?}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_wrong_key_is_refused_when_any_one_sealed_store_is_all_there_is(pool: PgPool) {
    let app = signup_app(pool.clone());
    let res = signup(&app, "keycheck").await;
    res.assert_status(201);
    app.patch("/api/v1/me")
        .session(&identity_support::session_cookie(&res))
        .json(json!({ "avatar_url": AVATAR }))
        .send()
        .await
        .assert_status(200);
    let wrong = SecretKey::from_bytes([9; 32]);
    let stored: (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT username_ct, username_bidx, display_name_ct, avatar_url_ct FROM users
          WHERE username_ct IS NOT NULL AND avatar_url_ct IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let session: (Vec<u8>, Vec<u8>) = sqlx::query_as("SELECT ip_ct, user_agent_ct FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    // Each store alone: everything else emptied, the key check forgotten.
    for only in [
        "username_ct",
        "display_name_ct",
        "avatar_url_ct",
        "ip_ct",
        "user_agent_ct",
    ] {
        let keep = |column: &str, value: &Vec<u8>| (column == only).then(|| value.clone());
        sqlx::query("DELETE FROM instance_key_check")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE users SET email_ct = NULL, email_bidx = NULL, username_ct = $1,
                    username_bidx = CASE WHEN $1::bytea IS NULL THEN NULL ELSE $2 END,
                    display_name_ct = $3, avatar_url_ct = $4
              WHERE username_bidx IS NOT NULL OR username_ct IS NULL",
        )
        .bind(keep("username_ct", &stored.0))
        .bind(&stored.1)
        .bind(keep("display_name_ct", &stored.2))
        .bind(keep("avatar_url_ct", &stored.3))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE sessions SET ip_ct = $1, user_agent_ct = $2")
            .bind(keep("ip_ct", &session.0))
            .bind(keep("user_agent_ct", &session.1))
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            oxidocket::db::verify_key(&pool, &wrong).await.is_err(),
            "a wrong key passed with only {only} sealed"
        );
        oxidocket::db::verify_key(&pool, &app.state.config.secret_key)
            .await
            .unwrap();
    }
}

// ---------------------------------------------------------------------------
// Issue history
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn history_records_an_assignee_by_id_and_shows_the_current_name(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let carol = app.user("carol_hist").await;
    app.post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "HST", "name": "History", "visibility": "internal" }))
        .send()
        .await
        .assert_status(201);
    work_support::add_member(&app, "HST", &root, &carol, "member").await;
    app.post("/api/v1/projects/HST/issues")
        .token(&root)
        .json(json!({ "summary": "who has it" }))
        .send()
        .await
        .assert_status(201);
    app.patch("/api/v1/issues/HST-1")
        .token(&root)
        .json(json!({ "assignee_id": carol.id }))
        .send()
        .await
        .assert_status(200);
    // Stored: the id and nothing else.
    let stored: (Option<Value>, Option<Value>) =
        sqlx::query_as("SELECT old_value, new_value FROM issue_history WHERE field = 'assignee'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored.1.unwrap(), json!({ "id": carol.id }));
    assert!(plaintext_hits(&pool, "carol_hist").await.is_empty());
    // Shown: as the person is called now.
    let feed = app
        .get("/api/v1/issues/HST-1/activity")
        .token(&root)
        .send()
        .await;
    feed.assert_status(200);
    let change = feed.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["field"] == "assignee")
        .unwrap();
    assert_eq!(change["new"]["username"], "carol_hist", "{change}");
    assert_eq!(change["new"]["display_name"], "CAROL_HIST", "{change}");
}

/// Failed logins an older pod recorded keep counting after the upgrade: the
/// rows are converted to digests, not deleted, so an attacker stays limited.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn limiter_rows_written_by_old_pods_are_converted_not_dropped(pool: PgPool) {
    let app = app_with(pool.clone(), |c| {
        c.login_limits.per_user = 3;
        c.login_limits.per_ip = 100;
        c.login_limits.per_account = 100;
        c.trusted_proxy_hops = 1;
    });
    let key = &app.state.config.secret_key;
    for _ in 0..3 {
        sqlx::query(
            "INSERT INTO login_attempts (kind, key, ip) VALUES ('login', 'name:ghost.user', '198.51.100.20')",
        )
        .execute(&pool)
        .await
        .unwrap();
    }
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    let rows: Vec<(String, Option<String>)> = sqlx::query_as("SELECT key, ip FROM login_attempts")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|(k, ip)| k.starts_with("name:h1:")
        && ip.as_deref().is_some_and(|ip| ip.starts_with("h1:"))));
    // Still limited: the fourth attempt is refused, not a plain 401.
    login_from(&app, "198.51.100.20", "Ghost.User", "x")
        .await
        .assert_status(429);
}

// ---------------------------------------------------------------------------
// Order by a person: case-insensitive, and stable across pages
// ---------------------------------------------------------------------------

async fn assigned_issues(
    app: &TestApp,
    root: &common::TestUser,
) -> Vec<(common::TestUser, String)> {
    app.post("/api/v1/projects")
        .token(root)
        .json(json!({ "key": "ORD", "name": "Order", "visibility": "internal" }))
        .send()
        .await
        .assert_status(201);
    let mut made = Vec::new();
    // Display names in mixed case: byte order would put "Bob" and "Dave" first.
    for (username, display) in [
        ("u_alice", "alice smith"),
        ("u_bob", "Bob Jones"),
        ("u_carol", "carol"),
        ("u_dave", "Dave"),
        ("u_erin", "erin"),
        ("u_fay", "Fay"),
    ] {
        let user = app.user(username).await;
        app.set_names(user.id, username, display).await;
        work_support::add_member(app, "ORD", root, &user, "member").await;
        let issue = app
            .post("/api/v1/projects/ORD/issues")
            .token(root)
            .json(json!({ "summary": display, "assignee_id": user.id }))
            .send()
            .await;
        issue.assert_status(201);
        made.push((user, issue.json["key"].as_str().unwrap().to_owned()));
    }
    made
}

async fn page(
    app: &TestApp,
    root: &common::TestUser,
    cursor: Option<&str>,
) -> (Vec<String>, Option<String>) {
    let res = app
        .post("/api/v1/search/issues")
        .token(root)
        .json(json!({ "oql": "ORDER BY assignee", "limit": 2, "cursor": cursor }))
        .send()
        .await;
    res.assert_status(200);
    let keys = res.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["summary"].as_str().unwrap().to_owned())
        .collect();
    (keys, res.json["next_cursor"].as_str().map(str::to_owned))
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ordering_by_a_person_ignores_case_whatever_the_database_collation(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    assigned_issues(&app, &root).await;
    let (mut all, mut cursor) = (Vec::new(), None);
    loop {
        let (keys, next) = page(&app, &root, cursor.as_deref()).await;
        all.extend(keys);
        if next.is_none() {
            break;
        }
        cursor = next;
    }
    assert_eq!(
        all,
        ["alice smith", "Bob Jones", "carol", "Dave", "erin", "Fay"],
        "case-insensitive, as an ICU or glibc database would order them"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_assignee_ordered_search_neither_repeats_nor_skips_when_people_come_and_go(
    pool: PgPool,
) {
    let app = signup_app(pool);
    let root = app.admin("root").await;
    let made = assigned_issues(&app, &root).await;
    let (first, cursor) = page(&app, &root, None).await;
    assert_eq!(first, ["alice smith", "Bob Jones"]);
    // Between the pages: somebody before the cursor signs up, and somebody
    // after it is renamed (every rank shifts).
    signup(&app, "aaa_newcomer").await.assert_status(201);
    let dave = &made[3].0;
    app.set_names(dave.id, "u_dave", "Zed Dave").await;
    let (second, cursor) = page(&app, &root, cursor.as_deref()).await;
    let (third, _) = page(&app, &root, cursor.as_deref()).await;
    let mut rest: Vec<String> = second.into_iter().chain(third).collect();
    assert_eq!(rest, ["carol", "erin", "Fay", "Dave"], "{rest:?}");
    rest.sort();
    rest.dedup();
    assert_eq!(rest.len(), 4, "no repeats");
}

/// The only columns that may be skipped by the raw scan. Reclassifying a
/// column as free text (to hide plaintext from the scan) fails here.
#[test]
fn only_the_known_free_text_columns_are_exempt_from_the_scan() {
    let free: BTreeSet<String> = pii::COLUMNS
        .iter()
        .filter(|(_, _, class)| *class == Class::FreeTextPending)
        .map(|(t, c, _)| format!("{t}.{c}"))
        .collect();
    let expected: BTreeSet<String> = [
        "api_tokens.name",
        "boards.filter_oql",
        "comments.body",
        "issue_history.new_value",
        "issue_history.old_value",
        "issues.description",
        "issues.labels",
        "issues.summary",
        "jobs.last_error",
        "portability_archives.failure",
        "portability_archives.filename",
        "projects.description",
        "saved_filters.description",
        "saved_filters.name",
        "saved_filters.oql",
        "sprints.goal",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(free, expected);
    // Columns that hold personal data are never "not personal".
    for (t, c) in [
        ("audit_log", "data"),
        ("jobs", "payload"),
        ("jobs", "result"),
        ("portability_archives", "analysis"),
        ("portability_archives", "result"),
    ] {
        assert_eq!(pii::class_of(t, c), Some(Class::Mixed), "{t}.{c}");
    }
    for (t, c) in [("users", "username"), ("sessions", "ip")] {
        assert_eq!(pii::class_of(t, c), Some(Class::LegacyPlaintext), "{t}.{c}");
    }
}

/// What the previous release left in the database is sealed or converted
/// by the housekeeping, and still works afterwards.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn plaintext_the_previous_release_left_in_jobs_audit_and_staged_data_is_cleaned(
    pool: PgPool,
) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let alice = app.user("alice").await;
    let created = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO audit_log (action, target_type, target_id, data) VALUES
           ('import.apply', 'import', 'x', $1)",
    )
    .bind(json!({ "users_created": [{ "id": created, "username": "devimportee", "is_admin": false }] }))
    .execute(&pool)
    .await
    .unwrap();
    let job = Uuid::now_v7();
    sqlx::query("INSERT INTO jobs (id, kind, payload) VALUES ($1, 'notifications.fanout', $2)")
        .bind(job)
        .bind(json!({ "issue_id": Uuid::now_v7(), "actor_id": created, "mentions": ["alice", "nobodyhere"], "at": "2026-01-01T00:00:00Z" }))
        .execute(&pool)
        .await
        .unwrap();
    let import = Uuid::now_v7();
    sqlx::query("INSERT INTO jobs (id, kind, payload, status, result) VALUES ($1, 'portability.import', $2, 'succeeded', $3)")
        .bind(Uuid::now_v7())
        .bind(json!({ "import_id": import }))
        .bind(json!({ "users_created": [{ "id": created, "archive_id": created, "archive_username": "devarchname", "username": "devimportee2" }] }))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO portability_archives (id, kind, scope, created_by, filename, expires_at, analysis)
         VALUES ($1, 'export', 'instance', $2, 'x', now() + interval '1 hour', $3)",
    )
    .bind(Uuid::now_v7())
    .bind(alice.id)
    .bind(json!({ "users": [{ "record": { "id": "u1", "username": "devstaged", "display_name": "Dev Staged Person",
                                          "avatar_url": "https://x.test/devstaged.png", "email": null } }] }))
    .execute(&pool)
    .await
    .unwrap();
    for needle in [
        "devimportee",
        "devarchname",
        "devstaged",
        "Dev Staged Person",
    ] {
        assert!(
            !plaintext_hits(&pool, needle).await.is_empty(),
            "the seed holds {needle}"
        );
    }
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    for needle in [
        "devimportee",
        "devarchname",
        "devstaged",
        "Dev Staged Person",
        "nobodyhere",
    ] {
        let hits = plaintext_hits(&pool, needle).await;
        assert!(hits.is_empty(), "{needle}: {hits:?}");
    }
    // The queued mention still reaches alice, now by id.
    let payload: Value = sqlx::query_scalar("SELECT payload FROM jobs WHERE id = $1")
        .bind(job)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(payload["mentioned"], json!([alice.id]));
    assert!(payload.get("mentions").is_none(), "{payload}");
    // An import's result is readable again by those who may read it.
    let mut shown: Value =
        sqlx::query_scalar("SELECT result FROM jobs WHERE kind = 'portability.import'")
            .fetch_one(&pool)
            .await
            .unwrap();
    oxidocket::portability::apply::reveal_result(key, import, &mut shown);
    assert_eq!(shown["users_created"][0]["username"], "devimportee2");
    // Idempotent.
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
}

/// Two pods never run the cleanup pass at once: the second finds the lock
/// held and does nothing, and the pass runs once the first is done.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_one_pod_runs_the_cleanup_pass_at_a_time(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let user = app.user("alice").await;
    sqlx::query(
        "INSERT INTO sessions (id, token_hash, user_id, expires_at, ip)
         VALUES ($1, '\\x02', $2, now() + interval '1 day', '192.0.2.77')",
    )
    .bind(Uuid::now_v7())
    .bind(user.id)
    .execute(&pool)
    .await
    .unwrap();
    let mut other_pod = pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(hashtextextended('oxidocket:housekeeping.pass', 0))")
        .execute(&mut *other_pod)
        .await
        .unwrap();
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    assert!(
        !plaintext_hits(&pool, "192.0.2.77").await.is_empty(),
        "skipped while held"
    );
    sqlx::query("SELECT pg_advisory_unlock(hashtextextended('oxidocket:housekeeping.pass', 0))")
        .execute(&mut *other_pod)
        .await
        .unwrap();
    oxidocket::bootstrap::housekeeping_once(&pool, key)
        .await
        .unwrap();
    assert!(plaintext_hits(&pool, "192.0.2.77").await.is_empty());
}

/// A user an older pod created (names not sealed yet) does not fail an export.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_export_includes_a_user_whose_names_are_not_sealed_yet(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    old_pod_user(&pool, "latecomer", "Late Comer", None).await;
    let archive = portability_support::export(&app, &root, "/api/v1/admin/export").await;
    assert!(!archive.is_empty());
}
