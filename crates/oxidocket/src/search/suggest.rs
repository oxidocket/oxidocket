// SPDX-License-Identifier: MPL-2.0

//! Autocomplete with values from the database. Values only ever come from
//! projects the caller can see (users are listed to every signed-in user,
//! as `GET /users` does).

use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    guard,
    oql::suggest::{
        self as pure, Expect, MAX_SUGGESTIONS, Suggestion, SuggestionKind, ValueSource,
    },
    prefix_pattern,
};
use crate::{error::ApiResult, users::directory::People, work::issues::like_pattern};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Context {
    Field,
    Operator,
    Value,
    Keyword,
    SortField,
    /// Nothing sensible can follow (e.g. after an unknown field).
    None,
}

/// The character range a suggestion replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Suggestions {
    pub context: Context,
    /// The field whose operator or value is being typed.
    pub field: Option<String>,
    /// What has been typed of the current token.
    pub prefix: String,
    pub replace: Range,
    /// Best first.
    pub suggestions: Vec<Suggestion>,
}

const VALUES_LIMIT: i64 = 15;

pub async fn suggest(
    db: &PgPool,
    people: People<'_>,
    user_id: Uuid,
    oql: &str,
    cursor: usize,
) -> ApiResult<Suggestions> {
    let ctx = pure::analyze(oql, cursor);
    let mut suggestions = pure::static_suggestions(&ctx);
    let (context, field) = match &ctx.expect {
        Expect::Field => (Context::Field, None),
        Expect::Operator(f) => (Context::Operator, Some(f.name)),
        Expect::Value(f) => (Context::Value, Some(f.name)),
        Expect::Keywords(_) => (Context::Keyword, None),
        Expect::SortField => (Context::SortField, None),
        Expect::Nothing => (Context::None, None),
    };
    if let Expect::Value(f) = &ctx.expect
        && let Some(source) = pure::value_source(f)
    {
        // Functions (`me()`), then the field's values, then `EMPTY`.
        let keywords: Vec<Suggestion> = suggestions
            .extract_if(.., |s| s.kind == SuggestionKind::Keyword)
            .collect();
        let mut tx = guard::timed(db).await?;
        let scope = guard::scope(&mut tx, user_id).await?;
        suggestions.extend(values(&mut tx, people, user_id, &scope, source, &ctx.prefix).await?);
        tx.commit().await?;
        suggestions.extend(keywords);
        suggestions.truncate(MAX_SUGGESTIONS);
    }
    Ok(Suggestions {
        context,
        field: field.map(str::to_owned),
        prefix: ctx.prefix,
        replace: Range {
            start: ctx.start,
            end: ctx.end,
        },
        suggestions,
    })
}

#[derive(sqlx::FromRow)]
struct Labelled {
    label: String,
    detail: Option<String>,
    /// The issue, for suggestions whose detail is its summary.
    #[sqlx(default)]
    issue_id: Option<Uuid>,
}

