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
    pii::{self, Class},
    users::{
        self,
        name::{AVATAR_URL, DISPLAY_NAME, USERNAME},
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
    // A ciphertext column is sealed data, whatever else it was labelled.
    let mislabelled: Vec<_> = pii::COLUMNS
        .iter()
        .filter(|(_, c, class)| c.ends_with("_ct") && *class != Class::Sealed)
        .collect();
    assert!(
        mislabelled.is_empty(),
        "`*_ct` columns must be Sealed: {mislabelled:?}"
    );
}

// ---------------------------------------------------------------------------
// The raw database holds none of it
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn no_table_holds_names_addresses_or_agents_in_plaintext(pool: PgPool) {
    let app = signup_app(pool.clone());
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
    // The plaintext columns are gone.
    for (t, c) in [
        ("users", "username"),
        ("users", "email"),
        ("sessions", "ip"),
    ] {
        assert_eq!(pii::class_of(t, c), None, "{t}.{c}");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_rename_updates_one_entry_of_the_directory_instead_of_rebuilding_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let (ann, bea) = (app.user("ann").await, app.user("bea").await);
    let key = &app.state.config.secret_key;
    let dir = &app.state.directory;
    let before = dir.snapshot(&app.state.db, key).await.unwrap();
    app.patch(&format!("/api/v1/users/{}", ann.id))
        .token(&root)
        .json(json!({ "display_name": "Annabel Renamed" }))
        .send()
        .await
        .assert_status(200);
    assert!(dir.is_loaded(), "the directory was updated, not dropped");
    assert_eq!(dir.marked_users(), 1, "ann is marked");
    let after = dir.snapshot(&app.state.db, key).await.unwrap();
    assert_eq!(dir.marked_users(), 0, "and read again once");
    assert_eq!(after.get(ann.id).unwrap().display_name(), "Annabel Renamed");
    let entry = |s: &oxidocket::users::directory::Snapshot| {
        std::sync::Arc::clone(&s.people()[s.position(bea.id).unwrap()])
    };
    assert!(
        std::sync::Arc::ptr_eq(&entry(&before), &entry(&after)),
        "bea's entry is shared, not rebuilt"
    );
    // A deactivation shows too, and so does a new account.
    app.patch(&format!("/api/v1/users/{}", bea.id))
        .token(&root)
        .json(json!({ "is_active": false }))
        .send()
        .await
        .assert_status(200);
    let late = app.user("latecomer").await;
    let now = dir.snapshot(&app.state.db, key).await.unwrap();
    assert!(!now.get(bea.id).unwrap().is_active);
    assert!(now.get(late.id).is_some());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_listing_keeps_paging_when_the_directory_is_behind_a_deactivation(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let mut ids = Vec::new();
    for n in 1..=5 {
        ids.push(app.user(&format!("u{n}")).await.id);
    }
    // The directory is loaded and current ...
    app.get("/api/v1/users?limit=2")
        .token(&root)
        .send()
        .await
        .assert_status(200);
    // ... then an account is deactivated behind its back.
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(ids[0])
        .execute(&pool)
        .await
        .unwrap();
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let url = format!(
            "/api/v1/users?is_active=true&limit=2{}",
            cursor
                .as_deref()
                .map(|c| format!("&cursor={c}"))
                .unwrap_or_default()
        );
        let res = app.get(&url).token(&root).send().await;
        res.assert_status(200);
        let items = res.json["items"].as_array().unwrap().clone();
        assert!(items.len() <= 2);
        seen.extend(
            items
                .iter()
                .map(|u| u["username"].as_str().unwrap().to_owned()),
        );
        match res.json["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    assert_eq!(
        seen,
        ["root", "u2", "u3", "u4", "u5"],
        "nobody skipped, none lost"
    );
}

/// The plaintext columns are gone and the sealed ones are required: nothing can
/// store a user whose names are not sealed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_user_without_sealed_names_cannot_be_stored(pool: PgPool) {
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name FROM information_schema.columns WHERE table_name IN ('users', 'sessions')",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for gone in [
        "username",
        "display_name",
        "avatar_url",
        "email",
        "external_id",
        "ip",
        "user_agent",
    ] {
        assert!(!columns.iter().any(|c| c == gone), "{gone} is dropped");
    }
    let err = sqlx::query("INSERT INTO users (id, password_hash) VALUES ($1, 'x')")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("null value"), "{err}");
    // Each sealed column is required on its own.
    for (given, missing) in [
        ("username_ct, username_bidx", "display_name_ct"),
        ("display_name_ct, username_bidx", "username_ct"),
        ("display_name_ct, username_ct", "username_bidx"),
    ] {
        let values = given
            .split(',')
            .map(|_| "'\x01'")
            .collect::<Vec<_>>()
            .join(", ");
        let sql =
            format!("INSERT INTO users (id, {given}, password_hash) VALUES ($1, {values}, 'x')");
        let err = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(Uuid::now_v7())
            .execute(&pool)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(missing) || err.contains("users_username_enc_pair"),
            "{missing}: {err}"
        );
    }
}

/// Sorting by a person ranks the people in the results (reporters as well as
/// assignees) and nobody else, and the order is exact page by page.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sorting_by_reporter_ranks_only_the_reporters_in_the_results(pool: PgPool) {
    let app = TestApp::new(pool);
    let admin = app.admin("rkadmin").await;
    work_support::create_project(&app, &admin, "RKR").await;
    // Created out of order; the reporter is whoever creates the issue.
    for who in ["c", "a", "e", "b", "d"] {
        let user = app.user(&format!("r_{who}")).await;
        work_support::add_member(&app, "RKR", &admin, &user, "member").await;
        work_support::create_issue(
            &app,
            &user,
            "RKR",
            json!({ "summary": format!("by {who}") }),
        )
        .await;
    }
    for n in 0..8 {
        app.user(&format!("filler{n}")).await; // in the directory, in no result
    }
    // Exact, page by page.
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let res = app
            .post("/api/v1/search/issues")
            .token(&admin)
            .json(json!({ "oql": "ORDER BY reporter, key", "limit": 2, "cursor": cursor }))
            .send()
            .await;
        res.assert_status(200);
        seen.extend(
            res.json["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["summary"].as_str().unwrap().to_owned()),
        );
        match res.json["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    assert_eq!(seen, ["by a", "by b", "by c", "by d", "by e"]);
    // Only the two reporters in the results are ranked, not the 14 people.
    let key = &app.state.config.secret_key;
    let people = app.state.directory.snapshot(app.db(), key).await.unwrap();
    assert!(people.len() >= 14);
    let ctx = oxidocket::search::oql::compile::Ctx::new(admin.id, key).with_people(people);
    let page = oxidocket::search::issues::search(
        app.db(),
        &ctx,
        &oxidocket::search::issues::Request {
            oql: "key = RKR-1 OR key = RKR-2 ORDER BY reporter",
            page: &oxidocket::api::pagination::PageParams::default(),
            include_description: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.ranked_people, 2, "the two reporters, nobody else");
}
