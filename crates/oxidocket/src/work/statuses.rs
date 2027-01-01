// SPDX-License-Identifier: MPL-2.0

//! Workflows: ordered statuses per project (each in a category) and the
//! allowed transitions between them. Unrestricted workflows allow any → any.

use std::collections::HashSet;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum StatusCategory {
    Todo,
    InProgress,
    Done,
}

#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct Status {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::FromRow,
)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    pub from_status_id: Uuid,
    pub to_status_id: Uuid,
}

/// The whole workflow of a project.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Workflow {
    /// Ordered by position.
    pub statuses: Vec<Status>,
    /// `false`: any status may move to any other and `transitions` is ignored.
    pub restricted: bool,
    pub transitions: Vec<Transition>,
    /// Changes whenever the flag, the transitions or the set of statuses
    /// change. Send it as `If-Match` when saving transitions.
    pub version: String,
}

/// A short hash of what a transitions edit is based on: the flag, the set
/// of statuses (ids, unordered: reordering is no change) and the moves.
fn workflow_version(restricted: bool, statuses: &[Status], transitions: &[Transition]) -> String {
    use sha2::{Digest, Sha256};
    let mut moves: Vec<_> = transitions
        .iter()
        .map(|t| (t.from_status_id, t.to_status_id))
        .collect();
    moves.sort_unstable();
    let mut ids: Vec<Uuid> = statuses.iter().map(|s| s.id).collect();
    ids.sort_unstable();
    let seed = serde_json::json!([restricted, ids, moves]).to_string();
    hex::encode(&Sha256::digest(seed)[..8])
}

const DEFAULTS: [(&str, StatusCategory, &str); 4] = [
    ("To Do", StatusCategory::Todo, "#64748b"),
    ("In Progress", StatusCategory::InProgress, "#3b82f6"),
    ("In Review", StatusCategory::InProgress, "#a855f7"),
    ("Done", StatusCategory::Done, "#22c55e"),
];

pub async fn seed_defaults(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<()> {
    for (position, (name, category, color)) in (0..).zip(DEFAULTS) {
        sqlx::query(
            "INSERT INTO statuses (id, project_id, name, category, color, position)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(project_id)
        .bind(name)
        .bind(category)
        .bind(color)
        .bind::<i32>(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, project_id, name, category, color, position, created_at
               FROM statuses WHERE project_id = $1 ",
            $rest
        )
    };
}

pub async fn list<'e>(db: impl PgExecutor<'e>, project_id: Uuid) -> ApiResult<Vec<Status>> {
    Ok(sqlx::query_as(select!("ORDER BY position, created_at, id"))
        .bind(project_id)
        .fetch_all(db)
        .await?)
}

pub async fn get<'e>(db: impl PgExecutor<'e>, project_id: Uuid, id: Uuid) -> ApiResult<Status> {
    sqlx::query_as(select!("AND id = $2"))
        .bind(project_id)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| ApiError::not_found("status"))
}

