// SPDX-License-Identifier: MPL-2.0

//! Issue types per project (Epic, Story, Task, Bug, Sub-task, ...).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{FieldErrors, issues, lock_project, publish_project};
use crate::{
    audit,
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct IssueType {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    /// Hierarchy level: a parent's level must be greater than its child's
    /// (Epic 1, Story/Task/Bug 0, Sub-task -1).
    pub level: i16,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

/// (name, icon, colour, level)
const DEFAULTS: [(&str, &str, &str, i16); 5] = [
    ("Epic", "bolt", "#a855f7", 1),
    ("Story", "bookmark", "#22c55e", 0),
    ("Task", "check-square", "#3b82f6", 0),
    ("Bug", "bug", "#ef4444", 0),
    ("Sub-task", "subtask", "#64748b", -1),
];

pub async fn seed_defaults(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<()> {
    for (position, (name, icon, color, level)) in (0..).zip(DEFAULTS) {
        sqlx::query(
            "INSERT INTO issue_types (id, project_id, name, icon, color, level, position)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(project_id)
        .bind(name)
        .bind(icon)
        .bind(color)
        .bind(level)
        .bind::<i32>(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, project_id, name, description, icon, color, level, position, created_at
               FROM issue_types WHERE project_id = $1 ",
            $rest
        )
    };
}

pub async fn list<'e>(db: impl PgExecutor<'e>, project_id: Uuid) -> ApiResult<Vec<IssueType>> {
    Ok(sqlx::query_as(select!("ORDER BY position, created_at, id"))
        .bind(project_id)
        .fetch_all(db)
        .await?)
}

/// A type of the given project (404 for unknown ids or other projects' types).
pub async fn get<'e>(db: impl PgExecutor<'e>, project_id: Uuid, id: Uuid) -> ApiResult<IssueType> {
    sqlx::query_as(select!("AND id = $2"))
        .bind(project_id)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| ApiError::not_found("issue type"))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewIssueType {
    pub name: String,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub description: String,
    pub icon: String,
    pub color: String,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub level: i16,
    /// Defaults to after the last type.
    pub position: Option<i32>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IssueTypePatch {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::null_clears")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub icon: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub color: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub level: Option<i16>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub position: Option<i32>,
}

fn validate(errors: &mut FieldErrors, p: &IssueTypePatch) -> Option<String> {
    let name = p.name.as_deref().map(|n| errors.text("name", n, 1, 60));
    if let Some(d) = &p.description {
        errors.no_nul("description", d);
    }
    if p.description
        .as_deref()
        .is_some_and(|d| d.chars().count() > 1000)
    {
        errors.add("description", "must be at most 1000 characters");
    }
    if let Some(i) = &p.icon {
        errors.icon("icon", i);
    }
    if let Some(c) = &p.color {
        errors.color("color", c);
    }
    if p.level.is_some_and(|l| !(-5..=5).contains(&l)) {
        errors.add("level", "must be between -5 and 5");
    }
    name
}

async fn audit_and_publish(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    id: Uuid,
    verb: &str,
    // The type's name, so the audit log keeps it after renames and deletes.
    name: &str,
) -> ApiResult<()> {
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor),
            action: &format!("issue_type.{verb}"),
            target_type: "issue_type",
            target_id: id.to_string(),
            project_id: Some(project_id),
            data: json!({ "name": name }),
        },
    )
    .await?;
    publish_project(
        conn,
        events,
        project_id,
        &format!("issue_type.{verb}"),
        json!({ "id": id }),
    )
    .await
}

fn name_conflict(e: sqlx::Error) -> ApiError {
    match ApiError::from(e) {
        ApiError::Conflict(_) => ApiError::invalid("name", "is already in use in this project"),
        other => other,
    }
}

pub async fn create(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    new: NewIssueType,
) -> ApiResult<IssueType> {
    let mut errors = FieldErrors::default();
    let name = validate(
        &mut errors,
        &IssueTypePatch {
            name: Some(new.name),
            description: Some(new.description.clone()),
            icon: Some(new.icon.clone()),
            color: Some(new.color.clone()),
            level: Some(new.level),
            position: new.position,
        },
    );
    errors.finish()?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO issue_types (id, project_id, name, description, icon, color, level, position)
         VALUES ($1, $2, $3, $4, $5, $6, $7,
                 COALESCE($8, (SELECT COALESCE(max(position) + 1, 0) FROM issue_types WHERE project_id = $2)))",
    )
    .bind(id)
    .bind(project_id)
    .bind(&name)
    .bind(new.description.trim())
    .bind(&new.icon)
    .bind(&new.color)
    .bind(new.level)
    .bind(new.position)
    .execute(&mut *conn)
    .await
    .map_err(name_conflict)?;
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        id,
        "created",
        name.as_deref().unwrap_or_default(),
    )
    .await?;
    get(&mut *conn, project_id, id).await
}

