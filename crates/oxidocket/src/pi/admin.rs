// SPDX-License-Identifier: MPL-2.0

//! The right to be forgotten: find and erase every stored occurrence of one
//! value, by its blind index. For an email address that includes the
//! invitations sent to it.
//!
//! Erasing deletes the `pi_values` rows (crypto-shredding: the original is
//! gone, every text that pointed at it reads `[removed]`), without rewriting
//! any of the texts. It is idempotent.

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;

use crate::{
    crypto::SecretKey,
    email,
    error::{ApiError, ApiResult},
    invitations, users,
};

/// What a request names.
struct Named {
    kind: &'static str,
    /// Its blind index as a value in free text.
    bidx: Vec<u8>,
    /// Its blind index as the address of an account or an invitation.
    address_bidx: [u8; 32],
}

/// The text must be exactly one value (an email address). An address that is
/// never recognized in free text (`sales&co@example.com`) can still have an
/// invitation.
fn lookup(key: &SecretKey, field: &str, text: &str) -> ApiResult<Named> {
    let address = users::canonical_email(text.trim());
    let (kind, bidx) = super::search::whole_value(key, text)
        .or_else(|| {
            let valid = email::address_errors(&address).is_empty();
            let bidx = super::detect::blind_index(key, "email", &address).filter(|_| valid)?;
            Some(("email", bidx.to_vec()))
        })
        .ok_or_else(|| ApiError::invalid(field, "must be one email address"))?;
    Ok(Named {
        kind,
        bidx,
        address_bidx: users::email::blind_index(key, &address),
    })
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
    /// Short id of the page, when the text is its title or body, or that of
    /// one of its versions: `/p/<short id>` leads to it. Its title is not
    /// given, as an administrator may not be allowed to read the page.
    pub page_short_id: Option<String>,
    /// The version of the page the text is in, if it is not the page itself.
    pub page_version: Option<i32>,
    /// `exact`: the text holds this address. `alias`: the text holds an
    /// address written with something glued to it (`ada@example.com.Thanks`,
    /// `連絡先はada@example.com`) that reads as this one but may be another:
    /// check before erasing it.
    #[serde(rename = "match")]
    #[sqlx(rename = "match_kind")]
    pub match_kind: String,
}

/// The most places [`find`] lists (it still counts them all).
pub const MAX_LISTED: i64 = 500;

/// The values that are `$1` (a blind index): `exact` where the value is the
/// address itself, `alias` where it is only known by it.
const HITS: &str = "WITH hits AS (
        SELECT v.id, 'exact' AS match_kind FROM pi_values v
         WHERE v.value_bidx = $1 AND v.kind = $2
        UNION ALL
        SELECT v.id, 'alias' FROM pi_value_aliases a JOIN pi_values v ON v.id = a.value_id
         WHERE a.alias_bidx = $1 AND v.value_bidx <> $1 AND v.kind = $2)";

/// What [`find`] found.
pub struct Found {
    pub kind: &'static str,
    /// Values that are the address.
    pub exact: i64,
    /// Values only known by it (see [`Occurrence::match_kind`]).
    pub aliases: i64,
    /// The first [`MAX_LISTED`] places, exact ones first.
    pub owners: Vec<Occurrence>,
    /// Invitations sent to the address.
    pub invitations: i64,
}

