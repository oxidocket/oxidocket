// SPDX-License-Identifier: MPL-2.0

//! Who may see and change a page.
//!
//! This is the one place that hides a project's pages while they are off, as
//! `work::access` does for its tickets. A page someone may not know of is the
//! same 404 as one that does not exist: a private project's, one in the trash
//! (viewers cannot see the trash), or none.
//!
//! The role is always `project_role_of`'s, through [`find_project`], so a
//! change to that rule covers pages.
//!
//! A tool that acts for someone (see `crate::mcp`) reaches less than they do:
//! personal spaces only if its token includes them, and never by the hour an
//! administrator has in a space ([`as_tool`]; for a search,
//! `search::guard::page_scope`).

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{
    paths::{self, Base, Link},
    tree,
};
use crate::{
    auth::{AuthUser, Credential, authz::ProjectRole},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    work::{
        self,
        access::{
            ProjectAccess, ProjectKind, find_own_space, find_project, find_space,
            project_access_columns,
        },
    },
};

/// A page the caller may access.
#[derive(Debug, Clone)]
pub struct PageAccess {
    pub id: Uuid,
    pub project: ProjectAccess,
    pub is_trashed: bool,
}

impl PageAccess {
    /// Only a restored page can be changed.
    pub fn ensure_live(&self) -> ApiResult<()> {
        if self.is_trashed {
            Err(ApiError::conflict(
                "the page is in the trash; restore it to make changes",
            ))
        } else {
            Ok(())
        }
    }
}

fn not_found() -> ApiError {
    ApiError::not_found("page")
}

/// 404 `pages_disabled` while the project's pages are off. Only for someone
/// who can see the project, as this value proves.
fn ensure_pages(project: &ProjectAccess) -> ApiResult<()> {
    if project.pages_enabled {
        Ok(())
    } else {
        Err(ApiError::NotFoundOf(
            "pages_disabled",
            "pages are turned off in this project".into(),
        ))
    }
}

/// `found` as far as the caller may reach it. A person: as it is. A tool that
/// acts for them: not a personal space, unless its token includes those, and
/// then with the role they have without an administrator's hour.
async fn as_tool(
    conn: &mut PgConnection,
    user: &AuthUser,
    found: Option<ProjectAccess>,
) -> ApiResult<Option<ProjectAccess>> {
    let (Credential::Tool { spaces }, Some(p)) = (user.credential, &found) else {
        return Ok(found);
    };
    if p.kind == ProjectKind::Team {
        return Ok(found);
    }
    if !spaces {
        return Ok(None);
    }
    let role: Option<ProjectRole> = sqlx::query_scalar("SELECT space_role_of($1, $2, false)")
        .bind(user.id)
        .bind(p.id)
        .fetch_one(conn)
        .await?;
    Ok(found.zip(role).map(|(p, role)| ProjectAccess { role, ..p }))
}

/// The project whose pages the user reads or, with a higher `min`, changes:
/// by key or id, or a personal space as `~<name>`, `~me` for their own.
pub async fn project(
    conn: &mut PgConnection,
    secret: &SecretKey,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let found = match ident.strip_prefix('~') {
        Some(name) if name.eq_ignore_ascii_case("me") => {
            find_own_space(&mut *conn, user.id).await?
        }
        Some(name) => find_space(&mut *conn, secret, user.id, name).await?,
        None => find_project(&mut *conn, user.id, ident).await?,
    };
    let p = as_tool(conn, user, found)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    ensure_pages(&p)?;
    p.require(conn, min).await?;
    Ok(p)
}

/// Same as [`project`] for writes: also rejects archived projects.
pub async fn active_project(
    conn: &mut PgConnection,
    secret: &SecretKey,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let p = project(conn, secret, user, ident, min).await?;
    p.ensure_active()?;
    Ok(p)
}

