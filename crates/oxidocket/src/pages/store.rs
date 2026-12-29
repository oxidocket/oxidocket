// SPDX-License-Identifier: MPL-2.0

//! Read, create and edit pages.

use std::collections::HashMap;

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    MAX_BODY, MAX_TITLE, MAX_VERSIONS, PRUNE_LIMIT, VERSION_DAYS, Writer,
    paths::{self, Base},
    tree,
};
use crate::{
    attachments::{self, Owner as Files, listed::HasText},
    auth::{Viewer, authz::ProjectRole},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    notifications,
    pi::{self, Owner},
    search, spaces,
    text_links::{self, Source},
    user_ref_columns,
    users::{self, UserRef},
    work::{FieldErrors, access::ProjectKind, rank::Placement},
};

/// The project a page belongs to.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PageProject {
    pub id: Uuid,
    /// `null` for a personal project.
    pub key: Option<String>,
    pub name: String,
    pub kind: ProjectKind,
}

/// The personal project a page belongs to.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PageSpace {
    pub name: String,
}

impl PageSpace {
    pub(super) fn of(base: Base) -> Option<Self> {
        match base {
            Base::Project(_) => None,
            Base::Space(name) => Some(Self { name }),
        }
    }
}

/// A page above another one.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct Ancestor {
    pub id: Uuid,
    pub short_id: String,
    pub title: String,
    pub slug: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Page {
    pub id: Uuid,
    /// Short id for links: `/p/<short id>` always leads to the page.
    pub short_id: String,
    pub project: PageProject,
    /// `null` unless the page is in a personal project.
    pub space: Option<PageSpace>,
    pub parent_id: Option<Uuid>,
    /// The pages above this one, from the top level down.
    pub ancestors: Vec<Ancestor>,
    pub title: String,
    pub slug: String,
    /// Markdown, stored raw: clients must render it sanitized.
    pub body: String,
    /// Goes up by one with each change of the title or the body. Send it back
    /// with an edit.
    pub version: i32,
    /// The page's address in the web UI. It changes with the slugs in it.
    pub path: String,
    pub created_by: Option<UserRef>,
    /// Who last changed the title or the body.
    pub updated_by: Option<UserRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set while the page is in the trash.
    pub deleted_at: Option<DateTime<Utc>>,
    /// The caller's role in the project.
    pub my_role: Option<ProjectRole>,
}

impl HasText for Page {
    fn text(&self) -> &str {
        &self.body
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    short_id: String,
    project_id: Uuid,
    project_key: Option<String>,
    project_name: String,
    project_kind: ProjectKind,
    space_name_ct: Option<Vec<u8>>,
    parent_id: Option<Uuid>,
    title: String,
    slug: String,
    body: String,
    version: i32,
    creator_id: Option<Uuid>,
    creator_username_ct: Option<Vec<u8>>,
    creator_display_name_ct: Option<Vec<u8>>,
    creator_avatar_url_ct: Option<Vec<u8>>,
    editor_id: Option<Uuid>,
    editor_username_ct: Option<Vec<u8>>,
    editor_display_name_ct: Option<Vec<u8>>,
    editor_avatar_url_ct: Option<Vec<u8>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    my_role: Option<ProjectRole>,
}

pub(crate) fn owner(page: Uuid, column: &'static str) -> Owner {
    Owner::new("pages", page, column)
}

/// What the addresses of a project's pages start with; `key` is `None` in a
/// personal project.
pub(super) fn base(
    secret: &SecretKey,
    project_id: Uuid,
    key: Option<&String>,
    space_name_ct: Option<&[u8]>,
) -> Base {
    match key {
        Some(key) => Base::Project(key.clone()),
        None => Base::Space(spaces::open_name(secret, project_id, space_name_ct)),
    }
}

/// The pages above each of these, from the top level down. Their titles are
/// as stored.
pub(crate) async fn ancestors(
    conn: &mut PgConnection,
    pages: &[Uuid],
) -> sqlx::Result<HashMap<Uuid, Vec<Ancestor>>> {
    #[derive(sqlx::FromRow)]
    struct Above {
        below: Uuid,
        #[sqlx(flatten)]
        page: Ancestor,
    }
    let rows: Vec<Above> = sqlx::query_as(
        "WITH RECURSIVE up AS (
             SELECT id AS below, parent_id, 0 AS n FROM pages WHERE id = ANY($1)
             UNION ALL
             SELECT up.below, p.parent_id, up.n + 1 FROM up JOIN pages p ON p.id = up.parent_id)
         SELECT up.below, p.id, p.short_id, p.title, p.slug
           FROM up JOIN pages p ON p.id = up.parent_id ORDER BY up.n DESC",
    )
    .persistent(false)
    .bind(pages)
    .fetch_all(conn)
    .await?;
    let mut out: HashMap<Uuid, Vec<Ancestor>> = HashMap::new();
    for row in rows {
        out.entry(row.below).or_default().push(row.page);
    }
    Ok(out)
}