pub async fn workflow(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<Workflow> {
    let restricted: bool =
        sqlx::query_scalar("SELECT transitions_restricted FROM projects WHERE id = $1")
            .bind(project_id)
            .fetch_one(&mut *conn)
            .await?;
    let transitions = sqlx::query_as(
        "SELECT t.from_status_id, t.to_status_id
           FROM workflow_transitions t
           JOIN statuses f ON f.id = t.from_status_id
           JOIN statuses s ON s.id = t.to_status_id
          WHERE t.project_id = $1
          ORDER BY f.position, s.position",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let statuses = list(&mut *conn, project_id).await?;
    let version = workflow_version(restricted, &statuses, &transitions);
    Ok(Workflow {
        statuses,
        restricted,
        transitions,
        version,
    })
}

/// May an issue move from `from` to `to` in this project?
pub async fn transition_allowed(
    conn: &mut PgConnection,
    project_id: Uuid,
    from: Uuid,
    to: Uuid,
) -> ApiResult<bool> {
    if from == to {
        return Ok(true);
    }
    Ok(sqlx::query_scalar(
        "SELECT NOT p.transitions_restricted
             OR EXISTS (SELECT 1 FROM workflow_transitions t
                         WHERE t.from_status_id = $2 AND t.to_status_id = $3)
           FROM projects p WHERE p.id = $1",
    )
    .bind(project_id)
    .bind(from)
    .bind(to)
    .fetch_one(&mut *conn)
    .await?)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewStatus {
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    /// Defaults to after the last status.
    pub position: Option<i32>,
    /// In a restricted workflow: the statuses that may move into this one.
    /// Omitted or `null`: every other status, so the new one is never
    /// stranded. Ignored when any status may move to any other.
    pub allow_from: Option<Vec<Uuid>>,
    /// In a restricted workflow: the statuses this one may move to.
    /// Omitted or `null`: every other status.
    pub allow_to: Option<Vec<Uuid>>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusPatch {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub category: Option<StatusCategory>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub color: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub position: Option<i32>,
}

async fn audit_and_publish(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    action: &str,
    target: String,
    // The status's name, so the audit log keeps it after renames and deletes.
    name: Option<&str>,
) -> ApiResult<()> {
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor),
            action,
            target_type: "workflow",
            target_id: target.clone(),
            project_id: Some(project_id),
            data: name.map_or_else(|| json!({}), |n| json!({ "name": n })),
        },
    )
    .await?;
    publish_project(conn, events, project_id, action, json!({ "id": target })).await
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
    new: NewStatus,
) -> ApiResult<Status> {
    let mut errors = FieldErrors::default();
    let name = errors.text("name", &new.name, 1, 40);
    errors.color("color", &new.color);
    let existing: Vec<Uuid> = list(&mut *conn, project_id)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect();
    for (field, ids) in [("allow_from", &new.allow_from), ("allow_to", &new.allow_to)] {
        if ids.iter().flatten().any(|id| !existing.contains(id)) {
            errors.add(field, "unknown status");
        }
    }
    errors.finish()?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO statuses (id, project_id, name, category, color, position)
         VALUES ($1, $2, $3, $4, $5,
                 COALESCE($6, (SELECT COALESCE(max(position) + 1, 0) FROM statuses WHERE project_id = $2)))",
    )
    .bind(id)
    .bind(project_id)
    .bind(&name)
    .bind(new.category)
    .bind(&new.color)
    .bind(new.position)
    .execute(&mut *conn)
    .await
    .map_err(name_conflict)?;
    // A restricted workflow: connect it (every other status both ways unless
    // narrowed), so no issue can be stranded in it or unable to reach it.
    let restricted: bool =
        sqlx::query_scalar("SELECT transitions_restricted FROM projects WHERE id = $1")
            .bind(project_id)
            .fetch_one(&mut *conn)
            .await?;
    if restricted {
        let from = new.allow_from.unwrap_or_else(|| existing.clone());
        let to = new.allow_to.unwrap_or_else(|| existing.clone());
        let pairs: Vec<(Uuid, Uuid)> = from
            .iter()
            .map(|f| (*f, id))
            .chain(to.iter().map(|t| (id, *t)))
            .collect();
        let (froms, tos): (Vec<Uuid>, Vec<Uuid>) = pairs.into_iter().unzip();
        sqlx::query(
            "INSERT INTO workflow_transitions (project_id, from_status_id, to_status_id)
             SELECT $1, f, t FROM unnest($2::uuid[], $3::uuid[]) AS x(f, t)
             ON CONFLICT DO NOTHING",
        )
        .bind(project_id)
        .bind(froms)
        .bind(tos)
        .execute(&mut *conn)
        .await?;
    }
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        "status.created",
        id.to_string(),
        Some(&name),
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
    patch: StatusPatch,
) -> ApiResult<Status> {
    let mut errors = FieldErrors::default();
    let name = patch.name.as_deref().map(|n| errors.text("name", n, 1, 40));
    if let Some(c) = &patch.color {
        errors.color("color", c);
    }
    errors.finish()?;
    let before = get(&mut *conn, project_id, id).await?;
    sqlx::query(
        "UPDATE statuses SET name = COALESCE($3, name), category = COALESCE($4, category),
                color = COALESCE($5, color), position = COALESCE($6, position)
          WHERE project_id = $1 AND id = $2",
    )
    .bind(project_id)
    .bind(id)
    .bind(&name)
    .bind(patch.category)
    .bind(&patch.color)
    .bind(patch.position)
    .execute(&mut *conn)
    .await
    .map_err(name_conflict)?;
    // Keep resolution times consistent with the new category, with history.
    let was_done = before.category == StatusCategory::Done;
    if let Some(now_done) = patch.category.map(|c| c == StatusCategory::Done)
        && now_done != was_done
    {
        sqlx::query(
            "WITH old AS (SELECT id, resolved_at FROM issues WHERE status_id = $1 FOR UPDATE),
              upd AS (UPDATE issues i SET resolved_at = CASE WHEN $2 THEN now() END
                        FROM old WHERE i.id = old.id
                    RETURNING i.id, old.resolved_at AS before, i.resolved_at AS after)
         INSERT INTO issue_history (issue_id, actor_id, field, old_value, new_value)
         SELECT id, $3, 'resolved_at', to_jsonb(before), to_jsonb(after) FROM upd",
        )
        .bind(id)
        .bind(now_done)
        .bind(actor)
        .execute(&mut *conn)
        .await?;
    }
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        "status.updated",
        id.to_string(),
        Some(name.as_deref().unwrap_or(&before.name)),
    )
    .await?;
    get(&mut *conn, project_id, id).await
}

