// SPDX-License-Identifier: MPL-2.0

//! Move a page with everything below it: among its siblings, below another
//! page, or to another project.

use anyhow::Context as _;
use serde::{Deserialize, Deserializer};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    Writer,
    access::PageAccess,
    tree::{self, Below},
};
use crate::{
    attachments::moves as files,
    auth::authz::ProjectRole,
    error::{ApiError, ApiResult},
    notifications,
    work::{
        access::{ProjectAccess, ProjectKind},
        rank::Placement,
    },
};

/// Present, but perhaps null.
fn nullable<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Uuid>, D::Error> {
    Option::deserialize(de)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MovePage {
    /// The key or id of the project to move to. Default: the page's own.
    pub project: Option<String>,
    /// The page to put it under, `null` for the top level.
    #[serde(deserialize_with = "nullable")]
    #[schema(required)]
    pub parent_id: Option<Uuid>,
    /// Put it before this child of the new parent.
    pub before_id: Option<Uuid>,
    /// Put it after this child of the new parent. Default: the last one.
    pub after_id: Option<Uuid>,
}

impl MovePage {
    pub fn placement(&self) -> ApiResult<Option<Placement<Uuid>>> {
        match (self.before_id, self.after_id) {
            (Some(_), Some(_)) => Err(ApiError::invalid(
                "after_id",
                "give before_id or after_id, not both",
            )),
            (Some(id), None) => Ok(Some(Placement::Before(id))),
            (None, Some(id)) => Ok(Some(Placement::After(id))),
            (None, None) => Ok(None),
        }
    }
}

/// Move a live page to `target`, its own project or another one. The writer
/// holds the locks of both, and the user may write in both. `file_quota` is
/// what the files of a project may take, in bytes.
///
/// People of the old project lose a page that leaves it, and only admins may
/// take something away for good. So they decide, and what is in the trash
/// below the page stays in the old project.
pub async fn move_page(
    w: &mut Writer<'_>,
    page: &PageAccess,
    target: &ProjectAccess,
    to: &MovePage,
    file_quota: u64,
) -> ApiResult<()> {
    let source = &page.project;
    let leaves = source.id != target.id;
    if leaves && source.role < ProjectRole::Admin {
        return Err(ApiError::forbidden(
            "only a project admin can move a page to another project",
        ));
    }
    // What is in the trash below moves too, as it would come back there.
    let below = if leaves { Below::SameState } else { Below::All };
    let subtree = tree::subtree(w.conn, page.id, below).await?;
    let height = subtree.iter().map(|(_, n)| *n).max().unwrap_or(1);
    let place = tree::check_place(
        w.conn,
        target.id,
        to.parent_id,
        to.placement()?,
        Some(page.id),
        usize::try_from(height).unwrap_or(usize::MAX),
    )
    .await?;
    if leaves {
        tree::check_room(w.conn, target.id, subtree.len()).await?;
    }

    let (slug, old_parent): (String, Option<Uuid>) =
        sqlx::query_as("SELECT slug, parent_id FROM pages WHERE id = $1")
            .bind(page.id)
            .fetch_one(&mut *w.conn)
            .await?;
    let slug = tree::free_slug(w.conn, place.list, page.id, &slug).await?;
    let ids: Vec<Uuid> = subtree.into_iter().map(|(id, _)| id).collect();
    let mut files = files::Moved::default();
    if leaves {
        // Before the pages are touched: see the lock order.
        files = {
            let mover = w.actor.context("a person moves a page")?;
            files::with_pages(w.conn, w.secret, mover, target.id, &ids, file_quota).await?
        };
        tree::leave_behind(w, source.id, page.id, &ids, old_parent).await?;
    }
    tree::defer_ranks(w.conn).await?;
    // One statement: every page and its parent change projects together.
    sqlx::query(
        "UPDATE pages SET project_id = $2,
                parent_id = CASE WHEN id = $1 THEN $3 ELSE parent_id END,
                slug = CASE WHEN id = $1 THEN $4 ELSE slug END
          WHERE id = $1 OR ($5 AND id = ANY($6))",
    )
    .bind(page.id)
    .bind(target.id)
    .bind(to.parent_id)
    .bind(&slug)
    .bind(leaves)
    .bind(&ids)
    .execute(&mut *w.conn)
    .await?;
    let rank = tree::place(w, target.id, place.list, page.id, place.placement).await?;

    let mut fields = vec!["rank"];
    if old_parent != to.parent_id {
        fields.push("parent_id");
    }
    if leaves {
        fields.push("project");
        if files.rewritten.contains(&page.id) {
            fields.push("body");
        }
        move_texts(w, target.id, &ids).await?;
        notifications::pages_moved(w.conn, &ids, target.id).await?;
        tree::check_text(w.conn, target.id).await?;
        // Two entries, one in the log of each project. Neither names the
        // other: not everyone who reads one may know of it. That pages went to
        // a space, or came from one, is said, or a project could lose them
        // without a trace.
        let entry = |other: &ProjectAccess| {
            let mut data =
                json!({ "pages": ids.len(), "files": files.files, "files_copied": files.copied });
            if other.kind == ProjectKind::Personal {
                data["other_side"] = "a personal space".into();
            }
            data
        };
        w.audit("page.move_out", source.id, page.id, entry(target))
            .await?;
        w.audit("page.move_in", target.id, page.id, entry(source))
            .await?;
        // An event of its own for those who follow the project it left.
        w.publish_to_project(
            source.id,
            page.id,
            "page.moved",
            json!({ "fields": ["project"] }),
        )
        .await?;
    }
    let data = json!({ "parent_id": to.parent_id, "rank": rank, "fields": fields });
    w.publish(target.id, page.id, "page.moved", data).await
}

/// The sealed values in the texts of these pages and their versions, and the
/// links in them, belong to the pages' new project.
async fn move_texts(w: &mut Writer<'_>, project_id: Uuid, pages: &[Uuid]) -> ApiResult<()> {
    sqlx::query(
        "UPDATE pi_values SET project_id = $1
          WHERE (owner_table = 'pages' AND owner_id IN (SELECT id::text FROM unnest($2) AS id))
             OR (owner_table = 'page_versions' AND owner_id IN (
                    SELECT id::text FROM page_versions WHERE page_id = ANY($2)))",
    )
    .bind(project_id)
    .bind(pages)
    .execute(&mut *w.conn)
    .await?;
    sqlx::query("UPDATE text_links SET project_id = $1 WHERE page_id = ANY($2)")
        .bind(project_id)
        .bind(pages)
        .execute(&mut *w.conn)
        .await?;
    Ok(())
}
