// SPDX-License-Identifier: MPL-2.0

//! The raw-database scan shared by the encryption tests: look at every cell
//! of every text, jsonb, bytea and array column (not the API) for a value.
#![allow(dead_code, clippy::unwrap_used)]

use sqlx::PgPool;

/// Every column that can hold text: `(table, column, data type)`.
pub async fn schema_columns(pool: &PgPool) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text
           FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name <> '_sqlx_migrations'
            AND data_type IN ('text', 'character varying', 'jsonb', 'json', 'inet', 'bytea', 'ARRAY', 'tsvector')
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// What a scan does with a column.
pub enum Scan {
    /// Look at every row.
    All,
    /// Skip the column.
    Skip,
    /// Only rows matching this SQL condition (written by the test, never input).
    Where(&'static str),
}

/// The `table.column`s with a cell that contains `needle` (in the original
/// and the lower case; as text, jsonb or raw bytes), where `scan` says how to
/// treat each column.
pub async fn plaintext_hits_in(
    pool: &PgPool,
    needle: &str,
    scan: impl Fn(&str, &str) -> Scan,
) -> Vec<String> {
    let mut hits = Vec::new();
    for (table, column, kind) in schema_columns(pool).await {
        let condition = match scan(&table, &column) {
            Scan::Skip => continue,
            Scan::All => "",
            Scan::Where(c) => c,
        };
        // Identifiers come from the catalog, never from input.
        let sql = if kind == "bytea" {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE position(convert_to($1, 'UTF8') in \"{column}\") > 0 {condition}"
            )
        } else {
            format!(
                "SELECT count(*) FROM \"{table}\" WHERE \"{column}\"::text ILIKE '%' || $1 || '%' {condition}"
            )
        };
        let mut n = 0;
        for candidate in [needle.to_owned(), needle.to_lowercase()] {
            n += sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql.clone()))
                .bind(candidate)
                .fetch_one(pool)
                .await
                .unwrap();
        }
        if n > 0 {
            hits.push(format!("{table}.{column}"));
        }
    }
    hits
}

/// [`plaintext_hits_in`] over every column.
pub async fn plaintext_hits(pool: &PgPool, needle: &str) -> Vec<String> {
    plaintext_hits_in(pool, needle, |_, _| Scan::All).await
}
