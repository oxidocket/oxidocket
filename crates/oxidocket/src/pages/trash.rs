// SPDX-License-Identifier: MPL-2.0

//! The trash of a project's pages.
//!
//! Deleting a page moves it and the live pages below it to the trash. They
//! stay in the tree and share a `trash_root_id`, the deleted page: a *batch*.
//! A page below that was in the trash already stays in its own batch. So a live
//! page never has a trashed one above it.
//!
//! Restoring covers a page and what is below it in the same batch. If the page
//! above is still in the trash, it goes to the nearest live one, or the top
//! level. After [`KEPT_DAYS`] days a job deletes a batch for good.

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Writer, access::PageAccess, store, tree};
use crate::{
    coord::jobs::{self, Job},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi,
    state::AppState,
    user_ref_columns,
    users::{self, UserRef},
    work,
};

/// Days a page stays in the trash.
pub const KEPT_DAYS: i32 = 30;
/// The job that deletes what was there for longer.
pub const JOB: &str = "pages.purge";
/// The most batches one job deletes; the next one continues.
const PURGE_LIMIT: i64 = 500;

/// A deleted page in the trash, with the pages that went along.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TrashedPage {
    pub id: Uuid,
    pub short_id: String,
    pub title: String,
    pub parent_id: Option<Uuid>,
    pub deleted_at: DateTime<Utc>,
    pub deleted_by: Option<UserRef>,
    /// How many pages a restore brings back, this one included.
    pub pages: i64,
    /// When it is deleted for good.
    pub purge_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    short_id: String,
    title: String,
    parent_id: Option<Uuid>,
    deleted_at: DateTime<Utc>,
    pages: i64,
    deleter_id: Option<Uuid>,
    deleter_username_ct: Option<Vec<u8>>,
    deleter_display_name_ct: Option<Vec<u8>>,
    deleter_avatar_url_ct: Option<Vec<u8>>,
}

/// The deleted pages of a project, last deleted first, after the
/// `(deleted_at, id)` cursor, at most `limit + 1`.
pub async fn list(
    conn: &mut PgConnection,
    secret: &SecretKey,
    project_id: Uuid,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u32,
) -> ApiResult<Vec<TrashedPage>> {
    let (at, id) = after.unzip();
    let mut rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT g.id, g.short_id, g.title, g.parent_id, g.deleted_at,
                (SELECT count(*) FROM pages b WHERE b.trash_root_id = g.id) AS pages, ",
        user_ref_columns!("d", "deleter"),
        " FROM pages g LEFT JOIN users d ON d.id = g.deleted_by
          WHERE g.project_id = $1 AND g.trash_root_id = g.id
            AND ($2::timestamptz IS NULL OR (g.deleted_at, g.id) < ($2, $3))
          ORDER BY g.deleted_at DESC, g.id DESC LIMIT $4"
    ))
    .bind(project_id)
    .bind(at)
    .bind(id)
    .bind(i64::from(limit) + 1)
    .fetch_all(&mut *conn)
    .await?;
    let mut batch = pi::Batch::new();
    for r in &mut rows {
        batch.text(store::owner(r.id, "title"), &mut r.title);
    }
    batch.resolve(conn, secret).await?;
    Ok(rows
        .into_iter()
        .map(|r| TrashedPage {
            deleted_by: users::user_ref(
                secret,
                r.deleter_id,
                r.deleter_username_ct,
                r.deleter_display_name_ct,
                r.deleter_avatar_url_ct,
            ),
            purge_at: r.deleted_at + TimeDelta::days(i64::from(KEPT_DAYS)),
            id: r.id,
            short_id: r.short_id,
            title: r.title,
            parent_id: r.parent_id,
            deleted_at: r.deleted_at,
            pages: r.pages,
        })
        .collect())
}

