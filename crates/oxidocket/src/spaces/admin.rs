// SPDX-License-Identifier: MPL-2.0

//! What administrators can do with the spaces of others. They know which spaces
//! there are and whose, not what is in them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    Writer, ensure_on, names,
    store::{self, Named, Row, Space, not_found, select},
};
use crate::{
    audit::{self, Actor},
    auth::authz::ProjectRole,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    notifications,
    pi::{self, Owner},
    user_ref_columns,
    users::{self, UserRef},
    work::{self, FieldErrors},
};

/// How long an administrator can read a space they asked for.
const ACCESS_MINUTES: i32 = 60;
const MAX_REASON: usize = 500;

/// A space as administrators see it, without how it is shared.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AdminSpace {
    pub id: Uuid,
    pub name: String,
    /// `null` once the account is deleted.
    pub owner: Option<UserRef>,
    /// While false, the space can be given to someone else.
    pub owner_is_active: bool,
    /// The caller's role, `null` if they cannot open it.
    pub my_role: Option<ProjectRole>,
    /// The caller can read it until then.
    pub access_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl AdminSpace {
    fn of(row: Row, key: &SecretKey) -> Self {
        let owner_is_active = row.owner_is_active;
        let s = row.open(key);
        Self {
            id: s.id,
            name: s.name,
            owner: s.owner,
            owner_is_active,
            my_role: s.my_role,
            access_expires_at: s.access_expires_at,
            created_at: s.created_at,
        }
    }
}

impl Named for AdminSpace {
    fn id(&self) -> Uuid {
        self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn owner(&self) -> Option<&UserRef> {
        self.owner.as_ref()
    }
}

/// Every space, for `viewer` (`None`: the master key).
pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Option<Uuid>,
) -> ApiResult<Vec<AdminSpace>> {
    let rows: Vec<Row> = sqlx::query_as(select!("true"))
        .bind(viewer)
        .fetch_all(&mut *conn)
        .await?;
    Ok(rows.into_iter().map(|r| AdminSpace::of(r, key)).collect())
}

async fn get(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Option<Uuid>,
    id: Uuid,
) -> ApiResult<AdminSpace> {
    let row: Option<Row> = sqlx::query_as(select!("p.id = $2"))
        .bind(viewer)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    row.map(|r| AdminSpace::of(r, key)).ok_or_else(not_found)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessRequest {
    /// Why. The owner and the audit log get to see it. At most 500 characters.
    pub reason: String,
}

pub(crate) fn reason_owner(access: Uuid) -> Owner {
    Owner::new("space_access", access, "reason")
}

/// Let an administrator read a space for an hour, and tell its owner.
pub async fn open(
    w: &mut Writer<'_>,
    admin: Uuid,
    id: Uuid,
    request: &AccessRequest,
) -> ApiResult<Space> {
    let mut errors = FieldErrors::default();
    let reason = errors.text("reason", &request.reason, 1, MAX_REASON);
    errors.finish()?;
    ensure_on(w.conn).await?;
    get(w.conn, w.secret, Some(admin), id).await?;
    work::lock_project(w.conn, id).await?;
    let space = get(w.conn, w.secret, Some(admin), id).await?;
    if space.my_role.is_some() {
        return Err(ApiError::ConflictOf(
            "space_open",
            "you can already open this space".into(),
        ));
    }
    let access = Uuid::now_v7();
    let scope = pi::Scope::Project(id);
    let owner = reason_owner(access);
    let stored = pi::tokenise(w.conn, w.secret, &owner, scope, pi::Mode::New, &reason).await?;
    let expires_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO space_access (id, project_id, user_id, reason, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5)) RETURNING expires_at",
    )
    .bind(access)
    .bind(id)
    .bind(admin)
    .bind(&stored)
    .bind(ACCESS_MINUTES)
    .fetch_one(&mut *w.conn)
    .await?;
    let data = json!({ "access_id": access, "expires_at": expires_at });
    // The copy in the log outlives an erasure, so it carries no address.
    let reason = pi::redact(&reason);
    let data = audit::seal_fields(w.secret, data, &[("reason", Some(&reason))]);
    w.audit(Actor::User(admin), "space.open", id, data).await?;
    if let Some(owner) = space.owner {
        notifications::space_opened(w.conn, w.events, owner.id, admin, id, access).await?;
    }
    store::get(w.conn, w.secret, admin, id).await
}

