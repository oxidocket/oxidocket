// SPDX-License-Identifier: MPL-2.0

//! Shared helpers for the personal-information tests (`pi_tokens.rs`,
//! `pi_surfaces.rs`): the distinctive addresses, the raw database scan and a
//! project with an issue that mentions an address everywhere.
#![allow(dead_code, clippy::unwrap_used, clippy::too_many_lines)]

use serde_json::{Value, json};
use sqlx::PgPool;

pub use crate::scan_support::plaintext_hits;
use crate::{
    common::{TestApp, TestResponse, TestUser},
    work_support::{Team, create_issue, team},
};

/// Every address the tests write. Distinct local parts (and one shared
/// unusual domain) so a raw scan finds any leftover, in any case.
pub const ADA: &str = "Ada.Lovelace.pi7q@zz-pi-test.example";
pub const BOB: &str = "bob.pi7q.second@zz-pi-test.example";

/// The pieces a raw scan looks for: the whole address, its local part, and the
/// domain, each in the original and the lower case.
pub fn needles(address: &str) -> Vec<String> {
    let (local, domain) = address.split_once('@').unwrap();
    let mut out: Vec<String> = [address, local, domain]
        .iter()
        .flat_map(|s| [(*s).to_owned(), s.to_lowercase()])
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Panic unless no column of any table holds any form of `address`.
pub async fn assert_nowhere(pool: &PgPool, address: &str) {
    for needle in needles(address) {
        let hits = plaintext_hits(pool, &needle).await;
        assert!(
            hits.is_empty(),
            "{needle:?} is stored in plaintext in {hits:?}"
        );
    }
}

/// A project `key` with a team and one issue.
pub async fn project_with_issue(app: &TestApp, key: &str, summary: &str) -> (Team, Value) {
    let t = team(app, key).await;
    let issue = create_issue(app, &t.member, key, json!({ "summary": summary })).await;
    (t, issue)
}

/// `GET path` as `user`, expecting 200: the response as text (so a test can
/// look for an address anywhere in it).
pub async fn body_of(app: &TestApp, user: &TestUser, path: &str) -> String {
    let res: TestResponse = app.get(path).token(user).send().await;
    res.assert_status(200);
    res.text()
}

/// Panic if a `pg_dump` of the database (what a backup, a replica or a
/// support engineer would see) contains any form of `address`. Skipped, with a
/// note, where `pg_dump` is not installed or cannot talk to the server.
pub fn assert_dump_clean(pool: &PgPool, addresses: &[&str]) {
    use std::process::Command;
    let Some(url) = std::env::var("DATABASE_URL")
        .ok()
        .and_then(|u| url::Url::parse(&u).ok())
    else {
        return;
    };
    let database = pool
        .connect_options()
        .get_database()
        .unwrap_or("postgres")
        .to_owned();
    let dump = Command::new("pg_dump")
        .args([
            "--no-owner",
            "--format=plain",
            "-h",
            url.host_str().unwrap_or("localhost"),
        ])
        .args([
            "-p",
            &url.port().unwrap_or(5432).to_string(),
            "-U",
            url.username(),
        ])
        .arg(&database)
        .env("PGPASSWORD", url.password().unwrap_or_default())
        .output();
    let dump = match dump {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).to_lowercase(),
        other => {
            eprintln!("pg_dump skipped: {other:?}");
            return;
        }
    };
    assert!(dump.contains("pi_values"), "the dump is of this database");
    for address in addresses {
        for needle in needles(address) {
            assert!(
                !dump.contains(&needle.to_lowercase()),
                "pg_dump holds {needle:?}"
            );
        }
    }
}
