// SPDX-License-Identifier: MPL-2.0

//! Recently viewed issues and pages, per user, kept on the server so they
//! follow you between devices. Recording needs view access (else 404, like every issue
//! endpoint); reading filters by current access, so an issue in a project
//! you lost access to disappears from the list at once.

use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::Viewer,
    crypto::SecretKey,
    error::ApiResult,
    pages::cards::{self, PageCard},
    work::issues::{self as work_issues, Issue},
};

/// How many recent issues, and as many pages, are kept per user.
pub const KEEP: i64 = 20;

/// What was viewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewed {
    Issue(Uuid),
    Page(Uuid),
}

/// The statements for one table of things viewed.
macro_rules! statements {
    ($table:literal, $id:literal) => {
        (
            concat!(
                "INSERT INTO ",
                $table,
                " (user_id, ",
                $id,
                ") VALUES ($1, $2)
                 ON CONFLICT (user_id, ",
                $id,
                ") DO UPDATE SET viewed_at = now()"
            ),
            concat!(
                "DELETE FROM ",
                $table,
                " WHERE user_id = $1 AND ",
                $id,
                " NOT IN (
                   SELECT ",
                $id,
                " FROM ",
                $table,
                " WHERE user_id = $1
                    ORDER BY viewed_at DESC, ",
                $id,
                " LIMIT $2)"
            ),
        )
    };
}

/// Record that `user` viewed something (already authorized), keeping the latest [`KEEP`].
pub async fn record(db: &PgPool, user: Uuid, viewed: Viewed) -> ApiResult<()> {
    let ((insert, forget), id) = match viewed {
        Viewed::Issue(id) => (statements!("recent_issues", "issue_id"), id),
        Viewed::Page(id) => (statements!("recent_pages", "page_id"), id),
    };
    let mut tx = db.begin().await?;
    if let Viewed::Page(id) = viewed {
        // First, so that deleting a tree of pages for good, some of them in
        // this list, waits here or is waited for here.
        sqlx::query("SELECT 1 FROM pages WHERE id = $1 FOR KEY SHARE")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(insert)
        .bind(user)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(forget)
        .bind(user)
        .bind(KEEP)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// What someone viewed recently and can still see.
#[derive(Debug, Serialize, ToSchema)]
pub struct Recent {
    /// Issues, most recent first; only those you can still see.
    pub items: Vec<Issue>,
    /// Pages, most recent first; only those you can still see.
    pub pages: Vec<PageCard>,
    /// The ids of both together, most recent first.
    pub order: Vec<Uuid>,
}

/// The issues and pages `viewer` viewed recently, at most `limit` of each.
pub async fn list(db: &PgPool, key: &SecretKey, viewer: Viewer, limit: i64) -> ApiResult<Recent> {
    let mut conn = db.acquire().await?;
    let found: Vec<(bool, Uuid)> = sqlx::query_as(
        "SELECT is_page, id FROM (
             (SELECT false AS is_page, r.issue_id AS id, r.viewed_at
                FROM recent_issues r JOIN issues i ON i.id = r.issue_id
               WHERE r.user_id = $1 AND ticket_role_of($1, i.project_id) IS NOT NULL
               ORDER BY r.viewed_at DESC, r.issue_id LIMIT $2)
             UNION ALL
             (SELECT true, r.page_id, r.viewed_at
                FROM recent_pages r JOIN pages g ON g.id = r.page_id
               WHERE r.user_id = $1 AND g.deleted_at IS NULL
                 AND page_role_of($1, g.project_id, $3) IS NOT NULL
               ORDER BY r.viewed_at DESC, r.page_id LIMIT $2)) x
          ORDER BY viewed_at DESC, id",
    )
    .bind(viewer.user_id)
    .bind(limit)
    .bind(viewer.reach)
    .fetch_all(&mut *conn)
    .await?;
    let ids = |pages: bool| -> Vec<Uuid> {
        let kind = found.iter().filter(|(is_page, _)| *is_page == pages);
        kind.map(|(_, id)| *id).collect()
    };
    let page_ids = ids(true);
    let mut cards = cards::of(&mut conn, key, &page_ids).await?;
    Ok(Recent {
        items: work_issues::get_many(&mut conn, key, &ids(false), None)
            .await?
            .rows,
        pages: page_ids.iter().filter_map(|id| cards.remove(id)).collect(),
        order: found.into_iter().map(|(_, id)| id).collect(),
    })
}
