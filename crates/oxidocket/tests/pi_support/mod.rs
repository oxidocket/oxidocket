//! Shared helpers for the personal-information tests (`pi_tokens.rs`,
//! `pi_surfaces.rs`): the distinctive addresses, the raw database scan and a
//! project with an issue that mentions an address everywhere.
#![allow(dead_code, clippy::unwrap_used, clippy::too_many_lines)]

use std::collections::BTreeSet;

use serde_json::{Value, json};
use sqlx::PgPool;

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

/// Every text, jsonb, bytea and array column of every table.
pub async fn schema_columns(pool: &PgPool) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text
           FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name <> '_sqlx_migrations'
            AND data_type IN ('text', 'character varying', 'jsonb', 'json', 'inet', 'bytea', 'ARRAY')
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The `table.column`s whose cells contain `needle` (any case; as text,
/// jsonb or raw bytes).
pub async fn plaintext_hits(pool: &PgPool, needle: &str) -> Vec<String> {
    let mut hits = BTreeSet::new();
    for (table, column, kind) in schema_columns(pool).await {
        let sql = if kind == "bytea" {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE position(convert_to($1, 'UTF8') in \"{column}\") > 0"
            )
        } else {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE \"{column}\"::text ILIKE '%' || $1 || '%'"
            )
        };
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(needle)
            .fetch_one(pool)
            .await
            .unwrap();
        if n > 0 {
            hits.insert(format!("{table}.{column}"));
        }
    }
    hits.into_iter().collect()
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
