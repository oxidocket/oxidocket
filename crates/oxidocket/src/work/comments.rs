// SPDX-License-Identifier: MPL-2.0

//! Markdown comments on issues.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{FieldErrors, publish_issue, watchers};
use crate::{
    api::pagination::Read,
    attachments::{self, listed::HasText},
    audit,
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    notifications::{Subject, before_delete},
    pi::{self, Owner},
    text_links::{self, Source},
    users::{self, UserRef},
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

impl HasText for Comment {
    fn text(&self) -> &str {
        &self.body
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    issue_id: Uuid,
    author_id: Option<Uuid>,
    username_ct: Option<Vec<u8>>,
    display_name_ct: Option<Vec<u8>>,
    avatar_url_ct: Option<Vec<u8>>,
    body: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    /// In lists only.
    #[sqlx(default)]
    found: i64,
}

impl Row {
    fn into_comment(self, key: &SecretKey) -> Comment {
        let r = self;
        Comment {
            author: users::user_ref(
                key,
                r.author_id,
                r.username_ct,
                r.display_name_ct,
                r.avatar_url_ct,
            ),
            edited: r.updated_at > r.created_at,
            id: r.id,
            issue_id: r.issue_id,
            body: r.body,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

fn body_owner(id: Uuid) -> Owner {
    Owner::new("comments", id, "body")
}

/// Put the original text (see `crate::pi`) into these comments: one query.
pub async fn interpolate(
    conn: &mut PgConnection,
    key: &SecretKey,
    comments: &mut [Comment],
) -> ApiResult<()> {
    let mut batch = pi::Batch::new();
    for c in comments.iter_mut() {
        batch.text(body_owner(c.id), &mut c.body);
    }
    batch.resolve(conn, key).await
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT c.id, c.issue_id, c.author_id, u.username_ct, u.display_name_ct, u.avatar_url_ct,
                    c.body, c.created_at, c.updated_at
               FROM comments c LEFT JOIN users u ON u.id = c.author_id
              WHERE c.issue_id = $1 ",
            $rest
        )
    };
}

/// Comments in time order after the `(created_at, id)` cursor, at most `limit` and
/// `max_texts` bytes.
pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    issue_id: Uuid,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u32,
    max_texts: i64,
) -> ApiResult<Read<Comment>> {
    let (at, id) = after.unzip();
    let rows: Vec<Row> = sqlx::query_as(crate::first_rows!(
        order: "x.created_at, x.id",
        bytes: "octet_length(x.body)",
        limit: "$4",
        max: "$5",
        rows: select!(
            "AND ($2::timestamptz IS NULL OR (c.created_at, c.id) > ($2, $3))
             ORDER BY c.created_at, c.id LIMIT $4"
        )
    ))
    .bind(issue_id)
    .bind(at)
    .bind(id)
    .bind(i64::from(limit) + 1)
    .bind(max_texts)
    .fetch_all(&mut *conn)
    .await?;
    let mut comments = Read::new(rows, |r| r.found).map(|r| r.into_comment(key));
    interpolate(conn, key, &mut comments.rows).await?;
    Ok(comments)
}

/// A comment of the given issue.
pub async fn get(
    conn: &mut PgConnection,
    key: &SecretKey,
    issue_id: Uuid,
    id: Uuid,
) -> ApiResult<Comment> {
    let row: Row = sqlx::query_as(select!("AND c.id = $2"))
        .bind(issue_id)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("comment"))?;
    let mut comment = [row.into_comment(key)];
    interpolate(conn, key, &mut comment).await?;
    let [comment] = comment;
    Ok(comment)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentBody {
    /// Markdown, 1-50000 characters, stored raw: clients must render it sanitized.
    pub body: String,
}

/// Record the attachments a comment refers to.
async fn sync_refs(
    conn: &mut PgConnection,
    project_id: Uuid,
    id: Uuid,
    author: Uuid,
    before: Option<&str>,
    body: &str,
) -> sqlx::Result<()> {
    let (owner, by) = (
        attachments::Owner::Comment(id),
        attachments::By::User(author),
    );
    attachments::sync_refs(conn, project_id, owner, by, before.as_slice(), body).await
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
    key: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    issue_id: Uuid,
    body: &str,
) -> ApiResult<Comment> {
    let body = validate(body)?;
    // The ticket before the files of the comment: see the lock order.
    let touched = sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *conn)
        .await?;
    if touched.rows_affected() == 0 {
        return Err(ApiError::not_found("issue"));
    }
    let id = Uuid::now_v7();
    let stored = pi::tokenise(
        conn,
        key,
        &body_owner(id),
        pi::Scope::Project(project_id),
        pi::Mode::New,
        &body,
    )
    .await?;
    sqlx::query("INSERT INTO comments (id, issue_id, author_id, body) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(issue_id)
        .bind(actor)
        .bind(&stored)
        .execute(&mut *conn)
        .await?;
    text_links::add(conn, [(Source::Comment(id), stored.as_str())]).await?;
    sync_refs(conn, project_id, id, actor, None, &body).await?;
    watchers::add_silently(conn, issue_id, actor).await?;
    let comment = get(&mut *conn, key, issue_id, id).await?;
    crate::notifications::comment_written(
        conn,
        key,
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
    get(&mut *conn, key, issue_id, id).await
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
    // Only whose it is matters here, not their name.
    let author: Option<Uuid> =
        sqlx::query_scalar("SELECT author_id FROM comments WHERE issue_id = $1 AND id = $2")
            .bind(issue_id)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| ApiError::not_found("comment"))?;
    if author == Some(actor) {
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
            data: json!({ "issue_id": issue_id, "author_id": author }),
        },
    )
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn update(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    issue_id: Uuid,
    id: Uuid,
    body: &str,
) -> ApiResult<Comment> {
    let body = validate(body)?;
    // The comment row first, as a delete takes it: then its values.
    sqlx::query("SELECT 1 FROM comments WHERE issue_id = $1 AND id = $2 FOR UPDATE")
        .bind(issue_id)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("comment"))?;
    let before = get(&mut *conn, key, issue_id, id).await?.body;
    audit_moderation(
        conn,
        actor,
        project_id,
        issue_id,
        id,
        "comment.moderate_update",
    )
    .await?;
    let stored = pi::tokenise(
        conn,
        key,
        &body_owner(id),
        pi::Scope::Project(project_id),
        pi::Mode::Replace,
        &body,
    )
    .await?;
    sqlx::query(
        "UPDATE comments SET body = $3, updated_at = now() WHERE issue_id = $1 AND id = $2",
    )
    .bind(issue_id)
    .bind(id)
    .bind(&stored)
    .execute(&mut *conn)
    .await?;
    text_links::sync(conn, Source::Comment(id), &stored).await?;
    sync_refs(conn, project_id, id, actor, Some(&before), &body).await?;
    crate::notifications::comment_written(
        conn,
        key,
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
    get(&mut *conn, key, issue_id, id).await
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
    before_delete(conn, Subject::Comment, &[id]).await?;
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
