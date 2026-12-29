// SPDX-License-Identifier: MPL-2.0

//! What people can read who are not signed on: the issues or the pages of a project,
//! if its admins made them public and the instance allows it.
//!
//! * What is public now is decided in SQL (`tickets_are_public`, `pages_are_public`,
//!   migration 1009), in the statement that reads the content, each time. So a switch
//!   that is turned off hides everything at once. A visitor has no role, and nothing
//!   that asks for one knows of them.
//! * The types here have no person in them, not even an id, and nothing reads who
//!   wrote something. Email addresses in texts are never opened (`pi::hide`), and
//!   names, which are stored as they were typed, lose theirs (`pi::redact`).
//! * What was public only to members stays with them: versions, history, the trash,
//!   links from elsewhere, boards. A file counts only while a text that is public now
//!   refers to it (`attachments::public_ref!`).
//! * What is hidden answers like what does not exist, after the same statements.
//! * Visitors share places of their own ([`Visitors`]), so they take nothing from
//!   those who are signed on.
//!
//! To show something more to visitors, add it here, never by letting them into a
//! handler that is for people. `tests/public_access.rs` calls every operation.

use std::{sync::Arc, time::Duration};

use axum::{extract::FromRequestParts, http::request::Parts};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    answers::{Limits, Rooms, Share, Taken},
    api::{
        auth::{ClientInfo, limiter},
        pagination::Read,
    },
    attachments::listed::HasText,
    error::{ApiError, ApiResult},
    pages::{
        paths::{self, Base, Link},
        store::{self, PageNode},
        tree,
    },
    pi,
    state::AppState,
    work::{
        access::parse_issue_key,
        issues::{IssueTypeRef, Priority, StatusRef},
        statuses::StatusCategory,
    },
};

// ------------------------------------------------------------------ places

/// What people who are not signed on can take of this server together.
#[derive(Clone)]
pub struct Visitors {
    /// Memory for their answers and files.
    pub rooms: Rooms,
    /// Requests that read something now, each with a connection to the database.
    reads: Arc<Share>,
}

/// How long a visitor waits for a place.
const PATIENCE: Duration = Duration::from_secs(2);

impl Visitors {
    /// A quarter of the connections to the database, and half of that for one address.
    pub fn new(connections: u32) -> Self {
        let all = (connections / 4).max(1);
        Self {
            rooms: Rooms::new(Limits {
                total: 12 * 1024 * 1024,
                each: 6 * 1024 * 1024,
                patience: PATIENCE,
            }),
            reads: Arc::new(Share::new(all, all.div_ceil(2))),
        }
    }

    /// A place among those who read, if there is one in time.
    pub async fn take(&self, visitor: Uuid) -> Option<Taken> {
        self.reads.take(visitor, 1, PATIENCE).await
    }
}

/// Someone who is not signed on, or whom it does not matter for. Every handler of
/// `/public` takes one, for its place.
pub struct Visitor {
    /// Made of the address, only to share the places. It is not kept.
    pub id: Uuid,
    _place: Taken,
}

impl FromRequestParts<AppState> for Visitor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let Ok(client) = ClientInfo::from_request_parts(parts, state).await;
        let address = limiter::ip_bucket(client.ip.as_deref().unwrap_or_default());
        let mut id = [0; 16];
        id.copy_from_slice(&Sha256::digest(address)[..16]);
        let id = Uuid::from_bytes(id);
        let place = state.visitors.take(id).await;
        Ok(Self {
            id,
            _place: place.ok_or(ApiError::RateLimited)?,
        })
    }
}

// ----------------------------------------------------------------- projects

/// A project of which something is public.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
#[schema(as = PublicProject)]
pub struct Project {
    pub key: String,
    pub name: String,
    /// Markdown, stored raw: clients must render it sanitized.
    pub description: String,
    pub color: Option<String>,
    pub icon: Option<String>,
    /// Whether its issues are public.
    pub issues: bool,
    /// Whether its pages are.
    pub pages: bool,
}

