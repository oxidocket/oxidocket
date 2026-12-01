//! Run an OQL query: authorization, filter, order and keyset page, then
//! hydrate the issues through `work::issues` (one row mapping for the app).

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgPool, Postgres, Row as _, postgres::PgRow, query::Query};
use uuid::Uuid;

use super::{
    keyset::{self, Cursor, SortValue},
    oql::{
        OqlError,
        compile::{self, Ctx, Param, Plan, Sql},
        fields::SortType,
    },
};
use crate::{
    api::pagination::{Page, PageParams, encode_cursor},
    error::{ApiError, ApiResult},
    work::issues::{self as work_issues, Issue},
};

/// The authorization rule every search query is combined with (AND): the issue's
/// project is visible to the caller (`$1`), by the one shared definition.
pub const VISIBLE: &str = "i.project_id IN (SELECT vp.id FROM projects vp WHERE project_role_of($1::uuid, vp.id) IS NOT NULL)";

/// The joins the OQL field table refers to (aliases p, s, t, a, r).
pub const FROM: &str = "FROM issues i
    JOIN projects p ON p.id = i.project_id
    JOIN statuses s ON s.id = i.status_id
    JOIN issue_types t ON t.id = i.type_id
    LEFT JOIN users a ON a.id = i.assignee_id
    LEFT JOIN users r ON r.id = i.reporter_id";

/// A query may run at most this long before it is cancelled.
const STATEMENT_TIMEOUT_MS: i64 = 5_000;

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
        };
    }
    q
}

/// An OQL problem as a 422 on the `oql` field (position and hint in the message).
pub fn invalid(e: &OqlError) -> ApiError {
    ApiError::invalid("oql", e.to_string())
}

/// What to search for and which page.
pub struct Request<'a> {
    pub oql: &'a str,
    pub page: &'a PageParams,
    pub include_description: bool,
}

/// One page of issues matching `oql`, as `ctx.user_id` may see them.
pub async fn search(db: &PgPool, ctx: &Ctx, req: &Request<'_>) -> ApiResult<Page<Issue>> {
    let (plan, mut sql) = compile::check(req.oql, ctx).map_err(|e| invalid(&e))?;
    let limit = req.page.limit();
    let cursor: Option<Cursor> = req.page.after()?;
    let after = match &cursor {
        Some(c) => Some(
            keyset::after(&plan.order, &plan.order_id, c, &mut sql).ok_or_else(|| {
                ApiError::invalid(
                    "cursor",
                    "malformed cursor, or from a query with another ORDER BY",
                )
            })?,
        ),
        None => None,
    };
    let text = statement(&plan, after.as_deref(), &mut sql, limit);
    let mut tx = db.begin().await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(STATEMENT_TIMEOUT_MS.to_string())
        .execute(&mut *tx)
        .await?;
    let rows: Vec<PgRow> = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .fetch_all(&mut *tx)
        .await
        .map_err(timeout_error)?;
    let keys = rows
        .iter()
        .map(|row| sort_values(&plan, row).map(|v| (row.get::<Uuid, _>("id"), v)))
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let ids: Vec<Uuid> = keys
        .iter()
        .take(limit as usize)
        .map(|(id, _)| *id)
        .collect();
    let mut issues = work_issues::get_many(&mut *tx, &ids).await?;
    tx.commit().await?;
    if !req.include_description {
        for i in &mut issues {
            i.description = None;
        }
    }
    let next_cursor = (keys.len() > limit as usize)
        .then(|| keys.get(limit as usize - 1))
        .flatten()
        .map(|(id, values)| encode_cursor(&keyset::cursor_of(&plan.order_id, values, *id)));
    Ok(Page {
        items: issues,
        next_cursor,
    })
}

/// The SQL text of a search page (`limit + 1` rows, to detect more). Public
/// so tests can `EXPLAIN` exactly what runs.
pub fn statement(plan: &Plan, after: Option<&str>, sql: &mut Sql, limit: u32) -> String {
    let select = keyset::select_list(&plan.order);
    let comma = if select.is_empty() { "" } else { ", " };
    let filter = plan.predicate.as_deref().unwrap_or("true");
    let after = after.unwrap_or("true");
    let order = keyset::order_by(&plan.order);
    let limit = sql.bind(Param::Int(i64::from(limit) + 1));
    format!(
        "SELECT i.id{comma}{select} {FROM}
          WHERE {VISIBLE}
            AND ({filter})
            AND {after}
          ORDER BY {order}
          LIMIT {limit}"
    )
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

/// A cancelled (too slow) query is the client's problem to narrow down.
fn timeout_error(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(db) = &e
        && db.code().as_deref() == Some("57014")
    {
        return ApiError::invalid(
            "oql",
            "the query took too long; narrow it down (e.g. by project) and try again",
        );
    }
    e.into()
}
