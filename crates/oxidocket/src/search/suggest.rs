//! Autocomplete with values from the database. Values only ever come from
//! projects the caller can see (users are listed to every signed-in user,
//! as `GET /users` does).

use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    issues::VISIBLE,
    oql::suggest::{
        self as pure, Expect, MAX_SUGGESTIONS, Suggestion, SuggestionKind, ValueSource,
    },
    prefix_pattern,
};
use crate::{error::ApiResult, work::issues::like_pattern};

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
        suggestions.extend(values(db, user_id, source, &ctx.prefix).await?);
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
}

/// Values of a field containing `prefix`, those starting with it first.
async fn values(
    db: &PgPool,
    user_id: Uuid,
    source: ValueSource,
    prefix: &str,
) -> ApiResult<Vec<Suggestion>> {
    let sql: String = match source {
        ValueSource::Projects => {
            "SELECT p.key AS label, p.name AS detail FROM projects p
              WHERE project_role_of($1, p.id) IS NOT NULL AND (p.key ILIKE $2 OR p.name ILIKE $2)
              ORDER BY (p.key ILIKE $3 OR p.name ILIKE $3) DESC, p.is_archived, p.key LIMIT $4".to_owned()
        }
        ValueSource::Statuses => {
            "SELECT min(s.name) AS label, 'in ' || string_agg(DISTINCT p.key, ', ') AS detail
               FROM statuses s JOIN projects p ON p.id = s.project_id
              WHERE project_role_of($1, p.id) IS NOT NULL AND s.name ILIKE $2
              GROUP BY lower(s.name)
              ORDER BY bool_or(s.name ILIKE $3) DESC, min(s.position), 1 LIMIT $4".to_owned()
        }
        ValueSource::Types => {
            "SELECT min(t.name) AS label, 'in ' || string_agg(DISTINCT p.key, ', ') AS detail
               FROM issue_types t JOIN projects p ON p.id = t.project_id
              WHERE project_role_of($1, p.id) IS NOT NULL AND t.name ILIKE $2
              GROUP BY lower(t.name)
              ORDER BY bool_or(t.name ILIKE $3) DESC, min(t.position), 1 LIMIT $4".to_owned()
        }
        ValueSource::Users => {
            "SELECT u.username AS label, u.display_name AS detail FROM users u
              WHERE u.is_active AND (u.username ILIKE $2 OR u.display_name ILIKE $2)
                AND $1::uuid IS NOT NULL
              ORDER BY (u.username ILIKE $3 OR u.display_name ILIKE $3) DESC, lower(u.username) LIMIT $4".to_owned()
        }
        ValueSource::Labels => format!(
            "SELECT l.v AS label, count(*) || ' issues' AS detail
               FROM issues i CROSS JOIN LATERAL unnest(i.labels) AS l(v)
              WHERE {VISIBLE} AND l.v ILIKE $2
              GROUP BY l.v
              ORDER BY bool_or(l.v ILIKE $3) DESC, count(*) DESC, l.v LIMIT $4"
        ),
        ValueSource::Issues => format!(
            "SELECT p.key || '-' || i.number AS label, i.summary AS detail
               FROM issues i JOIN projects p ON p.id = i.project_id
              WHERE {VISIBLE} AND (p.key || '-' || i.number ILIKE $3 OR i.summary ILIKE $2)
              ORDER BY (p.key || '-' || i.number ILIKE $3) DESC, i.updated_at DESC LIMIT $4"
        ),
        ValueSource::Ext(sql) => sql.to_owned(),
    };
    let rows: Vec<Labelled> = match source {
        // Contributed queries take ($1 user, $2 pattern) only.
        ValueSource::Ext(_) => {
            sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .bind(user_id)
                .bind(like_pattern(prefix))
                .fetch_all(db)
                .await?
        }
        _ => {
            sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .bind(user_id)
                .bind(like_pattern(prefix))
                .bind(prefix_pattern(prefix))
                .bind(VALUES_LIMIT)
                .fetch_all(db)
                .await?
        }
    };
    Ok(rows
        .into_iter()
        .map(|r| Suggestion::value(&r.label, r.detail))
        .collect())
}
