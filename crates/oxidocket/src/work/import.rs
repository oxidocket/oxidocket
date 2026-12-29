// SPDX-License-Identifier: MPL-2.0

//! Import primitives: recreate projects, workflows, issues, comments and
//! history exactly as they were exported (ids, numbers, authors, timestamps,
//! ranks), for lossless round trips. They validate data (lengths, labels,
//! hierarchy, references) but skip interactive rules (workflow transitions,
//! assignee membership, auto-watching), seed nothing and publish no
//! per-item events: an import job should announce its result once.
//! Authorization is the caller's.
//!
//! Order of operations: [`insert_project`] and [`insert_member`]s, then
//! [`insert_issue_type`]s, [`insert_status`]es and [`set_transitions`], then
//! issues (parents before children, or attach parents afterwards with
//! [`set_parent`]), then comments and history.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    FieldErrors,
    issues::{self, IssueRecord, Priority},
    lock_project,
    projects::{self, Visibility},
    rank,
    statuses::{StatusCategory, Transition},
};
use crate::{
    attachments,
    auth::authz::ProjectRole,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    text_links::{self, Source},
};

/// Map a unique violation to a clear conflict naming what already exists.
fn exists(what: String) -> impl FnOnce(sqlx::Error) -> ApiError {
    move |e| match ApiError::from(e) {
        ApiError::Conflict(_) => ApiError::conflict(format!("{what} already exists")),
        other => other,
    }
}

// ----------------------------------------------------------------- projects

#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // the project's switches
pub struct ImportedProject {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub lead_id: Option<Uuid>,
    pub visibility: Visibility,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub is_archived: bool,
    pub transitions_restricted: bool,
    pub tickets_enabled: bool,
    pub pages_enabled: bool,
    pub tickets_public: bool,
    pub pages_public: bool,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Insert a project with its original id, without default types, statuses
/// or members.
impl ImportedProject {
    /// The field checks [`insert_project`] applies, without a database.
    pub fn validate(&self) -> ApiResult<()> {
        let mut errors = FieldErrors::default();
        if !projects::valid_key(&self.key) {
            errors.add(
                "key",
                "must be 2-10 characters: an uppercase letter followed by uppercase letters or digits",
            );
        }
        errors.text("name", &self.name, 1, 80);
        if !(self.tickets_enabled || self.pages_enabled) {
            errors.add("pages_enabled", "issues and pages cannot both be off");
        }
        projects::check_common(
            &mut errors,
            Some(&self.description),
            self.color.as_deref(),
            self.icon.as_deref(),
        );
        errors.finish()
    }
}

pub async fn insert_project(
    conn: &mut PgConnection,
    key: &SecretKey,
    p: ImportedProject,
) -> ApiResult<Uuid> {
    p.validate()?;
    let description = pi::tokenise(
        conn,
        key,
        &Owner::new("projects", p.id, "description"),
        pi::Scope::Project(p.id),
        pi::Mode::New,
        &p.description,
    )
    .await?;
    sqlx::query(
        "INSERT INTO projects (id, key, name, description, lead_id, visibility, color, icon,
                               is_archived, transitions_restricted, created_by, created_at, updated_at,
                               tickets_enabled, pages_enabled, tickets_public, pages_public)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
    )
    .bind(p.id)
    .bind(&p.key)
    .bind(p.name.trim())
    .bind(&description)
    .bind(p.lead_id)
    .bind(p.visibility)
    .bind(&p.color)
    .bind(&p.icon)
    .bind(p.is_archived)
    .bind(p.transitions_restricted)
    .bind(p.created_by)
    .bind(p.created_at)
    .bind(p.updated_at)
    .bind(p.tickets_enabled)
    .bind(p.pages_enabled)
    .bind(p.tickets_public)
    .bind(p.pages_public)
    .execute(&mut *conn)
    .await
    .map_err(exists(format!("project {} or id {}", p.key, p.id)))?;
    Ok(p.id)
}

