// SPDX-License-Identifier: MPL-2.0

//! Run an OQL query: authorization, filter, order and keyset page, then
//! hydrate the issues through `work::issues` (one row mapping for the app).
//!
//! Authorization: the caller's visible projects are resolved first, through
//! the shared `project_role_of` rule, and every statement is restricted to
//! them (`i.project_id = ANY(...)`, see [`Sql::visible`]). With no visible
//! project the search returns nothing without running the query.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sqlx::{PgPool, Postgres, Row as _, postgres::PgRow, query::Query};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    error::{SearchError, SearchResult},
    guard,
    keyset::{self, Cursor, SortValue},
    names,
    oql::{
        OqlError,
        compile::{self, Ctx, Param, Plan, Sql},
        fields::SortType,
    },
};
use crate::{
    api::pagination::{PageParams, encode_cursor},
    error::ApiError,
    work::issues::{self as work_issues, Issue},
};

/// The joins the OQL field table refers to, by alias. Each joins exactly one
/// row per issue (foreign keys on non-null columns, or a LEFT JOIN), so
/// leaving out unused ones never changes the result, only the cost.
const JOINS: &[(&str, &str)] = &[
    ("p", "JOIN projects p ON p.id = i.project_id"),
    ("s", "JOIN statuses s ON s.id = i.status_id"),
    ("t", "JOIN issue_types t ON t.id = i.type_id"),
    ("a", "LEFT JOIN users a ON a.id = i.assignee_id"),
    ("r", "LEFT JOIN users r ON r.id = i.reporter_id"),
    // Sorting by a person: the directory's rank of their display name.
    (
        "an",
        "LEFT JOIN unnest({{rank_ids}}, {{rank_values}}) AS an(uid, rank) ON an.uid = i.assignee_id",
    ),
    (
        "rn",
        "LEFT JOIN unnest({{rank_ids}}, {{rank_values}}) AS rn(uid, rank) ON rn.uid = i.reporter_id",
    ),
];

/// Whether `sql` refers to `alias.` as a whole identifier.
fn uses_alias(sql: &str, alias: &str) -> bool {
    let needle = format!("{alias}.");
    sql.match_indices(&needle).any(|(at, _)| {
        !sql[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// `FROM issues i` plus the joins that `sql` needs.
pub fn from_clause(sql: &str) -> String {
    let mut from = "FROM issues i".to_owned();
    for (alias, join) in JOINS {
        if uses_alias(sql, alias) {
            from.push(' ');
            from.push_str(join);
        }
    }
    from
}

/// Bind compiled parameters, in order.
pub fn bind_all<'q>(
    mut q: Query<'q, Postgres, sqlx::postgres::PgArguments>,
    params: &'q [Param],
) -> Query<'q, Postgres, sqlx::postgres::PgArguments> {
    for p in params {
        q = match p {
            Param::Uuid(v) => q.bind(*v),
            Param::Text(v) => q.bind(v.as_str()),
            Param::Int(v) => q.bind(*v),
            Param::Float(v) => q.bind(*v),
            Param::Timestamp(v) => q.bind(*v),
            Param::Date(v) => q.bind(*v),
            Param::UuidArray(v) => q.bind(v.as_slice()),
            Param::TextArray(v) => q.bind(v.as_slice()),
            Param::IntArray(v) => q.bind(v.as_slice()),
            Param::Bytes(v) => q.bind(v.as_slice()),
        };
    }
    q
}

/// A page of search results: the `Page` shape plus warnings about the query
/// (e.g. an ignored `*`).
#[derive(Debug, Serialize, ToSchema)]
pub struct SearchPage {
    pub items: Vec<Issue>,
    /// Null at the end. With descriptions, a page can have fewer issues than
    /// asked for and still not be the last.
    pub next_cursor: Option<String>,
    /// Parts of the query that work but may not do what you meant.
    pub warnings: Vec<OqlError>,
    /// How many issues match, on the first page only (null on later pages,
    /// or when counting took too long). Only issues you can see are counted.
    pub total: Option<Total>,
    /// How many people's display-name ranks the query bound (zero unless it
    /// sorts by a person): only those in the results, never everyone.
    #[serde(skip)]
    #[schema(ignore)]
    pub ranked_people: usize,
}

/// The number of matches: exact up to [`TOTAL_CAP`], else "at least".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Total {
    pub count: i64,
    /// False when there are more than `count` matches.
    pub exact: bool,
}

/// Counting stops here: beyond it the total is "10,000+".
pub const TOTAL_CAP: i64 = 10_000;
/// How long counting may take (after the page itself is ready).
const TOTAL_TIMEOUT_MS: u32 = 500;

/// What to search for and which page.
pub struct Request<'a> {
    pub oql: &'a str,
    pub page: &'a PageParams,
    /// Bytes of descriptions at most; `None` leaves them out.
    pub descriptions: Option<i64>,
}