/// End the access of one administrator, or of all of them, to a space.
pub(super) async fn end_access(
    conn: &mut PgConnection,
    id: Uuid,
    admin: Option<Uuid>,
) -> ApiResult<()> {
    sqlx::query(
        "UPDATE space_access SET expires_at = now()
          WHERE project_id = $1 AND ($2::uuid IS NULL OR user_id = $2) AND expires_at > now()",
    )
    .bind(id)
    .bind(admin)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewOwner {
    /// An active person without a space of their own.
    pub user_id: Uuid,
}

/// Give a space whose owner is deactivated or deleted to someone else. It stays
/// shared as it was.
pub async fn reassign(
    w: &mut Writer<'_>,
    actor: Actor,
    id: Uuid,
    new_owner: Uuid,
) -> ApiResult<AdminSpace> {
    ensure_on(w.conn).await?;
    let viewer = actor.user_id();
    let before = get(w.conn, w.secret, viewer, id).await?;
    let old_owner = before.owner.as_ref().map(|o| o.id);
    // Neither of the two is activated or deactivated meanwhile.
    let mut people = vec![new_owner];
    people.extend(old_owner);
    sqlx::query("SELECT 1 FROM users WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE")
        .bind(&people)
        .execute(&mut *w.conn)
        .await?;
    work::lock_project(w.conn, id).await?;
    let now = get(w.conn, w.secret, viewer, id).await?;
    if now.owner_is_active || now.owner.map(|o| o.id) != old_owner {
        return Err(ApiError::ConflictOf(
            "owner_active",
            "this space has an active owner; only a space whose owner is deactivated or deleted can be given away".into(),
        ));
    }
    if !work::is_active_user(w.conn, new_owner).await? {
        return Err(ApiError::invalid("user_id", "no such active user"));
    }
    let has_one: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE owner_id = $1)")
            .bind(new_owner)
            .fetch_one(&mut *w.conn)
            .await?;
    if has_one {
        return Err(ApiError::invalid("user_id", "already has a personal space"));
    }
    sqlx::query("UPDATE projects SET owner_id = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(new_owner)
        .execute(&mut *w.conn)
        .await?;
    sqlx::query("DELETE FROM project_members WHERE project_id = $1 AND user_id = $2")
        .bind(id)
        .bind(new_owner)
        .execute(&mut *w.conn)
        .await?;
    end_access(w.conn, id, None).await?;
    if named_after_a_person(w.conn, id).await? {
        rename_after(w, id, new_owner).await?;
    }
    let data = json!({ "from": old_owner, "user_id": new_owner });
    w.audit(actor, "space.reassign", id, data).await?;
    w.announce(id, &["owner"]).await?;
    w.tell(new_owner, id).await?;
    get(w.conn, w.secret, viewer, id).await
}

/// Whether the name of a space is also the username of the person it belonged
/// to. That stays theirs.
async fn named_after_a_person(conn: &mut PgConnection, id: Uuid) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM space_names WHERE project_id = $1 AND user_id IS NOT NULL)",
    )
    .bind(id)
    .fetch_one(&mut *conn)
    .await?)
}

/// Name a space after its new owner: their username, or the first of
/// `<username>-2`, `<username>-3`, ... that they can have.
async fn rename_after(w: &mut Writer<'_>, id: Uuid, owner: Uuid) -> ApiResult<()> {
    let username = users::get(&mut *w.conn, w.secret, owner).await?.username;
    let stem: String = username.chars().take(users::MAX_USERNAME - 4).collect();
    let numbered = (2..1000).map(|n| format!("{stem}-{n}"));
    for name in std::iter::once(username).chain(numbered) {
        if names::errors(&name).is_empty() && names::set(w.conn, w.secret, id, owner, &name).await?
        {
            return Ok(());
        }
    }
    Err(ApiError::conflict("no free name for the space"))
}