/// The page and the pages below it in the same state: live, or in the same
/// batch of the trash.
async fn batch(conn: &mut PgConnection, page: Uuid) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE down AS (
             SELECT id, trash_root_id FROM pages WHERE id = $1
             UNION ALL
             SELECT p.id, p.trash_root_id FROM down
               JOIN pages p ON p.parent_id = down.id
                           AND p.trash_root_id IS NOT DISTINCT FROM down.trash_root_id)
         SELECT id FROM down",
    )
    .bind(page)
    .fetch_all(conn)
    .await?)
}

/// Move a page and the live pages below it to the trash. Nothing happens to
/// one that is there. The writer holds the project's lock, here and below.
pub async fn trash(w: &mut Writer<'_>, page: &PageAccess) -> ApiResult<()> {
    if page.is_trashed {
        return Ok(());
    }
    let ids = batch(w.conn, page.id).await?;
    sqlx::query(
        "UPDATE pages SET deleted_at = now(), deleted_by = $2, trash_root_id = $3
          WHERE id = ANY($1)",
    )
    .bind(&ids)
    .bind(w.actor)
    .bind(page.id)
    .execute(&mut *w.conn)
    .await?;
    let data = json!({ "pages": ids.len(), "permanent": false });
    w.audit("page.delete", page.project.id, page.id, data.clone())
        .await?;
    w.publish(page.project.id, page.id, "page.deleted", data)
        .await
}

/// Bring a page back from the trash, with the pages below that went with it.
pub async fn restore(w: &mut Writer<'_>, page: &PageAccess) -> ApiResult<()> {
    if !page.is_trashed {
        return Err(ApiError::conflict("the page is not in the trash"));
    }
    let project_id = page.project.id;
    let (old_parent, slug): (Option<Uuid>, String) =
        sqlx::query_as("SELECT parent_id, slug FROM pages WHERE id = $1")
            .bind(page.id)
            .fetch_one(&mut *w.conn)
            .await?;
    // The nearest live page above. Its own line got no longer, so the tree
    // does not get too deep.
    let above = tree::line(w.conn, page.id).await?;
    let live: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM pages WHERE id = ANY($1) AND deleted_at IS NULL")
            .bind(&above)
            .fetch_all(&mut *w.conn)
            .await?;
    let parent = above.into_iter().find(|id| live.contains(id));
    let list = parent.unwrap_or(project_id);
    let slug = tree::free_slug(w.conn, list, page.id, &slug).await?;
    let ids = batch(w.conn, page.id).await?;
    let moved = parent != old_parent;
    if moved {
        tree::defer_ranks(w.conn).await?;
    }
    sqlx::query(
        "UPDATE pages SET deleted_at = NULL, deleted_by = NULL, trash_root_id = NULL,
                parent_id = CASE WHEN id = $2 THEN $3 ELSE parent_id END,
                slug = CASE WHEN id = $2 THEN $4 ELSE slug END
          WHERE id = ANY($1)",
    )
    .bind(&ids)
    .bind(page.id)
    .bind(parent)
    .bind(&slug)
    .execute(&mut *w.conn)
    .await?;
    if moved {
        tree::place(w, project_id, list, page.id, None).await?;
    }
    w.audit(
        "page.restore",
        project_id,
        page.id,
        json!({ "pages": ids.len() }),
    )
    .await?;
    let data = json!({ "parent_id": parent, "pages": ids.len() });
    w.publish(project_id, page.id, "page.restored", data).await
}

/// Delete a page in the trash for good, with the pages below that went with
/// it. Pages below that were deleted on their own stay in the trash and move
/// up to its parent.
pub async fn delete(w: &mut Writer<'_>, page: &PageAccess) -> ApiResult<()> {
    if !page.is_trashed {
        return Err(ApiError::conflict(
            "move the page to the trash before you delete it permanently",
        ));
    }
    remove(w, page.project.id, page.id, "page.delete_permanent").await
}

