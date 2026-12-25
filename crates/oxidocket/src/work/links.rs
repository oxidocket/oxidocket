// SPDX-License-Identifier: MPL-2.0

//! Issue links: blocks / is blocked by, relates to, duplicates / is duplicated
//! by. Stored once, directed (`relates` once per pair); presented from the
//! point of view of the issue being viewed.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{history, issues::StatusRef, publish_issue, statuses::StatusCategory};
use crate::crypto::SecretKey;
use crate::error::{ApiError, ApiResult};
use crate::{coord::events::Events, work::projects::Viewer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Blocks,
    IsBlockedBy,
    RelatesTo,
    Duplicates,
    IsDuplicatedBy,
}

impl LinkKind {
    /// Stored kind and whether this issue is the stored source.
    fn stored(self) -> (&'static str, bool) {
        match self {
            Self::Blocks => ("blocks", true),
            Self::IsBlockedBy => ("blocks", false),
            Self::RelatesTo => ("relates", true),
            Self::Duplicates => ("duplicates", true),
            Self::IsDuplicatedBy => ("duplicates", false),
        }
    }

    fn from_stored(kind: &str, outgoing: bool) -> Self {
        match (kind, outgoing) {
            ("blocks", true) => Self::Blocks,
            ("blocks", false) => Self::IsBlockedBy,
            ("duplicates", true) => Self::Duplicates,
            ("duplicates", false) => Self::IsDuplicatedBy,
            _ => Self::RelatesTo,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::IsBlockedBy => "is_blocked_by",
            Self::RelatesTo => "relates_to",
            Self::Duplicates => "duplicates",
            Self::IsDuplicatedBy => "is_duplicated_by",
        }
    }

    fn inverse(self) -> Self {
        match self {
            Self::Blocks => Self::IsBlockedBy,
            Self::IsBlockedBy => Self::Blocks,
            Self::RelatesTo => Self::RelatesTo,
            Self::Duplicates => Self::IsDuplicatedBy,
            Self::IsDuplicatedBy => Self::Duplicates,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LinkedIssue {
    pub id: Uuid,
    pub key: String,
    pub summary: String,
    pub status: StatusRef,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Link {
    pub id: Uuid,
    /// The relation from the viewed issue to `issue`.
    pub kind: LinkKind,
    pub issue: LinkedIssue,
    pub created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    outgoing: bool,
    created_at: DateTime<Utc>,
    other_id: Uuid,
    other_key: String,
    other_summary: String,
    status_id: Uuid,
    status_name: String,
    status_category: StatusCategory,
    status_color: String,
}

impl From<Row> for Link {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            kind: LinkKind::from_stored(&r.kind, r.outgoing),
            issue: LinkedIssue {
                id: r.other_id,
                key: r.other_key,
                summary: r.other_summary,
                status: StatusRef {
                    id: r.status_id,
                    name: r.status_name,
                    category: r.status_category,
                    color: r.status_color,
                },
            },
            created_at: r.created_at,
        }
    }
}

/// Links of issue `$1` whose other end user `$2` can see.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT l.id, l.kind, l.source_id = $1 AS outgoing, l.created_at,
                    o.id AS other_id, op.key || '-' || o.number AS other_key, o.summary AS other_summary,
                    s.id AS status_id, s.name AS status_name, s.category AS status_category,
                    s.color AS status_color
               FROM issue_links l
               JOIN issues o ON o.id = CASE WHEN l.source_id = $1 THEN l.target_id ELSE l.source_id END
               JOIN projects op ON op.id = o.project_id
               JOIN statuses s ON s.id = o.status_id
              WHERE (l.source_id = $1 OR l.target_id = $1)
                AND ticket_role_of($2, op.id) IS NOT NULL ",
            $rest
        )
    };
}

/// Put the original summaries (see `crate::pi`) into the linked issues.
async fn interpolate(
    conn: &mut PgConnection,
    key: &SecretKey,
    links: &mut [Link],
) -> ApiResult<()> {
    let mut batch = crate::pi::Batch::new();
    for l in links.iter_mut() {
        batch.text(
            super::issues::text_owner(l.issue.id, "summary"),
            &mut l.issue.summary,
        );
    }
    batch.resolve(conn, key).await
}

pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    issue_id: Uuid,
) -> ApiResult<Vec<Link>> {
    let rows: Vec<Row> = sqlx::query_as(select!("ORDER BY l.created_at, l.id"))
        .bind(issue_id)
        .bind(viewer.user_id)
        .fetch_all(&mut *conn)
        .await?;
    let mut links: Vec<Link> = rows.into_iter().map(Into::into).collect();
    interpolate(conn, key, &mut links).await?;
    Ok(links)
}

async fn get(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    issue_id: Uuid,
    id: Uuid,
) -> ApiResult<Link> {
    let row: Row = sqlx::query_as(select!("AND l.id = $3"))
        .bind(issue_id)
        .bind(viewer.user_id)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("link"))?;
    let mut link = [Link::from(row)];
    interpolate(conn, key, &mut link).await?;
    let [link] = link;
    Ok(link)
}

