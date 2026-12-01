//! A job that ends while the database is unreachable has its outcome
//! recorded as soon as the database is back, not after its lease expires.

// Test helpers panic on malformed responses by design.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use oxidocket::coord::{jobs, shutdown::Shutdown};
use serde_json::json;
use sqlx::{
    Executor, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};

/// Refuse (or allow again) connections to this test's database, and drop
/// the ones it has: the outage the validator simulated.
async fn outage(admin: &PgPool, db: &str, on: bool) {
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS {}",
            !on
        )))
        .await
        .unwrap();
    if on {
        sqlx::query(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
              WHERE datname = $1 AND pid <> pg_backend_pid()",
        )
        .bind(db)
        .execute(admin)
        .await
        .unwrap();
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_outcome_is_recorded_once_the_database_is_back(
    _: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let db = connect.get_database().unwrap().to_owned();
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(1))
        .connect_with(connect.clone())
        .await
        .unwrap();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(connect.database("postgres"))
        .await
        .unwrap();
    let id = jobs::enqueue(&pool, "test.outage", json!({}), None)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE jobs SET status = 'running', attempts = 1, locked_by = 'w',
                locked_until = now() + interval '300 seconds' WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let job = jobs::get(&pool, id).await.unwrap().unwrap();

    outage(&admin, &db, true).await;
    let recording = tokio::spawn({
        let pool = pool.clone();
        async move {
            let failed: anyhow::Result<serde_json::Value> = Err(anyhow::anyhow!("database down"));
            jobs::record_outcome(&pool, &job, &failed, &Shutdown::default()).await
        }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!recording.is_finished(), "still waiting for the database");
    outage(&admin, &db, false).await;

    tokio::time::timeout(Duration::from_secs(20), recording)
        .await
        .expect("recorded within seconds of the database coming back")
        .unwrap()
        .unwrap();
    let (status, locked_by): (String, Option<String>) =
        sqlx::query_as("SELECT status, locked_by FROM jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), locked_by),
        ("queued", None),
        "retried later, lease released"
    );
}
