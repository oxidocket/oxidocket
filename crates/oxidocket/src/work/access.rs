// SPDX-License-Identifier: MPL-2.0

//! Resolve projects and issues from path identifiers and check the caller's
//! role. Anything the caller cannot see is a 404, with the same message
//! whether or not it exists.
//!
//! This is also the one place that hides a project's tickets while they are
//! off: here for a single resource, and in the SQL function `ticket_role_of`
//! for queries over many projects.

use serde::Serialize;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::{AuthUser, Viewer, authz::ProjectRole},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    spaces,
    users::name::username_index,
};

/// `personal`: the pages of one person (see `crate::spaces`), which is a
/// project only for its pages and the people it is shared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum ProjectKind {
    Team,
    Personal,
}

/// A project the caller may access, with their effective role.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProjectAccess {
    pub id: Uuid,
    pub kind: ProjectKind,
    /// Empty for a personal project, whose key is internal.
    pub key: String,
    pub is_archived: bool,
    pub tickets_enabled: bool,
    pub pages_enabled: bool,
    pub role: ProjectRole,
}

impl ProjectAccess {
    /// 403 unless the role is at least `min`. In a personal project, where a role
    /// is not what people know of, it says what is the matter: 409
    /// `personal_spaces_off` tells its owner, who can only read it then.
    pub async fn require(&self, conn: &mut PgConnection, min: ProjectRole) -> ApiResult<()> {
        if self.kind == ProjectKind::Team || self.role >= min {
            return self.role.require(min);
        }
        spaces::ensure_on(conn).await?;
        Err(ApiError::forbidden(if min == ProjectRole::Admin {
            "only the owner of this personal project can do this"
        } else {
            "you can only read this personal project"
        }))
    }

    /// Changes to an archived project's content are rejected until unarchived.
    pub fn ensure_active(&self) -> ApiResult<()> {
        if self.is_archived {
            Err(ApiError::conflict(
                "the project is archived; unarchive it to make changes",
            ))
        } else {
            Ok(())
        }
    }

    /// 404 `tickets_disabled` while the project's tickets are off. Only for
    /// someone who can see the project, as this value proves.
    pub fn ensure_tickets(&self) -> ApiResult<()> {
        if self.tickets_enabled {
            Ok(())
        } else {
            Err(ApiError::NotFoundOf(
                "tickets_disabled",
                "issues are turned off in this project".into(),
            ))
        }
    }
}

/// An issue the caller may access.
#[derive(Debug, Clone)]
pub struct IssueAccess {
    pub id: Uuid,
    pub key: String,
    pub project: ProjectAccess,
}

/// SQL: the columns of [`ProjectAccess`], from `projects p`, for the user `$1`
/// who reaches `$2` (a [`Viewer`]).
macro_rules! project_access_columns {
    () => {
        "p.id, p.kind, CASE p.kind WHEN 'team' THEN p.key ELSE '' END AS key,
         p.is_archived, p.tickets_enabled, p.pages_enabled,
         project_role_of($1, p.id, $2) AS role"
    };
}
pub(crate) use project_access_columns;

/// A project with the role of the viewer `$1`, `$2`, if they can see it.
macro_rules! select {
    ($where:literal) => {
        concat!(
            "SELECT * FROM (SELECT ",
            project_access_columns!(),
            " FROM projects p WHERE ",
            $where,
            ") p WHERE role IS NOT NULL"
        )
    };
}

/// The project with this key (case-insensitive) or UUID, or `None` if the
/// user cannot see it. Says nothing about its areas. A personal project is found
/// by its UUID only; for all but pages and sharing use [`project`].
pub async fn find_project(
    db: impl sqlx::PgExecutor<'_>,
    viewer: Viewer,
    ident: &str,
) -> ApiResult<Option<ProjectAccess>> {
    Ok(match Uuid::try_parse(ident) {
        Ok(id) => {
            sqlx::query_as(select!("p.id = $3"))
                .bind(viewer.user_id)
                .bind(viewer.reach)
                .bind(id)
                .fetch_optional(db)
                .await?
        }
        Err(_) => {
            sqlx::query_as(select!("p.key = $3 AND p.kind = 'team'"))
                .bind(viewer.user_id)
                .bind(viewer.reach)
                .bind(ident.to_ascii_uppercase())
                .fetch_optional(db)
                .await?
        }
    })
}

/// The personal project with this name (any case), or `None` if the user cannot
/// see it. One query either way, so the time it takes does not tell a hidden
/// space from none.
pub async fn find_space(
    db: impl sqlx::PgExecutor<'_>,
    secret: &SecretKey,
    viewer: Viewer,
    name: &str,
) -> ApiResult<Option<ProjectAccess>> {
    Ok(sqlx::query_as(select!(
        "p.id = (SELECT project_id FROM space_names WHERE name_bidx = $3)"
    ))
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .bind(username_index(secret, name).as_slice())
    .fetch_optional(db)
    .await?)
}

/// The personal project of a user, if they have one.
pub async fn find_own_space(
    db: impl sqlx::PgExecutor<'_>,
    viewer: Viewer,
) -> ApiResult<Option<ProjectAccess>> {
    Ok(sqlx::query_as(select!("p.owner_id = $1"))
        .bind(viewer.user_id)
        .bind(viewer.reach)
        .fetch_optional(db)
        .await?)
}

/// Look up a project by key (case-insensitive) or UUID and require `min`.
/// For the project itself (settings, exports); its tickets are behind
/// [`ticket_project`]. A personal project is none, also for its owner.
pub async fn project(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let mut conn = db.acquire().await?;
    find(&mut conn, user, ident, min, |p| p.kind == ProjectKind::Team).await
}