/// Values of a field containing `prefix` from the `visible` projects, those
/// starting with it first; values are only ever compared for rows of visible
/// projects (see [`guard::visible_first`]). Parameters: `$1` caller, `$2` anywhere pattern,
/// `$3` prefix pattern, `$4` limit, `$5` visible project ids.
async fn values(
    conn: &mut PgConnection,
    people: People<'_>,
    user_id: Uuid,
    scope: &guard::Scope,
    source: ValueSource,
    prefix: &str,
) -> ApiResult<Vec<Suggestion>> {
    let sql: String = match source {
        ValueSource::Projects => "SELECT p.key AS label, p.name AS detail FROM projects p
              WHERE p.id = ANY($5)
                AND CASE WHEN p.id = ANY($5) THEN p.key ILIKE $2 OR p.name ILIKE $2 ELSE false END
              ORDER BY (p.key ILIKE $3 OR p.name ILIKE $3) DESC, p.is_archived, p.key LIMIT $4"
            .to_owned(),
        ValueSource::Statuses => {
            "SELECT min(s.name) AS label, 'in ' || string_agg(DISTINCT p.key, ', ') AS detail
               FROM statuses s JOIN projects p ON p.id = s.project_id
              WHERE s.project_id = ANY($5)
                AND CASE WHEN s.project_id = ANY($5) THEN s.name ILIKE $2 ELSE false END
              GROUP BY lower(s.name)
              ORDER BY bool_or(s.name ILIKE $3) DESC, min(s.position), 1 LIMIT $4"
                .to_owned()
        }
        ValueSource::Types => {
            "SELECT min(t.name) AS label, 'in ' || string_agg(DISTINCT p.key, ', ') AS detail
               FROM issue_types t JOIN projects p ON p.id = t.project_id
              WHERE t.project_id = ANY($5)
                AND CASE WHEN t.project_id = ANY($5) THEN t.name ILIKE $2 ELSE false END
              GROUP BY lower(t.name)
              ORDER BY bool_or(t.name ILIKE $3) DESC, min(t.position), 1 LIMIT $4"
                .to_owned()
        }
        ValueSource::Users => {
            // Names are encrypted: the per-pod directory finds and orders
            // them, the database only says who is active.
            let ids = people.snapshot(&mut *conn).await?.suggest_users(prefix);
            let found =
                crate::users::active_in_order(&mut *conn, people.key, &ids, VALUES_LIMIT).await?;
            return Ok(found
                .into_iter()
                .map(|u| Suggestion::value(&u.username, Some(u.display_name)))
                .collect());
        }
        ValueSource::Labels => "SELECT l.v AS label,
                    CASE count(*) WHEN 1 THEN '1 issue' ELSE count(*) || ' issues' END AS detail
               FROM issues i CROSS JOIN LATERAL unnest(i.labels) AS l(v)
              WHERE i.project_id = ANY($5)
                AND CASE WHEN i.project_id = ANY($5) THEN l.v ILIKE $2 ELSE false END
              GROUP BY l.v
              ORDER BY bool_or(l.v ILIKE $3) DESC, count(*) DESC, l.v LIMIT $4"
            .to_owned(),
        ValueSource::Issues => {
            "SELECT p.key || '-' || i.number AS label, i.summary AS detail, i.id AS issue_id
               FROM issues i JOIN projects p ON p.id = i.project_id
              WHERE i.project_id = ANY($5)
                AND CASE WHEN i.project_id = ANY($5)
                         THEN p.key || '-' || i.number ILIKE $3 OR i.summary ILIKE $2 ELSE false END
              ORDER BY (p.key || '-' || i.number ILIKE $3) DESC, i.updated_at DESC LIMIT $4"
                .to_owned()
        }
        // Contributed values: generated here so the visibility guard always
        // applies (see `oql::ext`).
        ValueSource::Ext(e) => format!(
            "SELECT {label} AS label, {detail} AS detail FROM {from}
              WHERE {project} = ANY($5) AND $1::uuid IS NOT NULL
                AND CASE WHEN {project} = ANY($5) THEN {label} ILIKE $2 ELSE false END
              ORDER BY ({label} ILIKE $3) DESC, {order} LIMIT $4",
            label = e.label,
            detail = e.detail,
            from = e.from,
            project = e.project,
            order = e.order,
        ),
    };
    let query = sqlx::query_as(sqlx::AssertSqlSafe(scope.sql(&sql)))
        .bind(user_id)
        .bind(like_pattern(prefix))
        .bind(prefix_pattern(prefix))
        .bind(VALUES_LIMIT)
        .bind(&scope.projects);
    let mut rows: Vec<Labelled> = query.fetch_all(&mut *conn).await.map_err(guard::db_error)?;
    // An issue's summary is stored tokenised (`crate::pi`).
    let mut batch = crate::pi::Batch::new();
    for r in &mut rows {
        if let Some(id) = r.issue_id {
            batch.opt(
                crate::work::issues::text_owner(id, "summary"),
                &mut r.detail,
            );
        }
    }
    batch.resolve(conn, people.key).await?;
    Ok(rows
        .into_iter()
        .map(|r| Suggestion::value(&r.label, r.detail))
        .collect())
}
