//! Resolve projects and issues from path identifiers and check the caller's
//! role through `auth::authz`. Anything the caller cannot see is a 404, with
//! the same message whether or not it exists.

use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    auth::{
        AuthUser,
        authz::{self, ProjectRole},
    },
    error::{ApiError, ApiResult},
};

/// A project the caller may access, with their effective role.
#[derive(Debug, Clone)]
pub struct ProjectAccess {
    pub id: Uuid,
    pub key: String,
    pub is_archived: bool,
    pub role: ProjectRole,
}

impl ProjectAccess {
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
}

/// An issue the caller may access.
#[derive(Debug, Clone)]
pub struct IssueAccess {
    pub id: Uuid,
    pub key: String,
    pub project: ProjectAccess,
}

#[derive(sqlx::FromRow)]
struct ProjectRow {
    id: Uuid,
    key: String,
    is_archived: bool,
}

/// Look up a project by key (case-insensitive) or UUID and require `min`.
pub async fn project(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let row: Option<ProjectRow> = match Uuid::try_parse(ident) {
        Ok(id) => {
            sqlx::query_as("SELECT id, key, is_archived FROM projects WHERE id = $1")
                .bind(id)
                .fetch_optional(db)
                .await?
        }
        Err(_) => {
            sqlx::query_as("SELECT id, key, is_archived FROM projects WHERE key = $1")
                .bind(ident.to_ascii_uppercase())
                .fetch_optional(db)
                .await?
        }
    };
    let row = row.ok_or_else(|| ApiError::not_found("project"))?;
    let role = authz::require_project_role(db, user, row.id, min).await?;
    Ok(ProjectAccess {
        id: row.id,
        key: row.key,
        is_archived: row.is_archived,
        role,
    })
}

/// Same as [`project`] for writes to project content: also rejects archived projects.
pub async fn active_project(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<ProjectAccess> {
    let p = project(db, user, ident, min).await?;
    p.ensure_active()?;
    Ok(p)
}

/// Split `KEY-123` into (`KEY`, 123).
pub fn parse_issue_key(key: &str) -> Option<(String, i64)> {
    let (project, number) = key.rsplit_once('-')?;
    let number: i64 = number.parse().ok().filter(|n| *n > 0)?;
    let project = project.to_ascii_uppercase();
    let valid = (2..=10).contains(&project.len())
        && project.starts_with(|c: char| c.is_ascii_uppercase())
        && project
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    valid.then_some((project, number))
}

#[derive(sqlx::FromRow)]
struct IssueRow {
    id: Uuid,
    number: i64,
    project_id: Uuid,
    project_key: String,
    is_archived: bool,
}

/// Resolve an issue id without any permission check (`None` if absent).
pub async fn find_issue_id(db: &PgPool, ident: &str) -> ApiResult<Option<Uuid>> {
    Ok(lookup_issue(db, ident).await?.map(|r| r.id))
}

async fn lookup_issue(db: &PgPool, ident: &str) -> ApiResult<Option<IssueRow>> {
    macro_rules! select {
        ($where:literal) => {
            concat!(
                "SELECT i.id, i.number, i.project_id, p.key AS project_key, p.is_archived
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

/// Look up an issue by key (`KEY-12`) or UUID and require `min` in its project.
pub async fn issue(
    db: &PgPool,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<IssueAccess> {
    let row = lookup_issue(db, ident)
        .await?
        .ok_or_else(|| ApiError::not_found("issue"))?;
    let role = match authz::require_project_role(db, user, row.project_id, min).await {
        Err(ApiError::NotFound(_)) => return Err(ApiError::not_found("issue")),
        other => other?,
    };
    Ok(IssueAccess {
        id: row.id,
        key: format!("{}-{}", row.project_key, row.number),
        project: ProjectAccess {
            id: row.project_id,
            key: row.project_key,
            is_archived: row.is_archived,
            role,
        },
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

/// The role a given (other) user has in a project, as `authz` would compute it.
pub async fn role_of(
    db: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    project_id: Uuid,
) -> ApiResult<Option<ProjectRole>> {
    let row: Option<(bool, String, Option<ProjectRole>)> = sqlx::query_as(
        "SELECT u.is_admin, p.visibility, m.role
           FROM users u
           JOIN projects p ON p.id = $2
      LEFT JOIN project_members m ON m.project_id = p.id AND m.user_id = u.id
          WHERE u.id = $1 AND u.is_active",
    )
    .bind(user_id)
    .bind(project_id)
    .fetch_optional(db)
    .await?;
    Ok(row.and_then(|(is_admin, visibility, role)| {
        if is_admin {
            Some(ProjectRole::Admin)
        } else {
            role.or((visibility == "internal").then_some(ProjectRole::Viewer))
        }
    }))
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