/// Bytes of the text of a page.
pub async fn length(db: &PgPool, id: Uuid) -> sqlx::Result<i32> {
    let length = sqlx::query_scalar("SELECT octet_length(body) FROM pages WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(length.unwrap_or_default())
}

/// A page as `viewer` sees it. Access is the caller's to check.
pub async fn get(
    conn: &mut PgConnection,
    secret: &SecretKey,
    viewer: Viewer,
    id: Uuid,
) -> ApiResult<Page> {
    let mut r: Row = sqlx::query_as(concat!(
        "SELECT g.id, g.short_id, g.project_id, p.name AS project_name, p.kind AS project_kind,
                CASE p.kind WHEN 'team' THEN p.key END AS project_key, n.name_ct AS space_name_ct,
                g.parent_id, g.title, g.slug, g.body, g.version, ",
        user_ref_columns!("c", "creator"),
        ", ",
        user_ref_columns!("e", "editor"),
        ", g.created_at, g.updated_at, g.deleted_at, project_role_of($2, p.id, $3) AS my_role
           FROM pages g
           JOIN projects p ON p.id = g.project_id
      LEFT JOIN space_names n ON n.project_id = p.id
      LEFT JOIN users c ON c.id = g.created_by
      LEFT JOIN users e ON e.id = g.updated_by
          WHERE g.id = $1"
    ))
    .bind(id)
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| ApiError::not_found("page"))?;
    let mut ancestors = ancestors(conn, &[id])
        .await?
        .remove(&id)
        .unwrap_or_default();
    let mut batch = pi::Batch::new();
    batch.text(owner(r.id, "title"), &mut r.title);
    batch.text(owner(r.id, "body"), &mut r.body);
    for a in &mut ancestors {
        batch.text(owner(a.id, "title"), &mut a.title);
    }
    batch.resolve(conn, secret).await?;

    let base = base(
        secret,
        r.project_id,
        r.project_key.as_ref(),
        r.space_name_ct.as_deref(),
    );
    let slugs = ancestors.iter().map(|a| a.slug.as_str());
    let path = paths::build(&base, slugs.chain([r.slug.as_str()]), &r.short_id);
    Ok(Page {
        path,
        ancestors,
        project: PageProject {
            id: r.project_id,
            key: r.project_key,
            name: r.project_name,
            kind: r.project_kind,
        },
        space: PageSpace::of(base),
        created_by: users::user_ref(
            secret,
            r.creator_id,
            r.creator_username_ct,
            r.creator_display_name_ct,
            r.creator_avatar_url_ct,
        ),
        updated_by: users::user_ref(
            secret,
            r.editor_id,
            r.editor_username_ct,
            r.editor_display_name_ct,
            r.editor_avatar_url_ct,
        ),
        id: r.id,
        short_id: r.short_id,
        parent_id: r.parent_id,
        title: r.title,
        slug: r.slug,
        body: r.body,
        version: r.version,
        created_at: r.created_at,
        updated_at: r.updated_at,
        deleted_at: r.deleted_at,
        my_role: r.my_role,
    })
}

/// A page in the tree of its project.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct PageNode {
    pub id: Uuid,
    pub short_id: String,
    pub parent_id: Option<Uuid>,
    pub title: String,
    pub slug: String,
    /// Orders the children of one parent, compared as plain strings.
    pub rank: String,
    pub updated_at: DateTime<Utc>,
}

/// A page in a list of siblings.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct ChildPage {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub page: PageNode,
    /// Pages directly below it.
    pub children: i64,
}

