// SPDX-License-Identifier: MPL-2.0

//! The migrations that alter `users` must not stall every query on it behind
//! a long reader: they give up after a few seconds, and the migrate Job
//! retries, instead of freezing sign-in cluster-wide.
#![allow(clippy::unwrap_used)]

use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

use sqlx::{PgPool, migrate::Migrator};

fn migrator_up_to(last: i64) -> Migrator {
    let all = &oxidocket::db::MIGRATOR;
    Migrator {
        migrations: Cow::Owned(all.iter().filter(|m| m.version <= last).cloned().collect()),
        ..Migrator::DEFAULT
    }
}

#[sqlx::test(migrations = false)]
async fn altering_users_gives_up_instead_of_queueing_behind_a_reader(pool: PgPool) {
    migrator_up_to(104).run(&pool).await.unwrap();
    // A long-running reader of `users` (ACCESS SHARE until it ends).
    let mut reader = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *reader).await.unwrap();
    sqlx::query("SELECT count(*) FROM users")
        .execute(&mut *reader)
        .await
        .unwrap();

    let started = Instant::now();
    // A hang is a failure, not a stuck test run.
    let err = tokio::time::timeout(Duration::from_secs(20), migrator_up_to(106).run(&pool))
        .await
        .expect("the migration waited for the lock instead of giving up")
        .unwrap_err();
    let waited = started.elapsed();
    assert!(
        err.to_string().contains("lock timeout") || err.to_string().contains("lock"),
        "{err}"
    );
    assert!(waited < Duration::from_secs(10), "waited {waited:?}");
    // Nothing queued behind the migration: a plain read still goes through.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);

    // Once the reader is gone the same migrate succeeds (what a retried Job does).
    sqlx::query("ROLLBACK").execute(&mut *reader).await.unwrap();
    drop(reader);
    migrator_up_to(106).run(&pool).await.unwrap();
}
