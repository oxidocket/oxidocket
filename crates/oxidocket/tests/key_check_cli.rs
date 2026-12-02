//! The key check runs from the real commands, including the paths that skip
//! migrations (the Helm app pods).
#![allow(clippy::unwrap_used)]

use base64::{Engine, engine::general_purpose::STANDARD};
use oxidocket::{crypto::SecretKey, db};
use sqlx::PgPool;

fn url_of(pool: &PgPool) -> String {
    let base = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let name = pool.connect_options().get_database().unwrap().to_owned();
    let (head, _) = base.rsplit_once('/').unwrap();
    format!("{head}/{name}")
}

fn run(args: &[&str], url: &str, key: &str, skip_migrations: bool) -> std::process::Output {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_oxidocket"));
    cmd.args(args)
        .env("OXIDOCKET_DATABASE_URL", url)
        .env("OXIDOCKET_SECRET_KEY", key)
        .env("OXIDOCKET_ADMIN_PASSWORD", "long enough pass")
        .env("OXIDOCKET_LISTEN", "127.0.0.1:0")
        .env("OXIDOCKET_LOG_FORMAT", "pretty");
    if skip_migrations {
        cmd.env("OXIDOCKET_SKIP_MIGRATIONS", "1");
    }
    cmd.output().unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn commands_refuse_a_different_key_even_when_migrations_are_skipped(pool: PgPool) {
    let right = STANDARD.encode([3u8; 32]);
    let wrong = STANDARD.encode([4u8; 32]);
    let url = url_of(&pool);
    db::verify_key(&pool, &SecretKey::from_bytes([3; 32]))
        .await
        .unwrap();

    for (args, skip) in [
        (vec!["create-admin", "root"], true),
        (vec!["create-admin", "root"], false),
        (vec!["migrate"], false),
        (vec!["serve"], true),
        (vec!["serve"], false),
    ] {
        let out = run(&args, &url, &wrong, skip);
        assert!(!out.status.success(), "{args:?} skip={skip}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("not the key this database was first used with"),
            "{args:?} skip={skip}: {stderr}"
        );
    }
    let nobody: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(nobody, 0, "nothing was written under the wrong key");

    // The right key starts (create-admin returns).
    let ok = run(&["create-admin", "root"], &url, &right, true);
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

/// What an old pod writes during a rolling deploy: plaintext limiter keys,
/// unsealed archives, raw subjects and addresses in recent audit entries.
async fn seed_leftovers(pool: &PgPool) {
    sqlx::query(
        "INSERT INTO login_attempts (kind, key) VALUES ('login', 'name:old.pod@example.com')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_log (action, target_type, target_id, data) VALUES
           ('user.sso_linked', 'user', 'a', '{\"subject\": \"leftover.link@corp.example\"}'),
           ('user.sso_unlinked', 'user', 'b', '{\"subject\": \"cn=Left Over,dc=x\"}'),
           ('auth.sso_refused', 'auth_provider', 'c', '{\"subject\": \"leftover.refused@corp.example\"}'),
           ('user.update', 'user', 'd', '{\"changes\": {\"email\": \"leftover.edit@corp.example\"}}'),
           ('user.update', 'user', 'e', '{\"changes\": {\"email\": \"changed\"}}'),
           ('auth.sso_refused', 'auth_provider', 'f', '{\"subject\": \"opaque-subject-1\"}'),
           ('user.sso_linked', 'user', 'g', '{\"subject\": \"leftover.week-old@corp.example\"}')",
    )
    .execute(pool)
    .await
    .unwrap();
    // Written by an old pod some minutes ago, and (g) more than a week ago: a
    // rollback can be long.
    sqlx::query("UPDATE audit_log SET at = now() - interval '10 minutes' WHERE target_id IN ('a', 'b', 'c', 'd', 'e', 'f')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE audit_log SET at = now() - interval '8 days' WHERE target_id = 'g'")
        .execute(pool)
        .await
        .unwrap();
    let owner = uuid::Uuid::now_v7();
    sqlx::query("INSERT INTO users (id, username, display_name) VALUES ($1, $1::text, 'o')")
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
    let archive = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO portability_archives (id, kind, scope, created_by, filename, expires_at)
         VALUES ($1, 'export', 'instance', $2, 'x', now() + interval '1 hour')",
    )
    .bind(archive)
    .bind(owner)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO portability_chunks (archive_id, seq, data) VALUES ($1, 0, 'plain zstd-ish bytes')")
        .bind(archive)
        .execute(pool)
        .await
        .unwrap();
}

async fn leftovers(pool: &PgPool) -> (i64, i64, i64) {
    let archives = sqlx::query_scalar("SELECT count(*) FROM portability_archives")
        .fetch_one(pool)
        .await
        .unwrap();
    let limiter = sqlx::query_scalar("SELECT count(*) FROM login_attempts WHERE key LIKE '%@%'")
        .fetch_one(pool)
        .await
        .unwrap();
    let audit = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE data::text ILIKE '%leftover.%' OR data::text ILIKE '%left over%'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (archives, limiter, audit)
}

/// Helm app pods skip migrations: they still clean what old pods leave.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_start_that_skips_migrations_still_cleans_rollout_leftovers(pool: PgPool) {
    let key = STANDARD.encode([3u8; 32]);
    db::verify_key(&pool, &SecretKey::from_bytes([3; 32]))
        .await
        .unwrap();
    seed_leftovers(&pool).await;
    assert_eq!(leftovers(&pool).await, (1, 1, 5));
    let out = run(&["create-admin", "root"], &url_of(&pool), &key, true);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(leftovers(&pool).await, (0, 0, 0));
    // Entries that never held a person are untouched.
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE data::text LIKE '%opaque-subject-1%' OR data::text LIKE '%\"changed\"%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // The opaque subject, the already redacted edit and the redacted address edit.
    assert_eq!(kept, 3);
}

