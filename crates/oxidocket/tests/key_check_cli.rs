// SPDX-License-Identifier: MPL-2.0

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
