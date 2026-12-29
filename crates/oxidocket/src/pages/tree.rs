// SPDX-License-Identifier: MPL-2.0

//! The shape of a tree of pages: siblings and their order, slugs, ancestors
//! and subtrees. Everything here runs under the project's lock when it is
//! part of a write (see [`super::access::begin`]).

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{Writer, paths};
use crate::{
    error::{ApiError, ApiResult},
    work::rank::{self, Placement, RankStore as _, Ranked, RankedRows},
};

static RANKED: Ranked = Ranked {
    table: "pages",
    list: "list_id",
    constraint: "pages_rank_key",
};

/// Allow equal ranks in a list until [`place`]: call before a page enters it.
pub(super) async fn defer_ranks(conn: &mut PgConnection) -> ApiResult<()> {
    sqlx::query("SET CONSTRAINTS pages_rank_key DEFERRED")
        .execute(conn)
        .await?;
    Ok(())
}

/// No two pages of a list have the same rank, from here on.
async fn check_ranks(conn: &mut PgConnection) -> ApiResult<()> {
    sqlx::query("SET CONSTRAINTS pages_rank_key IMMEDIATE")
        .execute(conn)
        .await?;
    Ok(())
}

fn ranked<'c>(w: &'c mut Writer<'_>, list: Uuid) -> RankedRows<'c> {
    RankedRows {
        conn: &mut *w.conn,
        of: &RANKED,
        list,
    }
}

/// Rank `page`, which is already in `list` (see `pages.list_id`), next to a
/// sibling or, without one, last. Announces the siblings that had to make room.
/// Returns the page's rank.
pub(super) async fn place(
    w: &mut Writer<'_>,
    project_id: Uuid,
    list: Uuid,
    page: Uuid,
    placement: Option<Placement<Uuid>>,
) -> ApiResult<String> {
    let placement = match placement {
        Some(p) => Some(p),
        None => sqlx::query_scalar(
            "SELECT id FROM pages WHERE list_id = $1 AND id <> $2 ORDER BY rank DESC LIMIT 1",
        )
        .bind(list)
        .bind(page)
        .fetch_optional(&mut *w.conn)
        .await?
        .map(Placement::After),
    };
    let mut ranks = ranked(w, list);
    let changes = if let Some(placement) = placement {
        rank::place(&mut ranks, page, placement).await?
    } else {
        let first = rank::between(None, None).into_iter().map(|r| (page, r));
        let changes: Vec<(Uuid, String)> = first.collect();
        ranks.write(&changes).await?;
        changes
    };
    check_ranks(w.conn).await?;
    announce_ranks(w, project_id, list, page, &changes).await?;
    changes
        .into_iter()
        .find_map(|(id, rank)| (id == page).then_some(rank))
        .ok_or_else(|| anyhow::anyhow!("the placed page has no rank").into())
}

/// `page.reranked`: new ranks of siblings of `moved`. Those in the trash are
/// left out, as not everyone who follows the project can see it.
async fn announce_ranks(
    w: &mut Writer<'_>,
    project_id: Uuid,
    list: Uuid,
    moved: Uuid,
    changes: &[(Uuid, String)],
) -> ApiResult<()> {
    if changes.len() < 2 {
        return Ok(());
    }
    let ids: Vec<Uuid> = changes.iter().map(|(id, _)| *id).collect();
    let live: HashSet<Uuid> = sqlx::query_scalar(
        "SELECT id FROM pages WHERE id = ANY($1) AND id <> $2 AND deleted_at IS NULL",
    )
    .persistent(false)
    .bind(&ids)
    .bind(moved)
    .fetch_all(&mut *w.conn)
    .await?
    .into_iter()
    .collect();
    let ranks: Vec<Value> = changes
        .iter()
        .filter(|(id, _)| live.contains(id))
        .map(|(id, rank)| json!({ "id": id, "rank": rank }))
        .collect();
    if ranks.is_empty() {
        return Ok(());
    }
    let parent = Some(list).filter(|l| *l != project_id);
    let data = json!({ "parent_id": parent, "ranks": ranks });
    w.publish_to_project(project_id, moved, "page.reranked", data)
        .await
}

/// `slug`, changed if a live page other than `page` has it in `list`.
pub(super) async fn free_slug(
    conn: &mut PgConnection,
    list: Uuid,
    page: Uuid,
    slug: &str,
) -> ApiResult<String> {
    let taken: Vec<String> = sqlx::query_scalar(
        "SELECT slug FROM pages WHERE list_id = $1 AND id <> $2 AND deleted_at IS NULL",
    )
    .bind(list)
    .bind(page)
    .fetch_all(conn)
    .await?;
    Ok(paths::free(slug, &taken.into_iter().collect()))
}

