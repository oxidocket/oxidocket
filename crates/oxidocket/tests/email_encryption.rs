//! Email addresses are personal data: the application encrypts them before
//! they reach the database. These tests look at the raw database, not at the
//! API: a plaintext address anywhere in it is a failure.

#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::too_many_lines)]

mod common;
mod identity_support;
mod portability_support;
mod work_support;

use common::TestApp;
use futures_util::future::join_all;
use identity_support::{PASSWORD, app_with, login};
use oxidocket::{
    auth,
    crypto::SecretKey,
    users::{self, backfill, email},
};
use portability_support::{export, upload};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// A distinctive address, so a scan for it cannot hit anything else.
const NEEDLE: &str = "zelda.quuxington@distinct-mail.example";
/// The part before the `@`, which would survive a "mask the domain" scheme.
const NEEDLE_LOCAL: &str = "zelda.quuxington";

/// Every table and column of the database that can hold text: any cell that
/// contains `needle` (case-insensitively, as text, as jsonb or as raw bytes)
/// is returned as `table.column`.
async fn plaintext_hits(pool: &PgPool, needle: &str) -> Vec<String> {
    let columns: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text
           FROM information_schema.columns
          WHERE table_schema = 'public'
            AND data_type IN ('text', 'character varying', 'jsonb', 'json', 'bytea', 'ARRAY')
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut hits = Vec::new();
    for (table, column, kind) in columns {
        // Identifiers come from the catalog, never from input.
        let sql = if kind == "bytea" {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE position(convert_to($1, 'UTF8') in \"{column}\") > 0"
            )
        } else {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE \"{column}\"::text ILIKE '%' || $1 || '%'"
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

async fn signup(app: &TestApp, username: &str, email: &str) -> common::TestResponse {
    app.post("/api/v1/auth/signup")
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .json(json!({ "username": username, "password": "long enough pass", "email": email }))
        .send()
        .await
}

fn signup_app(pool: PgPool) -> TestApp {
    app_with(pool, |c| {
        c.allow_signup = true;
        c.login_limits.per_user = 50;
    })
}

// ---------------------------------------------------------------------------
// Nothing in the database holds the address
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn no_table_holds_an_address_in_plaintext(pool: PgPool) {
    let app = signup_app(pool.clone());
    // The schema as production has it: backfill run, plaintext guard in place.
    backfill::run(app.db(), &app.state.config.secret_key)
        .await
        .unwrap();
    let root = app.admin("root").await;

    // Signup.
    let res = signup(&app, "zelda", NEEDLE).await;
    res.assert_status(201);
    let zelda: Uuid = res.json["user"]["id"].as_str().unwrap().parse().unwrap();
    // A failed login by the address (known account, then unknown address).
    login(&app, NEEDLE, "not the password")
        .await
        .assert_status(401);
    login(&app, "nobody.here@distinct-mail.example", "x")
        .await
        .assert_status(401);
    // A failed LDAP login typed as an address.
    let ldap = app
        .post("/api/v1/admin/auth-providers")
        .token(&root)
        .json(json!({
            "kind": "ldap", "name": "Directory", "enabled": true,
            "config": {
                "url": "ldap://127.0.0.1:1",
                "user_base_dn": "ou=people,dc=example,dc=org",
                "bind_dn": "cn=admin,dc=example,dc=org",
            },
            "secrets": { "bind_password": "s3cr3t-bind-pw" },
        }))
        .send()
        .await;
    ldap.assert_status(201);
    let ldap_id = ldap.json["id"].as_str().unwrap().to_owned();
    let res = app
        .post(&format!("/api/v1/auth/ldap/{ldap_id}/login"))
        .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
        .json(json!({ "username": "ldap.person@distinct-mail.example", "password": "nope nope nope" }))
        .send()
        .await;
    assert!(!res.status.is_success(), "{}", res.text());
    // Admin creates a user, then edits another one's address.
    let created = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "link", "email": "link.hero@distinct-mail.example" }))
        .send()
        .await;
    created.assert_status(201);
    let link = created.json["id"].as_str().unwrap().to_owned();
    let edited = app
        .patch(&format!("/api/v1/users/{link}"))
        .token(&root)
        .json(json!({ "email": "link.edited@distinct-mail.example" }))
        .send()
        .await;
    edited.assert_status(200);
    // A user edits their own address.
    let me = app.user("selfedit").await;
    app.patch("/api/v1/me")
        .token(&me)
        .json(json!({ "email": "selfedit.new@distinct-mail.example" }))
        .send()
        .await
        .assert_status(200);

    // SSO provisioning creates a user with an address, then syncs a new one.
    let provider = app
        .post("/api/v1/admin/auth-providers")
        .token(&root)
        .json(json!({
            "kind": "ldap", "name": "Corp", "enabled": true,
            "config": {
                "url": "ldap://127.0.0.1:1",
                "user_base_dn": "ou=people,dc=example,dc=org",
                "bind_dn": "cn=admin,dc=example,dc=org",
            },
            "secrets": { "bind_password": "s3cr3t-bind-pw" },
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
    let mut ident = oxidocket::sso::ExternalIdentity {
        subject: "sso-zed".into(),
        username: Some("sso_zed".into()),
        email: Some("sso.zed@distinct-mail.example".into()),
        ..Default::default()
    };
    for address in [
        "sso.zed@distinct-mail.example",
        "sso.zed.moved@distinct-mail.example",
    ] {
        ident.email = Some(address.into());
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

    // An identity whose subject is an email address (a SAML NameID): the
    // second login finds the same account through the blind index.
    let nameid = oxidocket::sso::ExternalIdentity {
        subject: "saml.nameid@distinct-mail.example".into(),
        username: Some("nameid_user".into()),
        ..Default::default()
    };
    let mut first = None;
    for _ in 0..2 {
        let mut tx = app.db().begin().await.unwrap();
        let id = oxidocket::sso::provision::resolve_user(
            &mut tx,
            &app.state.config.secret_key,
            &provider,
            &nameid,
        )
        .await
        .unwrap()
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(*first.get_or_insert(id), id, "same identity, same account");
    }
    assert_eq!(
        app.external_id_of(first.unwrap()).await.unwrap(),
        format!("{}:saml.nameid@distinct-mail.example", provider.id)
    );
    // An administrator links another account to such an identity.
    let linkee = app.user("linkee").await;
    let linked = app
        .post(&format!("/api/v1/admin/users/{}/identities", linkee.id))
        .token(&root)
        .json(json!({ "provider_id": provider.id, "subject": "link.nameid@distinct-mail.example" }))
        .send()
        .await;
    linked.assert_status(201);
    let listed = app
        .get(&format!("/api/v1/admin/users/{}/identities", linkee.id))
        .token(&root)
        .send()
        .await;
    assert_eq!(
        listed.json[0]["subject"],
        "link.nameid@distinct-mail.example"
    );

    // The application still reads them all back.
    assert_eq!(app.email_of(zelda).await.as_deref(), Some(NEEDLE));
    assert_eq!(
        app.get(&format!("/api/v1/users/{link}"))
            .token(&root)
            .send()
            .await
            .json["email"],
        "link.edited@distinct-mail.example"
    );

    // And the database holds none of them.
    for needle in [
        NEEDLE,
        NEEDLE_LOCAL,
        "nobody.here",
        "link.hero",
        "link.edited",
        "selfedit.new",
        "sso.zed",
        "saml.nameid",
        "link.nameid",
        "ldap.person",
        "distinct-mail.example",
    ] {
        let hits = plaintext_hits(&pool, needle).await;
        assert!(hits.is_empty(), "{needle:?} found in plaintext in {hits:?}");
    }
    // The scan itself works: the harness user's username is findable.
    assert!(!plaintext_hits(&pool, "selfedit").await.is_empty());
}

/// A dry run and an apply keep the stored analysis, plan results, job rows and
/// audit entries free of the addresses in the archive. (The uploaded archive
/// itself sits in `portability_chunks` as the compressed bytes the user
/// brought: the scan cannot see through that, and encrypting those chunks is a
/// documented follow-up.)
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn import_dry_runs_and_applies_keep_addresses_out_of_the_row_data(pool: PgPool) {
    use portability_support::{apply_import, drop_instance, fresh_instance};
    let a = TestApp::new(pool.clone());
    let root = a.admin("root").await;
    let who = a.user("exported").await;
    a.set_email(who.id, Some(NEEDLE)).await;
    // An address the importer rejects (the findings must not quote it).
    let bad = a.user("badmail").await;
    a.set_email(bad.id, Some("bad quuxbad@address")).await;
    let with_bad = export(&a, &root, "/api/v1/admin/export").await;
    a.set_email(bad.id, None).await;
    let archive = export(&a, &root, "/api/v1/admin/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    backfill::run(b.db(), &b.state.config.secret_key)
        .await
        .unwrap();
    let importer = b.admin("importer").await;
    b.set_email(
        importer.id,
        Some("importer.quuximport@distinct-mail.example"),
    )
    .await;
    // The dry run of the archive with the invalid address reports it without
    // quoting it.
    let rejected = upload(&b, &importer, "/api/v1/admin/import", with_bad).await;
    rejected.assert_status(201);
    assert_eq!(rejected.json["ready"], false, "{}", rejected.text());
    assert!(
        !rejected.json["errors"].to_string().contains("quuxbad"),
        "{}",
        rejected.json["errors"]
    );
    let plan = upload(&b, &importer, "/api/v1/admin/import", archive).await;
    plan.assert_status(201);
    // The plan shows administrators what is needed (decrypted on the fly).
    assert!(plan.text().contains(NEEDLE), "{}", plan.text());
    let id = plan.json["id"].as_str().unwrap().to_owned();
    // A planning call and the apply job (its result is stored too).
    b.post(&format!("/api/v1/imports/{id}/plan"))
        .token(&importer)
        .json(json!({}))
        .send()
        .await
        .assert_status(200);
    let _ = apply_import(&b, &importer, &id, json!({})).await;
    for needle in [NEEDLE_LOCAL, "quuxbad", "quuximport"] {
        let hits = plaintext_hits(b.db(), needle).await;
        assert!(hits.is_empty(), "{needle:?} found in {hits:?}");
    }
    // Imported addresses are readable again through the application.
    let imported: Option<String> =
        sqlx::query_scalar("SELECT id::text FROM users WHERE username = 'exported'")
            .fetch_optional(b.db())
            .await
            .unwrap();
    let imported: Uuid = imported.unwrap().parse().unwrap();
    assert_eq!(b.email_of(imported).await.as_deref(), Some(NEEDLE));
    drop_instance(&pool, b, &db_b).await;
}

/// The scan must be able to see what it claims to look for.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_plaintext_scan_sees_text_jsonb_and_bytea(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let user = app.user("control").await;
    sqlx::query("INSERT INTO audit_log (action, target_type, target_id, data) VALUES ('x', 'x', 'ctrl-text-marker', '{\"k\": [\"ctrl-jsonb-marker\"]}')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (convert_to('ctrl-bytea-marker', 'UTF8'), $1, now() + interval '1 day')")
        .bind(user.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        plaintext_hits(&pool, "CTRL-TEXT-MARKER").await,
        ["audit_log.target_id"]
    );
    assert_eq!(
        plaintext_hits(&pool, "ctrl-jsonb-marker").await,
        ["audit_log.data"]
    );
    assert_eq!(
        plaintext_hits(&pool, "ctrl-bytea-marker").await,
        ["sessions.token_hash"]
    );
}

// ---------------------------------------------------------------------------
// Ciphertext integrity
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_tampered_or_moved_ciphertext_does_not_open(pool: PgPool) {
    let app = TestApp::new(pool);
    let key = &app.state.config.secret_key;
    let (a, b) = (app.user("alice").await, app.user("bob").await);
    let ct_of = |id: Uuid| {
        let db = app.db().clone();
        async move {
            sqlx::query_scalar::<_, Vec<u8>>("SELECT email_ct FROM users WHERE id = $1")
                .bind(id)
                .fetch_one(&db)
                .await
                .unwrap()
        }
    };
    let alice_ct = ct_of(a.id).await;
    assert_eq!(
        email::open(key, a.id, &alice_ct).unwrap(),
        "alice@example.com"
    );

    // Copied to another user's row (or column): refused.
    assert!(email::open(key, b.id, &alice_ct).is_err());
    // A flipped bit in the stored bytes.
    let mut flipped = alice_ct.clone();
    *flipped.last_mut().unwrap() ^= 1;
    assert!(email::open(key, a.id, &flipped).is_err());
    // Under another instance key.
    assert!(email::open(&SecretKey::from_bytes([1; 32]), a.id, &alice_ct).is_err());
    // Truncated, or a different format version.
    assert!(email::open(key, a.id, &alice_ct[..10]).is_err());
    let mut other_version = alice_ct.clone();
    other_version[0] = 9;
    assert!(email::open(key, a.id, &other_version).is_err());
}

/// What the application does when a stored address does not open: the row
/// shows no email, everything else keeps working, and an administrator can
/// repair it (the health check counts them).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_unreadable_address_degrades_to_no_email_and_can_be_repaired(pool: PgPool) {
    let app = TestApp::new(pool);
    let key = &app.state.config.secret_key;
    let root = app.admin("root").await;
    let (a, b) = (app.user("alice").await, app.user("bob").await);
    // Bob's row now holds Alice's ciphertext (copied), Alice's is bit-flipped.
    sqlx::query(
        "UPDATE users SET email_ct = (SELECT email_ct FROM users WHERE id = $1) WHERE id = $2",
    )
    .bind(a.id)
    .bind(b.id)
    .execute(app.db())
    .await
    .unwrap();
    sqlx::query("UPDATE users SET email_ct = set_byte(email_ct, length(email_ct) - 1, get_byte(email_ct, length(email_ct) - 1) # 1) WHERE id = $1")
        .bind(a.id)
        .execute(app.db())
        .await
        .unwrap();

    // Never another person's address; the profile reads fine with no email.
    let user = users::get(app.db(), key, b.id).await.unwrap();
    assert_eq!(user.email, None);
    let res = app
        .get(&format!("/api/v1/users/{}", b.id))
        .token(&root)
        .send()
        .await;
    res.assert_status(200);
    assert!(res.json["email"].is_null());
    // Signing in by username, and the unfiltered admin list, still work.
    login(&app, "bob", PASSWORD).await.assert_status(200);
    let list = app.get("/api/v1/users").token(&root).send().await;
    list.assert_status(200);
    assert_eq!(list.json["items"].as_array().unwrap().len(), 3);
    // Searching skips the damaged rows.
    let res = app
        .get("/api/v1/users?q=root@example")
        .token(&root)
        .send()
        .await;
    assert_eq!(res.json["total"], 1, "{}", res.text());
    // The health check counts them.
    assert_eq!(
        users::directory::unreadable_email_ids(app.db(), key)
            .await
            .unwrap()
            .len(),
        2
    );
    let checks = app
        .get("/api/v1/admin/system/health-checks")
        .token(&root)
        .send()
        .await;
    let check = checks.json["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "email_encryption")
        .unwrap()
        .clone();
    assert_eq!(check["status"], "fail", "{check}");

    // An administrator repairs one by setting the address again.
    app.patch(&format!("/api/v1/users/{}", b.id))
        .token(&root)
        .json(json!({ "email": "bob.new@example.com" }))
        .send()
        .await
        .assert_status(200);
    assert_eq!(
        app.email_of(b.id).await.as_deref(),
        Some("bob.new@example.com")
    );
    assert_eq!(
        users::directory::unreadable_email_ids(app.db(), key)
            .await
            .unwrap(),
        [a.id]
    );
}

// ---------------------------------------------------------------------------
// Uniqueness through the blind index
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn case_and_idna_variants_are_the_same_address(pool: PgPool) {
    let app = signup_app(pool);
    signup(&app, "first", "Ada@Example.COM")
        .await
        .assert_status(201);
    let dup = signup(&app, "second", "ada@example.com").await;
    dup.assert_status(422);
    assert_eq!(dup.json["errors"]["email"][0], "is already in use");

    signup(&app, "third", "x@bücher.example")
        .await
        .assert_status(201);
    signup(&app, "fourth", "X@xn--bcher-kva.example")
        .await
        .assert_status(422);
    signup(&app, "fifth", "x@BÜCHER.example")
        .await
        .assert_status(422);

    // The same through the admin API, on create and on update.
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "admin_made", "email": "ADA@example.com" }))
        .send()
        .await;
    res.assert_status(422);
    let other = app.user("other").await;
    let res = app
        .patch(&format!("/api/v1/users/{}", other.id))
        .token(&root)
        .json(json!({ "email": "ada@EXAMPLE.com" }))
        .send()
        .await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["email"][0], "is already in use");
    // Setting your own address to the one you already have is fine.
    app.patch(&format!("/api/v1/users/{}", other.id))
        .token(&root)
        .json(json!({ "email": "OTHER@example.com" }))
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_duplicate_signups_create_exactly_one_account(pool: PgPool) {
    let app = signup_app(pool);
    let attempts = (0..8).map(|i| {
        let app = &app;
        async move {
            // Different spellings of one address, different usernames.
            let spelling = if i % 2 == 0 {
                "Race@Example.com"
            } else {
                "race@EXAMPLE.com"
            };
            signup(app, &format!("racer{i}"), spelling)
                .await
                .status
                .as_u16()
        }
    });
    let statuses = join_all(attempts).await;
    assert_eq!(
        statuses.iter().filter(|s| **s == 201).count(),
        1,
        "{statuses:?}"
    );
    assert!(
        statuses.iter().all(|s| matches!(s, 201 | 422)),
        "{statuses:?}"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE email_bidx IS NOT NULL")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(n, 1);
}

// ---------------------------------------------------------------------------
// Login and the limiter
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn login_by_email_works_in_any_spelling(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    app.set_email(alice.id, Some("Alice.Liddell@Bücher.example"))
        .await;
    for spelling in [
        "Alice.Liddell@Bücher.example",
        "alice.liddell@bücher.example",
        "ALICE.LIDDELL@XN--BCHER-KVA.EXAMPLE",
        "  alice.liddell@xn--bcher-kva.example ",
    ] {
        let res = login(&app, spelling, PASSWORD).await;
        res.assert_status(200);
        assert_eq!(res.json["user"]["id"], alice.id.to_string(), "{spelling}");
        // The response carries the address as stored.
        assert_eq!(res.json["user"]["email"], "Alice.Liddell@Bücher.example");
    }
    login(&app, "alice.liddell@example.com", PASSWORD)
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_limiter_counts_email_failures_by_account_and_never_stores_the_address(pool: PgPool) {
    let app = app_with(pool.clone(), |c| c.login_limits.per_user = 3);
    app.user("alice").await;
    // Failures under three different handles of one account share a bucket.
    login(&app, "alice@example.com", "bad password!")
        .await
        .assert_status(401);
    login(&app, "ALICE@EXAMPLE.COM", "bad password!")
        .await
        .assert_status(401);
    login(&app, "alice", "bad password!")
        .await
        .assert_status(401);
    login(&app, "alice@example.com", PASSWORD)
        .await
        .assert_status(429);

    // An unknown address is limited the same way, under a keyed digest.
    for _ in 0..3 {
        login(&app, NEEDLE, "x").await.assert_status(401);
    }
    login(&app, &NEEDLE.to_uppercase(), "x")
        .await
        .assert_status(429);
    let keys: Vec<String> = sqlx::query_scalar("SELECT key FROM login_attempts")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
        keys.iter().any(|k| k.starts_with("name:email:")),
        "{keys:?}"
    );
    assert!(keys.iter().all(|k| !k.contains("quux")), "{keys:?}");
}

// ---------------------------------------------------------------------------
// Admin search
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn admins_find_users_by_an_email_fragment_and_others_do_not(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let zelda = app.user("zelda").await;
    app.set_email(zelda.id, Some(NEEDLE)).await;
    let nosy = app.user("nosy").await;

    let found = |res: &common::TestResponse| -> Vec<String> {
        res.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };
    for fragment in [
        "quuxington",
        "QUUX",
        "@distinct-mail",
        NEEDLE,
        "zelda.quuxington@distinct",
    ] {
        let res = app
            .get(&format!("/api/v1/users?q={fragment}"))
            .token(&root)
            .send()
            .await;
        res.assert_status(200);
        assert_eq!(found(&res), ["zelda"], "{fragment}");
        assert_eq!(res.json["total"], 1, "{fragment}");
        assert_eq!(res.json["items"][0]["email"], NEEDLE);
    }
    // Combined with another filter, and a fragment matching nobody.
    let res = app
        .get("/api/v1/users?q=quux&is_active=false")
        .token(&root)
        .send()
        .await;
    assert!(found(&res).is_empty());
    let res = app
        .get("/api/v1/users?q=nomatch@")
        .token(&root)
        .send()
        .await;
    assert!(found(&res).is_empty());

    // Not an administrator: the address is never matched, so it cannot be
    // enumerated, and it is never shown.
    for who in [&nosy, &zelda] {
        let res = app
            .get("/api/v1/users?q=quuxington")
            .token(who)
            .send()
            .await;
        res.assert_status(200);
        assert!(found(&res).is_empty(), "{}", who.username);
    }
    let res = app.get("/api/v1/users?q=zelda").token(&nosy).send().await;
    assert_eq!(found(&res), ["zelda"]);
    assert!(res.json["items"][0]["email"].is_null());
    // The user themself sees their own address.
    let res = app.get("/api/v1/users?q=zelda").token(&zelda).send().await;
    assert_eq!(res.json["items"][0]["email"], NEEDLE);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn fragment_search_helper_decrypts_and_filters(pool: PgPool) {
    let app = TestApp::new(pool);
    let key = &app.state.config.secret_key;
    let a = app.user("alice").await;
    let b = app.user("bob").await;
    let none = app.user("nomail").await;
    app.set_email(none.id, None).await;
    let hit = users::directory::ids_matching_email(app.db(), key, "BOB@")
        .await
        .unwrap();
    assert_eq!(hit, [b.id]);
    let both = users::directory::ids_matching_email(app.db(), key, "@example.com")
        .await
        .unwrap();
    assert_eq!(both.len(), 2);
    assert!(both.contains(&a.id) && both.contains(&b.id));
    assert!(
        users::directory::ids_matching_email(app.db(), key, "  ")
            .await
            .unwrap()
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_entries_say_an_address_changed_not_what_it_became(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let me = app.user("carol").await;
    app.patch("/api/v1/me")
        .token(&me)
        .json(json!({ "email": "carol.new@distinct-mail.example" }))
        .send()
        .await
        .assert_status(200);
    app.patch(&format!("/api/v1/users/{}", me.id))
        .token(&root)
        .json(json!({ "email": null, "display_name": "Carol" }))
        .send()
        .await
        .assert_status(200);
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT data -> 'changes' FROM audit_log WHERE action = 'user.update' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(rows[0]["email"], "changed");
    assert_eq!(rows[1]["email"], "cleared");
    assert_eq!(rows[1]["display_name"], "Carol");
}

/// Entries written before the encryption are redacted by the migration.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn old_audit_entries_are_redacted_by_the_migration(pool: PgPool) {
    sqlx::query(
        "INSERT INTO audit_log (action, target_type, target_id, data) VALUES
           ('user.update', 'user', 'x', '{\"changes\": {\"email\": \"old.leak@distinct-mail.example\", \"display_name\": \"D\"}}'),
           ('user.update', 'user', 'y', '{\"changes\": {\"display_name\": \"E\"}}'),
           ('project.update', 'project', 'z', '{\"changes\": \"not an object\"}')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let migration = include_str!("../migrations/0105_encrypt_email.sql");
    let redaction = &migration[migration.find("UPDATE audit_log").unwrap()..];
    // One statement at a time (a prepared statement holds only one).
    for statement in redaction.split(";\n").filter(|s| !s.trim().is_empty()) {
        sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
            .execute(&pool)
            .await
            .unwrap();
    }
    assert!(plaintext_hits(&pool, "old.leak").await.is_empty());
    let kept: Value = sqlx::query_scalar("SELECT data FROM audit_log WHERE target_id = 'x'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        kept["changes"],
        json!({ "email": "changed", "display_name": "D" })
    );
}

// ---------------------------------------------------------------------------
// Backfill (expand/contract)
// ---------------------------------------------------------------------------

async fn plaintext_user(pool: &PgPool, username: &str, address: Option<&str>) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users (id, username, email, display_name) VALUES ($1, $2, $3, $2)")
        .bind(id)
        .bind(username)
        .bind(address)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn plaintext_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM users WHERE email IS NOT NULL")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn backfill_encrypts_plaintext_rows_and_closes_the_door(pool: PgPool) {
    let key = SecretKey::from_bytes([7; 32]);
    let ada = plaintext_user(&pool, "ada", Some("Ada@Example.COM")).await;
    let bue = plaintext_user(&pool, "bue", Some("x@bücher.example")).await;
    let none = plaintext_user(&pool, "none", None).await;
    let blank = plaintext_user(&pool, "blank", Some("  ")).await;

    assert!(
        !plaintext_hits(&pool, "example.com").await.is_empty(),
        "the scan sees plaintext"
    );
    assert_eq!(backfill::run(&pool, &key).await.unwrap(), 3);
    assert_eq!(plaintext_count(&pool).await, 0);

    let read = |id: Uuid| {
        let (pool, key) = (pool.clone(), key.clone());
        async move {
            let ct: Option<Vec<u8>> =
                sqlx::query_scalar("SELECT email_ct FROM users WHERE id = $1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            ct.map(|ct| email::open(&key, id, &ct).unwrap())
        }
    };
    assert_eq!(
        read(ada).await.as_deref(),
        Some("Ada@Example.COM"),
        "kept as written"
    );
    assert_eq!(read(bue).await.as_deref(), Some("x@bücher.example"));
    assert_eq!(read(none).await, None);
    assert_eq!(read(blank).await, None, "a blank address means none");
    let bidx: Vec<u8> = sqlx::query_scalar("SELECT email_bidx FROM users WHERE id = $1")
        .bind(ada)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(bidx, email::blind_index(&key, "ada@example.com"));
    assert!(plaintext_hits(&pool, "example.com").await.is_empty());

    // Idempotent: nothing left to do, and the contract step is not repeated.
    assert_eq!(backfill::run(&pool, &key).await.unwrap(), 0);

    // The guard: plaintext writes (an old pod during a rolling deploy) fail.
    let err = sqlx::query("UPDATE users SET email = 'late@example.com' WHERE id = $1")
        .bind(ada)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("users_email_plaintext_cleared"),
        "{err}"
    );
    let err = sqlx::query("INSERT INTO users (id, username, email, display_name) VALUES ($1, 'late', 'l@example.com', 'L')")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("users_email_plaintext_cleared"),
        "{err}"
    );
    // The old index is gone; the new one enforces uniqueness.
    let old: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_indexes WHERE indexname = 'users_email_key'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(old, 0);
    let c = email::seal(&key, none, "ada@example.com");
    let err = sqlx::query("UPDATE users SET email_ct = $2, email_bidx = $3 WHERE id = $1")
        .bind(none)
        .bind(&c.ct)
        .bind(&c.bidx)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("users_email_bidx_key"), "{err}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_interrupted_backfill_resumes_where_it_stopped(pool: PgPool) {
    let key = SecretKey::from_bytes([7; 32]);
    let mut ids = Vec::new();
    for i in 0..5 {
        ids.push(plaintext_user(&pool, &format!("u{i}"), Some(&format!("u{i}@example.com"))).await);
    }
    // Two batches of two, then the process "dies".
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        backfill::encrypt_batch(&mut conn, &key, 2).await.unwrap(),
        2
    );
    assert_eq!(
        backfill::encrypt_batch(&mut conn, &key, 2).await.unwrap(),
        2
    );
    drop(conn);
    assert_eq!(plaintext_count(&pool).await, 1);
    let guard: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_constraint WHERE conname = 'users_email_plaintext_cleared'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(guard, 0, "the guard only follows a complete run");

    // The next start finishes the job without redoing the first four.
    assert_eq!(backfill::run(&pool, &key).await.unwrap(), 1);
    assert_eq!(plaintext_count(&pool).await, 0);
    for (i, id) in ids.iter().enumerate() {
        let ct: Vec<u8> = sqlx::query_scalar("SELECT email_ct FROM users WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            email::open(&key, *id, &ct).unwrap(),
            format!("u{i}@example.com")
        );
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_backfills_do_not_race(pool: PgPool) {
    let key = SecretKey::from_bytes([7; 32]);
    for i in 0..30 {
        plaintext_user(&pool, &format!("u{i}"), Some(&format!("u{i}@example.com"))).await;
    }
    let runs = (0..4).map(|_| backfill::run(&pool, &key));
    let total: u64 = join_all(runs).await.into_iter().map(|r| r.unwrap()).sum();
    assert_eq!(total, 30, "every row encrypted exactly once");
    assert_eq!(plaintext_count(&pool).await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn two_spellings_of_one_address_stop_the_backfill_with_a_clear_error(pool: PgPool) {
    let key = SecretKey::from_bytes([7; 32]);
    // Distinct as text (the old index let both in), one address once normalised.
    let a = plaintext_user(&pool, "a", Some("x@bücher.example")).await;
    let b = plaintext_user(&pool, "b", Some("x@xn--bcher-kva.example")).await;
    let fine = plaintext_user(&pool, "fine", Some("fine@example.com")).await;

    let err = backfill::run(&pool, &key).await.unwrap_err().to_string();
    assert!(
        err.contains(&a.to_string()) && err.contains(&b.to_string()),
        "{err}"
    );
    assert!(
        !err.contains("cher.example") && !err.contains("bcher"),
        "no address in the error: {err}"
    );
    // Nothing was half-done in the failed batch, and no guard was added.
    assert_eq!(plaintext_count(&pool).await, 3);

    // Fix one of them; the run completes.
    sqlx::query("UPDATE users SET email = NULL WHERE id = $1")
        .bind(b)
        .execute(&pool)
        .await
        .unwrap();
    backfill::run(&pool, &key).await.unwrap();
    assert_eq!(plaintext_count(&pool).await, 0);
    let ct: Vec<u8> = sqlx::query_scalar("SELECT email_ct FROM users WHERE id = $1")
        .bind(fine)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(email::open(&key, fine, &ct).unwrap(), "fine@example.com");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_collision_across_batches_names_both_accounts(pool: PgPool) {
    let key = SecretKey::from_bytes([7; 32]);
    let a = plaintext_user(&pool, "a", Some("x@bücher.example")).await;
    // Already encrypted by a newer pod: holds the blind index.
    let b = Uuid::now_v7();
    let sealed = email::seal(&key, b, "x@xn--bcher-kva.example");
    sqlx::query("INSERT INTO users (id, username, email_ct, email_bidx, display_name) VALUES ($1, 'b', $2, $3, 'b')")
        .bind(b)
        .bind(&sealed.ct)
        .bind(&sealed.bidx)
        .execute(&pool)
        .await
        .unwrap();
    let err = backfill::run(&pool, &key).await.unwrap_err().to_string();
    assert!(
        err.contains(&a.to_string()) && err.contains(&b.to_string()),
        "{err}"
    );
}

/// The write paths a new pod uses clear any plaintext copy an older pod left,
/// so the backfill can never resurrect a stale address over a newer one.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn editing_an_address_drops_a_leftover_plaintext_copy(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    let old = plaintext_user(&pool, "old", Some("old.copy@example.com")).await;
    app.patch(&format!("/api/v1/users/{old}"))
        .token(&root)
        .json(json!({ "email": "fresh@example.com" }))
        .send()
        .await
        .assert_status(200);
    assert_eq!(plaintext_count(&pool).await, 0);
    backfill::run(&pool, &app.state.config.secret_key)
        .await
        .unwrap();
    assert_eq!(
        app.email_of(old).await.as_deref(),
        Some("fresh@example.com")
    );
}

// ---------------------------------------------------------------------------
// The key is mandatory
// ---------------------------------------------------------------------------

#[test]
fn commands_refuse_to_start_without_the_key() {
    for command in ["serve", "migrate", "create-admin"] {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_oxidocket"));
        cmd.arg(command);
        if command == "create-admin" {
            cmd.arg("root");
        }
        let out = cmd
            .env(
                "OXIDOCKET_DATABASE_URL",
                "postgres://nobody@127.0.0.1:1/none",
            )
            .env_remove("OXIDOCKET_SECRET_KEY")
            .env("OXIDOCKET_ADMIN_PASSWORD", "long enough pass")
            .output()
            .unwrap();
        assert!(!out.status.success(), "{command}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("OXIDOCKET_SECRET_KEY is required"),
            "{command}: {stderr}"
        );
        assert!(
            stderr.contains("openssl rand -base64 32"),
            "{command}: {stderr}"
        );
    }
    // A malformed key is refused the same way.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_oxidocket"))
        .arg("migrate")
        .env(
            "OXIDOCKET_DATABASE_URL",
            "postgres://nobody@127.0.0.1:1/none",
        )
        .env("OXIDOCKET_SECRET_KEY", "too-short")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("OXIDOCKET_SECRET_KEY"));
}

/// `cargo test --release --test email_encryption -- --ignored --nocapture bench`
/// (50,000 users; prints the timings quoted in the docs and the PR).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
#[ignore = "benchmark"]
async fn bench_fragment_search_over_50000_users(pool: PgPool) {
    use std::time::Instant;
    let key = SecretKey::from_bytes([7; 32]);
    let n = 50_000usize;
    let (mut ids, mut names, mut cts, mut bidxs) = (vec![], vec![], vec![], vec![]);
    for i in 0..n {
        let id = Uuid::now_v7();
        let address = format!("person{i}@company-{}.example.org", i % 97);
        let stored = email::seal(&key, id, &address);
        ids.push(id);
        names.push(format!("user{i}"));
        cts.push(stored.ct);
        bidxs.push(stored.bidx);
    }
    sqlx::query(
        "INSERT INTO users (id, username, display_name, email_ct, email_bidx)
         SELECT * FROM unnest($1::uuid[], $2::text[], $2::text[], $3::bytea[], $4::bytea[])",
    )
    .bind(&ids)
    .bind(&names)
    .bind(&cts)
    .bind(&bidxs)
    .execute(&pool)
    .await
    .unwrap();
    for fragment in [
        "person49999@",
        "company-42",
        "@company-1.",
        "nomatch-anywhere",
    ] {
        let mut best = std::time::Duration::MAX;
        let mut hits = 0;
        for _ in 0..5 {
            let t = Instant::now();
            hits = users::directory::ids_matching_email(&pool, &key, fragment)
                .await
                .unwrap()
                .len();
            best = best.min(t.elapsed());
        }
        println!("BENCH {n} users, fragment {fragment:?}: {hits} hits, best of 5: {best:?}");
    }

    // End to end: `GET /users?q=` as an administrator, through the router.
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    for fragment in ["company-42", "person", "nomatch-anywhere"] {
        let url = format!("/api/v1/users?q={fragment}&limit=50");
        let t = std::time::Instant::now();
        let first = app.get(&url).token(&root).send().await;
        first.assert_status(200);
        println!(
            "BENCH GET /users?q={fragment} (cold cache, {} matches): {:?}",
            first.json["total"],
            t.elapsed()
        );
        let mut best = std::time::Duration::MAX;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            app.get(&url).token(&root).send().await.assert_status(200);
            best = best.min(t.elapsed());
        }
        println!("BENCH GET /users?q={fragment} (warm cache), best of 5: {best:?}");
        app.state.emails.invalidate();
    }
    // 20 concurrent searches, cold and warm.
    for label in ["cold", "warm"] {
        if label == "cold" {
            app.state.emails.invalidate();
        }
        let t = std::time::Instant::now();
        let all = (0..20).map(|_| async {
            app.get("/api/v1/users?q=company-42&limit=50")
                .token(&root)
                .send()
                .await
                .status
                .as_u16()
        });
        let statuses = join_all(all).await;
        assert!(statuses.iter().all(|s| *s == 200));
        println!("BENCH 20 concurrent searches ({label}): {:?}", t.elapsed());
    }
}

// ---------------------------------------------------------------------------
// users.external_id
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn backfill_encrypts_identity_provider_identities_too(pool: PgPool) {
    let key = SecretKey::from_bytes([7; 32]);
    let provider = Uuid::now_v7();
    let mut ids = Vec::new();
    for (name, value) in [
        (
            "sso1",
            format!("{provider}:Alice.NameID@distinct-mail.example"),
        ),
        ("sso2", "cn=Alice Smith,ou=people,dc=example".to_owned()),
    ] {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, username, display_name, auth_source, external_id) VALUES ($1, $2, $2, 'saml', $3)")
            .bind(id)
            .bind(name)
            .bind(&value)
            .execute(&pool)
            .await
            .unwrap();
        ids.push((id, value));
    }
    assert!(
        !plaintext_hits(&pool, "nameid@distinct").await.is_empty(),
        "the scan sees it"
    );
    backfill::run(&pool, &key).await.unwrap();
    for needle in ["nameid", "alice smith"] {
        assert!(plaintext_hits(&pool, needle).await.is_empty(), "{needle}");
    }
    for (id, value) in &ids {
        let ct: Vec<u8> = sqlx::query_scalar("SELECT external_id_ct FROM users WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(&users::external::open(&key, *id, &ct).unwrap(), value);
    }
    let (with_provider,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM users WHERE external_provider_id = $1")
            .bind(provider)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        with_provider, 1,
        "only the value shaped <provider>:<subject>"
    );
    // The guard and the old index.
    let err = sqlx::query("UPDATE users SET external_id = 'late' WHERE id = $1")
        .bind(ids[0].0)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("users_external_id_plaintext_cleared"),
        "{err}"
    );
    let old: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_indexes WHERE indexname = 'users_external_key'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old, 0);
    // Unique per (auth source, identity).
    let c = users::external::seal(&key, ids[1].0, &ids[0].1);
    let err =
        sqlx::query("UPDATE users SET external_id_ct = $2, external_id_bidx = $3 WHERE id = $1")
            .bind(ids[1].0)
            .bind(&c.stored.ct)
            .bind(&c.stored.bidx)
            .execute(&pool)
            .await
            .unwrap_err();
    assert!(err.to_string().contains("users_external_bidx_key"), "{err}");
    assert_eq!(backfill::run(&pool, &key).await.unwrap(), 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn linking_an_email_shaped_subject_keeps_the_address_out_of_the_database(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    backfill::run(app.db(), &app.state.config.secret_key)
        .await
        .unwrap();
    let root = app.admin("root").await;
    let target = app.user("target").await;
    let p = app
        .post("/api/v1/admin/auth-providers")
        .token(&root)
        .json(json!({
            "kind": "ldap", "name": "Corp", "enabled": true,
            "config": {
                "url": "ldap://127.0.0.1:1",
                "user_base_dn": "ou=people,dc=example,dc=org",
                "bind_dn": "cn=admin,dc=example,dc=org",
            },
            "secrets": { "bind_password": "s3cr3t-bind-pw" },
        }))
        .send()
        .await;
    let pid = p.json["id"].as_str().unwrap().to_owned();
    let url = format!("/api/v1/admin/users/{}/identities", target.id);
    app.post(&url)
        .token(&root)
        .json(json!({ "provider_id": pid, "subject": "Grizelda.Linkprobe@Corp.Example" }))
        .send()
        .await
        .assert_status(201);
    let hits = plaintext_hits(&pool, "linkprobe").await;
    assert!(hits.is_empty(), "{hits:?}");
    // Unlinking records the subject the same way.
    app.delete(&format!("{url}/{pid}"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    assert!(plaintext_hits(&pool, "linkprobe").await.is_empty());
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT data ->> 'subject' FROM audit_log WHERE action IN ('user.sso_linked', 'user.sso_unlinked') ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        kinds.iter().all(|k| k.starts_with("identifying:")),
        "{kinds:?}"
    );
}

/// Entries written before the upgrade are redacted by migration 0106.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn old_sso_audit_subjects_are_redacted_by_the_migration(pool: PgPool) {
    sqlx::query(
        r#"INSERT INTO audit_log (action, target_type, target_id, data) VALUES
           ('user.sso_linked', 'user', 'a', '{"subject": "old.link@corp.example"}'),
           ('user.sso_unlinked', 'user', 'b', '{"subject": "cn=Old Person,dc=x"}'),
           ('auth.sso_refused', 'auth_provider', 'c', '{"subject": "old.refused@corp.example", "reason": "x"}'),
           ('auth.sso_refused', 'auth_provider', 'd', '{"subject": "opaque-sub-1"}')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let migration = include_str!("../migrations/0106_encrypt_external_id.sql");
    let redaction = &migration[migration.find("UPDATE audit_log").unwrap()..];
    for statement in redaction
        .split(
            ";
",
        )
        .filter(|s| !s.trim().is_empty())
    {
        sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
            .execute(&pool)
            .await
            .unwrap();
    }
    for needle in ["old.link", "old person", "old.refused"] {
        assert!(plaintext_hits(&pool, needle).await.is_empty(), "{needle}");
    }
    let kept: String =
        sqlx::query_scalar("SELECT data ->> 'subject' FROM audit_log WHERE target_id = 'd'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(kept, "opaque-sub-1");
}
