//! Global quick search for the command palette: issues (exact key first,
//! then text matches ranked by where and how well they match) and projects.
//!
//! Text matching uses `ILIKE` on summary and description, which the `pg_trgm`
//! GIN indexes (migration 0301) serve. Each kind of hit is its own branch of
//! a `UNION`, so the planner can use the issue-key index and the trigram
//! indexes instead of scanning every issue.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    guard,
    issues::bind_all,
    oql::compile::{Param, Sql, text_match},
    prefix_pattern,
};
use crate::{
    error::ApiResult,
    work::{access::parse_issue_key, issues as work_issues, issues::Issue, issues::like_pattern},
};

/// Shortest query that searches text (trigrams need three characters).
pub const MIN_TEXT_LEN: usize = 3;
const MAX_QUERY_LEN: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Matched {
    /// The query is the issue's key (or its number).
    Key,
    Summary,
    Description,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct IssueHit {
    /// The issue, in the slim list shape (no description).
    pub issue: Issue,
    pub matched: Matched,
    /// Higher is better; only meaningful within one response.
    pub score: f64,
}

#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct ProjectHit {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub is_archived: bool,
    pub score: f64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct QuickResults {
    pub query: String,
    /// Best first.
    pub issues: Vec<IssueHit>,
    /// Best first.
    pub projects: Vec<ProjectHit>,
}

#[derive(sqlx::FromRow)]
struct Scored {
    id: Uuid,
    score: f64,
    matched: String,
}

/// Search issues and projects visible to `user_id`.
pub async fn search(db: &PgPool, user_id: Uuid, q: &str, limit: u32) -> ApiResult<QuickResults> {
    let q: String = q.trim().chars().take(MAX_QUERY_LEN).collect();
    if q.is_empty() {
        return Ok(QuickResults {
            query: q,
            issues: Vec::new(),
            projects: Vec::new(),
        });
    }
    let mut tx = guard::timed(db).await?;
    let visible = guard::visible_projects(&mut tx, user_id).await?;
    if visible.is_empty() {
        return Ok(QuickResults {
            query: q,
            issues: Vec::new(),
            projects: Vec::new(),
        });
    }
    let issues = issues(&mut tx, user_id, visible.clone(), &q, limit).await?;
    let projects = projects(&mut tx, &visible, &q, limit.min(10)).await?;
    tx.commit().await?;
    Ok(QuickResults {
        query: q,
        issues,
        projects,
    })
}

/// The ranked issue-search statement for `q` over the `visible` projects
/// (`None`: nothing can match). Every branch is restricted to them.
pub fn issue_statement(sql: &mut Sql, visible: Vec<Uuid>, q: &str, limit: u32) -> Option<String> {
    let visible = sql.visible(visible);
    let mut branches = Vec::new();
    let mut key_match = "false".to_owned();
    if let Some((key, number)) = parse_issue_key(q) {
        let (key, number) = (sql.bind_text(key), sql.bind(Param::Int(number)));
        key_match = format!("(p.key = {key} AND i.number = {number})");
        branches.push(format!(
            "SELECT i.id FROM issues i JOIN projects p ON p.id = i.project_id WHERE {visible} AND {key_match}"
        ));
    } else if let Ok(number) = q.parse::<i64>() {
        let number = sql.bind(Param::Int(number));
        key_match = format!("i.number = {number}");
        branches.push(format!(
            "SELECT i.id FROM issues i WHERE {visible} AND {key_match}"
        ));
    }
    let mut summary_match = "false".to_owned();
    let mut score_terms = Vec::new();
    if q.chars().count() >= MIN_TEXT_LEN
        && let Some(anywhere) = text_match(sql, &["i.summary", "i.description"], q)
    {
        branches.push(format!(
            "SELECT i.id FROM issues i WHERE {visible} AND {anywhere}"
        ));
        summary_match = text_match(sql, &["i.summary"], q).unwrap_or_else(|| "false".to_owned());
        let phrase = sql.bind_text(like_pattern(q));
        let prefix = sql.bind_text(prefix_pattern(q));
        score_terms.push(format!(
            "CASE WHEN i.summary ILIKE {phrase} THEN 4 ELSE 0 END"
        ));
        score_terms.push(format!(
            "CASE WHEN i.summary ILIKE {prefix} THEN 2 ELSE 0 END"
        ));
        score_terms.push(format!("CASE WHEN {summary_match} THEN 2 ELSE 0 END"));
        score_terms.push(format!(
            "CASE WHEN i.description ILIKE {phrase} THEN 1 ELSE 0 END"
        ));
    }
    if branches.is_empty() {
        return None;
    }
    score_terms.insert(0, format!("CASE WHEN {key_match} THEN 100 ELSE 0 END"));
    let score = score_terms.join(" + ");
    let limit = sql.bind(Param::Int(i64::from(limit)));
    Some(format!(
        "SELECT i.id, ({score})::float8 AS score,
                CASE WHEN {key_match} THEN 'key' WHEN {summary_match} THEN 'summary' ELSE 'description' END AS matched
           FROM ({}) hits
           JOIN issues i ON i.id = hits.id
           JOIN projects p ON p.id = i.project_id
          ORDER BY score DESC, i.updated_at DESC, i.id
          LIMIT {limit}",
        branches.join(" UNION ")
    ))
}

async fn issues(
    conn: &mut PgConnection,
    user_id: Uuid,
    visible: Vec<Uuid>,
    q: &str,
    limit: u32,
) -> ApiResult<Vec<IssueHit>> {
    let mut sql = Sql::new(user_id);
    let Some(text) = issue_statement(&mut sql, visible, q, limit) else {
        return Ok(Vec::new());
    };
    let scored: Vec<Scored> = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .try_map(|row| sqlx::FromRow::from_row(&row))
        .fetch_all(&mut *conn)
        .await
        .map_err(guard::db_error)?;
    let ids: Vec<Uuid> = scored.iter().map(|s| s.id).collect();
    let mut by_id: HashMap<Uuid, Issue> = work_issues::get_many(&mut *conn, &ids)
        .await?
        .into_iter()
        .map(|i| (i.id, i))
        .collect();
    Ok(scored
        .into_iter()
        .filter_map(|s| by_id.remove(&s.id).map(|issue| (s, issue)))
        .map(|(s, issue)| IssueHit {
            issue: Issue {
                description: None,
                ..issue
            },
            matched: match s.matched.as_str() {
                "key" => Matched::Key,
                "summary" => Matched::Summary,
                _ => Matched::Description,
            },
            score: s.score,
        })
        .collect())
}

async fn projects(
    conn: &mut PgConnection,
    visible: &[Uuid],
    q: &str,
    limit: u32,
) -> ApiResult<Vec<ProjectHit>> {
    let anywhere = like_pattern(q);
    let prefix = prefix_pattern(q);
    sqlx::query_as(
        "SELECT id, key, name, color, icon, is_archived, score FROM (
             SELECT p.*, (CASE WHEN p.key = upper($2) THEN 10 ELSE 0 END
                        + CASE WHEN p.key ILIKE $4 THEN 5 ELSE 0 END
                        + CASE WHEN p.name ILIKE $4 THEN 3 ELSE 0 END
                        + CASE WHEN p.name ILIKE $3 THEN 1 ELSE 0 END
                        - CASE WHEN p.is_archived THEN 0.5 ELSE 0 END)::float8 AS score
               FROM projects p
              WHERE p.id = ANY($1)
                AND (p.key ILIKE $3 OR p.name ILIKE $3)
         ) x
         ORDER BY score DESC, key LIMIT $5",
    )
    .bind(visible)
    .bind(q)
    .bind(&anywhere)
    .bind(&prefix)
    .bind(i64::from(limit))
    .fetch_all(conn)
    .await
    .map_err(guard::db_error)
}
