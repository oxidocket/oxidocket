//! Import primitives: recreate issues, comments and history exactly as they
//! were exported (ids, numbers, authors, timestamps, ranks), for lossless
//! round trips. They skip the interactive rules (workflow transitions,
//! assignee membership, auto-watching) and publish no per-item events: an
//! import job should announce its result once. Authorization is the caller's.
//!
//! Order of operations for a project: issue types and statuses, then issues
//! (parents before children, or attach parents afterwards with
//! [`set_parent`]), then comments and history.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    FieldErrors,
    issues::{self, IssueRecord, Priority},
    lock_project, rank,
};
use crate::{
    coord::events::Events,
    error::{ApiError, ApiResult},
};

/// An issue as exported. Its key is `<project key>-<number>`.
#[derive(Debug, Clone)]
pub struct ImportedIssue {
    pub id: Uuid,
    pub number: i64,
    pub type_id: Uuid,
    pub status_id: Uuid,
    pub summary: String,
    pub description: String,
    pub priority: Priority,
    pub assignee_id: Option<Uuid>,
    pub reporter_id: Option<Uuid>,
    pub labels: Vec<String>,
    pub due_date: Option<NaiveDate>,
    pub estimate: Option<f64>,
    pub parent_id: Option<Uuid>,
    /// Kept when valid and free; otherwise the issue goes last.
    pub rank: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

/// Insert an issue with its original number and timestamps. The project's
/// key counter moves past `number`, so later issues never reuse it.
pub async fn insert_issue(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    issue: ImportedIssue,
) -> ApiResult<Uuid> {
    let mut errors = FieldErrors::default();
    if issue.number < 1 {
        errors.add("number", "must be positive");
    }
    errors.no_nul("summary", &issue.summary);
    errors.no_nul("description", &issue.description);
    errors.finish()?;
    lock_project(conn, project_id).await?;
    let taken: bool = match issue.rank.as_deref().filter(|r| rank::is_valid(r)) {
        Some(r) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM issues WHERE project_id = $1 AND rank = $2)",
            )
            .bind(project_id)
            .bind(r)
            .fetch_one(&mut *conn)
            .await?
        }
        None => true,
    };
    let rank = match issue.rank {
        Some(r) if !taken => r,
        _ => issues::next_rank(conn, events, project_id).await?,
    };
    issues::insert_record(
        conn,
        &IssueRecord {
            id: issue.id,
            project_id,
            number: issue.number,
            type_id: issue.type_id,
            status_id: issue.status_id,
            summary: issue.summary,
            description: issue.description,
            priority: issue.priority,
            assignee_id: issue.assignee_id,
            reporter_id: issue.reporter_id,
            labels: issue.labels,
            due_date: issue.due_date,
            estimate: issue.estimate,
            parent_id: issue.parent_id,
            rank,
            created_at: Some(issue.created_at),
            updated_at: Some(issue.updated_at),
            resolved_at: Some(issue.resolved_at),
        },
    )
    .await
    .map_err(|e| match e {
        ApiError::Conflict(_) => ApiError::conflict(format!(
            "issue number {} or id {} already exists",
            issue.number, issue.id
        )),
        other => other,
    })?;
    sqlx::query("UPDATE projects SET issue_seq = GREATEST(issue_seq, $2) WHERE id = $1")
        .bind(project_id)
        .bind(issue.number)
        .execute(&mut *conn)
        .await?;
    Ok(issue.id)
}

/// Attach a parent after both issues exist (no hierarchy rules applied).
pub async fn set_parent(
    conn: &mut PgConnection,
    issue_id: Uuid,
    parent_id: Option<Uuid>,
) -> ApiResult<()> {
    sqlx::query("UPDATE issues SET parent_id = $2 WHERE id = $1")
        .bind(issue_id)
        .bind(parent_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ImportedComment {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub author_id: Option<Uuid>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub async fn insert_comment(conn: &mut PgConnection, c: ImportedComment) -> ApiResult<()> {
    let mut errors = FieldErrors::default();
    errors.no_nul("body", &c.body);
    errors.finish()?;
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(c.id)
    .bind(c.issue_id)
    .bind(c.author_id)
    .bind(&c.body)
    .bind(c.created_at)
    .bind(c.updated_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// One field change, as recorded by `history::record_changes`.
#[derive(Debug, Clone)]
pub struct ImportedChange {
    pub issue_id: Uuid,
    pub actor_id: Option<Uuid>,
    pub at: DateTime<Utc>,
    pub field: String,
    pub old: Value,
    pub new: Value,
}

pub async fn insert_change(conn: &mut PgConnection, h: ImportedChange) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO issue_history (issue_id, actor_id, at, field, old_value, new_value)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(h.issue_id)
    .bind(h.actor_id)
    .bind(h.at)
    .bind(&h.field)
    .bind(&h.old)
    .bind(&h.new)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