async fn remove(
    w: &mut Writer<'_>,
    project_id: Uuid,
    page_id: Uuid,
    action: &'static str,
) -> ApiResult<()> {
    let ids = batch(w.conn, page_id).await?;
    let (parent, short_id): (Option<Uuid>, String) =
        sqlx::query_as("SELECT parent_id, short_id FROM pages WHERE id = $1")
            .bind(page_id)
            .fetch_one(&mut *w.conn)
            .await?;
    let others: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM pages WHERE parent_id = ANY($1) AND id <> ALL($1) ORDER BY rank, id",
    )
    .bind(&ids)
    .fetch_all(&mut *w.conn)
    .await?;
    for id in others {
        tree::defer_ranks(w.conn).await?;
        sqlx::query("UPDATE pages SET parent_id = $2 WHERE id = $1")
            .bind(id)
            .bind(parent)
            .execute(&mut *w.conn)
            .await?;
        tree::place(w, project_id, parent.unwrap_or(project_id), id, None).await?;
    }
    sqlx::query("DELETE FROM pages WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&mut *w.conn)
        .await?;
    // The short id says which page it was: it cannot be looked up any more.
    let data = json!({ "short_id": short_id, "pages": ids.len() });
    w.audit(action, project_id, page_id, data).await?;
    let data = json!({ "pages": ids.len(), "permanent": true });
    w.publish(project_id, page_id, "page.deleted", data).await
}

/// SQL: page `g` of project `p` is the root of a batch whose time is up. While
/// a project is archived, or its pages are off, they are kept as they are.
macro_rules! due {
    () => {
        "g.trash_root_id = g.id
         AND g.deleted_at < statement_timestamp() - make_interval(days => $1)
         AND p.pages_enabled AND NOT p.is_archived"
    };
}

/// Queue a [`JOB`] if something is due and none is queued, running or just
/// done. Housekeeping calls this each minute, on one pod at a time.
pub async fn queue_due(conn: &mut PgConnection) -> anyhow::Result<bool> {
    let due: bool = sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM pages g JOIN projects p ON p.id = g.project_id WHERE ",
        due!(),
        ") AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.kind = $2
                AND (j.status IN ('queued', 'running')
                     OR j.finished_at > statement_timestamp() - interval '10 minutes'))"
    ))
    .bind(KEPT_DAYS)
    .bind(JOB)
    .fetch_one(&mut *conn)
    .await?;
    if due {
        jobs::enqueue(&mut *conn, JOB, json!({}), None).await?;
    }
    Ok(due)
}

/// Forget finished jobs after a week.
pub async fn prune<'e>(db: impl sqlx::PgExecutor<'e>) -> sqlx::Result<()> {
    jobs::prune(db, JOB, &["succeeded", "failed", "cancelled"]).await
}

/// Job handler: delete the batches whose time is up, each in a transaction of
/// its own.
pub async fn run_job(state: AppState, _job: Job) -> anyhow::Result<Value> {
    let found: Vec<(Uuid, Uuid)> = sqlx::query_as(concat!(
        "SELECT g.id, g.project_id FROM pages g JOIN projects p ON p.id = g.project_id WHERE ",
        due!(),
        " ORDER BY g.deleted_at, g.id LIMIT $2"
    ))
    .bind(KEPT_DAYS)
    .bind(PURGE_LIMIT)
    .fetch_all(&state.db)
    .await?;
    let mut purged = 0;
    for (page_id, project_id) in found {
        let mut tx = state.db.begin().await?;
        work::lock_project(&mut tx, project_id).await?;
        // Restored, moved or deleted meanwhile?
        let still: bool = sqlx::query_scalar(concat!(
            "SELECT EXISTS (SELECT 1 FROM pages g JOIN projects p ON p.id = g.project_id
                             WHERE g.id = $2 AND g.project_id = $3 AND ",
            due!(),
            ")"
        ))
        .bind(KEPT_DAYS)
        .bind(page_id)
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await?;
        if !still {
            continue;
        }
        let mut writer = Writer {
            conn: &mut tx,
            events: &state.events,
            secret: &state.config.secret_key,
            actor: None,
        };
        remove(&mut writer, project_id, page_id, "page.purge").await?;
        tx.commit().await?;
        purged += 1;
    }
    Ok(json!({ "purged": purged }))
}