pub async fn project(conn: &mut PgConnection, key: &str) -> ApiResult<Project> {
    let mut p: Project = sqlx::query_as(
        "SELECT * FROM (
             SELECT key, name, description, color, icon,
                    tickets_are_public(id) AS issues, pages_are_public(id) AS pages
               FROM projects WHERE key = $1 AND kind = 'team') p
          WHERE issues OR pages",
    )
    .bind(key.to_ascii_uppercase())
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| ApiError::not_found("project"))?;
    p.name = pi::redact(&p.name);
    p.description = pi::hide(&p.description);
    Ok(p)
}

// ------------------------------------------------------------------- issues

#[derive(Debug, Serialize, ToSchema)]
pub struct PublicIssueRef {
    pub key: String,
    pub summary: String,
}

/// An issue, without the people in it.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = PublicIssue)]
pub struct Issue {
    pub key: String,
    pub project_key: String,
    pub project_name: String,
    pub summary: String,
    /// Markdown, stored raw: clients must render it sanitized. Not in lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub issue_type: IssueTypeRef,
    pub status: StatusRef,
    pub priority: Priority,
    pub labels: Vec<String>,
    pub due_date: Option<NaiveDate>,
    pub parent: Option<PublicIssueRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Null while it is open.
    pub resolved_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    pub number: i64,
}

impl HasText for Issue {
    fn text(&self) -> &str {
        self.description.as_deref().unwrap_or_default()
    }
}

#[derive(sqlx::FromRow)]
struct IssueRow {
    project_key: String,
    project_name: String,
    number: i64,
    summary: String,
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
    labels: Vec<String>,
    due_date: Option<NaiveDate>,
    parent_number: Option<i64>,
    parent_summary: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    resolved_at: Option<DateTime<Utc>>,
}

impl From<IssueRow> for Issue {
    fn from(r: IssueRow) -> Self {
        let key = |number: i64| format!("{}-{number}", r.project_key);
        let parent = r.parent_number.zip(r.parent_summary.as_deref());
        Self {
            key: key(r.number),
            parent: parent.map(|(number, summary)| PublicIssueRef {
                key: key(number),
                summary: pi::hide(summary),
            }),
            number: r.number,
            project_key: r.project_key,
            project_name: pi::redact(&r.project_name),
            summary: pi::hide(&r.summary),
            description: r.description.as_deref().map(pi::hide),
            issue_type: IssueTypeRef {
                id: r.type_id,
                name: pi::redact(&r.type_name),
                icon: r.type_icon,
                color: r.type_color,
            },
            status: StatusRef {
                id: r.status_id,
                name: pi::redact(&r.status_name),
                category: r.status_category,
                color: r.status_color,
            },
            priority: r.priority,
            labels: r.labels,
            due_date: r.due_date,
            created_at: r.created_at,
            updated_at: r.updated_at,
            resolved_at: r.resolved_at,
        }
    }
}

macro_rules! select_issues {
    ($description:literal, $rest:literal) => {
        concat!(
            "SELECT p.key AS project_key, p.name AS project_name, i.number, i.summary, ",
            $description,
            " AS description,
                    t.id AS type_id, t.name AS type_name, t.icon AS type_icon, t.color AS type_color,
                    s.id AS status_id, s.name AS status_name, s.category AS status_category,
                    s.color AS status_color, i.priority, i.labels, i.due_date,
                    up.number AS parent_number, up.summary AS parent_summary,
                    i.created_at, i.updated_at, i.resolved_at
               FROM issues i
               JOIN projects p ON p.id = i.project_id
               JOIN issue_types t ON t.id = i.type_id
               JOIN statuses s ON s.id = i.status_id
          LEFT JOIN issues up ON up.id = i.parent_id ",
            $rest
        )
    };
}

