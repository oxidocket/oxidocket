// SPDX-License-Identifier: MPL-2.0

//! The instance key is checked against the database before anything is read
//! or written with it: a wrong but valid key must not "work" (and quietly
//! store new data under a second key).
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

use oxidocket::{crypto::SecretKey, db};
use sqlx::PgPool;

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
async fn prepare_refuses_a_wrong_key(pool: PgPool) {
    db::prepare(&pool, &key(1)).await.unwrap();
    let err = db::prepare(&pool, &key(2)).await.unwrap_err();
    assert!(
        format!("{err:#}").contains("OXIDOCKET_SECRET_KEY"),
        "{err:#}"
    );
    db::prepare(&pool, &key(1)).await.unwrap();
}
