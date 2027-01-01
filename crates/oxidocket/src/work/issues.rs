// SPDX-License-Identifier: MPL-2.0

//! Issues: the single write path for creating, changing, ranking and deleting
//! issues. Every change records history and publishes realtime events.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    FieldErrors, access, history, hooks, lock_project, publish_issue, publish_project, rank,
    statuses, statuses::StatusCategory, watchers,
};
use crate::{
    api::pagination::Read,
    attachments::{self, listed::HasText},
    audit,
    auth::authz::ProjectRole,
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    notifications::{Subject, before_delete},
    pi::{self, Owner},
    text_links::{self, Source},
    users::{self, UserRef},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Priority {
    Lowest,
    Low,
    Medium,
    High,
    Highest,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct IssueTypeRef {
    pub id: Uuid,
    pub name: String,
    pub icon: String,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct StatusRef {
    pub id: Uuid,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct IssueRef {
    pub id: Uuid,
    pub key: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Issue {
    pub id: Uuid,
    /// Human key, e.g. `OXI-42`.
    pub key: String,
    pub project_id: Uuid,
    pub project_key: String,
    pub number: i64,
    pub summary: String,
    /// Markdown, stored raw: clients must render it sanitized. Left out of
    /// list responses unless asked for (`include=description`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub issue_type: IssueTypeRef,
    pub status: StatusRef,
    pub priority: Priority,
    pub assignee: Option<UserRef>,
    pub reporter: Option<UserRef>,
    pub labels: Vec<String>,
    pub due_date: Option<NaiveDate>,
    /// Story points.
    pub estimate: Option<f64>,
    pub parent: Option<IssueRef>,
    /// Opaque, fixed-width rank: order issues by plain string comparison
    /// (ascending). See `work::rank`.
    pub rank: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When the issue entered a `done` status (null while unresolved).
    pub resolved_at: Option<DateTime<Utc>>,
}

impl HasText for Issue {
    fn text(&self) -> &str {
        self.description.as_deref().unwrap_or_default()
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    project_id: Uuid,
    project_key: String,
    number: i64,
    summary: String,
    /// Not read in lists: see [`describe`].
    description: Option<String>,
    type_id: Uuid,
    type_name: String,
    type_icon: String,
    type_color: String,
    status_id: Uuid,
    status_name: String,
    status_category: StatusCategory,
    status_color: String,
    priority: Priority,
    assignee_id: Option<Uuid>,
    assignee_username_ct: Option<Vec<u8>>,
    assignee_display_name_ct: Option<Vec<u8>>,
    assignee_avatar_url_ct: Option<Vec<u8>>,
    reporter_id: Option<Uuid>,
    reporter_username_ct: Option<Vec<u8>>,
    reporter_display_name_ct: Option<Vec<u8>>,
    reporter_avatar_url_ct: Option<Vec<u8>>,
    labels: Vec<String>,
    due_date: Option<NaiveDate>,
    estimate: Option<f64>,
    parent_id: Option<Uuid>,
    parent_number: Option<i64>,
    parent_summary: Option<String>,
    rank: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    resolved_at: Option<DateTime<Utc>>,
}

impl Row {
    fn into_issue(self, secret: &SecretKey) -> Issue {
        let r = self;
        let key = format!("{}-{}", r.project_key, r.number);
        let parent = match (r.parent_id, r.parent_number, r.parent_summary) {
            (Some(id), Some(n), Some(summary)) => Some(IssueRef {
                id,
                key: format!("{}-{n}", r.project_key),
                summary,
            }),
            _ => None,
        };
        Issue {
            id: r.id,
            key,
            project_id: r.project_id,
            project_key: r.project_key,
            number: r.number,
            summary: r.summary,
            description: r.description,
            issue_type: IssueTypeRef {
                id: r.type_id,
                name: r.type_name,
                icon: r.type_icon,
                color: r.type_color,
            },
            status: StatusRef {
                id: r.status_id,
                name: r.status_name,
                category: r.status_category,
                color: r.status_color,
            },
            priority: r.priority,
            assignee: users::user_ref(
                secret,
                r.assignee_id,
                r.assignee_username_ct,
                r.assignee_display_name_ct,
                r.assignee_avatar_url_ct,
            ),
            reporter: users::user_ref(
                secret,
                r.reporter_id,
                r.reporter_username_ct,
                r.reporter_display_name_ct,
                r.reporter_avatar_url_ct,
            ),
            labels: r.labels,
            due_date: r.due_date,
            estimate: r.estimate,
            parent,
            rank: r.rank,
            created_at: r.created_at,
            updated_at: r.updated_at,
            resolved_at: r.resolved_at,
        }
    }
}

macro_rules! select {
    (description: $description:literal, $($rest:literal),*) => {
        concat!(
            "SELECT i.id, i.project_id, p.key AS project_key, i.number, i.summary,
                    ", $description, " AS description,
                    t.id AS type_id, t.name AS type_name, t.icon AS type_icon, t.color AS type_color,
                    s.id AS status_id, s.name AS status_name, s.category AS status_category,
                    s.color AS status_color, i.priority,
                    ", crate::user_ref_columns!("a", "assignee"), ",
                    ", crate::user_ref_columns!("r", "reporter"), ",
                    i.labels, i.due_date, i.estimate,
                    i.parent_id, pi.number AS parent_number, pi.summary AS parent_summary,
                    i.rank::text AS rank, i.created_at, i.updated_at, i.resolved_at
               FROM issues i
               JOIN projects p ON p.id = i.project_id
               JOIN issue_types t ON t.id = i.type_id
               JOIN statuses s ON s.id = i.status_id
          LEFT JOIN users a ON a.id = i.assignee_id
          LEFT JOIN users r ON r.id = i.reporter_id
          LEFT JOIN issues pi ON pi.id = i.parent_id ",
            $($rest),*
        )
    };
}

/// The owner of an issue's `summary` or `description` text.
pub fn text_owner(issue_id: Uuid, column: &'static str) -> Owner {
    Owner::new("issues", issue_id, column)
}

/// Put the original text (addresses interpolated, see `crate::pi`) into
/// `issues` and their parents, with one query.
pub async fn interpolate(
    conn: &mut PgConnection,
    key: &SecretKey,
    issues: &mut [Issue],
) -> ApiResult<()> {
    let mut batch = pi::Batch::new();
    for i in issues.iter_mut() {
        batch.text(text_owner(i.id, "summary"), &mut i.summary);
        batch.opt(text_owner(i.id, "description"), &mut i.description);
        if let Some(p) = &mut i.parent {
            batch.text(text_owner(p.id, "summary"), &mut p.summary);
        }
    }
    batch.resolve(conn, key).await
}

/// Bytes of an issue's description.
pub async fn length(db: &PgPool, id: Uuid) -> sqlx::Result<i32> {
    let length = sqlx::query_scalar("SELECT octet_length(description) FROM issues WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(length.unwrap_or_default())
}

pub async fn get(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Issue> {
    let row: Row = sqlx::query_as(select!(description: "i.description", "WHERE i.id = $1"))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("issue"))?;
    let mut issue = [row.into_issue(key)];
    interpolate(conn, key, &mut issue).await?;
    let [issue] = issue;
    Ok(issue)
}

/// Read the descriptions of `issues`, which come without them, as far as they
/// have `max` bytes together, and at least the first. The issues after that are
/// taken off the end; true if there were any.
async fn describe(conn: &mut PgConnection, issues: &mut Vec<Issue>, max: i64) -> ApiResult<bool> {
    let ids: Vec<Uuid> = issues.iter().map(|i| i.id).collect();
    let texts: Vec<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT x.id, CASE WHEN x.nth = 1 OR x.bytes <= $2 THEN i.description END
           FROM (SELECT o.id, row_number() OVER w AS nth, sum(octet_length(i.description)) OVER w AS bytes
                   FROM unnest($1::uuid[]) WITH ORDINALITY AS o(id, n) JOIN issues i ON i.id = o.id
                 WINDOW w AS (ORDER BY o.n)) x
           JOIN issues i ON i.id = x.id",
    )
    .bind(&ids)
    .bind(max)
    .fetch_all(conn)
    .await?;
    let mut texts: HashMap<Uuid, Option<String>> = texts.into_iter().collect();
    for (at, issue) in issues.iter_mut().enumerate() {
        match texts.remove(&issue.id) {
            Some(None) => {
                issues.truncate(at);
                return Ok(true);
            }
            // (One that was deleted meanwhile has no text any more.)
            text => issue.description = text.flatten(),
        }
    }
    Ok(false)
}

/// The issues with these ids, in the order given (missing ids are skipped),
/// without their descriptions, or with at most so many bytes of them: then maybe
/// only the first issues (see [`describe`]).
/// No permission check: callers pass ids they have already authorized.
pub async fn get_many(
    conn: &mut PgConnection,
    key: &SecretKey,
    ids: &[Uuid],
    descriptions: Option<i64>,
) -> ApiResult<Read<Issue>> {
    let rows: Vec<Row> = sqlx::query_as(select!(description: "NULL::text", "WHERE i.id = ANY($1)"))
        .bind(ids)
        .fetch_all(&mut *conn)
        .await?;
    let mut by_id: HashMap<Uuid, Issue> = rows
        .into_iter()
        .map(|r| (r.id, r.into_issue(key)))
        .collect();
    let mut rows: Vec<Issue> = ids.iter().filter_map(|id| by_id.remove(id)).collect();
    let more = match descriptions {
        Some(max) => describe(conn, &mut rows, max).await?,
        None => false,
    };
    interpolate(conn, key, &mut rows).await?;
    Ok(Read { rows, more })
}

/// Lock the bare issue row, then read it. (Locking through the joined SELECT
/// would make Postgres re-evaluate the joins after waiting for a concurrent
/// change of status, type or parent, and report a spurious "not found".)
async fn get_for_update(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Issue> {
    sqlx::query("SELECT 1 FROM issues WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("issue"))?;
    get(&mut *conn, key, id).await
}

/// Foreign-key violations on issue writes (e.g. a status deleted concurrently)
/// are validation errors on the field that referenced it.
fn reference_error(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(db) = &e
        && db.is_foreign_key_violation()
    {
        let constraint = db.constraint().unwrap_or_default();
        let field = ["status_id", "type_id", "parent_id", "assignee_id"]
            .into_iter()
            .find(|f| constraint.contains(f))
            .map_or("body", |f| if f == "parent_id" { "parent" } else { f });
        return ApiError::invalid(field, "refers to something that no longer exists");
    }
    e.into()
}

// ---------------------------------------------------------------- validation

const MAX_LABELS: usize = 30;

/// Trim, validate and de-duplicate labels (order preserved).
pub(super) fn normalize_labels(
    errors: &mut FieldErrors,
    field: &str,
    labels: &[String],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for label in labels {
        let l = label.trim();
        if !pi::detect::find_all(l).is_empty() {
            errors.add(
                field,
                format!("invalid label {l:?}: labels are identifiers, not email addresses"),
            );
        } else if l.is_empty()
            || l.chars().count() > 50
            || l.contains(|c: char| c.is_whitespace() || c.is_control() || c == ',')
        {
            errors.add(
                field,
                format!("invalid label {l:?}: 1-50 characters, no spaces or commas"),
            );
        } else if !out.iter().any(|x| x == l) {
            out.push(l.to_owned());
        }
    }
    if out.len() > MAX_LABELS {
        errors.add(field, format!("at most {MAX_LABELS} labels"));
    }
    out
}

pub(super) fn check_estimate(errors: &mut FieldErrors, estimate: Option<f64>) {
    if estimate.is_some_and(|e| !e.is_finite() || !(0.0..=100_000.0).contains(&e)) {
        errors.add("estimate", "must be between 0 and 100000");
    }
}

/// Due dates are calendar days people plan with: 1970-9999.
fn check_due_date(errors: &mut FieldErrors, due: Option<NaiveDate>) {
    if due.is_some_and(|d| !(1970..=9999).contains(&d.year())) {
        errors.add("due_date", "must be a date between 1970 and 9999");
    }
}

pub(super) fn check_description(errors: &mut FieldErrors, description: &str) {
    errors.no_nul("description", description);
    if description.chars().count() > 100_000 {
        errors.add("description", "must be at most 100000 characters");
    }
}

/// The assignee must be an active user with at least the Member role.
async fn check_assignee(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    project_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    match access::ticket_role_of(&mut *conn, user_id, project_id).await? {
        Some(role) if role >= ProjectRole::Member => {}
        _ => errors.add("assignee_id", "must be an active member of the project"),
    }
    Ok(())
}

/// Resolve an issue reference (key or id) to an issue of this project.
pub async fn resolve_in_project(
    conn: &mut PgConnection,
    project_id: Uuid,
    ident: &str,
) -> ApiResult<Option<Uuid>> {
    Ok(if let Ok(id) = Uuid::try_parse(ident) {
        sqlx::query_scalar("SELECT id FROM issues WHERE id = $1 AND project_id = $2")
            .bind(id)
            .bind(project_id)
            .fetch_optional(&mut *conn)
            .await?
    } else if let Some((key, number)) = access::parse_issue_key(ident) {
        sqlx::query_scalar(
            "SELECT i.id FROM issues i JOIN projects p ON p.id = i.project_id
              WHERE p.key = $1 AND i.number = $2 AND i.project_id = $3",
        )
        .bind(key)
        .bind(number)
        .bind(project_id)
        .fetch_optional(&mut *conn)
        .await?
    } else {
        None
    })
}

/// Resolve a parent reference (key or id) inside the project, with its type level.
pub(super) async fn resolve_parent(
    conn: &mut PgConnection,
    project_id: Uuid,
    ident: &str,
) -> ApiResult<Option<(Uuid, i16)>> {
    let Some(id) = resolve_in_project(conn, project_id, ident).await? else {
        return Ok(None);
    };
    Ok(sqlx::query_as(
        "SELECT i.id, t.level FROM issues i JOIN issue_types t ON t.id = i.type_id WHERE i.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?)
}

pub(super) async fn type_level(
    conn: &mut PgConnection,
    project_id: Uuid,
    type_id: Uuid,
) -> ApiResult<Option<i16>> {
    Ok(
        sqlx::query_scalar("SELECT level FROM issue_types WHERE id = $1 AND project_id = $2")
            .bind(type_id)
            .bind(project_id)
            .fetch_optional(&mut *conn)
            .await?,
    )
}

/// Hierarchy rules: the parent's type level must exceed the issue's, every
/// child's must be below it, and an issue cannot be its own ancestor.
/// Callers hold the project lock so concurrent changes cannot race.
pub(super) async fn check_hierarchy(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    issue_id: Option<Uuid>,
    parent: Option<(Uuid, i16)>,
    level: i16,
) -> ApiResult<()> {
    if let Some((parent_id, parent_level)) = parent {
        if Some(parent_id) == issue_id {
            errors.add("parent", "an issue cannot be its own parent");
            return Ok(());
        }
        if parent_level <= level {
            errors.add("parent", "the parent's issue type must be higher in the hierarchy (e.g. an epic above a story, a story above a sub-task)");
        }
        if let Some(id) = issue_id {
            let cycle: bool = sqlx::query_scalar(
                "WITH RECURSIVE ancestors(id, parent_id) AS (
                     SELECT id, parent_id FROM issues WHERE id = $1
                     UNION
                     SELECT i.id, i.parent_id FROM issues i JOIN ancestors a ON i.id = a.parent_id
                 ) SELECT EXISTS (SELECT 1 FROM ancestors WHERE id = $2)",
            )
            .bind(parent_id)
            .bind(id)
            .fetch_one(&mut *conn)
            .await?;
            if cycle {
                errors.add("parent", "would create a cycle");
            }
        }
    }
    if let Some(id) = issue_id {
        let child_too_high: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM issues c JOIN issue_types t ON t.id = c.type_id
                             WHERE c.parent_id = $1 AND t.level >= $2)",
        )
        .bind(id)
        .bind(level)
        .fetch_one(&mut *conn)
        .await?;
        if child_too_high {
            errors.add(
                "type_id",
                "this type cannot be the parent of the issue's existing children",
            );
        }
    }
    Ok(())
}

// ------------------------------------------------------------------- create

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewIssue {
    pub summary: String,
    /// Markdown, stored raw: clients must render it sanitized.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub description: String,
    /// Defaults to the project's first standard (level 0) type.
    pub type_id: Option<Uuid>,
    /// Defaults to the first status of the workflow.
    pub status_id: Option<Uuid>,
    pub priority: Option<Priority>,
    pub assignee_id: Option<Uuid>,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub labels: Vec<String>,
    pub due_date: Option<NaiveDate>,
    pub estimate: Option<f64>,
    /// Parent issue key (`KEY-1`) or id, in the same project.
    pub parent: Option<String>,
}

/// Every stored column of an issue, for the single INSERT shared by `create`
/// and the import primitives (`work::import`).
pub(super) struct IssueRecord {
    pub id: Uuid,
    pub project_id: Uuid,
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
    pub rank: String,
    /// `None`: now.
    pub created_at: Option<DateTime<Utc>>,
    /// `None`: same as `created_at`.
    pub updated_at: Option<DateTime<Utc>>,
    /// `None`: now if the status is in the `done` category.
    pub resolved_at: Option<Option<DateTime<Utc>>>,
}

/// Insert an issue; its summary and description are tokenised on the way.
pub(super) async fn insert_record(
    conn: &mut PgConnection,
    key: &SecretKey,
    by: attachments::By,
    r: &IssueRecord,
) -> ApiResult<()> {
    let (mut summary, mut description) = (r.summary.clone(), r.description.clone());
    pi::tokenise_in_place(
        conn,
        key,
        &text_owner(r.id, "summary"),
        pi::Scope::Project(r.project_id),
        pi::Mode::New,
        &mut [&mut summary],
    )
    .await?;
    pi::tokenise_in_place(
        conn,
        key,
        &text_owner(r.id, "description"),
        pi::Scope::Project(r.project_id),
        pi::Mode::New,
        &mut [&mut description],
    )
    .await?;
    sqlx::query(
        "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, description,
                             priority, assignee_id, reporter_id, labels, due_date, estimate,
                             parent_id, rank, created_at, updated_at, resolved_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
                 COALESCE($16, now()), COALESCE($17, $16, now()),
                 CASE WHEN $18 THEN $19
                      WHEN (SELECT category FROM statuses WHERE id = $5) = 'done' THEN now() END)",
    )
    .bind(r.id)
    .bind(r.project_id)
    .bind(r.number)
    .bind(r.type_id)
    .bind(r.status_id)
    .bind(&summary)
    .bind(&description)
    .bind(r.priority)
    .bind(r.assignee_id)
    .bind(r.reporter_id)
    .bind(&r.labels)
    .bind(r.due_date)
    .bind(r.estimate)
    .bind(r.parent_id)
    .bind(&r.rank)
    .bind(r.created_at)
    .bind(r.updated_at)
    .bind(r.resolved_at.is_some())
    .bind(r.resolved_at.flatten())
    .execute(&mut *conn)
    .await
    .map_err(reference_error)?;
    text_links::add(conn, [(Source::Issue(r.id), description.as_str())]).await?;
    let owner = attachments::Owner::Issue(r.id);
    attachments::sync_refs(conn, r.project_id, owner, by, &[], &r.description).await?;
    Ok(())
}

/// The projects of these issues.
pub async fn projects_of(
    conn: &mut PgConnection,
    issues: &[Uuid],
) -> sqlx::Result<HashMap<Uuid, Uuid>> {
    let found: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, project_id FROM issues WHERE id = ANY($1)")
            .persistent(false)
            .bind(issues)
            .fetch_all(conn)
            .await?;
    Ok(found.into_iter().collect())
}

/// Resolve a parent reference, reporting unknown ones as a field error.
async fn parent_ref(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    project_id: Uuid,
    ident: Option<&str>,
) -> ApiResult<Option<(Uuid, i16)>> {
    let Some(ident) = ident else { return Ok(None) };
    let parent = resolve_parent(conn, project_id, ident).await?;
    if parent.is_none() {
        errors.add("parent", "no such issue in this project");
    }
    Ok(parent)
}

/// The given type (validated) or the project's default: the first standard type.
async fn type_or_default(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    project_id: Uuid,
    type_id: Option<Uuid>,
) -> ApiResult<Option<(Uuid, i16)>> {
    if let Some(id) = type_id {
        let level = type_level(conn, project_id, id).await?;
        if level.is_none() {
            errors.add("type_id", "no such issue type in this project");
        }
        return Ok(level.map(|l| (id, l)));
    }
    Ok(sqlx::query_as(
        "SELECT id, level FROM issue_types WHERE project_id = $1
          ORDER BY level <> 0, position, created_at LIMIT 1",
    )
    .bind(project_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// The given status (validated) or the first status of the workflow.
async fn status_or_default(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    project_id: Uuid,
    status_id: Option<Uuid>,
) -> ApiResult<Option<Uuid>> {
    if let Some(id) = status_id {
        let found = statuses::get(&mut *conn, project_id, id)
            .await
            .ok()
            .map(|s| s.id);
        if found.is_none() {
            errors.add("status_id", "no such status in this project");
        }
        return Ok(found);
    }
    Ok(statuses::list(&mut *conn, project_id)
        .await?
        .first()
        .map(|s| s.id))
}

/// Create an issue reported by `actor`. Keys are allocated under the project
/// row lock, so concurrent creates never collide or skip numbers.
pub async fn create(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    new: NewIssue,
) -> ApiResult<Issue> {
    let mut errors = FieldErrors::default();
    let summary = errors.title("summary", &new.summary, 255);
    check_description(&mut errors, &new.description);
    let labels = normalize_labels(&mut errors, "labels", &new.labels);
    check_estimate(&mut errors, new.estimate);
    check_due_date(&mut errors, new.due_date);
    errors.finish()?;

    // Lock the project and allocate the number first: everything below is
    // then serialised per project (ranks, hierarchy).
    let number: i64 = sqlx::query_scalar(
        "UPDATE projects SET issue_seq = issue_seq + 1 WHERE id = $1 RETURNING issue_seq",
    )
    .bind(project_id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| ApiError::not_found("project"))?;

    let mut errors = FieldErrors::default();
    let issue_type = type_or_default(conn, &mut errors, project_id, new.type_id).await?;
    let status_id = status_or_default(conn, &mut errors, project_id, new.status_id).await?;
    if let Some(assignee) = new.assignee_id {
        check_assignee(conn, &mut errors, project_id, assignee).await?;
    }
    let parent = parent_ref(conn, &mut errors, project_id, new.parent.as_deref()).await?;
    if let Some((_, level)) = issue_type {
        check_hierarchy(conn, &mut errors, None, parent, level).await?;
    }
    errors.finish()?;
    let (Some((type_id, _)), Some(status_id)) = (issue_type, status_id) else {
        return Err(ApiError::conflict(
            "the project has no issue types or statuses",
        ));
    };

    let id = Uuid::now_v7();
    let proposed = hooks::ProposedValues {
        issue_id: id,
        status_id,
        type_id,
        priority: new.priority.unwrap_or(Priority::Medium),
        assignee_id: new.assignee_id,
        labels: labels.clone(),
        parent_id: parent.map(|p| p.0),
    };
    // Guards (e.g. hard WIP limits) decide under the project lock taken by
    // the key allocation above.
    let ctx = hooks::GuardContext {
        project_id,
        before: None,
        after: &proposed,
        guards: hooks::Guards::On,
        secret: key,
    };
    let pending = if hooks::active(conn, project_id).await? {
        Some(hooks::check(conn, ctx).await?)
    } else {
        None
    };
    let rank = next_rank(conn, events, project_id).await?;
    insert_record(
        conn,
        key,
        attachments::By::User(actor),
        &IssueRecord {
            id,
            project_id,
            number,
            type_id,
            status_id,
            summary,
            description: new.description.trim_end().to_owned(),
            priority: new.priority.unwrap_or(Priority::Medium),
            assignee_id: new.assignee_id,
            reporter_id: Some(actor),
            labels,
            due_date: new.due_date,
            estimate: new.estimate,
            parent_id: parent.map(|p| p.0),
            rank,
            created_at: None,
            updated_at: None,
            resolved_at: None,
        },
    )
    .await?;
    if let Some(pending) = pending {
        hooks::check_written(conn, ctx, pending).await?;
    }

    watchers::add_silently(conn, id, actor).await?;
    if let Some(assignee) = new.assignee_id {
        watchers::add_silently(conn, id, assignee).await?;
    }
    let issue = get(&mut *conn, key, id).await?;
    crate::notifications::issue_created(conn, key, actor, &issue).await?;
    let data = json!({ "id": id, "key": issue.key, "actor_id": actor });
    publish_issue(conn, events, project_id, id, "issue.created", data).await?;
    Ok(issue)
}

// ------------------------------------------------------------------- update

/// Where to put an issue relative to another issue of the same project
/// (give exactly one).
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RankPlacement {
    /// Place immediately before this issue (key or id).
    pub before: Option<String>,
    /// Place immediately after this issue (key or id).
    pub after: Option<String>,
}

/// A partial update. Absent fields are unchanged; `null` clears nullable
/// fields and is rejected for the others.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IssueChanges {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub summary: Option<String>,
    /// Markdown, stored raw: clients must render it sanitized.
    #[serde(default, deserialize_with = "crate::api::body::null_clears")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub type_id: Option<Uuid>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub status_id: Option<Uuid>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub priority: Option<Priority>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<Uuid>)]
    pub assignee_id: Option<Option<Uuid>>,
    /// Replace all labels.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub labels: Option<Vec<String>>,
    /// Add these labels (applied after `labels`).
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub add_labels: Option<Vec<String>>,
    /// Remove these labels (applied last).
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub remove_labels: Option<Vec<String>>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<NaiveDate>)]
    pub due_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<f64>)]
    pub estimate: Option<Option<f64>>,
    /// Parent issue key or id in the same project; `null` detaches.
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub parent: Option<Option<String>>,
    /// Also move the issue (e.g. a board drag into another column): one
    /// atomic change and one `issue.updated` event listing `rank`.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub rank: Option<RankPlacement>,
    /// Optimistic concurrency: the `updated_at` the client last saw. If the
    /// issue changed since, the update is refused with 409 and the current
    /// issue (so the client can show both versions).
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub expected_updated_at: Option<DateTime<Utc>>,
}

/// The 409 detail of a refused stale update (see `IssueChanges::expected_updated_at`).
pub const STALE_ISSUE: &str = "the issue changed since you loaded it";

/// Which rules an update enforces.
#[derive(Debug, Clone, Copy)]
pub struct Enforce {
    /// Workflow transitions (off when an admin deletes a status with a replacement).
    pub transitions: bool,
    /// Registered [`hooks::IssueChangeGuard`]s (e.g. hard WIP limits); an
    /// audited admin override may exempt one target.
    pub guards: hooks::Guards,
}

impl Default for Enforce {
    fn default() -> Self {
        Self {
            transitions: true,
            guards: hooks::Guards::On,
        }
    }
}

impl IssueChanges {
    /// Whether the change can alter what a guard looks at: the status or a
    /// field boards filter on.
    fn touches_guarded_fields(&self) -> bool {
        self.status_id.is_some()
            || self.type_id.is_some()
            || self.priority.is_some()
            || self.assignee_id.is_some()
            || self.labels.is_some()
            || self.add_labels.is_some()
            || self.remove_labels.is_some()
            || self.parent.is_some()
    }
}

/// The complete set of writable values after applying changes.
struct Values {
    summary: String,
    description: String,
    type_id: Uuid,
    status_id: Uuid,
    priority: Priority,
    assignee_id: Option<Uuid>,
    labels: Vec<String>,
    due_date: Option<NaiveDate>,
    estimate: Option<f64>,
    parent_id: Option<Uuid>,
}

/// Apply the plain (non-reference) changes on top of `before`.
fn apply_plain(errors: &mut FieldErrors, before: &Issue, changes: &IssueChanges) -> Values {
    let summary = changes.summary.as_deref().map_or_else(
        || before.summary.clone(),
        |s| errors.title("summary", s, 255),
    );
    let description = changes.description.as_deref().map_or_else(
        || before.description.clone().unwrap_or_default(),
        |d| d.trim_end().to_owned(),
    );
    check_description(errors, &description);
    let mut labels = match &changes.labels {
        Some(l) => normalize_labels(errors, "labels", l),
        None => before.labels.clone(),
    };
    if let Some(add) = &changes.add_labels {
        for l in normalize_labels(errors, "add_labels", add) {
            if !labels.contains(&l) {
                labels.push(l);
            }
        }
        if labels.len() > MAX_LABELS {
            errors.add("add_labels", format!("at most {MAX_LABELS} labels"));
        }
    }
    if let Some(remove) = &changes.remove_labels {
        labels.retain(|l| !remove.iter().any(|r| r.trim() == l));
    }
    let estimate = changes.estimate.unwrap_or(before.estimate);
    check_estimate(errors, estimate);
    if let Some(due) = changes.due_date {
        check_due_date(errors, due);
    }
    Values {
        summary,
        description,
        type_id: changes.type_id.unwrap_or(before.issue_type.id),
        status_id: changes.status_id.unwrap_or(before.status.id),
        priority: changes.priority.unwrap_or(before.priority),
        assignee_id: changes
            .assignee_id
            .unwrap_or(before.assignee.as_ref().map(|a| a.id)),
        labels,
        due_date: changes.due_date.unwrap_or(before.due_date),
        estimate,
        parent_id: before.parent.as_ref().map(|p| p.id),
    }
}

/// Validate the referenced type, status, assignee and parent of `v`.
async fn check_references(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    before: &Issue,
    changes: &IssueChanges,
    v: &mut Values,
    enforce: Enforce,
) -> ApiResult<()> {
    let project_id = before.project_id;
    if v.status_id != before.status.id {
        match statuses::get(&mut *conn, project_id, v.status_id).await {
            Err(_) => errors.add("status_id", "no such status in this project"),
            Ok(target)
                if enforce.transitions
                    && !statuses::transition_allowed(
                        conn,
                        project_id,
                        before.status.id,
                        v.status_id,
                    )
                    .await? =>
            {
                errors.add(
                    "status_id",
                    format!(
                        "the workflow does not allow moving from {} to {}",
                        before.status.name, target.name
                    ),
                );
            }
            Ok(_) => {}
        }
    }
    let old_assignee = before.assignee.as_ref().map(|a| a.id);
    if let Some(a) = v.assignee_id.filter(|a| Some(*a) != old_assignee) {
        check_assignee(conn, errors, project_id, a).await?;
    }
    if changes.parent.is_none() && v.type_id == before.issue_type.id {
        return Ok(());
    }
    // Hierarchy changes run under the project lock (taken in `update`).
    let level = type_or_default(conn, errors, project_id, Some(v.type_id)).await?;
    let ident = match &changes.parent {
        Some(p) => p.clone(),
        None => v.parent_id.map(|id| id.to_string()),
    };
    let parent = parent_ref(conn, errors, project_id, ident.as_deref()).await?;
    v.parent_id = parent.map(|p| p.0);
    if let Some((_, level)) = level {
        check_hierarchy(conn, errors, Some(before.id), parent, level).await?;
    }
    Ok(())
}

/// Resolve a rank placement (keys or ids) to anchors in the issue's project.
async fn resolve_placement(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    project_id: Uuid,
    p: &RankPlacement,
) -> ApiResult<Option<Placement>> {
    let (field, ident, make): (&str, &str, fn(Uuid) -> Placement) =
        match (p.before.as_deref(), p.after.as_deref()) {
            (Some(b), None) => ("before", b, Placement::Before),
            (None, Some(a)) => ("after", a, Placement::After),
            _ => {
                errors.add("rank", "give exactly one of before or after");
                return Ok(None);
            }
        };
    let anchor = resolve_in_project(conn, project_id, ident).await?;
    if anchor.is_none() {
        errors.add(&format!("rank.{field}"), "no such issue in this project");
    }
    Ok(anchor.map(make))
}

/// Apply changes to an issue: validates, writes, records history, auto-watches
/// a new assignee and publishes `issue.updated`. A no-op change writes nothing.
pub async fn update(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    issue_id: Uuid,
    changes: IssueChanges,
    enforce: Enforce,
) -> ApiResult<Issue> {
    let (after, fields) = apply(conn, events, key, actor, issue_id, changes, enforce).await?;
    if !fields.is_empty() {
        let data = updated_data(&after, &fields, actor);
        publish_issue(
            conn,
            events,
            after.project_id,
            issue_id,
            "issue.updated",
            data,
        )
        .await?;
    }
    Ok(after)
}

/// The `issue.updated` payload: `{id, key, fields, actor_id}` plus `rank` when
/// it moved. `actor_id` says who made the change (clients show it).
pub fn updated_data(after: &Issue, fields: &[&str], actor: Uuid) -> Value {
    let mut data = json!({ "id": after.id, "key": after.key, "fields": fields, "actor_id": actor });
    if fields.contains(&"rank") {
        data["rank"] = json!(after.rank);
    }
    data
}

/// [`update`] without publishing `issue.updated`: returns the issue and the
/// changed fields, so a caller (e.g. a board move) can announce the change
/// itself in a single event. Neighbour respacing is still published.
#[allow(clippy::too_many_lines)]
pub async fn apply(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    issue_id: Uuid,
    changes: IssueChanges,
    enforce: Enforce,
) -> ApiResult<(Issue, Vec<&'static str>)> {
    // Lock order is always project, then issue: hierarchy changes and moves
    // need the project lock, so take it before the issue row.
    // So do changes an active guard looks at: it decides under this lock.
    // Projects without active guards (e.g. no hard WIP limit) skip both.
    // Guards that judge any field (`hooks::watches_any_field`) see every change.
    let hierarchy = changes.rank.is_some() || changes.parent.is_some() || changes.type_id.is_some();
    let project_id: Uuid = sqlx::query_scalar("SELECT project_id FROM issues WHERE id = $1")
        .bind(issue_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("issue"))?;
    let guarded = hooks::active(conn, project_id).await?
        && (changes.touches_guarded_fields() || hooks::watches_any_field(conn, project_id).await?);
    if hierarchy || guarded {
        lock_project(conn, project_id).await?;
    }
    let before = get_for_update(conn, key, issue_id).await?;
    if changes
        .expected_updated_at
        .is_some_and(|seen| seen != before.updated_at)
    {
        return Err(ApiError::conflict(STALE_ISSUE));
    }
    let mut errors = FieldErrors::default();
    let mut v = apply_plain(&mut errors, &before, &changes);
    check_references(conn, &mut errors, &before, &changes, &mut v, enforce).await?;
    let placement = match &changes.rank {
        Some(p) => resolve_placement(conn, &mut errors, before.project_id, p).await?,
        None => None,
    };
    errors.finish()?;
    let proposed = hooks::ProposedValues {
        issue_id,
        status_id: v.status_id,
        type_id: v.type_id,
        priority: v.priority,
        assignee_id: v.assignee_id,
        labels: v.labels.clone(),
        parent_id: v.parent_id,
    };
    let ctx = hooks::GuardContext {
        project_id: before.project_id,
        before: Some(&before),
        after: &proposed,
        guards: enforce.guards,
        secret: key,
    };
    let pending = if guarded {
        Some(hooks::check(conn, ctx).await?)
    } else {
        None
    };

    // Only a text that changed is tokenised again; `None` keeps what is stored.
    let (mut summary, mut description) = (
        (v.summary != before.summary).then(|| v.summary.clone()),
        (before.description.as_deref() != Some(v.description.as_str()))
            .then(|| v.description.clone()),
    );
    for (column, text) in [("summary", &mut summary), ("description", &mut description)] {
        if let Some(text) = text {
            pi::tokenise_in_place(
                conn,
                key,
                &text_owner(issue_id, column),
                pi::Scope::Project(before.project_id),
                pi::Mode::Replace,
                &mut [text],
            )
            .await?;
        }
    }
    sqlx::query(
        "UPDATE issues SET
            summary = COALESCE($2, summary), description = COALESCE($3, description), type_id = $4, status_id = $5, priority = $6,
            assignee_id = $7, labels = $8, due_date = $9, estimate = $10, parent_id = $11,
            resolved_at = CASE
                WHEN (SELECT category FROM statuses WHERE id = $5) <> 'done' THEN NULL
                WHEN status_id = $5 THEN COALESCE(resolved_at, now())
                ELSE now() END,
            updated_at = now()
          WHERE id = $1
            AND (summary, description, type_id, status_id, priority, assignee_id, labels,
                 due_date, estimate, parent_id)
                IS DISTINCT FROM (COALESCE($2, summary), COALESCE($3, description),
                                  $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(issue_id)
    .bind(&summary)
    .bind(&description)
    .bind(v.type_id)
    .bind(v.status_id)
    .bind(v.priority)
    .bind(v.assignee_id)
    .bind(&v.labels)
    .bind(v.due_date)
    .bind(v.estimate)
    .bind(v.parent_id)
    .execute(&mut *conn)
    .await
    .map_err(reference_error)?;
    if let Some(text) = &description {
        text_links::sync(conn, Source::Issue(issue_id), text).await?;
    }
    // Other tickets may make room: they come before the files in the lock order.
    if let Some(p) = placement {
        place(conn, events, before.project_id, issue_id, p).await?;
    }
    if description.is_some() {
        let (owner, by) = (
            attachments::Owner::Issue(issue_id),
            attachments::By::User(actor),
        );
        let said = before.description.as_deref();
        attachments::sync_refs(
            conn,
            before.project_id,
            owner,
            by,
            said.as_slice(),
            &v.description,
        )
        .await?;
    }
    if let Some(pending) = pending {
        hooks::check_written(conn, ctx, pending).await?;
    }

    let after = get(&mut *conn, key, issue_id).await?;
    let mut fields = history::record_changes(conn, key, actor, &before, &after).await?;
    if after.rank != before.rank {
        fields.push("rank"); // ordering is not history, but clients need to know
    }
    if let Some(a) = v.assignee_id.filter(|_| fields.contains(&"assignee")) {
        watchers::add_silently(conn, issue_id, a).await?;
    }
    crate::notifications::issue_changed(conn, key, actor, &before, &after, &fields).await?;
    Ok((after, fields))
}

/// Apply the same changes to many issues of `project_id`, atomically.
pub async fn bulk_update(
    conn: &mut PgConnection,
    events: &Events,
    secret: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    issue_ids: &[Uuid],
    changes: &IssueChanges,
) -> ApiResult<Vec<Issue>> {
    if changes.rank.is_some() {
        return Err(ApiError::invalid(
            "changes.rank",
            "cannot rank issues in bulk",
        ));
    }
    if changes.expected_updated_at.is_some() {
        return Err(ApiError::invalid(
            "changes.expected_updated_at",
            "is only for single-issue updates",
        ));
    }
    // Project before issue rows, as everywhere else (see `update`).
    lock_project(conn, project_id).await?;
    if let Some(description) = &changes.description {
        // All rows, then all files, as for a single issue.
        sqlx::query(
            "SELECT 1 FROM issues WHERE id = ANY($1) AND project_id = $2
              ORDER BY id FOR NO KEY UPDATE",
        )
        .persistent(false)
        .bind(issue_ids)
        .bind(project_id)
        .execute(&mut *conn)
        .await?;
        let owners: Vec<_> = issue_ids
            .iter()
            .map(|id| attachments::Owner::Issue(*id))
            .collect();
        attachments::lock_files(conn, project_id, description, &owners).await?;
    }
    let mut out = Vec::with_capacity(issue_ids.len());
    for id in issue_ids {
        let current = get(&mut *conn, secret, *id).await?;
        if current.project_id != project_id {
            return Err(ApiError::invalid(
                "issues",
                format!("{} is not in this project", current.key),
            ));
        }
        let key = current.key;
        let updated = update(
            conn,
            events,
            secret,
            actor,
            *id,
            changes.clone(),
            Enforce::default(),
        )
        .await
        .map_err(|e| match e {
            ApiError::Validation(map) => ApiError::Validation(
                map.into_iter()
                    .map(|(f, msgs)| (f, msgs.into_iter().map(|m| format!("{key}: {m}")).collect()))
                    .collect(),
            ),
            other => other,
        })?;
        // As in lists: 500 of them can be long.
        out.push(Issue {
            description: None,
            ..updated
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------ ranking

pub type Placement = rank::Placement<Uuid>;

static RANKED: rank::Ranked = rank::Ranked {
    table: "issues",
    list: "project_id",
    constraint: "issues_rank_key",
};

/// A project's issues as a [`rank::RankStore`]. Use inside a transaction that
/// holds the project lock.
pub fn project_ranks(conn: &mut PgConnection, project_id: Uuid) -> rank::RankedRows<'_> {
    rank::RankedRows {
        conn,
        of: &RANKED,
        list: project_id,
    }
}

/// Announce ranks of issues other than `moved` that changed (a respaced
/// window, or a full rebalance), so clients patch them without refetching.
async fn publish_reranked(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    moved: Option<Uuid>,
    changes: &[(Uuid, String)],
) -> ApiResult<()> {
    let others: Vec<Value> = changes
        .iter()
        .filter(|(id, _)| Some(*id) != moved)
        .map(|(id, rank)| json!({ "id": id, "rank": rank }))
        .collect();
    if others.is_empty() {
        return Ok(());
    }
    // Large lists exceed the NOTIFY payload and arrive with `data: null`:
    // clients then refetch the list.
    let data = json!({ "project_id": project_id, "ranks": others });
    publish_project(conn, events, project_id, "issues.reranked", data).await
}

/// The rank for a new last issue of the project (caller holds the project lock).
pub(super) async fn next_rank(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
) -> ApiResult<String> {
    for _ in 0..2 {
        let last: Option<String> =
            sqlx::query_scalar("SELECT max(rank) FROM issues WHERE project_id = $1")
                .bind(project_id)
                .fetch_one(&mut *conn)
                .await?;
        if let Some(r) = rank::between(last.as_deref(), None) {
            return Ok(r);
        }
        rebalance(conn, events, project_id).await?;
    }
    Err(anyhow::anyhow!("no rank available after rebalancing").into())
}

/// Give all of the project's issues evenly spaced ranks, keeping their order.
/// Only needed when the end of the rank space is reached (about a billion
/// appends); moves respace locally instead. The caller holds the project lock.
pub async fn rebalance(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
) -> ApiResult<()> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM issues WHERE project_id = $1 ORDER BY rank, id")
            .bind(project_id)
            .fetch_all(&mut *conn)
            .await?;
    let ranks = rank::spread(ids.len());
    let changes: Vec<(Uuid, String)> = ids.into_iter().zip(ranks).collect();
    let mut store = project_ranks(conn, project_id);
    rank::RankStore::write(&mut store, &changes).await?;
    publish_reranked(conn, events, project_id, None, &changes).await
}

/// Set `issue_id`'s rank next to its anchor (respacing nearby issues when the
/// gap is full). The caller holds the project lock. Returns the new rank.
async fn place(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    issue_id: Uuid,
    placement: Placement,
) -> ApiResult<String> {
    let field = match placement {
        Placement::Before(_) => "before",
        Placement::After(_) => "after",
    };
    let mut store = project_ranks(conn, project_id);
    let changes = rank::place(&mut store, issue_id, placement)
        .await
        .map_err(|e| match e {
            ApiError::NotFound(_) => ApiError::invalid(field, "no such issue in this project"),
            ApiError::BadRequest(_) => {
                ApiError::invalid(field, "cannot rank an issue relative to itself")
            }
            other => other,
        })?;
    publish_reranked(conn, events, project_id, Some(issue_id), &changes).await?;
    changes
        .into_iter()
        .find(|(id, _)| *id == issue_id)
        .map(|(_, r)| r)
        .ok_or_else(|| anyhow::anyhow!("moved issue missing from rank changes").into())
}

/// Move an issue immediately before or after another issue of the same
/// project and publish `issue.ranked` (plus `issues.reranked` listing any
/// neighbours that were respaced).
pub async fn rank(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    issue_id: Uuid,
    placement: Placement,
) -> ApiResult<Issue> {
    let project_id = get(&mut *conn, key, issue_id).await?.project_id;
    lock_project(conn, project_id).await?;
    let new_rank = place(conn, events, project_id, issue_id, placement).await?;
    let after = get(&mut *conn, key, issue_id).await?;
    let data = json!({ "id": issue_id, "key": after.key, "rank": new_rank });
    publish_issue(conn, events, project_id, issue_id, "issue.ranked", data).await?;
    Ok(after)
}

// ------------------------------------------------------------------- delete

pub async fn delete(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    issue_id: Uuid,
) -> ApiResult<()> {
    before_delete(conn, Subject::Issue, &[issue_id]).await?;
    let issue = get(&mut *conn, key, issue_id).await?;
    sqlx::query("DELETE FROM issues WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *conn)
        .await?;
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor),
            action: "issue.delete",
            target_type: "issue",
            target_id: issue_id.to_string(),
            project_id: Some(issue.project_id),
            // A copy of the title in the permanent log: nothing recoverable.
            data: json!({ "key": issue.key, "summary": pi::redact(&issue.summary) }),
        },
    )
    .await?;
    publish_issue(
        conn,
        events,
        issue.project_id,
        issue_id,
        "issue.deleted",
        json!({ "id": issue_id, "key": issue.key, "actor_id": actor }),
    )
    .await
}

// --------------------------------------------------------------------- list

#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub status_ids: Option<Vec<Uuid>>,
    pub categories: Option<Vec<StatusCategory>>,
    pub type_ids: Option<Vec<Uuid>>,
    /// Assignee ids; combine with `unassigned` for "these people or nobody".
    pub assignees: Option<Vec<Uuid>>,
    pub unassigned: bool,
    /// Issues with any of these labels.
    pub labels: Option<Vec<String>>,
    /// Text search in summary and description; a number or `KEY-n` also matches the issue number.
    pub q: Option<String>,
    pub parent_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// Ascending rank (backlog order).
    #[default]
    Rank,
    /// Newest first.
    Created,
    /// Most recently updated first.
    Updated,
}

/// Keyset cursor: the sort value of the last row (as text) and its id.
pub type Cursor = (String, Uuid);

impl Order {
    pub fn cursor_of(self, issue: &Issue) -> Cursor {
        let value = match self {
            Self::Rank => issue.rank.clone(),
            Self::Created => issue.created_at.to_rfc3339(),
            Self::Updated => issue.updated_at.to_rfc3339(),
        };
        (value, issue.id)
    }
}

macro_rules! list_sql {
    ($q:literal, $cursor:literal, $order:literal) => {
        select!(
            description: "NULL::text",
            "WHERE i.project_id = $1
               AND ($2::uuid[] IS NULL OR i.status_id = ANY($2))
               AND ($3::text[] IS NULL OR s.category = ANY($3))
               AND ($4::uuid[] IS NULL OR i.type_id = ANY($4))
               AND (($5::uuid[] IS NULL AND NOT $6)
                    OR i.assignee_id = ANY($5) OR ($6 AND i.assignee_id IS NULL))
               AND ($7::text[] IS NULL OR i.labels && $7)
               AND ($10::uuid IS NULL OR i.parent_id = $10)
               AND ",
            $q,
            $cursor,
            " ORDER BY ",
            $order,
            " LIMIT $13"
        )
    };
}

/// An ILIKE pattern matching `q` anywhere (wildcards escaped).
pub(crate) fn like_pattern(q: &str) -> String {
    let escaped = q
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// Issues of a project matching `filter`, at most `limit`, and with
/// `descriptions` (at most so many bytes) maybe fewer (see [`describe`]).
#[allow(clippy::too_many_arguments)]
pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    project_id: Uuid,
    project_key: &str,
    filter: &ListFilter,
    order: Order,
    after: Option<Cursor>,
    limit: u32,
    descriptions: Option<i64>,
) -> ApiResult<Read<Issue>> {
    let q = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
    let q_number: Option<i64> = q.and_then(|q| {
        q.parse().ok().or_else(|| {
            access::parse_issue_key(q)
                .filter(|(k, _)| k == project_key)
                .map(|(_, n)| n)
        })
    });
    let categories: Option<Vec<String>> = filter.categories.as_ref().map(|cs| {
        cs.iter()
            .map(|c| {
                serde_json::to_value(c)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default()
            })
            .collect()
    });
    let invalid_cursor = || ApiError::invalid("cursor", "malformed cursor");
    let (after_value, after_id) = after.unzip();
    if order == Order::Rank && after_value.as_deref().is_some_and(|v| !rank::is_valid(v)) {
        return Err(invalid_cursor());
    }
    // The text search clause is only present when searching, so the planner
    // can use the trigram indexes (an `$8 IS NULL OR ...` form defeats them).
    macro_rules! ordered {
        ($q:literal) => {
            match order {
                Order::Rank => list_sql!(
                    $q,
                    "($11::text IS NULL OR (i.rank, i.id) > ($11, $12::uuid))",
                    "i.rank, i.id"
                ),
                Order::Created => list_sql!(
                    $q,
                    "($11::text IS NULL OR (i.created_at, i.id) < ($11::timestamptz, $12::uuid))",
                    "i.created_at DESC, i.id DESC"
                ),
                Order::Updated => list_sql!(
                    $q,
                    "($11::text IS NULL OR (i.updated_at, i.id) < ($11::timestamptz, $12::uuid))",
                    "i.updated_at DESC, i.id DESC"
                ),
            }
        };
    }
    // An address typed whole is found through its blind index (the text
    // holds references, not addresses): `$14` is that index.
    let address = q
        .and_then(|q| pi::search::whole_value(key, q))
        .map(|(_, b)| b);
    let sql = if address.is_some() {
        ordered!(
            "(EXISTS (SELECT 1 FROM pi_values v
                       WHERE v.owner_table = 'issues' AND v.owner_id = i.id::text
                         AND v.owner_column IN ('summary', 'description')
                         AND (v.value_bidx = $14::bytea
                              OR EXISTS (SELECT 1 FROM pi_value_aliases a
                                          WHERE a.value_id = v.id AND a.alias_bidx = $14::bytea)))
                OR i.number = $9) AND "
        )
    } else if q.is_some() {
        ordered!("(i.summary ILIKE $8 OR i.description ILIKE $8 OR i.number = $9) AND ")
    } else {
        ordered!("")
    };
    if order != Order::Rank
        && after_value
            .as_deref()
            .is_some_and(|v| DateTime::parse_from_rfc3339(v).is_err())
    {
        return Err(invalid_cursor());
    }
    let mut query = sqlx::query_as(sql)
        .bind(project_id)
        .bind(&filter.status_ids)
        .bind(categories)
        .bind(&filter.type_ids)
        .bind(&filter.assignees)
        .bind(filter.unassigned)
        .bind(&filter.labels)
        .bind(q.map(like_pattern))
        .bind(q_number)
        .bind(filter.parent_id)
        .bind(after_value)
        .bind(after_id)
        .bind(i64::from(limit) + 1);
    if let Some(bidx) = address {
        query = query.bind(bidx);
    }
    let rows: Vec<Row> = query.fetch_all(&mut *conn).await?;
    let mut more = rows.len() > limit as usize;
    let mut rows: Vec<Issue> = rows
        .into_iter()
        .take(limit as usize)
        .map(|r| r.into_issue(key))
        .collect();
    if let Some(max) = descriptions {
        more |= describe(conn, &mut rows, max).await?;
    }
    interpolate(conn, key, &mut rows).await?;
    Ok(Read { rows, more })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_trimmed_deduplicated_and_validated() {
        let mut errors = FieldErrors::default();
        let labels = normalize_labels(
            &mut errors,
            "labels",
            &[" ui ".into(), "ui".into(), "backend".into()],
        );
        assert_eq!(labels, vec!["ui", "backend"]);
        assert!(errors.finish().is_ok());

        let mut errors = FieldErrors::default();
        normalize_labels(&mut errors, "labels", &["has space".into(), String::new()]);
        assert!(errors.finish().is_err());
    }

    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(like_pattern("50%_off\\"), "%50\\%\\_off\\\\%");
    }
}