/// The live page with these slugs from the top level down.
pub(super) async fn by_slugs(
    conn: &mut PgConnection,
    project_id: Uuid,
    slugs: &[String],
) -> ApiResult<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE walk AS (
             SELECT id, 1 AS n FROM pages
              WHERE list_id = $1 AND slug = $2[1] AND deleted_at IS NULL
             UNION ALL
             SELECT p.id, walk.n + 1 FROM walk
               JOIN pages p ON p.list_id = walk.id AND p.slug = $2[walk.n + 1]
                           AND p.deleted_at IS NULL
              WHERE walk.n < cardinality($2))
         SELECT id FROM walk WHERE n = cardinality($2)",
    )
    .bind(project_id)
    .bind(slugs)
    .fetch_optional(conn)
    .await?)
}

/// The live page below `above` that `last`, the end of its address, names: as it
/// is, or as the slug of a page that is gone and was written again.
pub(crate) async fn named(
    conn: &mut PgConnection,
    project_id: Uuid,
    mut above: Vec<String>,
    last: &str,
) -> ApiResult<Option<Uuid>> {
    let slug = paths::split_id(last).map(|(slug, _)| slug);
    for name in [Some(last), slug].into_iter().flatten() {
        above.push(name.to_owned());
        if let Some(id) = by_slugs(conn, project_id, &above).await? {
            return Ok(Some(id));
        }
        above.pop();
    }
    Ok(None)
}

/// The page and the pages above it, nearest first.
pub(super) async fn line(conn: &mut PgConnection, page: Uuid) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE up AS (
             SELECT id, parent_id, 1 AS n FROM pages WHERE id = $1
             UNION ALL
             SELECT p.id, p.parent_id, up.n + 1 FROM up JOIN pages p ON p.id = up.parent_id)
         SELECT id FROM up ORDER BY n",
    )
    .bind(page)
    .fetch_all(conn)
    .await?)
}

/// Which pages below one a [`subtree`] has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Below {
    /// All, in the trash or not.
    All,
    /// Those in the same state: live, or in the same batch of the trash.
    SameState,
}

/// The page and the pages below it, with their level (the page itself: 1).
pub(super) async fn subtree(
    conn: &mut PgConnection,
    page: Uuid,
    below: Below,
) -> ApiResult<Vec<(Uuid, i32)>> {
    let root: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT trash_root_id FROM pages WHERE id = $1")
            .bind(page)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    // Level by level: one recursive statement would join the pages.
    let (mut found, mut level, mut n) = (Vec::new(), vec![page], 1);
    while !level.is_empty() {
        found.extend(level.iter().map(|id| (*id, n)));
        level = sqlx::query_scalar(
            "SELECT id FROM pages
              WHERE parent_id = ANY($1) AND ($2 OR trash_root_id IS NOT DISTINCT FROM $3)",
        )
        .persistent(false)
        .bind(&level)
        .bind(below == Below::All)
        .bind(root)
        .fetch_all(&mut *conn)
        .await?;
        n += 1;
    }
    Ok(found)
}

/// The page and the pages below it in the same state.
pub(super) async fn batch(conn: &mut PgConnection, page: Uuid) -> ApiResult<Vec<Uuid>> {
    let pages = subtree(conn, page, Below::SameState).await?;
    Ok(pages.into_iter().map(|(id, _)| id).collect())
}

/// The pages of `batch` are about to leave the project, or for good. Pages
/// directly below them that were deleted on their own stay in the trash: they
/// move up to `parent`, after its children. `root` is the page at the top of
/// the batch.
///
/// There can be thousands, so nothing here is one query per page.
pub(super) async fn leave_behind(
    w: &mut Writer<'_>,
    project_id: Uuid,
    root: Uuid,
    batch: &[Uuid],
    parent: Option<Uuid>,
) -> ApiResult<()> {
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM pages WHERE parent_id = ANY($1) AND id <> ALL($1) ORDER BY rank, id",
    )
    .persistent(false)
    .bind(batch)
    .fetch_all(&mut *w.conn)
    .await?;
    if left.is_empty() {
        return Ok(());
    }
    let list = parent.unwrap_or(project_id);
    let highest: Option<String> =
        sqlx::query_scalar("SELECT max(rank) FROM pages WHERE list_id = $1")
            .bind(list)
            .fetch_one(&mut *w.conn)
            .await?;
    let mut respaced = Vec::new();
    let ranks: Vec<String> = if let Some(ranks) = rank::append(highest.as_deref(), left.len()) {
        ranks
    } else {
        // The list is full at its end: spread all of it.
        let there: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM pages WHERE list_id = $1 ORDER BY rank")
                .bind(list)
                .fetch_all(&mut *w.conn)
                .await?;
        let mut ranks = rank::spread(there.len() + left.len());
        let rest = ranks.split_off(there.len());
        respaced = there.into_iter().zip(ranks).collect();
        rest
    };
    let ranks: HashMap<Uuid, String> = left.iter().copied().zip(ranks).collect();
    defer_ranks(w.conn).await?;
    sqlx::query("UPDATE pages SET parent_id = $3, rank = $2 ->> id::text WHERE id = ANY($1)")
        .persistent(false)
        .bind(&left)
        .bind(Json(ranks))
        .bind(parent)
        .execute(&mut *w.conn)
        .await?;
    if !respaced.is_empty() {
        ranked(w, list).write(&respaced).await?;
        announce_ranks(w, project_id, list, root, &respaced).await?;
    }
    check_ranks(w.conn).await
}

