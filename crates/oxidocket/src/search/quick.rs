// SPDX-License-Identifier: MPL-2.0

//! Global quick search for the command palette: issues (exact key first,
//! then text matches ranked by where and how well they match), projects, and
//! pages (see [`super::pages`]).
//!
//! Text matching uses `ILIKE` on summary and description, which the `pg_trgm`
//! GIN indexes (migration 0301) serve. Each kind of hit is its own branch of
//! a `UNION`, so the planner can use the issue-key index and the trigram
//! indexes instead of scanning every issue.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    guard,
    issues::bind_all,
    oql::compile::{Param, Sql, text_match},
    pages::{self, PageHit},
    prefix_pattern,
};
use crate::{
    crypto::SecretKey,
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
    /// Best first.
    pub pages: Vec<PageHit>,
    /// Looking through the pages took too long, so `pages` is empty.
    pub pages_incomplete: bool,
}

/// What to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Issues,
    Projects,
    Pages,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Issues, Self::Projects, Self::Pages];
}

#[derive(sqlx::FromRow)]
struct Scored {
    id: Uuid,
    score: f64,
    matched: String,
}

/// Search what `user_id` can see.
pub async fn search(
    db: &PgPool,
    key: &SecretKey,
    user_id: Uuid,
    q: &str,
    kinds: &[Kind],
    limit: u32,
) -> ApiResult<QuickResults> {
    let mut found = QuickResults {
        query: q.trim().chars().take(MAX_QUERY_LEN).collect(),
        issues: Vec::new(),
        projects: Vec::new(),
        pages: Vec::new(),
        pages_incomplete: false,
    };
    if found.query.is_empty() {
        return Ok(found);
    }
    let q = found.query.clone();
    let mut tx = guard::timed(db).await?;
    if kinds.contains(&Kind::Issues) || kinds.contains(&Kind::Projects) {
        let scope = guard::scope(&mut tx, user_id).await?;
        if kinds.contains(&Kind::Issues) && !scope.all_projects.is_empty() {
            found.issues = issues(&mut tx, key, user_id, &scope, &q, limit).await?;
        }
        if kinds.contains(&Kind::Projects) && !scope.all_projects.is_empty() {
            found.projects = projects(&mut tx, &scope, &q, limit.min(10)).await?;
        }
    }
    // Last: it may only add restrictions, and if it takes too long the
    // transaction ends with it, but not the other results.
    if kinds.contains(&Kind::Pages) {
        match pages::search(&mut tx, key, user_id, &q, limit).await {
            Ok(pages) => found.pages = pages,
            Err(e) if guard::is_timeout(&e) => {
                tracing::warn!("a quick search of pages took too long");
                found.pages_incomplete = true;
                return Ok(found);
            }
            Err(e) => return Err(e),
        }
    }
    tx.commit().await?;
    Ok(found)
}

/// Candidates per tier before scoring (see [`issue_statement`]).
pub const SUMMARY_CANDIDATES: i64 = 300;
/// Descriptions are only searched among this many most recently updated
/// issues: the palette is for jumping to things; OQL `text ~` is exhaustive.
pub const DESCRIPTION_WINDOW: i64 = 5_000;

