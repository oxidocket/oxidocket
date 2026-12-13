// SPDX-License-Identifier: MPL-2.0

//! The per-pod cache behind the administrator's email-fragment search: it must
//! speed repeated searches up, notice every address change through the events
//! machinery, and never be staler than its hard bound.
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

mod common;

use std::time::Duration;

use common::TestApp;
use oxidocket::{
    coord::events::Events,
    users::directory::{self, EmailDirectory},
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn raw_set_email(app: &TestApp, id: Uuid, address: &str) {
    // Straight into the table: no event, so only invalidation or age can
    // make the cache notice.
    let s = oxidocket::users::email::seal(&app.state.config.secret_key, id, address);
    sqlx::query("UPDATE users SET email_ct = $2, email_bidx = $3 WHERE id = $1")
        .bind(id)
        .bind(&s.ct)
        .bind(&s.bidx)
        .execute(app.db())
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn repeated_searches_use_the_cache_until_an_event_or_the_age_bound(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let a = app.user("alice").await;
    let events = Events::default();
    events.spawn_listener(pool.clone());
    tokio::time::sleep(Duration::from_millis(300)).await; // LISTEN is up
    let cache = EmailDirectory::with_max_age(&events, Duration::from_millis(600));

    assert_eq!(
        cache.ids_matching(&pool, key, "alice@").await.unwrap(),
        [a.id]
    );
    assert!(cache.is_loaded());
    // Changed behind its back: still the cached view.
    raw_set_email(&app, a.id, "renamed@example.com").await;
    assert_eq!(
        cache.ids_matching(&pool, key, "alice@").await.unwrap(),
        [a.id]
    );
    assert!(
        cache
            .ids_matching(&pool, key, "renamed@")
            .await
            .unwrap()
            .is_empty()
    );

    // An announcement (as every write path makes in its transaction) is
    // delivered through Postgres and drops the cache.
    directory::announce_email_change(&pool).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        cache
            .ids_matching(&pool, key, "alice@")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        cache.ids_matching(&pool, key, "renamed@").await.unwrap(),
        [a.id]
    );

    // Without any event, the age bound still limits staleness.
    raw_set_email(&app, a.id, "third@example.com").await;
    assert!(
        cache
            .ids_matching(&pool, key, "third@")
            .await
            .unwrap()
            .is_empty()
    );
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        cache.ids_matching(&pool, key, "third@").await.unwrap(),
        [a.id]
    );
}

/// The write paths announce their changes: signup, admin create and update,
/// own edit, SSO provisioning and import all end up in the search at once.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_write_path_invalidates_the_search_cache(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    app.listen_for_events().await;
    let root = app.admin("root").await;
    let search = |q: &'static str| {
        let (app, root) = (&app, &root);
        async move {
            let res = app
                .get(&format!("/api/v1/users?q={q}"))
                .token(root)
                .send()
                .await;
            res.json["total"].as_i64().unwrap()
        }
    };
    // Warm the cache with nothing matching.
    assert_eq!(search("cachecheck").await, 0);

    // Admin create.
    app.post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "made", "email": "made.cachecheck@example.com" }))
        .send()
        .await
        .assert_status(201);
    settle().await;
    assert_eq!(search("cachecheck").await, 1);

    // Admin update, and the old address stops matching.
    let made = app.get("/api/v1/users/made").token(&root).send().await.json["id"]
        .as_str()
        .unwrap()
        .to_owned();
    app.patch(&format!("/api/v1/users/{made}"))
        .token(&root)
        .json(json!({ "email": "moved.elsewhere@example.com" }))
        .send()
        .await
        .assert_status(200);
    settle().await;
    assert_eq!(search("cachecheck").await, 0);
    assert_eq!(search("elsewhere").await, 1);

    // Own edit.
    let me = app.user("selfedit").await;
    app.patch("/api/v1/me")
        .token(&me)
        .json(json!({ "email": "mine.selfcheck@example.com" }))
        .send()
        .await
        .assert_status(200);
    settle().await;
    assert_eq!(search("selfcheck").await, 1);

    // Clearing.
    app.patch(&format!("/api/v1/users/{made}"))
        .token(&root)
        .json(json!({ "email": null }))
        .send()
        .await
        .assert_status(200);
    settle().await;
    assert_eq!(search("elsewhere").await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sso_provisioning_and_sync_invalidate_the_search_cache(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    app.listen_for_events().await;
    let root = app.admin("root").await;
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
    let provider = oxidocket::sso::get_provider(
        app.db(),
        provider.json["id"].as_str().unwrap().parse().unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    let search = |q: &'static str| {
        let (app, root) = (&app, &root);
        async move {
            app.get(&format!("/api/v1/users?q={q}"))
                .token(root)
                .send()
                .await
                .json["total"]
                .as_i64()
                .unwrap()
        }
    };
    assert_eq!(search("ssocache").await, 0);
    for (address, here, gone) in [
        ("first.ssocache@example.com", "ssocache", "ssomoved"),
        ("second.ssomoved@example.com", "ssomoved", "ssocache"),
    ] {
        let ident = oxidocket::sso::ExternalIdentity {
            subject: "cache-user".into(),
            username: Some("cache_user".into()),
            email: Some(address.into()),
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
        settle().await;
        assert_eq!(search(here).await, 1, "{address}");
        assert_eq!(search(gone).await, 0, "{address}");
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(250)).await;
}