pub async fn update(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    id: Uuid,
    patch: IssueTypePatch,
) -> ApiResult<IssueType> {
    let mut errors = FieldErrors::default();
    let name = validate(&mut errors, &patch);
    errors.finish()?;
    let current = get(&mut *conn, project_id, id).await?;
    if let Some(level) = patch.level.filter(|l| *l != current.level) {
        // Changing the level must keep every existing parent/child pair valid.
        lock_project(conn, project_id).await?;
        let broken: Option<String> = sqlx::query_scalar(
            "SELECT p.key || '-' || i.number
               FROM issues i
               JOIN projects p ON p.id = i.project_id
               LEFT JOIN issues parent ON parent.id = i.parent_id
               LEFT JOIN issue_types pt ON pt.id = parent.type_id
              WHERE i.project_id = $1
                AND ((i.type_id = $2 AND parent.id IS NOT NULL AND pt.level <= $3)
                  OR (EXISTS (SELECT 1 FROM issues c JOIN issue_types ct ON ct.id = c.type_id
                               WHERE c.parent_id = i.id AND i.type_id = $2 AND ct.level >= $3)))
              LIMIT 1",
        )
        .bind(project_id)
        .bind(id)
        .bind(level)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(key) = broken {
            return Err(ApiError::invalid(
                "level",
                format!("would break the parent/child hierarchy of {key}"),
            ));
        }
    }
    sqlx::query(
        "UPDATE issue_types SET
            name = COALESCE($3, name), description = COALESCE($4, description),
            icon = COALESCE($5, icon), color = COALESCE($6, color),
            level = COALESCE($7, level), position = COALESCE($8, position)
          WHERE project_id = $1 AND id = $2",
    )
    .bind(project_id)
    .bind(id)
    .bind(&name)
    .bind(patch.description.as_deref().map(str::trim))
    .bind(&patch.icon)
    .bind(&patch.color)
    .bind(patch.level)
    .bind(patch.position)
    .execute(&mut *conn)
    .await
    .map_err(name_conflict)?;
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        id,
        "updated",
        name.as_deref().unwrap_or(&current.name),
    )
    .await?;
    get(&mut *conn, project_id, id).await
}

/// Delete a type. Issues using it must be moved to `replacement` first, which
/// goes through the normal issue update path (history, events).
pub async fn delete(
    conn: &mut PgConnection,
    events: &Events,
    secret: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    id: Uuid,
    replacement: Option<Uuid>,
) -> ApiResult<()> {
    // Moving issues changes their type: take the project lock first (lock order).
    lock_project(conn, project_id).await?;
    let gone = get(&mut *conn, project_id, id).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM issue_types WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&mut *conn)
        .await?;
    if count <= 1 {
        return Err(ApiError::conflict(
            "a project needs at least one issue type",
        ));
    }
    let in_use: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM issues WHERE type_id = $1 ORDER BY number FOR UPDATE")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
    if !in_use.is_empty() {
        let Some(replacement) = replacement else {
            return Err(ApiError::conflict(format!(
                "{} issue(s) use this type; pass ?replacement=<type id> to move them",
                in_use.len()
            )));
        };
        if replacement == id {
            return Err(ApiError::invalid("replacement", "must be a different type"));
        }
        get(&mut *conn, project_id, replacement)
            .await
            .map_err(|_| ApiError::invalid("replacement", "no such issue type in this project"))?;
        let changes = issues::IssueChanges {
            type_id: Some(replacement),
            ..issues::IssueChanges::default()
        };
        for issue_id in in_use {
            issues::update(
                conn,
                events,
                secret,
                actor,
                issue_id,
                changes.clone(),
                issues::Enforce::default(),
            )
            .await?;
        }
    }
    sqlx::query("DELETE FROM issue_types WHERE project_id = $1 AND id = $2")
        .bind(project_id)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    audit_and_publish(conn, events, actor, project_id, id, "deleted", &gone.name).await
}
