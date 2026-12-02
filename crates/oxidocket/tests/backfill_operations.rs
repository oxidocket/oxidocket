//! How the startup data step behaves in operation: on a one-connection pool,
//! without redoing DDL on every start, without queueing behind long
//! transactions, and cleaning what old pods write during a rolling deploy.
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

use std::time::Duration;

use oxidocket::{crypto::SecretKey, db, users::backfill};
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

fn key() -> SecretKey {
    SecretKey::from_bytes([7; 32])
}

/// The same database through a pool that has exactly one connection.
async fn single_connection(pool: &PgPool) -> PgPool {
    PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(3))
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap()
}

/// Advisory locks of the backfill in this database: not other tests' (the
/// sqlx migrator takes its own advisory lock, in a database of its own).
async fn backfill_locks(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_locks
          WHERE locktype = 'advisory'
            AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
            AND ((classid::bigint << 32) | objid::bigint)
                = hashtextextended('oxidocket:users.email.backfill', 0)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn plaintext_user(pool: &PgPool, name: &str, email: &str) {
    sqlx::query("INSERT INTO users (id, username, display_name, email) VALUES ($1, $2, $2, $3)")
        .bind(Uuid::now_v7())
        .bind(name)
        .bind(email)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn one_database_connection_is_enough(pool: PgPool) {
    let one = single_connection(&pool).await;
    for i in 0..3 {
        plaintext_user(&one, &format!("u{i}"), &format!("u{i}@example.com")).await;
    }
    // Encrypting, then the already-done case that every later start takes.
    assert_eq!(backfill::run(&one, &key()).await.unwrap(), 3);
    assert_eq!(backfill::run(&one, &key()).await.unwrap(), 0);
    db::prepare(&one, &key()).await.unwrap();
    // The lock is not left behind on the connection the pool hands out next.
    assert_eq!(backfill_locks(&one).await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_run_still_releases_the_lock(pool: PgPool) {
    let one = single_connection(&pool).await;
    plaintext_user(&one, "a", "x@bücher.example").await;
    plaintext_user(&one, "b", "x@xn--bcher-kva.example").await;
    assert!(backfill::run(&one, &key()).await.is_err());
    assert_eq!(backfill_locks(&one).await, 0);
    sqlx::query(
        "UPDATE users SET email = NULL WHERE id = (SELECT id FROM users ORDER BY id DESC LIMIT 1)",
    )
    .execute(&one)
    .await
    .unwrap();
    backfill::run(&one, &key()).await.unwrap();
}

/// An old pod's failed login by email writes `name:<address>` again.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn plaintext_limiter_keys_written_by_old_pods_are_purged_at_every_start(pool: PgPool) {
    backfill::run(&pool, &key()).await.unwrap();
    for k in [
        "name:old.pod@example.com",
        "name:email:abc123",
        "name:plainusername",
        "user:x",
    ] {
        sqlx::query("INSERT INTO login_attempts (kind, key) VALUES ('login', $1)")
            .bind(k)
            .execute(&pool)
            .await
            .unwrap();
    }
    backfill::run(&pool, &key()).await.unwrap();
    let mut left: Vec<String> = sqlx::query_scalar("SELECT key FROM login_attempts ORDER BY key")
        .fetch_all(&pool)
        .await
        .unwrap();
    left.sort();
    // A typed name is converted in place to its keyed digest (so the limit it
    // counts towards survives); the legacy `name:email:` digest, which this
    // code cannot compute, goes.
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(left.contains(&"user:x".to_owned()), "{left:?}");
    assert_eq!(
        left.iter().filter(|k| k.starts_with("name:h1:")).count(),
        2,
        "{left:?}"
    );
}

/// Once the guards are validated a start does no DDL: it must not wait for
/// (or block) anything that holds a conflicting table lock.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_finished_backfill_does_no_ddl_on_later_starts(pool: PgPool) {
    backfill::run(&pool, &key()).await.unwrap();
    // A long transaction that conflicts with VALIDATE CONSTRAINT / ALTER TABLE.
    let mut holder = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *holder).await.unwrap();
    sqlx::query("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let other = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let run = tokio::time::timeout(Duration::from_secs(3), backfill::run(&other, &key())).await;
    sqlx::query("ROLLBACK").execute(&mut *holder).await.unwrap();
    assert_eq!(run.expect("did not queue behind the lock").unwrap(), 0);
}

/// Adding the guard waits for a lock only briefly, retries, and then fails
/// instead of queueing behind a long transaction (and, behind it, every other
/// query on `users`).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn adding_the_guard_gives_up_instead_of_blocking_users(pool: PgPool) {
    let mut holder = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *holder).await.unwrap();
    sqlx::query("SELECT count(*) FROM users")
        .execute(&mut *holder)
        .await
        .unwrap(); // ACCESS SHARE until the transaction ends
    let mut conn = pool.acquire().await.unwrap();
    let started = std::time::Instant::now();
    let err = backfill::add_guard(
        &mut conn,
        "users_email_plaintext_cleared",
        "email",
        Duration::from_millis(100),
        3,
    )
    .await
    .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(format!("{err:#}").contains("lock"), "{err:#}");
    // Others were never queued behind it: a plain read still goes through.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(n, 0);
    sqlx::query("ROLLBACK").execute(&mut *holder).await.unwrap();
    backfill::add_guard(
        &mut conn,
        "users_email_plaintext_cleared",
        "email",
        Duration::from_millis(100),
        3,
    )
    .await
    .unwrap();
}

/// The hourly housekeeping runs the rollout cleanup (tested with a short period).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_hourly_housekeeping_cleans_rollout_leftovers(pool: PgPool) {
    sqlx::query(
        "INSERT INTO login_attempts (kind, key) VALUES ('login', 'name:old.pod@example.com')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let job = oxidocket::bootstrap::spawn_housekeeping_every(
        pool.clone(),
        key(),
        Duration::from_millis(100),
    );
    let mut left: i64 = 1;
    for _ in 0..50 {
        left = sqlx::query_scalar("SELECT count(*) FROM login_attempts WHERE key LIKE '%@%'")
            .fetch_one(&pool)
            .await
            .unwrap();
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    job.abort();
    assert_eq!(left, 0, "the periodic job did not clean up");
}