/// Where a page is put.
pub(super) struct Place {
    /// The list it is in: the parent, or the project at the top level.
    pub list: Uuid,
    pub placement: Option<Placement<Uuid>>,
}

/// Check the place of a page that brings `height` levels: the parent is a
/// live page of the project, the tree does not get too deep, and the sibling
/// is a live child of that parent. `moving` is the page if it exists already.
/// What the user names wrongly, cannot see or finds elsewhere is the same
/// field error.
pub(super) async fn check_place(
    conn: &mut PgConnection,
    project_id: Uuid,
    parent_id: Option<Uuid>,
    placement: Option<Placement<Uuid>>,
    moving: Option<Uuid>,
    height: usize,
) -> ApiResult<Place> {
    let list = parent_id.unwrap_or(project_id);
    if let Some(parent) = parent_id {
        if !is_live(conn, project_id, parent, None).await? {
            return Err(ApiError::invalid(
                "parent_id",
                "no such page in this project",
            ));
        }
        let line = line(conn, parent).await?;
        if moving.is_some_and(|m| line.contains(&m)) {
            return Err(ApiError::invalid(
                "parent_id",
                "a page cannot be below itself",
            ));
        }
        if line.len() + height > super::MAX_DEPTH {
            return Err(ApiError::invalid(
                "parent_id",
                format!("pages can be at most {} levels deep", super::MAX_DEPTH),
            ));
        }
    }
    if let Some(p) = placement {
        let (field, sibling) = match p {
            Placement::Before(id) => ("before_id", id),
            Placement::After(id) => ("after_id", id),
        };
        if moving == Some(sibling) || !is_live(conn, project_id, sibling, Some(list)).await? {
            return Err(ApiError::invalid(field, "no such page in that place"));
        }
    }
    Ok(Place { list, placement })
}

async fn is_live(
    conn: &mut PgConnection,
    project_id: Uuid,
    page: Uuid,
    list: Option<Uuid>,
) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pages WHERE id = $1 AND project_id = $2
                           AND deleted_at IS NULL AND ($3::uuid IS NULL OR list_id = $3))",
    )
    .bind(page)
    .bind(project_id)
    .bind(list)
    .fetch_one(conn)
    .await?)
}

/// Refuse `more` pages when the project would have too many.
pub(super) async fn check_room(
    conn: &mut PgConnection,
    project_id: Uuid,
    more: usize,
) -> ApiResult<()> {
    let there: i64 = sqlx::query_scalar("SELECT count(*) FROM pages WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(conn)
        .await?;
    if there + i64::try_from(more).unwrap_or(i64::MAX) > super::MAX_PAGES {
        return Err(ApiError::conflict(format!(
            "a project can have at most {} pages, the trash included",
            super::MAX_PAGES
        )));
    }
    Ok(())
}

/// Refuse what was just written if the project's texts take too much space.
pub(super) async fn check_text(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<()> {
    let bytes: Option<i64> =
        sqlx::query_scalar("SELECT bytes FROM page_text_usage WHERE project_id = $1")
            .bind(project_id)
            .fetch_optional(conn)
            .await?;
    if bytes.unwrap_or(0) > super::MAX_TEXT {
        return Err(ApiError::ConflictOf(
            "page_text_quota_exceeded",
            format!(
                "the pages of a project or personal project and their versions can take at most {} GiB; to make room, a project admin or the owner of the personal project can move pages elsewhere, or delete some permanently",
                super::MAX_TEXT >> 30
            ),
        ));
    }
    Ok(())
}