/// The ranked issue-search statement for `q` over the `visible` projects
/// (`None`: nothing can match). Candidates come in tiers, each from the
/// visible projects only and capped separately, so a strong match is never
/// crowded out by many weak ones:
///
/// 1. the exact issue key (or number);
/// 2. summaries containing every word: those starting with `q` first, then
///    those containing it as a phrase, then the rest, most recent first (one
///    pass over the summaries);
/// 3. summaries or descriptions containing every word, among the
///    [`DESCRIPTION_WINDOW`] most recently updated issues.
///
/// The candidates are then scored (key, then phrase/prefix/all words in the
/// summary, then description) and the best `limit` returned.
pub fn issue_statement(
    sql: &mut Sql,
    visible: Vec<Uuid>,
    restricted: bool,
    q: &str,
    limit: u32,
) -> Option<String> {
    let visible = sql.visible(visible);
    let mut branches = Vec::new();
    let mut key_match = None;
    if let Some((key, number)) = parse_issue_key(q) {
        let (key, number) = (sql.bind_text(key), sql.bind(Param::Int(number)));
        key_match = Some(format!(
            "i.number = {number} AND i.project_id = (SELECT id FROM projects WHERE key = {key})"
        ));
    } else if let Ok(number) = q.parse::<i64>() {
        key_match = Some(format!("i.number = {}", sql.bind(Param::Int(number))));
    }
    if let Some(m) = &key_match {
        branches.push(format!(
            "SELECT i.id, 100::float8 AS score, 'key' AS matched, i.updated_at
               FROM issues i WHERE {visible} AND {m}"
        ));
    }
    // An issue key (`OXI-12`) is looked up, not searched as text.
    if q.chars().count() >= MIN_TEXT_LEN
        && parse_issue_key(q).is_none()
        && let Some(anywhere) = {
            // The window is a short list of candidates: each is looked up.
            sql.address_by_row = true;
            let anywhere = text_match(sql, &["i.summary", "i.description"], q);
            sql.address_by_row = false;
            anywhere
        }
    {
        let summary_match =
            text_match(sql, &["i.summary"], q).unwrap_or_else(|| "false".to_owned());
        let phrase = sql.bind_text(like_pattern(q));
        let prefix = sql.bind_text(prefix_pattern(q));
        let not_key = key_match
            .as_ref()
            .map_or(String::new(), |m| format!("AND NOT ({m})"));
        let summary_where =
            guard::visible_first(&visible, &format!("{summary_match} {not_key}"), restricted);
        let (summary_cap, window, any_cap) = (
            sql.bind(Param::Int(SUMMARY_CANDIDATES)),
            sql.bind(Param::Int(DESCRIPTION_WINDOW)),
            sql.bind(Param::Int(SUMMARY_CANDIDATES)),
        );
        branches.push(format!(
            "SELECT i.id,
                    (CASE WHEN i.summary ILIKE {phrase} THEN 4 ELSE 0 END
                     + CASE WHEN i.summary ILIKE {prefix} THEN 2 ELSE 0 END
                     + CASE WHEN {summary_match} THEN 2 ELSE 0 END
                     + CASE WHEN i.description ILIKE {phrase} THEN 1 ELSE 0 END)::float8 AS score,
                    CASE WHEN {summary_match} THEN 'summary' ELSE 'description' END AS matched,
                    i.updated_at
               FROM ((SELECT i.id FROM issues i
                       WHERE {summary_where}
                       ORDER BY (i.summary ILIKE {prefix}) DESC, (i.summary ILIKE {phrase}) DESC,
                                i.updated_at DESC
                       LIMIT {summary_cap})
                     UNION
                     (SELECT i.id FROM (SELECT i.id, i.number, i.project_id, i.summary,
                                               i.description, i.updated_at
                                          FROM issues i WHERE {visible}
                                         ORDER BY i.updated_at DESC LIMIT {window}) i
                       WHERE {anywhere} {not_key}
                       ORDER BY i.updated_at DESC LIMIT {any_cap})) c
               JOIN issues i ON i.id = c.id"
        ));
    }
    if branches.is_empty() {
        return None;
    }
    let limit = sql.bind(Param::Int(i64::from(limit)));
    Some(format!(
        "SELECT id, score, matched FROM ({}) hits
          ORDER BY score DESC, updated_at DESC, id
          LIMIT {limit}",
        branches.join(" UNION ALL ")
    ))
}

async fn issues(
    conn: &mut PgConnection,
    key: &SecretKey,
    user_id: Uuid,
    scope: &guard::Scope,
    q: &str,
    limit: u32,
) -> ApiResult<Vec<IssueHit>> {
    let mut sql = Sql::new(user_id).with_key(key);
    let Some(text) = issue_statement(&mut sql, scope.projects.clone(), scope.restricted, q, limit)
    else {
        return Ok(Vec::new());
    };
    let scored: Vec<Scored> = bind_all(
        sqlx::query(sqlx::AssertSqlSafe(scope.sql(&text))),
        &sql.params,
    )
    .try_map(|row| sqlx::FromRow::from_row(&row))
    .fetch_all(&mut *conn)
    .await
    .map_err(guard::db_error)?;
    let ids: Vec<Uuid> = scored.iter().map(|s| s.id).collect();
    let mut by_id: HashMap<Uuid, Issue> = work_issues::get_many(&mut *conn, key, &ids)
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
    scope: &guard::Scope,
    q: &str,
    limit: u32,
) -> ApiResult<Vec<ProjectHit>> {
    let anywhere = like_pattern(q);
    let prefix = prefix_pattern(q);
    sqlx::query_as(sqlx::AssertSqlSafe(scope.sql(
        "SELECT id, key, name, color, icon, is_archived, score FROM (
             SELECT p.*, (CASE WHEN p.key = upper($2) THEN 10 ELSE 0 END
                        + CASE WHEN p.key ILIKE $4 THEN 5 ELSE 0 END
                        + CASE WHEN p.name ILIKE $4 THEN 3 ELSE 0 END
                        + CASE WHEN p.name ILIKE $3 THEN 1 ELSE 0 END
                        - CASE WHEN p.is_archived THEN 0.5 ELSE 0 END)::float8 AS score
               FROM projects p
              WHERE p.id = ANY($1)
                AND CASE WHEN p.id = ANY($1) THEN p.key ILIKE $3 OR p.name ILIKE $3 ELSE false END
         ) x
         ORDER BY score DESC, key LIMIT $5",
    )))
    .bind(&scope.all_projects)
    .bind(q)
    .bind(&anywhere)
    .bind(&prefix)
    .bind(i64::from(limit))
    .fetch_all(conn)
    .await
    .map_err(guard::db_error)
}