/// The live pages of one list (see `pages.list_id`) after the given rank and
/// id, in their order: at most `limit + 1`.
pub async fn children(
    conn: &mut PgConnection,
    secret: &SecretKey,
    list: Uuid,
    after: Option<(String, Uuid)>,
    limit: u32,
) -> ApiResult<Vec<ChildPage>> {
    let (after_rank, after_id) = after.unzip();
    let mut found: Vec<ChildPage> = sqlx::query_as(
        "SELECT g.id, g.short_id, g.parent_id, g.title, g.slug, g.rank, g.updated_at,
                (SELECT count(*) FROM pages c WHERE c.list_id = g.id AND c.deleted_at IS NULL) AS children
           FROM pages g
          WHERE g.list_id = $1 AND g.deleted_at IS NULL
            AND ($2::text IS NULL OR (g.rank, g.id) > ($2 COLLATE \"C\", $3))
          ORDER BY g.rank, g.id LIMIT $4",
    )
    .bind(list)
    .bind(after_rank)
    .bind(after_id)
    .bind(i64::from(limit) + 1)
    .fetch_all(&mut *conn)
    .await?;
    let mut batch = pi::Batch::new();
    for c in &mut found {
        batch.text(owner(c.page.id, "title"), &mut c.page.title);
    }
    batch.resolve(conn, secret).await?;
    Ok(found)
}

/// Every live page of a project, siblings in their order. The titles are as
/// stored.
pub(crate) async fn nodes(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> sqlx::Result<Vec<PageNode>> {
    sqlx::query_as(
        "SELECT id, short_id, parent_id, title, slug, rank, updated_at
           FROM pages WHERE project_id = $1 AND deleted_at IS NULL ORDER BY rank, id",
    )
    .bind(project_id)
    .fetch_all(conn)
    .await
}

/// [`nodes`] with their titles.
pub async fn tree(
    conn: &mut PgConnection,
    secret: &SecretKey,
    project_id: Uuid,
) -> ApiResult<Vec<PageNode>> {
    let mut nodes = nodes(&mut *conn, project_id).await?;
    let mut batch = pi::Batch::new();
    for n in &mut nodes {
        batch.text(owner(n.id, "title"), &mut n.title);
    }
    batch.resolve(conn, secret).await?;
    Ok(nodes)
}

fn check_title(errors: &mut FieldErrors, title: &str) -> String {
    errors.title("title", title, MAX_TITLE)
}

fn check_body(errors: &mut FieldErrors, body: &str) {
    errors.no_nul("body", body);
    if body.chars().count() > MAX_BODY {
        errors.add("body", format!("must be at most {MAX_BODY} characters"));
    }
}

/// The title and body a save writes.
pub(super) struct Text<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// The bodies that the author of this save did not write: what the page
    /// says until now, and a restored version. See `attachments::sync_refs`.
    pub before: &'a [&'a str],
}

/// Write the title and body of a page, and the same as a new version. Every
/// save goes through here with its final Markdown: a new page, an edit and a
/// restored version. Whatever is derived from the text of a page (the files
/// it refers to) belongs here, once for the page and once for the version.
/// What it links to and its words are kept for the page only. (A move to
/// another project changes the ids of copied files in place, see
/// `attachments::moves`; neither the links nor the words depend on them.)
///
/// Both texts are tokenized on their own: a stored reference only opens for
/// the row it was written for, so one cannot be copied to the other.
pub(super) async fn save_text(
    w: &mut Writer<'_>,
    project_id: Uuid,
    page_id: Uuid,
    version: i32,
    text: &Text<'_>,
) -> ApiResult<()> {
    let version_id = Uuid::now_v7();
    let scope = pi::Scope::Project(project_id);
    let mut stored = Vec::with_capacity(4);
    for (owner, mode) in [
        (owner(page_id, "title"), pi::Mode::Replace),
        (super::versions::owner(version_id, "title"), pi::Mode::New),
    ] {
        for (column, value) in [("title", text.title), ("body", text.body)] {
            let owner = owner.column(column);
            stored.push(pi::tokenise(w.conn, w.secret, &owner, scope, mode, value).await?);
        }
    }
    sqlx::query(
        "WITH page AS (
             UPDATE pages SET title = $3, body = $4, version = $2, updated_by = $8, updated_at = now()
              WHERE id = $1)
         INSERT INTO page_versions (id, page_id, version, title, body, author_id)
         VALUES ($5, $1, $2, $6, $7, $8)",
    )
    .bind(page_id)
    .bind(version)
    .bind(&stored[0])
    .bind(&stored[1])
    .bind(version_id)
    .bind(&stored[2])
    .bind(&stored[3])
    .bind(w.actor)
    .execute(&mut *w.conn)
    .await?;
    let old: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM (SELECT id, created_at FROM page_versions WHERE page_id = $1 AND version <= $2
                          ORDER BY version LIMIT $4) v
          WHERE created_at < now() - make_interval(days => $3)",
    )
    .bind(page_id)
    .bind(version - MAX_VERSIONS)
    .bind(VERSION_DAYS)
    .bind(PRUNE_LIMIT)
    .fetch_all(&mut *w.conn)
    .await?;
    text_links::sync(w.conn, Source::Page(page_id), &stored[1]).await?;
    search::pages::keep_words(w.conn, page_id, &stored[0], &stored[1]).await?;
    let mut owners = vec![Files::Page(page_id)];
    owners.extend(old.iter().copied().map(Files::PageVersion));
    attachments::lock_files(w.conn, project_id, text.body, &owners).await?;
    sqlx::query("DELETE FROM page_versions WHERE id = ANY($1)")
        .persistent(false)
        .bind(&old)
        .execute(&mut *w.conn)
        .await?;
    let by = attachments::By::User(w.actor.context("a person saves a page")?);
    for owner in [Files::Page(page_id), Files::PageVersion(version_id)] {
        attachments::sync_refs(w.conn, project_id, owner, by, text.before, text.body).await?;
    }
    tree::check_text(w.conn, project_id).await
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPage {
    /// 1-255 characters.
    pub title: String,
    /// Markdown, at most 200,000 characters.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub body: String,
    /// The page to put it under. Default: the top level.
    pub parent_id: Option<Uuid>,
    /// The sibling to put it after. Default: the last one.
    pub after_id: Option<Uuid>,
}