/// One page of issues matching `oql`, as `ctx.user_id` may see them.
pub async fn search(db: &PgPool, ctx: &Ctx, req: &Request<'_>) -> SearchResult<SearchPage> {
    let (plan, mut sql) = compile::check(req.oql, ctx).map_err(SearchError::oql)?;
    let limit = req.page.limit();
    let cursor: Option<Cursor> = req.page.after()?;
    let after = match &cursor {
        Some(c) => Some(
            keyset::after(
                &plan.order,
                &plan.order_id,
                &ranks_from_keys(&plan.order, c, ctx),
                &mut sql,
            )
            .ok_or_else(|| {
                ApiError::invalid(
                    "cursor",
                    "malformed cursor, or from a query with another ORDER BY",
                )
            })?,
        ),
        None => None,
    };
    let mut tx = guard::timed(db).await?;
    let scope = guard::scope(&mut tx, ctx.user_id).await?;
    // Names nothing visible has (checked once per search, on its first page).
    let mut warnings = plan.warnings.clone();
    if cursor.is_none() {
        warnings.extend(names::unknown(&mut tx, &scope, &plan.names).await?);
    }
    if scope.is_empty() {
        return Ok(SearchPage {
            items: Vec::new(),
            next_cursor: None,
            warnings,
            total: cursor.is_none().then_some(Total {
                count: 0,
                exact: true,
            }),
            ranked_people: 0,
        });
    }
    let visible = sql.visible(scope.projects.clone());
    if plan.needs_people
        && let Some(people) = ctx.people.as_deref()
    {
        rank_results(&mut tx, &scope, &plan, &visible, &mut sql, people).await?;
    }
    let ranked_people = sql.ranked_people();
    let text = scope.sql(&statement(
        &plan,
        &visible,
        scope.restricted,
        after.as_deref(),
        &mut sql,
        limit,
    ));
    let rows: Vec<PgRow> = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .fetch_all(&mut *tx)
        .await
        .map_err(guard::db_error)?;
    let keys = rows
        .iter()
        .map(|row| sort_values(&plan, row).map(|v| (row.get::<Uuid, _>("id"), v)))
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let ids: Vec<Uuid> = keys
        .iter()
        .take(limit as usize)
        .map(|(id, _)| *id)
        .collect();
    let issues = work_issues::get_many(&mut tx, &ctx.key, &ids, req.descriptions).await?;
    let total = if cursor.is_none() {
        count(&mut tx, &scope, &plan, &visible, &sql).await?
    } else {
        None
    };
    tx.commit().await?;
    // The last one on this page, if there are more.
    let last = if issues.more {
        let last = issues.rows.last();
        last.and_then(|last| keys.iter().find(|(id, _)| *id == last.id))
    } else {
        (keys.len() > limit as usize)
            .then(|| keys.get(limit as usize - 1))
            .flatten()
    };
    let next_cursor = last.map(|(id, values)| {
        let values = keys_from_ranks(&plan.order, values, ctx);
        encode_cursor(&keyset::cursor_of(&plan.order_id, &values, *id))
    });
    Ok(SearchPage {
        items: issues.rows,
        next_cursor,
        warnings,
        total,
        ranked_people,
    })
}

