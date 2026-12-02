//! The instance key is checked against the database before anything is read
//! or written with it: a wrong but valid key must not "work" (and quietly
//! store new data under a second key).
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

mod common;

use common::TestApp;
use oxidocket::{crypto::SecretKey, db};
use sqlx::PgPool;
use uuid::Uuid;

fn key(b: u8) -> SecretKey {
    SecretKey::from_bytes([b; 32])
}

async fn recorded(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM instance_key_check")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_first_start_records_the_key_and_a_matching_key_starts(pool: PgPool) {
    assert_eq!(recorded(&pool).await, 0);
    db::verify_key(&pool, &key(1)).await.unwrap();
    assert_eq!(recorded(&pool).await, 1);
    db::verify_key(&pool, &key(1)).await.unwrap();
    assert_eq!(recorded(&pool).await, 1, "recorded once");
    // What is stored is a MAC, not the key.
    let stored: Vec<u8> = sqlx::query_scalar("SELECT value FROM instance_key_check")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored.len(), 32);
    assert!(!stored.windows(8).any(|w| w == [1u8; 8]));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_different_key_is_refused_with_a_clear_message(pool: PgPool) {
    db::verify_key(&pool, &key(1)).await.unwrap();
    let err = db::verify_key(&pool, &key(2))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("OXIDOCKET_SECRET_KEY"), "{err}");
    assert!(err.contains("different key"), "{err}");
    // The right one still works afterwards.
    db::verify_key(&pool, &key(1)).await.unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn prepare_refuses_a_wrong_key_before_it_touches_any_data(pool: PgPool) {
    sqlx::query("INSERT INTO users (id, username, display_name, email) VALUES ($1, 'a', 'a', 'a@example.com')")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .unwrap();
    db::prepare(&pool, &key(1)).await.unwrap();
    let encrypted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE email_ct IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(encrypted, 1);
    // Another user appears in plaintext (an older pod); a start under a second
    // key must neither encrypt it nor change anything.
    sqlx::query("ALTER TABLE users DROP CONSTRAINT users_email_plaintext_cleared")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE users DROP CONSTRAINT IF EXISTS users_username_sealed")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO users (id, username, display_name, email) VALUES ($1, 'b', 'b', 'b@example.com')")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .unwrap();
    let err = db::prepare(&pool, &key(2)).await.unwrap_err();
    assert!(
        format!("{err:#}").contains("OXIDOCKET_SECRET_KEY"),
        "{err:#}"
    );
    let plain: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE email IS NOT NULL")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(plain, 1, "left alone");
}

/// A database that already holds sealed data but no recorded check (it was
/// started before the check existed) still refuses a key that cannot open it,
/// and records nothing.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn existing_data_is_used_to_check_a_key_when_none_is_recorded(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    app.user("alice").await; // sealed under the harness key [7; 32]
    assert!(db::verify_key(&pool, &key(9)).await.is_err());
    assert_eq!(recorded(&pool).await, 0);
    db::verify_key(&pool, &app.state.config.secret_key)
        .await
        .unwrap();
    assert_eq!(recorded(&pool).await, 1);
}