/// Reorder: `ids` must list every status of the project exactly once.
pub async fn reorder(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    ids: &[Uuid],
) -> ApiResult<Vec<Status>> {
    let current: HashSet<Uuid> = list(&mut *conn, project_id)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let given: HashSet<Uuid> = ids.iter().copied().collect();
    if given.len() != ids.len() || given != current {
        return Err(ApiError::invalid(
            "status_ids",
            "must list every status of the project exactly once",
        ));
    }
    sqlx::query(
        "UPDATE statuses s SET position = o.ord - 1
           FROM unnest($2::uuid[]) WITH ORDINALITY AS o(id, ord)
          WHERE s.project_id = $1 AND s.id = o.id",
    )
    .bind(project_id)
    .bind(ids)
    .execute(&mut *conn)
    .await?;
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        "workflow.updated",
        project_id.to_string(),
        None,
    )
    .await?;
    list(&mut *conn, project_id).await
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TransitionsUpdate {
    /// `false` allows any status → any status.
    pub restricted: bool,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub transitions: Vec<Transition>,
}

/// Replace the transitions and the restriction flag. With `if_match`,
/// refuse (409) unless the workflow is still at that version.
pub async fn set_transitions(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    update: TransitionsUpdate,
    if_match: Option<&str>,
) -> ApiResult<Workflow> {
    // One edit at a time per project, so the version check holds (the
    // project write lock: issue writes, which only key-share it, go on).
    lock_project(&mut *conn, project_id).await?;
    if let Some(v) = if_match {
        let current = workflow(&mut *conn, project_id).await?.version;
        if current != v {
            return Err(ApiError::conflict(
                "the workflow or its statuses changed while you were editing; reload it and try again",
            ));
        }
    }
    let ids: HashSet<Uuid> = list(&mut *conn, project_id)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let mut errors = FieldErrors::default();
    for (i, t) in update.transitions.iter().enumerate() {
        if !ids.contains(&t.from_status_id) || !ids.contains(&t.to_status_id) {
            errors.add(&format!("transitions[{i}]"), "unknown status");
        } else if t.from_status_id == t.to_status_id {
            errors.add(
                &format!("transitions[{i}]"),
                "must connect two different statuses",
            );
        }
    }
    errors.finish()?;
    let unique: HashSet<Transition> = update.transitions.into_iter().collect();
    sqlx::query("DELETE FROM workflow_transitions WHERE project_id = $1")
        .bind(project_id)
        .execute(&mut *conn)
        .await?;
    let (from, to): (Vec<Uuid>, Vec<Uuid>) = unique
        .iter()
        .map(|t| (t.from_status_id, t.to_status_id))
        .unzip();
    sqlx::query(
        "INSERT INTO workflow_transitions (project_id, from_status_id, to_status_id)
         SELECT $1, f, t FROM unnest($2::uuid[], $3::uuid[]) AS x(f, t)",
    )
    .bind(project_id)
    .bind(from)
    .bind(to)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE projects SET transitions_restricted = $2, updated_at = now() WHERE id = $1",
    )
    .bind(project_id)
    .bind(update.restricted)
    .execute(&mut *conn)
    .await?;
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        "workflow.updated",
        project_id.to_string(),
        None,
    )
    .await?;
    workflow(conn, project_id).await
}

/// Delete a status. Issues in it must be moved to `replacement` (bypassing
/// transition rules, but with history and events). Its transitions go too.
pub async fn delete(
    conn: &mut PgConnection,
    events: &Events,
    secret: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    id: Uuid,
    replacement: Option<Uuid>,
) -> ApiResult<()> {
    // Project lock first (lock order: project, then rows), so this serialises
    // with bulk updates, which lock the same issue rows in another order.
    lock_project(conn, project_id).await?;
    let gone = get(&mut *conn, project_id, id).await?;
    // Then the status: moves into it (which need a key-share lock on it
    // for the foreign key) wait, then fail cleanly once it is gone, instead of
    // committing after the scan below and leaving issues in a deleted status.
    sqlx::query("SELECT 1 FROM statuses WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM statuses WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&mut *conn)
        .await?;
    if count <= 1 {
        return Err(ApiError::conflict("a workflow needs at least one status"));
    }
    let in_use: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM issues WHERE status_id = $1 ORDER BY number FOR UPDATE")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
    if !in_use.is_empty() {
        let Some(replacement) = replacement else {
            return Err(ApiError::conflict(format!(
                "{} issue(s) are in this status; pass ?replacement=<status id> to move them",
                in_use.len()
            )));
        };
        if replacement == id {
            return Err(ApiError::invalid(
                "replacement",
                "must be a different status",
            ));
        }
        get(&mut *conn, project_id, replacement)
            .await
            .map_err(|_| ApiError::invalid("replacement", "no such status in this project"))?;
        let changes = issues::IssueChanges {
            status_id: Some(replacement),
            ..issues::IssueChanges::default()
        };
        let enforce = issues::Enforce {
            transitions: false,
            ..issues::Enforce::default()
        };
        for issue_id in in_use {
            issues::update(
                conn,
                events,
                secret,
                actor,
                issue_id,
                changes.clone(),
                enforce,
            )
            .await?;
        }
    }
    super::hooks::status_deleted(conn, events, project_id, id).await?;
    sqlx::query("DELETE FROM statuses WHERE project_id = $1 AND id = $2")
        .bind(project_id)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    audit_and_publish(
        conn,
        events,
        actor,
        project_id,
        "status.deleted",
        id.to_string(),
        Some(&gone.name),
    )
    .await
}