/// Matches per status (statuses of the same name and category in different
/// projects are one), most first.
#[derive(Debug, Serialize, ToSchema)]
pub struct StatusFacet {
    pub name: String,
    pub category: String,
    pub color: String,
    pub count: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StatusFacets {
    pub items: Vec<StatusFacet>,
    /// All matches (the sum of the counts).
    pub total: Total,
}

/// Count a query's matches per status, with the same predicate and
/// visibility guard as [`search`]: only issues the caller can see count.
pub async fn status_facets(db: &PgPool, ctx: &Ctx, oql: &str) -> SearchResult<StatusFacets> {
    let (plan, mut sql) = compile::check(oql, ctx).map_err(SearchError::oql)?;
    let mut tx = guard::timed(db).await?;
    let scope = guard::scope(&mut tx, ctx.user_id).await?;
    if scope.is_empty() {
        return Ok(StatusFacets {
            items: Vec::new(),
            total: Total {
                count: 0,
                exact: true,
            },
        });
    }
    let visible = sql.visible(scope.projects.clone());
    let filter = sql.resolve(plan.predicate.as_deref().unwrap_or("true"));
    let from = from_clause(&format!("{filter} s.name"));
    let filter = guard::visible_first(&visible, &format!("({filter})"), scope.restricted);
    let text = scope.sql(&format!(
        "SELECT min(s.name) AS name, s.category, min(s.color) AS color, count(*) AS n
           {from} WHERE {filter}
          GROUP BY lower(s.name), s.category
          ORDER BY n DESC, name"
    ));
    let rows: Vec<PgRow> = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .fetch_all(&mut *tx)
        .await
        .map_err(guard::db_error)?;
    tx.commit().await?;
    let items = rows
        .iter()
        .map(|r| {
            Ok(StatusFacet {
                name: r.try_get("name")?,
                category: r.try_get("category")?,
                color: r.try_get("color")?,
                count: r.try_get("n")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let count = items.iter().map(|i| i.count).sum();
    Ok(StatusFacets {
        items,
        total: Total { count, exact: true },
    })
}

/// Count the matches (up to [`TOTAL_CAP`] + 1) with the same predicate and
/// visibility guard as the page, so only visible issues are ever counted.
/// Best effort: a count that takes too long gives `None`, not an error.
async fn count(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    scope: &guard::Scope,
    plan: &Plan,
    visible: &str,
    sql: &Sql,
) -> Result<Option<Total>, sqlx::Error> {
    let filter = sql.resolve(plan.predicate.as_deref().unwrap_or("true"));
    let from = from_clause(&filter);
    let filter = guard::visible_first(visible, &format!("({filter})"), scope.restricted);
    let cap = TOTAL_CAP + 1;
    let text = scope.sql(&format!(
        "SELECT count(*) FROM (SELECT 1 {from} WHERE {filter} LIMIT {cap}) matches"
    ));
    sqlx::query("SAVEPOINT total").execute(&mut **tx).await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(TOTAL_TIMEOUT_MS.to_string())
        .execute(&mut **tx)
        .await?;
    let counted = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .fetch_one(&mut **tx)
        .await
        .and_then(|row| row.try_get::<i64, _>(0));
    // The savepoint ends either way; a failed count only loses the total.
    let end = if counted.is_ok() {
        "RELEASE SAVEPOINT total"
    } else {
        "ROLLBACK TO SAVEPOINT total"
    };
    sqlx::query(end).execute(&mut **tx).await?;
    Ok(counted.ok().map(|n| Total {
        count: n.min(TOTAL_CAP),
        exact: n <= TOTAL_CAP,
    }))
}

/// The SQL text of a search page (`limit + 1` rows, to detect more), given
/// the authorization predicate (see [`guard::visible_first`]). Public so tests can `EXPLAIN` exactly what runs.
pub fn statement(
    plan: &Plan,
    visible: &str,
    restricted: bool,
    after: Option<&str>,
    sql: &mut Sql,
    limit: u32,
) -> String {
    let select = keyset::select_list(&plan.order);
    let comma = if select.is_empty() { "" } else { ", " };
    let filter = plan.predicate.as_deref().unwrap_or("true");
    let after = after.unwrap_or("true");
    let order = keyset::order_by(&plan.order);
    let limit = sql.bind(Param::Int(i64::from(limit) + 1));
    let filter = sql.resolve(filter);
    let from = sql.resolve(&from_clause(&format!("{select} {filter} {after}")));
    let filter = guard::visible_first(visible, &format!("({filter}) AND {after}"), restricted);
    format!(
        "SELECT i.id{comma}{select} {from}
          WHERE {filter}
          ORDER BY {order}
          LIMIT {limit}"
    )
}

/// Bind the display-name ranks of the people in the results of a search that
/// sorts by a person, and of nobody else, so the cost follows the results and
/// not the number of users. No ranks are sent while the results are looked at.
async fn rank_results(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    scope: &guard::Scope,
    plan: &Plan,
    visible: &str,
    sql: &mut Sql,
    people: &crate::users::directory::Snapshot,
) -> SearchResult<()> {
    sql.restrict_ranks(people, &std::collections::HashSet::new());
    let filter = sql.resolve(plan.predicate.as_deref().unwrap_or("true"));
    let from = from_clause(&filter);
    let filter = guard::visible_first(visible, &format!("({filter})"), scope.restricted);
    let text = scope.sql(&format!(
        "SELECT DISTINCT i.assignee_id, i.reporter_id {from} WHERE {filter}{}",
        mention_all(&sql.params)
    ));
    let pairs: Vec<PgRow> = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .fetch_all(&mut **tx)
        .await
        .map_err(guard::db_error)?;
    let wanted = pairs
        .iter()
        .flat_map(|r| [r.get::<Option<Uuid>, _>(0), r.get::<Option<Uuid>, _>(1)])
        .flatten()
        .collect();
    sql.restrict_ranks(people, &wanted);
    Ok(())
}

/// ` AND (true OR $n::type IS NULL)` for every bound parameter, so a statement
/// that does not use some of them still gives each its type (an unused one
/// would be taken for text, and its binary value refused).
fn mention_all(params: &[Param]) -> String {
    use std::fmt::Write;
    params
        .iter()
        .enumerate()
        .fold(String::new(), |mut out, (n, p)| {
            let _ = write!(out, " AND (true OR ${}::{} IS NULL)", n + 1, p.cast());
            out
        })
}

/// Whether an order part sorts by a person (see `Sql::rank_people`).
fn sorts_by_person(part: &compile::OrderPart) -> bool {
    part.part.sql.starts_with("an.") || part.part.sql.starts_with("rn.")
}

/// A cursor's person components hold the sort key of the name (text), not a
/// rank: ranks shift whenever anybody signs up or is renamed, and differ
/// between pods whose directories are of different ages. Turn the keys into
/// the ranks of the directory this search runs with, so paging resumes at the
/// same place in the order.
fn ranks_from_keys(order: &[compile::OrderPart], cursor: &Cursor, ctx: &Ctx) -> Cursor {
    let mut cursor = cursor.clone();
    let Some(people) = ctx.people.as_deref() else {
        return cursor;
    };
    for (n, part) in order.iter().enumerate() {
        if sorts_by_person(part)
            && let Some(key) = cursor.k.get(n).and_then(|v| v.as_str())
        {
            cursor.k[n] = serde_json::Value::from(people.display_ranks().rank_for(key));
        }
    }
    cursor
}

/// The inverse of [`ranks_from_keys`], for the cursor of the next page.
fn keys_from_ranks(
    order: &[compile::OrderPart],
    values: &[SortValue],
    ctx: &Ctx,
) -> Vec<SortValue> {
    values
        .iter()
        .zip(order)
        .map(|(value, part)| match (value, ctx.people.as_deref()) {
            (SortValue::Int(rank), Some(people)) if sorts_by_person(part) => people
                .display_ranks()
                .key_of(*rank)
                .map_or(SortValue::Null, |key| SortValue::Text(key.to_owned())),
            _ => value.clone(),
        })
        .collect()
}

/// Read the order components back from a result row.
fn sort_values(plan: &Plan, row: &PgRow) -> Result<Vec<SortValue>, sqlx::Error> {
    plan.order
        .iter()
        .enumerate()
        .map(|(n, o)| {
            let col = format!("k{n}");
            let col = col.as_str();
            Ok(match o.part.ty {
                SortType::Text => row.try_get::<Option<String>, _>(col)?.map(SortValue::Text),
                SortType::Int => row.try_get::<Option<i64>, _>(col)?.map(SortValue::Int),
                SortType::Float => row.try_get::<Option<f64>, _>(col)?.map(SortValue::Float),
                SortType::Timestamp => row
                    .try_get::<Option<DateTime<Utc>>, _>(col)?
                    .map(SortValue::Timestamp),
                SortType::Date => row
                    .try_get::<Option<NaiveDate>, _>(col)?
                    .map(SortValue::Date),
            }
            .unwrap_or(SortValue::Null))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_only_the_aliases_in_use() {
        assert_eq!(
            from_clause("(i.created_at) AS k0 true true"),
            "FROM issues i"
        );
        let from = from_clause("lower(s.name) = $2 AND vp.id AND w.user_id AND (a.display_name)");
        assert!(
            from.contains("JOIN statuses s") && from.contains("JOIN users a"),
            "{from}"
        );
        assert!(!from.contains("projects p"), "vp. is not p.: {from}");
        assert!(!from.contains("users r"), "{from}");
    }
}