pub async fn insert_member(
    conn: &mut PgConnection,
    project_id: Uuid,
    user_id: Uuid,
    role: ProjectRole,
    added_at: DateTime<Utc>,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO project_members (project_id, user_id, role, added_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(project_id)
    .bind(user_id)
    .bind(role)
    .bind(added_at)
    .execute(&mut *conn)
    .await
    .map_err(exists(format!("membership of {user_id}")))?;
    Ok(())
}

// ---------------------------------------------------------------- workflows

#[derive(Debug, Clone)]
pub struct ImportedIssueType {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub level: i16,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

impl ImportedIssueType {
    /// The field checks [`insert_issue_type`] applies, without a database.
    pub fn validate(&self) -> ApiResult<()> {
        let mut errors = FieldErrors::default();
        errors.text("name", &self.name, 1, 60);
        errors.no_nul("description", &self.description);
        errors.icon("icon", &self.icon);
        errors.color("color", &self.color);
        errors.finish()
    }
}

pub async fn insert_issue_type(
    conn: &mut PgConnection,
    project_id: Uuid,
    t: ImportedIssueType,
) -> ApiResult<()> {
    t.validate()?;
    sqlx::query(
        "INSERT INTO issue_types (id, project_id, name, description, icon, color, level, position, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(t.id)
    .bind(project_id)
    .bind(t.name.trim())
    .bind(&t.description)
    .bind(&t.icon)
    .bind(&t.color)
    .bind(t.level)
    .bind(t.position)
    .bind(t.created_at)
    .execute(&mut *conn)
    .await
    .map_err(exists(format!("issue type {:?} or id {}", t.name, t.id)))?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ImportedStatus {
    pub id: Uuid,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

impl ImportedStatus {
    /// The field checks [`insert_status`] applies, without a database.
    pub fn validate(&self) -> ApiResult<()> {
        let mut errors = FieldErrors::default();
        errors.text("name", &self.name, 1, 40);
        errors.color("color", &self.color);
        errors.finish()
    }
}

pub async fn insert_status(
    conn: &mut PgConnection,
    project_id: Uuid,
    s: ImportedStatus,
) -> ApiResult<()> {
    s.validate()?;
    sqlx::query(
        "INSERT INTO statuses (id, project_id, name, category, color, position, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(s.id)
    .bind(project_id)
    .bind(s.name.trim())
    .bind(s.category)
    .bind(&s.color)
    .bind(s.position)
    .bind(s.created_at)
    .execute(&mut *conn)
    .await
    .map_err(exists(format!("status {:?} or id {}", s.name, s.id)))?;
    Ok(())
}

/// Insert workflow transitions (the project's `transitions_restricted` flag
/// comes with [`insert_project`]).
pub async fn set_transitions(
    conn: &mut PgConnection,
    project_id: Uuid,
    transitions: &[Transition],
) -> ApiResult<()> {
    let (from, to): (Vec<Uuid>, Vec<Uuid>) = transitions
        .iter()
        .map(|t| (t.from_status_id, t.to_status_id))
        .unzip();
    sqlx::query(
        "INSERT INTO workflow_transitions (project_id, from_status_id, to_status_id)
         SELECT $1, f, t FROM unnest($2::uuid[], $3::uuid[]) AS x(f, t)
         ON CONFLICT DO NOTHING",
    )
    .bind(project_id)
    .bind(from)
    .bind(to)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ------------------------------------------------------------------- issues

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
    /// Must be a valid rank not used in the project; `None` puts the issue last.
    pub rank: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

impl ImportedIssue {
    /// The field checks [`insert_issue`] applies, without a database
    /// (references and hierarchy need one). Returns the trimmed summary and
    /// normalized labels.
    pub fn checked(&self) -> ApiResult<(String, Vec<String>)> {
        let mut errors = FieldErrors::default();
        if self.number < 1 {
            errors.add("number", "must be positive");
        }
        let summary = errors.title("summary", &self.summary, 255);
        issues::check_description(&mut errors, &self.description);
        let labels = issues::normalize_labels(&mut errors, "labels", &self.labels);
        issues::check_estimate(&mut errors, self.estimate);
        if self.rank.as_deref().is_some_and(|r| !rank::is_valid(r)) {
            errors.add("rank", "is not a valid rank");
        }
        errors.finish()?;
        Ok((summary, labels))
    }
}

/// Insert an issue with its original number and timestamps. The project's
/// key counter moves past `number`, so later issues never reuse it.
pub async fn insert_issue(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &crate::coord::events::Events,
    project_id: Uuid,
    issue: ImportedIssue,
) -> ApiResult<Uuid> {
    let (summary, labels) = issue.checked()?;
    lock_project(conn, project_id).await?;
    let mut errors = FieldErrors::default();
    let level = issues::type_level(conn, project_id, issue.type_id).await?;
    if level.is_none() {
        errors.add("type_id", "no such issue type in this project");
    }
    if let (Some(parent), Some(level)) = (issue.parent_id, level) {
        let parent = issues::resolve_parent(conn, project_id, &parent.to_string()).await?;
        if parent.is_none() {
            errors.add("parent", "no such issue in this project");
        }
        issues::check_hierarchy(conn, &mut errors, Some(issue.id), parent, level).await?;
    }
    errors.finish()?;
    let rank = match issue.rank {
        Some(r) => r,
        None => issues::next_rank(conn, events, project_id).await?,
    };
    issues::insert_record(
        conn,
        key,
        attachments::By::Import,
        &IssueRecord {
            id: issue.id,
            project_id,
            number: issue.number,
            type_id: issue.type_id,
            status_id: issue.status_id,
            summary,
            description: issue.description,
            priority: issue.priority,
            assignee_id: issue.assignee_id,
            reporter_id: issue.reporter_id,
            labels,
            due_date: issue.due_date,
            estimate: issue.estimate,
            parent_id: issue.parent_id,
            rank: rank.clone(),
            created_at: Some(issue.created_at),
            updated_at: Some(issue.updated_at),
            resolved_at: Some(issue.resolved_at),
        },
    )
    .await
    .map_err(|e| match e {
        ApiError::Conflict(_) => ApiError::conflict(format!(
            "issue number {}, id {} or rank {rank} is already used in this project",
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

/// Attach (or detach) a parent after both issues exist, with the same
/// same-project, level and cycle checks as interactive edits.
pub async fn set_parent(
    conn: &mut PgConnection,
    issue_id: Uuid,
    parent_id: Option<Uuid>,
) -> ApiResult<()> {
    let (project_id, type_id): (Uuid, Uuid) =
        sqlx::query_as("SELECT project_id, type_id FROM issues WHERE id = $1")
            .bind(issue_id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| ApiError::not_found("issue"))?;
    lock_project(conn, project_id).await?;
    let mut errors = FieldErrors::default();
    let level = issues::type_level(conn, project_id, type_id)
        .await?
        .unwrap_or_default();
    let parent = match parent_id {
        Some(p) => {
            let parent = issues::resolve_parent(conn, project_id, &p.to_string()).await?;
            if parent.is_none() {
                errors.add("parent", "no such issue in this project");
            }
            parent
        }
        None => None,
    };
    issues::check_hierarchy(conn, &mut errors, Some(issue_id), parent, level).await?;
    errors.finish()?;
    sqlx::query("UPDATE issues SET parent_id = $2 WHERE id = $1")
        .bind(issue_id)
        .bind(parent_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ------------------------------------------------------ comments and history

#[derive(Debug, Clone)]
pub struct ImportedComment {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub author_id: Option<Uuid>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ImportedComment {
    /// The field checks [`insert_comment`] applies; returns the stored body.
    pub fn checked(&self) -> ApiResult<String> {
        let mut errors = FieldErrors::default();
        let body = errors.text("body", &self.body, 1, 50_000);
        errors.finish()?;
        Ok(body)
    }
}

pub async fn insert_comment(
    conn: &mut PgConnection,
    key: &SecretKey,
    c: ImportedComment,
) -> ApiResult<()> {
    let body = c.checked()?;
    let body = pi::tokenise(
        conn,
        key,
        &Owner::new("comments", c.id, "body"),
        pi::Scope::Issue(c.issue_id),
        pi::Mode::New,
        &body,
    )
    .await?;
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(c.id)
    .bind(c.issue_id)
    .bind(c.author_id)
    .bind(&body)
    .bind(c.created_at)
    .bind(c.updated_at)
    .execute(&mut *conn)
    .await
    .map_err(exists(format!("comment {}", c.id)))?;
    text_links::add(conn, [(Source::Comment(c.id), body.as_str())]).await?;
    comment_refs(conn, &[&c]).await?;
    Ok(())
}

/// Record the attachments that imported comments refer to.
pub async fn comment_refs(
    conn: &mut PgConnection,
    comments: &[&ImportedComment],
) -> sqlx::Result<()> {
    let with: Vec<_> = (comments.iter())
        .filter(|c| attachments::mentioned(&c.body))
        .collect();
    if with.is_empty() {
        return Ok(());
    }
    let issues: Vec<Uuid> = with.iter().map(|c| c.issue_id).collect();
    let projects = issues::projects_of(conn, &issues).await?;
    let texts: Vec<_> = (with.iter())
        .filter_map(|c| {
            let project = *projects.get(&c.issue_id)?;
            Some((project, attachments::Owner::Comment(c.id), c.body.as_str()))
        })
        .collect();
    attachments::import::refer(conn, &texts).await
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

impl ImportedChange {
    /// The field checks [`insert_change`] applies, without a database.
    pub fn validate(&self) -> ApiResult<()> {
        let mut errors = FieldErrors::default();
        errors.text("field", &self.field, 1, 40);
        errors.finish()
    }
}

pub async fn insert_change(
    conn: &mut PgConnection,
    key: &SecretKey,
    h: ImportedChange,
) -> ApiResult<()> {
    h.validate()?;
    super::history::insert(
        conn,
        Some(key),
        &super::history::Change {
            issue_id: h.issue_id,
            actor_id: h.actor_id,
            at: Some(h.at),
            field: &h.field,
            old: &h.old,
            new: &h.new,
        },
    )
    .await
}