/// Every place `email` is written, for review before erasing: the kind
/// found, how many places there are, and the first [`MAX_LISTED`] of them.
pub async fn find(conn: &mut PgConnection, key: &SecretKey, email: &str) -> ApiResult<Found> {
    let Named {
        kind,
        bidx,
        address_bidx,
    } = lookup(key, "email", email)?;
    let owners = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{HITS}
         SELECT v.owner_table, v.owner_id, v.owner_column, CASE p.kind WHEN 'team' THEN p.key END AS project_key,
                CASE WHEN x.id IS NULL THEN NULL ELSE p.key || '-' || x.number END AS issue_key,
                g.short_id AS page_short_id, gv.version AS page_version, h.match_kind
           FROM hits h
           JOIN pi_values v ON v.id = h.id
           LEFT JOIN comments c ON v.owner_table = 'comments' AND c.id::text = v.owner_id
           LEFT JOIN issue_history ih ON v.owner_table = 'issue_history' AND ih.id::text = v.owner_id
           LEFT JOIN issues x ON x.id = CASE v.owner_table
                    WHEN 'issues' THEN v.owner_id::uuid
                    WHEN 'comments' THEN c.issue_id
                    WHEN 'issue_history' THEN ih.issue_id END
           LEFT JOIN page_versions gv ON v.owner_table = 'page_versions' AND gv.id::text = v.owner_id
           LEFT JOIN pages g ON g.id = CASE v.owner_table
                    WHEN 'pages' THEN v.owner_id::uuid
                    WHEN 'page_versions' THEN gv.page_id END
           LEFT JOIN projects p ON p.id = COALESCE(v.project_id, x.project_id)
          ORDER BY (h.match_kind = 'alias'), v.owner_table, v.owner_id, v.owner_column
          LIMIT $3"
    )))
    .bind(&bidx)
    .bind(kind)
    .bind(MAX_LISTED)
    .fetch_all(&mut *conn)
    .await?;
    let (exact, aliases): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{HITS}
         SELECT count(*) FILTER (WHERE match_kind = 'exact'),
                count(*) FILTER (WHERE match_kind = 'alias')
           FROM hits"
    )))
    .bind(&bidx)
    .bind(kind)
    .fetch_one(&mut *conn)
    .await?;
    let invitations = sqlx::query_scalar("SELECT count(*) FROM invitations WHERE email_bidx = $1")
        .bind(address_bidx.as_slice())
        .fetch_one(&mut *conn)
        .await?;
    Ok(Found {
        kind,
        exact,
        aliases,
        owners,
        invitations,
    })
}

/// What [`erase`] did.
pub struct Erased {
    pub kind: &'static str,
    /// Values that are the address, deleted.
    pub exact: u64,
    /// Values only known by the address, deleted (only when asked for).
    pub aliases: u64,
    /// Values only known by the address, left alone (see [`find`]).
    pub aliases_kept: i64,
    /// Invitations sent to the address, deleted.
    pub invitations: u64,
}

/// Delete the invitations of `email` and every stored value that is it, and
/// with `include_aliases` the values that are only known by it (an address with
/// a word glued to it: it may be a different person's, so they are left unless
/// asked for). Erasing twice is fine.
pub async fn erase(
    conn: &mut PgConnection,
    key: &SecretKey,
    email: &str,
    include_aliases: bool,
) -> ApiResult<Erased> {
    let Named {
        kind,
        bidx,
        address_bidx,
    } = lookup(key, "email", email)?;
    let invitations = invitations::erase(conn, &address_bidx).await?;
    let exact = sqlx::query("DELETE FROM pi_values WHERE value_bidx = $1 AND kind = $2")
        .bind(&bidx)
        .bind(kind)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    // What is left that is only known by the address (the exact values and
    // their alias rows are gone).
    let (aliases, aliases_kept) = if include_aliases {
        let deleted = sqlx::query(
            "DELETE FROM pi_values WHERE kind = $2
                AND id IN (SELECT value_id FROM pi_value_aliases WHERE alias_bidx = $1)",
        )
        .bind(&bidx)
        .bind(kind)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        (deleted, 0)
    } else {
        let kept = sqlx::query_scalar(
            "SELECT count(*) FROM pi_value_aliases a JOIN pi_values v ON v.id = a.value_id
              WHERE a.alias_bidx = $1 AND v.kind = $2",
        )
        .bind(&bidx)
        .bind(kind)
        .fetch_one(&mut *conn)
        .await?;
        (0, kept)
    };
    Ok(Erased {
        kind,
        exact,
        aliases,
        aliases_kept,
        invitations,
    })
}