/// The issues of a project, the newest first, from the one before number `before`:
/// at most `limit`. With `open`, only those that are open, or only the others.
pub async fn issues(
    conn: &mut PgConnection,
    project_key: &str,
    open: Option<bool>,
    before: Option<i64>,
    limit: u32,
) -> ApiResult<Read<Issue>> {
    let project: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM projects WHERE key = $1 AND tickets_are_public(id)")
            .bind(project_key.to_ascii_uppercase())
            .fetch_optional(&mut *conn)
            .await?;
    let project = project.ok_or_else(|| ApiError::not_found("project"))?;
    let mut rows: Vec<IssueRow> = sqlx::query_as(select_issues!(
        "NULL::text",
        "WHERE i.project_id = $1 AND ($2::bigint IS NULL OR i.number < $2)
           AND ($3::boolean IS NULL OR (i.resolved_at IS NULL) = $3)
         ORDER BY i.number DESC LIMIT $4"
    ))
    .bind(project)
    .bind(before)
    .bind(open)
    .bind(i64::from(limit) + 1)
    .fetch_all(conn)
    .await?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    Ok(Read { rows, more }.map(Issue::from))
}

/// A public issue, page or something else to read, and how long its text is.
#[derive(Debug, Clone, Copy, sqlx::FromRow)]
pub struct Found {
    pub id: Uuid,
    pub bytes: i32,
}

fn no_issue() -> ApiError {
    ApiError::not_found("issue")
}

pub async fn find_issue(conn: &mut PgConnection, key: &str) -> ApiResult<Found> {
    let (project, number) = parse_issue_key(key).ok_or_else(no_issue)?;
    sqlx::query_as(
        "SELECT i.id, octet_length(i.description) AS bytes
           FROM issues i JOIN projects p ON p.id = i.project_id
          WHERE p.key = $1 AND i.number = $2 AND tickets_are_public(p.id)",
    )
    .bind(project)
    .bind(number)
    .fetch_optional(conn)
    .await?
    .ok_or_else(no_issue)
}

pub async fn issue(conn: &mut PgConnection, id: Uuid) -> ApiResult<Issue> {
    let row: Option<IssueRow> = sqlx::query_as(select_issues!(
        "i.description",
        "WHERE i.id = $1 AND tickets_are_public(i.project_id)"
    ))
    .bind(id)
    .fetch_optional(conn)
    .await?;
    Ok(row.ok_or_else(no_issue)?.into())
}

/// A comment, without who wrote it.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
#[schema(as = PublicComment)]
pub struct Comment {
    pub id: Uuid,
    /// Markdown, stored raw: clients must render it sanitized.
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub edited: bool,
    #[serde(skip)]
    found: i64,
}

impl HasText for Comment {
    fn text(&self) -> &str {
        &self.body
    }
}

/// The comments on an issue, the oldest first, as `work::comments::list` has them.
pub async fn comments(
    conn: &mut PgConnection,
    issue: Uuid,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u32,
    max_texts: i64,
) -> ApiResult<Read<Comment>> {
    let (at, id) = after.unzip();
    let rows: Vec<Comment> = sqlx::query_as(crate::first_rows!(
        order: "x.created_at, x.id",
        bytes: "octet_length(x.body)",
        limit: "$4",
        max: "$5",
        rows: "SELECT c.id, c.body, c.created_at, c.updated_at > c.created_at AS edited
                 FROM comments c JOIN issues i ON i.id = c.issue_id
                WHERE c.issue_id = $1 AND tickets_are_public(i.project_id)
                  AND ($2::timestamptz IS NULL OR (c.created_at, c.id) > ($2, $3))
                ORDER BY c.created_at, c.id LIMIT $4"
    ))
    .bind(issue)
    .bind(at)
    .bind(id)
    .bind(i64::from(limit) + 1)
    .bind(max_texts)
    .fetch_all(conn)
    .await?;
    Ok(Read::new(rows, |c| c.found).map(|mut c| {
        c.body = pi::hide(&c.body);
        c
    }))
}

// -------------------------------------------------------------------- pages

/// A page above another one.
#[derive(Debug, Serialize, ToSchema)]
pub struct PublicAncestor {
    pub short_id: String,
    pub title: String,
}

/// A page, without the people who wrote it.
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = PublicPage)]
pub struct Page {
    /// `/p/<short id>` always leads to the page.
    pub short_id: String,
    pub project_key: String,
    pub project_name: String,
    /// The pages above this one, from the top level down.
    pub ancestors: Vec<PublicAncestor>,
    pub title: String,
    /// Markdown, stored raw: clients must render it sanitized.
    pub body: String,
    /// The page's address in the web UI. It changes with the names in it.
    pub path: String,
    pub updated_at: DateTime<Utc>,
}

