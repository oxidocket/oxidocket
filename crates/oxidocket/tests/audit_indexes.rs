//! The partial indexes behind the audit redaction are a convenience: building
//! them must never hold a start up, and a half-built one is rebuilt.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use oxidocket::users::backfill::ensure_audit_indexes;
use sqlx::{Connection, PgPool};

async fn valid_indexes(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid
          WHERE c.relname LIKE 'audit_log_unredacted_%' AND i.indisvalid",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn all_indexes(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM pg_class WHERE relname LIKE 'audit_log_unredacted_%'")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_build_blocked_by_an_open_writer_gives_up_and_the_next_start_finishes_it(pool: PgPool) {
    // An uncommitted insert: CREATE INDEX CONCURRENTLY waits for it.
    let mut writer = pool.acquire().await.unwrap();
    let mut tx = writer.begin().await.unwrap();
    sqlx::query("INSERT INTO audit_log (action, target_type, target_id) VALUES ('x', 'x', 'x')")
        .execute(&mut *tx)
        .await
        .unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(30), ensure_audit_indexes(&mut conn))
        .await
        .expect("the build waited for the writer without bound")
        .expect("giving up is not an error");
    assert!(started.elapsed() < Duration::from_secs(25));
    assert_eq!(valid_indexes(&pool).await, 0);
    // The session setting is put back for whoever uses the connection next.
    let timeout: String = sqlx::query_scalar("SHOW lock_timeout")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(timeout, "0");

    // Once the writer is gone, the next start leaves four valid indexes (the
    // cancelled build's invalid leftover is dropped and built again).
    tx.rollback().await.unwrap();
    ensure_audit_indexes(&mut conn).await.unwrap();
    assert_eq!(valid_indexes(&pool).await, 4);
    assert_eq!(all_indexes(&pool).await, 4);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_invalid_index_is_rebuilt(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    ensure_audit_indexes(&mut conn).await.unwrap();
    assert_eq!(valid_indexes(&pool).await, 4);
    // What an interrupted CREATE INDEX CONCURRENTLY leaves behind.
    sqlx::query(
        "UPDATE pg_index SET indisvalid = false
          WHERE indexrelid = 'audit_log_unredacted_subject_idx'::regclass",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(valid_indexes(&pool).await, 3);
    ensure_audit_indexes(&mut conn).await.unwrap();
    assert_eq!(valid_indexes(&pool).await, 4);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_one_pod_builds_the_indexes_at_a_time(pool: PgPool) {
    // Another pod is building: its advisory lock is held.
    let mut other = pool.acquire().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_lock(hashtextextended('oxidocket:audit.redaction-indexes', 0))",
    )
    .execute(&mut *other)
    .await
    .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    ensure_audit_indexes(&mut conn).await.unwrap();
    assert_eq!(all_indexes(&pool).await, 0, "skipped, not built twice");
    sqlx::query(
        "SELECT pg_advisory_unlock(hashtextextended('oxidocket:audit.redaction-indexes', 0))",
    )
    .execute(&mut *other)
    .await
    .unwrap();
    ensure_audit_indexes(&mut conn).await.unwrap();
    assert_eq!(valid_indexes(&pool).await, 4);
}