/// The API's words for an `ident` of [`project_or_space`].
pub const PROJECT_OR_SPACE: &str = "Project key or id, or the id of a personal project";

/// Same as [`project`], or a personal project: for the people in it.
pub async fn project_or_space(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    find(&mut *db.acquire().await?, user, ident, min, |_| true).await
}

async fn find(
    conn: &mut PgConnection,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
    wanted: impl Fn(&ProjectAccess) -> bool,
) -> ApiResult<ProjectAccess> {
    let p = find_project(&mut *conn, user.viewer(), ident)
        .await?
        .filter(wanted)
        .ok_or_else(|| ApiError::not_found("project"))?;
    p.require(conn, min).await?;
    Ok(p)
}

/// Same as [`project_or_space`], to change it: a transaction that holds the
/// project's lock, and access as it is under that lock (someone may just have
/// removed the user or changed their role).
pub async fn begin(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<(Transaction<'static, Postgres>, ProjectAccess)> {
    let mut tx = db.begin().await?;
    // Nobody without access takes the lock.
    let p = find(&mut tx, user, ident, min, |_| true).await?;
    super::lock_project(&mut tx, p.id).await?;
    let p = find(&mut tx, user, &p.id.to_string(), min, |_| true).await?;
    Ok((tx, p))
}

/// Same as [`project_or_space`] for writes that belong to neither area, such as
/// file uploads: also rejects archived projects.
pub async fn active_project(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let p = project_or_space(db, user, ident, min).await?;
    p.ensure_active()?;
    Ok(p)
}

/// Same as [`project`] for everything that belongs to its tickets (issues,
/// boards, issue types, workflow): also requires that they are on.
pub async fn ticket_project(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let p = project(db, user, ident, ProjectRole::Viewer).await?;
    p.ensure_tickets()?;
    p.role.require(min)?;
    Ok(p)
}

/// Same as [`ticket_project`] for writes: also rejects archived projects.
pub async fn active_ticket_project(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let p = ticket_project(db, user, ident, min).await?;
    p.ensure_active()?;
    Ok(p)
}

/// Whether `key` (any case) has the shape of a project key: 2-10 letters and
/// digits, starting with a letter.
pub fn is_project_key(key: &str) -> bool {
    (2..=10).contains(&key.len())
        && key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Split `KEY-123` into (`KEY`, 123).
pub fn parse_issue_key(key: &str) -> Option<(String, i64)> {
    let (project, number) = key.rsplit_once('-')?;
    let number: i64 = number.parse().ok().filter(|n| *n > 0)?;
    is_project_key(project).then(|| (project.to_ascii_uppercase(), number))
}

#[derive(sqlx::FromRow)]
struct IssueRow {
    id: Uuid,
    number: i64,
    project_id: Uuid,
}

/// Resolve an issue id without any permission check (`None` if absent).
pub async fn find_issue_id(db: &PgPool, ident: &str) -> ApiResult<Option<Uuid>> {
    Ok(lookup_issue(db, ident).await?.map(|r| r.id))
}

async fn lookup_issue(db: &PgPool, ident: &str) -> ApiResult<Option<IssueRow>> {
    macro_rules! select {
        ($where:literal) => {
            concat!(
                "SELECT i.id, i.number, i.project_id
                   FROM issues i JOIN projects p ON p.id = i.project_id WHERE ",
                $where
            )
        };
    }
    Ok(if let Ok(id) = Uuid::try_parse(ident) {
        sqlx::query_as(select!("i.id = $1"))
            .bind(id)
            .fetch_optional(db)
            .await?
    } else if let Some((key, number)) = parse_issue_key(ident) {
        sqlx::query_as(select!("p.key = $1 AND i.number = $2"))
            .bind(key)
            .bind(number)
            .fetch_optional(db)
            .await?
    } else {
        None
    })
}

/// Look up an issue by key (`KEY-12`) or UUID and require `min` in its
/// project, whose tickets must be on.
pub async fn issue(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<IssueAccess> {
    let not_found = || ApiError::not_found("issue");
    let row = lookup_issue(db, ident).await?.ok_or_else(not_found)?;
    let project = find_project(db, user.viewer(), &row.project_id.to_string())
        .await?
        .ok_or_else(not_found)?;
    project.ensure_tickets()?;
    project.role.require(min)?;
    Ok(IssueAccess {
        id: row.id,
        key: format!("{}-{}", project.key, row.number),
        project,
    })
}

/// Same as [`issue`] for changes: also rejects issues in archived projects.
pub async fn active_issue(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<IssueAccess> {
    let i = issue(db, user, ident, min).await?;
    i.project.ensure_active()?;
    Ok(i)
}

/// The role a given (other) user has as far as a project's tickets go:
/// `None` also while they are off.
pub async fn ticket_role_of(
    db: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    project_id: Uuid,
) -> ApiResult<Option<ProjectRole>> {
    Ok(sqlx::query_scalar("SELECT ticket_role_of($1, $2)")
        .bind(user_id)
        .bind(project_id)
        .fetch_one(db)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::parse_issue_key;

    #[test]
    fn parses_issue_keys() {
        assert_eq!(parse_issue_key("OXI-12"), Some(("OXI".into(), 12)));
        assert_eq!(parse_issue_key("oxi-3"), Some(("OXI".into(), 3)));
        assert_eq!(parse_issue_key("A1B-1"), Some(("A1B".into(), 1)));
        assert_eq!(parse_issue_key("OXI-0"), None);
        assert_eq!(parse_issue_key("OXI-x"), None);
        assert_eq!(parse_issue_key("1X-1"), None);
        assert_eq!(parse_issue_key("O-1"), None);
        assert_eq!(parse_issue_key("OXI"), None);
    }
}