/// Create a page. The writer holds the project's lock.
pub async fn create(w: &mut Writer<'_>, project_id: Uuid, new: NewPage) -> ApiResult<Uuid> {
    let mut errors = FieldErrors::default();
    let title = check_title(&mut errors, &new.title);
    check_body(&mut errors, &new.body);
    errors.finish()?;
    let after = new.after_id.map(Placement::After);
    let place = tree::check_place(w.conn, project_id, new.parent_id, after, None, 1).await?;
    tree::check_room(w.conn, project_id, 1).await?;

    let id = Uuid::now_v7();
    let slug = tree::free_slug(w.conn, place.list, id, &paths::slugify(&title)).await?;
    tree::defer_ranks(w.conn).await?;
    let mut inserted = false;
    for _ in 0..5 {
        // `save_text` and `place` fill in the rest.
        inserted = sqlx::query(
            "INSERT INTO pages (id, short_id, project_id, parent_id, title, slug, body, rank, created_by)
             VALUES ($1, $2, $3, $4, '', $5, '', '', $6)
             ON CONFLICT (short_id) DO NOTHING",
        )
        .bind(id)
        .bind(paths::new_short_id())
        .bind(project_id)
        .bind(new.parent_id)
        .bind(&slug)
        .bind(w.actor)
        .execute(&mut *w.conn)
        .await?
        .rows_affected()
            == 1;
        if inserted {
            break;
        }
    }
    if !inserted {
        return Err(anyhow::anyhow!("no free short id for a page").into());
    }
    let rank = tree::place(w, project_id, place.list, id, place.placement).await?;
    let text = Text {
        title: &title,
        body: &new.body,
        before: &[],
    };
    save_text(w, project_id, id, 1, &text).await?;
    notifications::page_written(w.conn, w.secret, w.actor, id, None, &new.body).await?;
    let data = json!({ "parent_id": new.parent_id, "rank": rank, "version": 1 });
    w.publish(project_id, id, "page.created", data).await?;
    Ok(id)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PagePatch {
    /// The `version` the edit started from.
    pub version: i32,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub title: Option<String>,
    /// Markdown, at most 200,000 characters. Kept exactly as sent.
    #[serde(default, deserialize_with = "crate::api::body::null_clears")]
    pub body: Option<String>,
    /// The page's name in its address, for example `install`. `null` lets it
    /// follow the title again.
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub slug: Option<Option<String>>,
}

/// What became of an edit.
pub enum Edited {
    Saved(Page),
    /// Someone saved another version first. This is the page as it is now.
    Stale(Page),
}

/// Where the text of an edit comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFrom {
    /// The user wrote it. People it mentions who were not mentioned before are
    /// told, and files it names are the user's own words.
    Author,
    /// An old version. It tells nobody, and someone else may have written the
    /// ids of the files in it.
    Version,
}

