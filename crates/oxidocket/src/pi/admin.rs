//! The right to be forgotten: find and erase every stored occurrence of one
//! value, by its blind index.
//!
//! Erasing deletes the `pi_values` rows (crypto-shredding: the original is
//! gone, every text that pointed at it reads `[removed]`), without rewriting
//! any of the texts. It is idempotent.

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// The kind of value a request names, and its blind index. The text must be
/// exactly one value (an email address).
fn lookup(key: &SecretKey, field: &str, text: &str) -> ApiResult<(&'static str, Vec<u8>)> {
    super::search::whole_value(key, text)
        .ok_or_else(|| ApiError::invalid(field, "must be one email address"))
}

/// Where a value is written.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct Occurrence {
    /// The table holding the text (`issues`, `comments`, `issue_history`, ...).
    pub owner_table: String,
    /// The row's id.
    pub owner_id: String,
    /// The column holding the text.
    pub owner_column: String,
    /// Project key, when the text belongs to a project.
    pub project_key: Option<String>,
    /// Issue key, when the text belongs to an issue (its comments and history too).
    pub issue_key: Option<String>,
}

/// The most places [`find`] lists (it still counts them all).
pub const MAX_LISTED: i64 = 500;

/// Every place `email` is written, for review before erasing: the kind
/// found, how many places there are, and the first [`MAX_LISTED`] of them.
pub async fn find(
    conn: &mut PgConnection,
    key: &SecretKey,
    email: &str,
) -> ApiResult<(&'static str, i64, Vec<Occurrence>)> {
    let (kind, bidx) = lookup(key, "email", email)?;
    let rows = sqlx::query_as(
        "SELECT v.owner_table, v.owner_id, v.owner_column, p.key AS project_key,
                CASE WHEN x.id IS NULL THEN NULL ELSE p.key || '-' || x.number END AS issue_key
           FROM pi_values v
           LEFT JOIN comments c ON v.owner_table = 'comments' AND c.id::text = v.owner_id
           LEFT JOIN issue_history h ON v.owner_table = 'issue_history' AND h.id::text = v.owner_id
           LEFT JOIN issues x ON x.id = CASE v.owner_table
                    WHEN 'issues' THEN v.owner_id::uuid
                    WHEN 'comments' THEN c.issue_id
                    WHEN 'issue_history' THEN h.issue_id END
           LEFT JOIN projects p ON p.id = COALESCE(v.project_id, x.project_id)
          WHERE v.value_bidx = $1 AND v.kind = $2
          ORDER BY v.owner_table, v.owner_id, v.owner_column
          LIMIT $3",
    )
    .bind(&bidx)
    .bind(kind)
    .bind(MAX_LISTED)
    .fetch_all(&mut *conn)
    .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pi_values WHERE value_bidx = $1 AND kind = $2")
            .bind(&bidx)
            .bind(kind)
            .fetch_one(&mut *conn)
            .await?;
    Ok((kind, total, rows))
}

/// Delete every stored occurrence of `email`. Returns the kind and how many
/// values were deleted (0 when there are none: erasing twice is fine).
pub async fn erase(
    conn: &mut PgConnection,
    key: &SecretKey,
    email: &str,
) -> ApiResult<(&'static str, u64)> {
    let (kind, bidx) = lookup(key, "email", email)?;
    let deleted = sqlx::query("DELETE FROM pi_values WHERE value_bidx = $1 AND kind = $2")
        .bind(bidx)
        .bind(kind)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    Ok((kind, deleted))
}

/// The ids of the values a row owns (for tests and diagnostics).
pub async fn owned_by(
    conn: &mut PgConnection,
    table: &str,
    id: &str,
    column: &str,
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT id FROM pi_values WHERE owner_table = $1 AND owner_id = $2 AND owner_column = $3
          ORDER BY id",
    )
    .bind(table)
    .bind(id)
    .bind(column)
    .fetch_all(&mut *conn)
    .await
}