/// The same cleaning runs through the startup data step itself (`prepare`) and
/// the hourly housekeeping.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn prepare_and_housekeeping_clean_rollout_leftovers(pool: PgPool) {
    let key = SecretKey::from_bytes([3; 32]);
    seed_leftovers(&pool).await;
    db::prepare(&pool, &key).await.unwrap();
    assert_eq!(leftovers(&pool).await, (0, 0, 0));
    seed_leftovers(&pool).await;
    oxidocket::bootstrap::housekeeping_once(&pool)
        .await
        .unwrap();
    assert_eq!(leftovers(&pool).await, (0, 0, 0));
}

/// A failed cleanup is logged: it never keeps a pod from starting (the key
/// check is the fatal part, and the hourly housekeeping retries).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failing_cleanup_does_not_stop_a_start_that_skips_migrations(pool: PgPool) {
    sqlx::query("DROP TABLE login_attempts")
        .execute(&pool)
        .await
        .unwrap();
    let key = STANDARD.encode([3u8; 32]);
    let out = run(&["create-admin", "root"], &url_of(&pool), &key, true);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let logs = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(logs.contains("cleaning rollout leftovers failed"), "{logs}");
}

/// Redaction goes by a stored high-water mark, not a time window: nothing an
/// old pod wrote is missed however long the rollback lasted, and a run only
/// reads what is new.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn audit_redaction_covers_all_history_once_and_then_only_new_rows(pool: PgPool) {
    seed_leftovers(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    oxidocket::users::backfill::redact_new_audit_entries(&mut conn)
        .await
        .unwrap();
    assert_eq!(leftovers(&pool).await.2, 0, "including the 8 days old row");
    // A row written after the mark but not yet five minutes old is left for a
    // later run (it may still belong to a transaction that has not committed).
    sqlx::query(r#"INSERT INTO audit_log (action, target_type, target_id, data) VALUES ('user.sso_linked', 'user', 'h', '{"subject": "leftover.fresh@corp.example"}')"#)
        .execute(&pool)
        .await
        .unwrap();
    oxidocket::users::backfill::redact_new_audit_entries(&mut conn)
        .await
        .unwrap();
    assert_eq!(leftovers(&pool).await.2, 1);
    sqlx::query("UPDATE audit_log SET at = now() - interval '10 minutes' WHERE target_id = 'h'")
        .execute(&pool)
        .await
        .unwrap();
    oxidocket::users::backfill::redact_new_audit_entries(&mut conn)
        .await
        .unwrap();
    assert_eq!(leftovers(&pool).await.2, 0);
}