impl HasText for Page {
    fn text(&self) -> &str {
        &self.body
    }
}

fn no_page() -> ApiError {
    ApiError::not_found("page")
}

/// The project whose pages are public, by its key.
async fn page_project(conn: &mut PgConnection, key: &str) -> ApiResult<Option<Uuid>> {
    let found =
        sqlx::query_scalar("SELECT id FROM projects WHERE key = $1 AND pages_are_public(id)")
            .bind(key.to_ascii_uppercase())
            .fetch_optional(conn)
            .await?;
    Ok(found)
}

/// All pages of a project, siblings in their order.
pub async fn pages(conn: &mut PgConnection, project_key: &str) -> ApiResult<Vec<PageNode>> {
    let project = page_project(conn, project_key).await?;
    let project = project.ok_or_else(|| ApiError::not_found("project"))?;
    let mut nodes = store::nodes(conn, project).await?;
    for n in &mut nodes {
        n.title = pi::hide(&n.title);
    }
    Ok(nodes)
}

/// The page with this short id.
pub async fn find_page(conn: &mut PgConnection, short_id: &str) -> ApiResult<Found> {
    page_where(conn, None, Some(short_id)).await
}

async fn page_where(
    conn: &mut PgConnection,
    id: Option<Uuid>,
    short_id: Option<&str>,
) -> ApiResult<Found> {
    sqlx::query_as(
        "SELECT id, octet_length(body) AS bytes FROM pages
          WHERE (id = $1 OR short_id = $2) AND deleted_at IS NULL AND pages_are_public(project_id)",
    )
    .bind(id)
    .bind(short_id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(no_page)
}

/// The page that a path of the web UI leads to, as `pages::access::resolve` has it.
pub async fn resolve(conn: &mut PgConnection, path: &str) -> ApiResult<Found> {
    let (base, mut slugs) = match paths::parse(path).ok_or_else(no_page)? {
        Link::Permanent(id) => return find_page(conn, &id).await,
        Link::In { base, slugs } => (base, slugs),
    };
    let last = slugs.pop().ok_or_else(no_page)?;
    if let Some((_, id)) = paths::split_id(&last) {
        match find_page(conn, id).await {
            Err(ApiError::NotFound(_)) => {}
            found => return found,
        }
    }
    let Base::Project(key) = base else {
        return Err(no_page());
    };
    let project = page_project(conn, &key).await?.ok_or_else(no_page)?;
    let id = tree::named(conn, project, slugs, &last).await?;
    page_where(conn, Some(id.ok_or_else(no_page)?), None).await
}

pub async fn page(conn: &mut PgConnection, id: Uuid) -> ApiResult<Page> {
    #[derive(sqlx::FromRow)]
    struct Row {
        short_id: String,
        project_key: String,
        project_name: String,
        title: String,
        slug: String,
        body: String,
        updated_at: DateTime<Utc>,
    }
    let r: Option<Row> = sqlx::query_as(
        "SELECT g.short_id, p.key AS project_key, p.name AS project_name, g.title, g.slug, g.body, g.updated_at
           FROM pages g JOIN projects p ON p.id = g.project_id
          WHERE g.id = $1 AND g.deleted_at IS NULL AND pages_are_public(p.id)",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let r = r.ok_or_else(no_page)?;
    let above = store::ancestors(conn, &[id]).await?.remove(&id);
    let above = above.unwrap_or_default();
    let slugs = above.iter().map(|a| a.slug.as_str());
    let base = Base::Project(r.project_key.clone());
    Ok(Page {
        path: paths::build(&base, slugs.chain([r.slug.as_str()]), &r.short_id),
        ancestors: above
            .into_iter()
            .map(|a| PublicAncestor {
                short_id: a.short_id,
                title: pi::hide(&a.title),
            })
            .collect(),
        short_id: r.short_id,
        project_key: r.project_key,
        project_name: pi::redact(&r.project_name),
        title: pi::hide(&r.title),
        body: pi::hide(&r.body),
        updated_at: r.updated_at,
    })
}