/// Look up a page by UUID or short id and require `min` in its project.
pub async fn page(
    conn: &mut PgConnection,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<PageAccess> {
    #[derive(sqlx::FromRow)]
    struct Row {
        page_id: Uuid,
        is_trashed: bool,
        #[sqlx(flatten)]
        project: ProjectAccess,
    }
    // One query, so the time it takes does not tell a hidden page from none.
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT * FROM (SELECT g.id AS page_id, g.deleted_at IS NOT NULL AS is_trashed, ",
        project_access_columns!(),
        " FROM pages g JOIN projects p ON p.id = g.project_id
           WHERE g.id = $2 OR g.short_id = $3) p WHERE role IS NOT NULL"
    ))
    .bind(user.id)
    .bind(Uuid::try_parse(ident).ok())
    .bind(Some(ident).filter(|i| paths::is_short_id(i)))
    .fetch_optional(&mut *conn)
    .await?;
    let Row {
        page_id: id,
        is_trashed,
        project,
    } = row.ok_or_else(not_found)?;
    let project = as_tool(conn, user, Some(project))
        .await?
        .ok_or_else(not_found)?;
    ensure_pages(&project)?;
    if is_trashed && project.role < ProjectRole::Member {
        return Err(not_found());
    }
    project.require(conn, min).await?;
    Ok(PageAccess {
        id,
        project,
        is_trashed,
    })
}

/// Begin a write in a project: a transaction that holds the project's lock,
/// and access as it is under that lock (someone may just have removed the
/// user, archived the project or switched its pages off).
pub async fn begin_in_project(
    db: &PgPool,
    secret: &SecretKey,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<(Transaction<'static, Postgres>, ProjectAccess)> {
    let mut tx = db.begin().await?;
    // Nobody without access takes the lock.
    let p = active_project(&mut tx, secret, user, ident, min).await?;
    work::lock_project(&mut tx, p.id).await?;
    let p = active_project(&mut tx, secret, user, &p.id.to_string(), min).await?;
    Ok((tx, p))
}

/// Begin a write to a page: a transaction that holds the lock of its project
/// (and of `also`, the project it moves to), and access as it is under the
/// lock.
pub async fn begin(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
    also: Option<Uuid>,
) -> ApiResult<(Transaction<'static, Postgres>, PageAccess)> {
    for _ in 0..5 {
        let mut tx = db.begin().await?;
        let before = page(&mut tx, user, ident, min).await?;
        before.project.ensure_active()?;
        // By id, whichever way the page moves: two moves that cross between
        // the same projects wait for each other instead of deadlocking.
        let mut projects = vec![before.project.id];
        projects.extend(also);
        projects.sort_unstable();
        projects.dedup();
        for id in projects {
            work::lock_project(&mut tx, id).await?;
        }
        let now = page(&mut tx, user, &before.id.to_string(), min).await?;
        if now.project.id == before.project.id {
            now.project.ensure_active()?;
            return Ok((tx, now));
        }
        // Moved to another project while this waited: with the locks of the
        // wrong one nothing can be written. Start over.
    }
    Err(ApiError::conflict(
        "the page keeps moving between projects; try again",
    ))
}

/// The page a path leads to: by the short id at its end, which still works
/// after the page was renamed or moved, else by its slugs.
pub async fn resolve(
    conn: &mut PgConnection,
    secret: &SecretKey,
    user: &AuthUser,
    path: &str,
) -> ApiResult<PageAccess> {
    let (base, mut slugs) = match paths::parse(path).ok_or_else(not_found)? {
        Link::Permanent(id) => return page(conn, user, &id, ProjectRole::Viewer).await,
        Link::In { base, slugs } => (base, slugs),
    };
    let last = slugs.pop().ok_or_else(not_found)?;
    let split = paths::split_id(&last);
    if let Some((_, id)) = split {
        match page(conn, user, id, ProjectRole::Viewer).await {
            Err(ApiError::NotFound(_)) => {}
            found => return found,
        }
    }
    let found = base_project(conn, secret, user.id, &base).await?;
    let project = as_tool(conn, user, found).await?.ok_or_else(not_found)?;
    ensure_pages(&project)?;
    // The last segment as it is, or as the slug of a page that is gone and
    // was written again.
    for name in [Some(last.as_str()), split.map(|(slug, _)| slug)]
        .into_iter()
        .flatten()
    {
        slugs.push(name.to_owned());
        if let Some(id) = tree::by_slugs(conn, project.id, &slugs).await? {
            return Ok(PageAccess {
                id,
                project,
                is_trashed: false,
            });
        }
        slugs.pop();
    }
    Err(not_found())
}

/// What the pages under a base belong to, if the user can see it.
async fn base_project(
    conn: &mut PgConnection,
    secret: &SecretKey,
    user: Uuid,
    base: &Base,
) -> ApiResult<Option<ProjectAccess>> {
    match base {
        Base::Project(key) => find_project(conn, user, key).await,
        Base::Space(name) => find_space(conn, secret, user, name).await,
    }
}