/// Edit a live page. The writer holds the project's lock. An edit that changes
/// nothing makes no version.
pub async fn update(
    w: &mut Writer<'_>,
    viewer: Viewer,
    page_id: Uuid,
    patch: PagePatch,
    from: TextFrom,
) -> ApiResult<Edited> {
    let mut errors = FieldErrors::default();
    let title = patch.title.as_deref().map(|t| check_title(&mut errors, t));
    if let Some(body) = &patch.body {
        check_body(&mut errors, body);
    }
    // `Some(None)`: follow the title.
    let chosen = patch.slug.map(|s| s.filter(|s| !s.trim().is_empty()));
    let chosen_slug = chosen.as_ref().and_then(Option::as_deref).map(|s| {
        if s.chars().count() > MAX_TITLE {
            errors.add("slug", format!("must be at most {MAX_TITLE} characters"));
        }
        paths::slug_of(s).unwrap_or_else(|| {
            errors.add("slug", "needs a letter or a digit");
            String::new()
        })
    });
    errors.finish()?;

    let current = get(w.conn, w.secret, viewer, page_id).await?;
    if patch.version != current.version {
        return Ok(Edited::Stale(current));
    }
    let title = title.as_deref().unwrap_or(&current.title);
    let body = patch.body.as_deref().unwrap_or(&current.body);
    let mut fields = Vec::new();
    if title != current.title {
        fields.push("title");
    }
    if body != current.body {
        fields.push("body");
    }
    let text_changed = !fields.is_empty();

    let was_custom: bool = sqlx::query_scalar("SELECT slug_is_custom FROM pages WHERE id = $1")
        .bind(page_id)
        .fetch_one(&mut *w.conn)
        .await?;
    let is_custom = chosen.as_ref().map_or(was_custom, Option::is_some);
    let from_title = paths::slugify(title);
    let wanted = match chosen_slug {
        Some(slug) => Some(slug),
        // Only when it would differ: `install-2` stays while the title does.
        None if !is_custom && (was_custom || from_title != paths::slugify(&current.title)) => {
            Some(from_title)
        }
        None => None,
    };
    let list = current.parent_id.unwrap_or(current.project.id);
    let slug = match wanted {
        Some(slug) => tree::free_slug(w.conn, list, page_id, &slug).await?,
        None => current.slug.clone(),
    };
    if slug != current.slug {
        fields.push("slug");
    }
    if slug != current.slug || is_custom != was_custom {
        sqlx::query("UPDATE pages SET slug = $2, slug_is_custom = $3 WHERE id = $1")
            .bind(page_id)
            .bind(&slug)
            .bind(is_custom)
            .execute(&mut *w.conn)
            .await?;
    }
    if fields.is_empty() {
        return Ok(Edited::Saved(current));
    }
    let version = current.version + i32::from(text_changed);
    if text_changed {
        let restored = (from == TextFrom::Version).then_some(body);
        let before: Vec<&str> = [current.body.as_str()]
            .into_iter()
            .chain(restored)
            .collect();
        let text = Text {
            title,
            body,
            before: &before,
        };
        save_text(w, current.project.id, page_id, version, &text).await?;
        if from == TextFrom::Author {
            let before = Some(current.body.as_str());
            notifications::page_written(w.conn, w.secret, w.actor, page_id, before, body).await?;
        }
    }
    let data = json!({ "version": version, "fields": fields });
    w.publish(current.project.id, page_id, "page.updated", data)
        .await?;
    get(w.conn, w.secret, viewer, page_id)
        .await
        .map(Edited::Saved)
}
