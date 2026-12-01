//! Markdown comments on issues.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{FieldErrors, publish_issue, watchers};
use crate::{
    audit,
    coord::events::Events,
    error::{ApiError, ApiResult},
    users::UserRef,
};

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Comment {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub author: Option<UserRef>,
    /// Markdown, stored raw: clients must render it sanitized.
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub edited: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    issue_id: Uuid,
    author_id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    avatar_url: Option<String>,
    body: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<Row> for Comment {
    fn from(r: Row) -> Self {
        Self {
            author: super::user_ref(r.author_id, r.username, r.display_name, r.avatar_url),
            edited: r.updated_at > r.created_at,
            id: r.id,
            issue_id: r.issue_id,
            body: r.body,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT c.id, c.issue_id, c.author_id, u.username, u.display_name, u.avatar_url,
                    c.body, c.created_at, c.updated_at
               FROM comments c LEFT JOIN users u ON u.id = c.author_id
              WHERE c.issue_id = $1 ",
            $rest
        )
    };
}

/// Comments in time order after the `(created_at, id)` cursor, `limit + 1` rows.
pub async fn list<'e>(
    db: impl PgExecutor<'e>,
    issue_id: Uuid,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u32,
) -> ApiResult<Vec<Comment>> {
    let (at, id) = after.unzip();
    let rows: Vec<Row> = sqlx::query_as(select!(
        "AND ($2::timestamptz IS NULL OR (c.created_at, c.id) > ($2, $3))
         ORDER BY c.created_at, c.id LIMIT $4"
    ))
    .bind(issue_id)
    .bind(at)
    .bind(id)
    .bind(i64::from(limit) + 1)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

/// A comment of the given issue.
pub async fn get<'e>(db: impl PgExecutor<'e>, issue_id: Uuid, id: Uuid) -> ApiResult<Comment> {
    let row: Row = sqlx::query_as(select!("AND c.id = $2"))
        .bind(issue_id)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| ApiError::not_found("comment"))?;
    Ok(row.into())
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentBody {
    /// Markdown, 1-50000 characters, stored raw: clients must render it sanitized.
    pub body: String,
}

fn validate(body: &str) -> ApiResult<String> {
    let mut errors = FieldErrors::default();
    let body = errors.text("body", body, 1, 50_000);
    errors.finish()?;
    Ok(body)
}

pub async fn create(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    issue_id: Uuid,
    body: &str,
) -> ApiResult<Comment> {
    let body = validate(body)?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO comments (id, issue_id, author_id, body) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(issue_id)
        .bind(actor)
        .bind(&body)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *conn)
        .await?;
    watchers::add_silently(conn, issue_id, actor).await?;
    let comment = get(&mut *conn, issue_id, id).await?;
    crate::notifications::comment_written(
        conn,
        actor,
        issue_id,
        id,
        None,
        &body,
        comment.created_at,
    )
    .await?;
    publish_issue(
        conn,
        events,
        project_id,
        issue_id,
        "comment.created",
        json!({ "issue_id": issue_id, "id": id, "actor_id": actor }),
    )
    .await?;
    get(&mut *conn, issue_id, id).await
}

/// Changes to someone else's comment (by a project admin) go to the audit log.
async fn audit_moderation(
    conn: &mut PgConnection,
    actor: Uuid,
    project_id: Uuid,
    issue_id: Uuid,
    id: Uuid,
    action: &str,
) -> ApiResult<()> {
    let comment = get(&mut *conn, issue_id, id).await?;
    if comment.author.as_ref().is_some_and(|a| a.id == actor) {
        return Ok(());
    }
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor),
            action,
            target_type: "comment",
            target_id: id.to_string(),
            project_id: Some(project_id),
            data: json!({ "issue_id": issue_id, "author_id": comment.author.map(|a| a.id) }),
        },
    )
    .await?;
    Ok(())
}

pub async fn update(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    issue_id: Uuid,
    id: Uuid,
    body: &str,
) -> ApiResult<Comment> {
    let body = validate(body)?;
    let before = get(&mut *conn, issue_id, id).await?.body;
    audit_moderation(
        conn,
        actor,
        project_id,
        issue_id,
        id,
        "comment.moderate_update",
    )
    .await?;
    sqlx::query(
        "UPDATE comments SET body = $3, updated_at = now() WHERE issue_id = $1 AND id = $2",
    )
    .bind(issue_id)
    .bind(id)
    .bind(&body)
    .execute(&mut *conn)
    .await?;
    crate::notifications::comment_written(
        conn,
        actor,
        issue_id,
        id,
        Some(&before),
        &body,
        chrono::Utc::now(),
    )
    .await?;
    publish_issue(
        conn,
        events,
        project_id,
        issue_id,
        "comment.updated",
        json!({ "issue_id": issue_id, "id": id, "actor_id": actor }),
    )
    .await?;
    get(&mut *conn, issue_id, id).await
}

pub async fn delete(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    issue_id: Uuid,
    id: Uuid,
) -> ApiResult<()> {
    audit_moderation(
        conn,
        actor,
        project_id,
        issue_id,
        id,
        "comment.moderate_delete",
    )
    .await?;
    sqlx::query("DELETE FROM comments WHERE issue_id = $1 AND id = $2")
        .bind(issue_id)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    publish_issue(
        conn,
        events,
        project_id,
        issue_id,
        "comment.deleted",
        json!({ "issue_id": issue_id, "id": id, "actor_id": actor }),
    )
    .await
}
