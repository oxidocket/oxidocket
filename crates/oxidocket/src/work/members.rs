// SPDX-License-Identifier: MPL-2.0

//! Project membership. A project always keeps at least one admin member.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{lock_project, project_topic, publish_project};
use crate::{
    audit,
    auth::authz::ProjectRole,
    coord::events::{Event, Events},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    users::{self, UserRef, name::SealedNames},
};

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Member {
    pub user: UserRef,
    pub role: ProjectRole,
    pub added_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    names: SealedNames,
    role: ProjectRole,
    added_at: DateTime<Utc>,
}

impl Row {
    fn into_member(self, key: &SecretKey) -> Member {
        Member {
            user: users::open_names(key, &self.names).into(),
            role: self.role,
            added_at: self.added_at,
        }
    }
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT u.id, u.username_ct, u.display_name_ct, u.avatar_url_ct, m.role, m.added_at
               FROM project_members m JOIN users u ON u.id = m.user_id
              WHERE m.project_id = $1 ",
            $rest
        )
    };
}

pub async fn list<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    project_id: Uuid,
) -> ApiResult<Vec<Member>> {
    let rows: Vec<Row> = sqlx::query_as(select!(""))
        .bind(project_id)
        .fetch_all(db)
        .await?;
    let mut members: Vec<Member> = rows.into_iter().map(|r| r.into_member(key)).collect();
    members.sort_by(|a, b| UserRef::display_order(&a.user, &b.user));
    Ok(members)
}

pub async fn get<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    project_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Member> {
    let row: Row = sqlx::query_as(select!("AND m.user_id = $2"))
        .bind(project_id)
        .bind(user_id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| ApiError::not_found("member"))?;
    Ok(row.into_member(key))
}

async fn record(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    action: &str,
    user_id: Uuid,
    role: Option<ProjectRole>,
) -> ApiResult<()> {
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor),
            action: &format!("project.member_{action}"),
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: Some(project_id),
            data: json!({ "role": role }),
        },
    )
    .await?;
    // Who a personal space is shared with is for its owner only; the others who
    // follow it learn that something changed, and streams check their access.
    let personal: bool = sqlx::query_scalar("SELECT kind = 'personal' FROM projects WHERE id = $1")
        .bind(project_id)
        .fetch_one(&mut *conn)
        .await?;
    if personal {
        let data = json!({ "id": project_id, "fields": ["members"] });
        return publish_project(conn, events, project_id, "project.updated", data).await;
    }
    let mut data = json!({ "project_id": project_id, "user_id": user_id });
    if let Some(role) = role {
        data["role"] = json!(role);
    }
    // One change with one `id`. Who is added follows nothing of the project yet,
    // so it is also on their own topic.
    let event = Event::new(project_topic(project_id), format!("member.{action}"), data);
    let own = event.on_topic(format!("user:{user_id}"));
    events.publish_many(&mut *conn, &[event, own]).await?;
    Ok(())
}

pub async fn add(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    user_id: Uuid,
    role: ProjectRole,
) -> ApiResult<Member> {
    // The project first, here and below: what a member can see follows by a
    // trigger, which locks more (docs/ARCHITECTURE.md, Database).
    lock_project(conn, project_id).await?;
    if !super::is_active_user(&mut *conn, user_id).await? {
        return Err(ApiError::invalid("user_id", "no such active user"));
    }
    let inserted = sqlx::query(
        "INSERT INTO project_members (project_id, user_id, role) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(project_id)
    .bind(user_id)
    .bind(role)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(ApiError::conflict("the user is already a member"));
    }
    record(
        conn,
        events,
        actor,
        project_id,
        "added",
        user_id,
        Some(role),
    )
    .await?;
    get(&mut *conn, key, project_id, user_id).await
}

/// Fails if removing `user_id`'s admin role would leave no admin member. The
/// caller holds the project's lock.
async fn ensure_other_admin(
    conn: &mut PgConnection,
    project_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM project_members m JOIN users u ON u.id = m.user_id
          WHERE m.project_id = $1 AND m.role = 'admin' AND m.user_id <> $2 AND u.is_active",
    )
    .bind(project_id)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await?;
    if others == 0 {
        return Err(ApiError::conflict("a project must keep at least one admin"));
    }
    Ok(())
}

pub async fn change_role(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    user_id: Uuid,
    role: ProjectRole,
) -> ApiResult<Member> {
    lock_project(conn, project_id).await?;
    let current = get(&mut *conn, key, project_id, user_id).await?;
    if current.role == role {
        return Ok(current);
    }
    if current.role == ProjectRole::Admin {
        ensure_other_admin(conn, project_id, user_id).await?;
    }
    sqlx::query("UPDATE project_members SET role = $3 WHERE project_id = $1 AND user_id = $2")
        .bind(project_id)
        .bind(user_id)
        .bind(role)
        .execute(&mut *conn)
        .await?;
    record(
        conn,
        events,
        actor,
        project_id,
        "updated",
        user_id,
        Some(role),
    )
    .await?;
    get(&mut *conn, key, project_id, user_id).await
}

pub async fn remove(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    actor: Uuid,
    project_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    lock_project(conn, project_id).await?;
    let current = get(&mut *conn, key, project_id, user_id).await?;
    if current.role == ProjectRole::Admin {
        ensure_other_admin(conn, project_id, user_id).await?;
    }
    sqlx::query("DELETE FROM project_members WHERE project_id = $1 AND user_id = $2")
        .bind(project_id)
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    record(conn, events, actor, project_id, "removed", user_id, None).await
}