/// These issues as a link shows them, by id. Access is the caller's to check.
pub async fn linked_issues(
    conn: &mut PgConnection,
    key: &SecretKey,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, LinkedIssue>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        key: String,
        summary: String,
        #[sqlx(flatten)]
        status: Status,
    }
    #[derive(sqlx::FromRow)]
    struct Status {
        status_id: Uuid,
        status_name: String,
        status_category: StatusCategory,
        status_color: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.id, p.key || '-' || i.number AS key, i.summary, s.id AS status_id,
                s.name AS status_name, s.category AS status_category, s.color AS status_color
           FROM issues i
           JOIN projects p ON p.id = i.project_id
           JOIN statuses s ON s.id = i.status_id
          WHERE i.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut issues: Vec<LinkedIssue> = rows
        .into_iter()
        .map(|r| LinkedIssue {
            id: r.id,
            key: r.key,
            summary: r.summary,
            status: StatusRef {
                id: r.status.status_id,
                name: r.status.status_name,
                category: r.status.status_category,
                color: r.status.status_color,
            },
        })
        .collect();
    let mut batch = crate::pi::Batch::new();
    for i in &mut issues {
        batch.text(super::issues::text_owner(i.id, "summary"), &mut i.summary);
    }
    batch.resolve(conn, key).await?;
    Ok(issues.into_iter().map(|i| (i.id, i)).collect())
}

/// One side of a link: (issue id, project id, key).
#[derive(Debug, Clone)]
pub struct End {
    pub id: Uuid,
    pub project_id: Uuid,
    pub key: String,
}

async fn record_both(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    this: &End,
    other: &End,
    (link_id, kind): (Uuid, LinkKind),
    added: bool,
) -> ApiResult<()> {
    for (a, b, k) in [(this, other, kind), (other, this, kind.inverse())] {
        let entry = json!({ "kind": k.as_str(), "issue": b.key, "issue_id": b.id });
        let (old, new) = if added {
            (Value::Null, entry)
        } else {
            (entry, Value::Null)
        };
        history::record(conn, actor, a.id, "links", &old, &new).await?;
        publish_issue(
            conn,
            events,
            a.project_id,
            a.id,
            if added {
                "link.created"
            } else {
                "link.deleted"
            },
            json!({ "id": link_id, "issue_id": a.id }),
        )
        .await?;
    }
    Ok(())
}

pub async fn create(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Viewer,
    this: &End,
    kind: LinkKind,
    other: &End,
) -> ApiResult<Link> {
    if this.id == other.id {
        return Err(ApiError::invalid("issue", "an issue cannot link to itself"));
    }
    // Serialise link changes between these two issues (sorted, so two
    // opposite requests cannot deadlock): the mutual-blocks check below
    // would otherwise race.
    let mut pair = [this.id, other.id];
    pair.sort();
    for id in pair {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    let (stored, outgoing) = kind.stored();
    if stored == "blocks" {
        let (source_id, target_id) = if outgoing {
            (this.id, other.id)
        } else {
            (other.id, this.id)
        };
        let mutual: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM issue_links
                         WHERE kind = 'blocks' AND source_id = $1 AND target_id = $2)",
        )
        .bind(target_id)
        .bind(source_id)
        .fetch_one(&mut *conn)
        .await?;
        if mutual {
            return Err(ApiError::conflict(
                "the other issue already blocks this one",
            ));
        }
    }
    let (source, target) = if outgoing {
        (this, other)
    } else {
        (other, this)
    };
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO issue_links (id, source_id, target_id, kind, created_by)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(source.id)
    .bind(target.id)
    .bind(stored)
    .bind(actor.user_id)
    .execute(&mut *conn)
    .await
    .map_err(|e| match ApiError::from(e) {
        ApiError::Conflict(_) => ApiError::conflict("these issues are already linked that way"),
        other => other,
    })?;
    record_both(conn, events, actor.user_id, this, other, (id, kind), true).await?;
    get(conn, key, actor, this.id, id).await
}

/// Delete a link of `this` issue (the caller must be able to see both ends).
pub async fn delete(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Viewer,
    this: &End,
    link_id: Uuid,
) -> ApiResult<()> {
    let link = get(conn, key, actor, this.id, link_id).await?;
    let other: End = sqlx::query_as::<_, (Uuid, Uuid, String)>(
        "SELECT i.id, i.project_id, p.key || '-' || i.number
           FROM issues i JOIN projects p ON p.id = i.project_id WHERE i.id = $1",
    )
    .bind(link.issue.id)
    .fetch_one(&mut *conn)
    .await
    .map(|(id, project_id, key)| End {
        id,
        project_id,
        key,
    })?;
    sqlx::query("DELETE FROM issue_links WHERE id = $1")
        .bind(link_id)
        .execute(&mut *conn)
        .await?;
    record_both(
        conn,
        events,
        actor.user_id,
        this,
        &other,
        (link_id, link.kind),
        false,
    )
    .await
}
