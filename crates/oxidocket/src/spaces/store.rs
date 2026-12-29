// SPDX-License-Identifier: MPL-2.0

//! Read, create, change and share spaces.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    Writer, ensure_on,
    names::{self, Wait},
};
use crate::{
    audit::Actor,
    auth::{Reach, Viewer, authz::ProjectRole},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    user_ref_columns,
    users::{self, UserRef, directory::People, name::username_index},
    work::{self, projects::Visibility},
};

/// The name of every space as a project. People see the name in `space_names`.
const PROJECT_NAME: &str = "Personal project";

/// Why nobody can change a personal project at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReadOnly {
    /// Personal projects are switched off: only its owner can still read it.
    SwitchedOff,
    /// Its owner is deactivated or deleted.
    NoOwner,
}

/// A personal project. Its pages are at `/projects/{id}/pages`, the people it is
/// shared with at `/projects/{id}/members`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Space {
    pub id: Uuid,
    /// As in `/u/<name>`.
    pub name: String,
    /// `null` once the account is deleted.
    pub owner: Option<UserRef>,
    /// `private`: its owner and the people it is shared with. `internal`:
    /// everyone who is signed on can read it as well.
    pub visibility: Visibility,
    /// The caller's role; the owner is the only `admin`.
    pub my_role: Option<ProjectRole>,
    /// Shared with the caller by name, not only with everyone.
    pub shared_with_me: bool,
    /// Set while nobody can change it.
    pub read_only: Option<ReadOnly>,
    /// The caller is an administrator who can read it until then.
    pub access_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
#[allow(clippy::struct_excessive_bools)] // a row of independent facts
pub(super) struct Row {
    id: Uuid,
    name_ct: Option<Vec<u8>>,
    visibility: Visibility,
    owner_id: Option<Uuid>,
    owner_username_ct: Option<Vec<u8>>,
    owner_display_name_ct: Option<Vec<u8>>,
    owner_avatar_url_ct: Option<Vec<u8>>,
    pub(super) owner_is_active: bool,
    pub(super) owner_deactivated_at: Option<DateTime<Utc>>,
    pub(super) can_reassign: bool,
    my_role: Option<ProjectRole>,
    shared_with_me: bool,
    spaces_on: bool,
    access_expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl Row {
    pub(super) fn open(self, key: &SecretKey) -> Space {
        Space {
            name: names::open_name(key, self.id, self.name_ct.as_deref()),
            id: self.id,
            owner: users::user_ref(
                key,
                self.owner_id,
                self.owner_username_ct,
                self.owner_display_name_ct,
                self.owner_avatar_url_ct,
            ),
            visibility: self.visibility,
            my_role: self.my_role,
            shared_with_me: self.shared_with_me,
            read_only: if !self.spaces_on {
                Some(ReadOnly::SwitchedOff)
            } else if self.owner_is_active {
                None
            } else {
                Some(ReadOnly::NoOwner)
            },
            access_expires_at: self.access_expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// Spaces as the viewer `$1`, `$2` (perhaps nobody) sees them, whether or not they may.
macro_rules! select {
    ($where:literal) => {
        concat!(
            "SELECT p.id, n.name_ct, p.visibility, ",
            user_ref_columns!("o", "owner"),
            ", COALESCE(o.is_active, false) AS owner_is_active, o.deactivated_at AS owner_deactivated_at,
                    o.id IS NULL OR COALESCE(o.deactivated_at <= now() - interval '7 days', false) AS can_reassign,
                    project_role_of($1, p.id, $2) AS my_role,
                    EXISTS (SELECT 1 FROM project_members m
                             WHERE m.project_id = p.id AND m.user_id = $1) AS shared_with_me,
                    personal_spaces_on() AS spaces_on,
                    (SELECT max(a.expires_at) FROM space_access a JOIN users me ON me.id = a.user_id
                      WHERE a.project_id = p.id AND a.user_id = $1 AND me.is_admin AND $2 = 'in_person'
                        AND a.expires_at > statement_timestamp()) AS access_expires_at,
                    p.created_at, p.updated_at
               FROM projects p
          LEFT JOIN space_names n ON n.project_id = p.id
          LEFT JOIN users o ON o.id = p.owner_id
              WHERE p.kind = 'personal' AND ",
            $where
        )
    };
}
pub(super) use select;

pub fn not_found() -> ApiError {
    ApiError::not_found("personal project")
}

/// A space the user can open.
pub async fn get(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    id: Uuid,
) -> ApiResult<Space> {
    let row: Option<Row> = sqlx::query_as(select!("p.id = $3"))
        .bind(viewer.user_id)
        .bind(viewer.reach)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    visible(row, key)
}

/// A space the user can open, by its name (any case). One query, whether it is
/// hidden or there is none: the time it takes must not tell.
pub async fn by_name(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    name: &str,
) -> ApiResult<Space> {
    let row: Option<Row> = sqlx::query_as(select!(
        "p.id = (SELECT project_id FROM space_names WHERE name_bidx = $3)"
    ))
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .bind(username_index(key, name).as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    visible(row, key)
}

fn visible(row: Option<Row>, key: &SecretKey) -> ApiResult<Space> {
    row.filter(|r| r.my_role.is_some())
        .map(|r| r.open(key))
        .ok_or_else(not_found)
}

/// The viewer's own space, also while spaces are switched off. Not for a token that does
/// not include them.
pub async fn own_id(conn: &mut PgConnection, viewer: Viewer) -> ApiResult<Uuid> {
    sqlx::query_scalar(
        "SELECT id FROM projects WHERE owner_id = $1 AND project_role_of($1, id, $2) IS NOT NULL",
    )
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| {
        ApiError::NotFoundOf("no_space", "you do not have a personal project yet".into())
    })
}

/// The viewer's own space, or 404 `no_space`.
pub async fn own(conn: &mut PgConnection, key: &SecretKey, viewer: Viewer) -> ApiResult<Space> {
    let id = own_id(conn, viewer).await?;
    get(conn, key, viewer, id).await
}

/// Which personal projects of others to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SharedWith {
    /// Every one the caller can open.
    #[default]
    Any,
    /// Those shared with the caller by name.
    Me,
}

/// Whose list of spaces, and which part of it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Listed {
    /// Every space there is.
    All,
    /// Those of others that this person can open, and their own if `own`.
    SharedWith {
        viewer: Viewer,
        with: SharedWith,
        own: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Search<'a> {
    /// Part of the name of the space, or of the username or display name of
    /// its owner.
    pub q: Option<&'a str>,
    /// The last space of the page before.
    pub after: Option<Uuid>,
    pub limit: u32,
}

/// How many names a search opens at a time.
const NAMES_AT_ONCE: u32 = 500;

/// The ids of the spaces on one page of a list, newest first, at most
/// `limit + 1`. The database can neither order nor match names, which are
/// sealed. So lists are in the order of the ids, and a search opens names, only
/// those, until the page is full.
pub(super) async fn page(
    conn: &mut PgConnection,
    people: People<'_>,
    listed: Listed,
    search: Search<'_>,
) -> ApiResult<Vec<Uuid>> {
    let q = search.q.unwrap_or_default().trim().to_lowercase();
    let owners: HashSet<Uuid> = if q.is_empty() {
        HashSet::new()
    } else {
        let snapshot = people.snapshot(&mut *conn).await?;
        snapshot.ids_matching_names(&q).into_iter().collect()
    };
    let (viewer, with, own) = match listed {
        Listed::All => (None, SharedWith::Any, false),
        Listed::SharedWith { viewer, with, own } => (Some(viewer), with, own),
    };
    let wanted = search.limit + 1;
    let batch = if q.is_empty() { wanted } else { NAMES_AT_ONCE };
    let mut after = search.after;
    let mut found = Vec::new();
    loop {
        // The role takes a query of its own. Only CASE makes sure that it is
        // asked for last, of spaces that may be shared: AND has no order.
        let rows: Vec<(Uuid, Option<Uuid>, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT p.id, p.owner_id, n.name_ct
               FROM projects p LEFT JOIN space_names n ON n.project_id = p.id
              WHERE p.kind = 'personal' AND ($1::uuid IS NULL OR p.id < $1)
                AND ($2::uuid IS NULL
                     OR CASE WHEN CASE WHEN p.owner_id = $2 THEN $5 ELSE
                                  EXISTS (SELECT 1 FROM project_members m
                                           WHERE m.project_id = p.id AND m.user_id = $2)
                                  OR ($3 AND (p.visibility = 'internal'
                                              OR EXISTS (SELECT 1 FROM space_access a
                                                          WHERE a.project_id = p.id AND a.user_id = $2)))
                                  END
                             THEN project_role_of($2, p.id, $6) IS NOT NULL ELSE false END)
              ORDER BY p.id DESC LIMIT $4",
        )
        .bind(after)
        .bind(viewer.map(|v| v.user_id))
        .bind(with == SharedWith::Any)
        .bind(i64::from(batch))
        .bind(own)
        .bind(viewer.map(|v| v.reach))
        .fetch_all(&mut *conn)
        .await?;
        let last = rows.len() < batch as usize;
        after = rows.last().map(|r| r.0);
        found.extend(rows.into_iter().filter_map(|(id, owner, name_ct)| {
            let named = || names::open_name(people.key, id, name_ct.as_deref());
            let hit = q.is_empty()
                || owner.is_some_and(|o| owners.contains(&o))
                || named().to_lowercase().contains(&q);
            hit.then_some(id)
        }));
        if last || found.len() >= wanted as usize {
            found.truncate(wanted as usize);
            return Ok(found);
        }
    }
}

/// These spaces as `viewer` sees them, newest first.
pub(super) async fn rows(
    conn: &mut PgConnection,
    viewer: Option<Viewer>,
    ids: &[Uuid],
) -> ApiResult<Vec<Row>> {
    Ok(sqlx::query_as(select!("p.id = ANY($3) ORDER BY p.id DESC"))
        .bind(viewer.map(|v| v.user_id))
        .bind(viewer.map(|v| v.reach))
        .bind(ids)
        .fetch_all(&mut *conn)
        .await?)
}

/// The spaces of others that the viewer can open (and their `own`), newest first, at most
/// `limit + 1`.
pub async fn shared(
    conn: &mut PgConnection,
    people: People<'_>,
    viewer: Viewer,
    with: SharedWith,
    own: bool,
    search: Search<'_>,
) -> ApiResult<Vec<Space>> {
    let ids = page(
        conn,
        people,
        Listed::SharedWith { viewer, with, own },
        search,
    )
    .await?;
    let rows = rows(conn, Some(viewer), &ids).await?;
    Ok(rows.into_iter().map(|r| r.open(people.key)).collect())
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSpace {
    /// 2-64 letters, digits, `.`, `_` and `-`; unique among personal
    /// projects and usernames. Default: your username.
    pub name: Option<String>,
    /// Default: `private`.
    pub visibility: Option<Visibility>,
}

fn check_name(name: &str) -> ApiResult<()> {
    let errors = names::errors(name);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation([("name".to_owned(), errors)].into()))
    }
}

fn name_taken() -> ApiError {
    ApiError::invalid("name", "is already taken")
}

/// Add the row of a space, which has no name yet. False if its owner has one.
/// `times`: when it was created and changed, if that was not now.
pub(super) async fn insert(
    conn: &mut PgConnection,
    id: Uuid,
    owner: Option<Uuid>,
    visibility: Visibility,
    times: Option<(DateTime<Utc>, DateTime<Utc>)>,
) -> sqlx::Result<bool> {
    let inserted = sqlx::query(
        "INSERT INTO projects (id, kind, key, name, owner_id, created_by, visibility,
                               tickets_enabled, pages_enabled, created_at, updated_at)
         VALUES ($1, 'personal', $2, $3, $4, $4, $5, false, true,
                 COALESCE($6, now()), COALESCE($7, now()))
         ON CONFLICT (owner_id) WHERE owner_id IS NOT NULL DO NOTHING",
    )
    .bind(id)
    .bind(format!("~{}", Uuid::new_v4().simple()))
    .bind(PROJECT_NAME)
    .bind(owner)
    .bind(visibility)
    .bind(times.map(|t| t.0))
    .bind(times.map(|t| t.1))
    .execute(conn)
    .await?
    .rows_affected();
    Ok(inserted == 1)
}

/// 403 for a token that does not include personal projects: the same whether or
/// not there are any.
pub fn ensure_reach(viewer: Viewer) -> ApiResult<()> {
    if viewer.reach == Reach::None {
        return Err(ApiError::forbidden(
            "this token does not include personal projects",
        ));
    }
    Ok(())
}

/// Create the viewer's space.
pub async fn create(w: &mut Writer<'_>, viewer: Viewer, new: NewSpace) -> ApiResult<Space> {
    ensure_reach(viewer)?;
    let user = viewer.user_id;
    ensure_on(w.conn).await?;
    let name = match new.name {
        Some(name) => name.trim().to_owned(),
        None => users::get(&mut *w.conn, w.secret, user).await?.username,
    };
    check_name(&name)?;
    // Whoever gives them a space at the same time locks them first, too.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user)
        .execute(&mut *w.conn)
        .await?;
    let id = Uuid::now_v7();
    let visibility = new.visibility.unwrap_or(Visibility::Private);
    if !insert(w.conn, id, Some(user), visibility, None).await? {
        return Err(ApiError::ConflictOf(
            "space_exists",
            "you already have a personal project".into(),
        ));
    }
    if !names::set(w.conn, w.secret, id, Some(user), &name, Wait::Briefly).await? {
        return Err(name_taken());
    }
    let data = json!({ "visibility": visibility });
    w.audit(Actor::User(user), "space.create", id, data).await?;
    w.tell(user, id).await?;
    get(w.conn, w.secret, viewer, id).await
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SpacePatch {
    /// The old name is held for you for 90 days.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub visibility: Option<Visibility>,
}

/// Change the viewer's space.
pub async fn update(w: &mut Writer<'_>, viewer: Viewer, patch: SpacePatch) -> ApiResult<Space> {
    let user = viewer.user_id;
    let id = own_id(w.conn, viewer).await?;
    ensure_on(w.conn).await?;
    work::lock_project(w.conn, id).await?;
    // Still theirs, now that nobody else changes it?
    let before = own(w.conn, w.secret, viewer).await?;
    let mut changes = Map::new();
    let name = (patch.name.as_deref().map(str::trim)).filter(|name| *name != before.name);
    if let Some(name) = name {
        check_name(name)?;
        // The log says that it changed, not from what to what.
        changes.insert("name".into(), json!("changed"));
    }
    if let Some(visibility) = patch.visibility
        && visibility != before.visibility
    {
        let change = json!({ "before": before.visibility, "after": visibility });
        changes.insert("visibility".into(), change);
    }
    if changes.is_empty() {
        return Ok(before);
    }
    if let Some(name) = name {
        if !names::set(w.conn, w.secret, id, Some(user), name, Wait::Briefly).await? {
            return Err(name_taken());
        }
        names::check_held(w.conn, user).await?;
    }
    sqlx::query(
        "UPDATE projects SET visibility = COALESCE($2, visibility), updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(patch.visibility)
    .execute(&mut *w.conn)
    .await?;
    let fields: Vec<&str> = changes.keys().map(String::as_str).collect();
    w.announce(id, &fields).await?;
    w.tell_all(id).await?;
    let data = json!({ "changes": Value::Object(changes) });
    w.audit(Actor::User(user), "space.update", id, data).await?;
    get(w.conn, w.secret, viewer, id).await
}

/// After the account of `owner` was activated or deactivated: nobody can change
/// their space meanwhile, so tell who has it in their list.
pub async fn owner_changed(w: &mut Writer<'_>, owner: Uuid) -> ApiResult<()> {
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM projects WHERE owner_id = $1")
        .bind(owner)
        .fetch_optional(&mut *w.conn)
        .await?;
    match id {
        Some(id) => w.tell_all(id).await,
        None => Ok(()),
    }
}

/// Before the people of a space change, by its owner or by someone who leaves:
/// takes its lock and checks what differs from a project. `role` is what
/// `person` is to become, `None` when they are removed.
pub async fn share(
    w: &mut Writer<'_>,
    id: Uuid,
    actor: Viewer,
    person: Uuid,
    role: Option<ProjectRole>,
) -> ApiResult<()> {
    work::lock_project(w.conn, id).await?;
    let space = get(w.conn, w.secret, actor, id).await?;
    let min = if role.is_none() && person == actor.user_id {
        ProjectRole::Viewer
    } else {
        ProjectRole::Admin
    };
    space.my_role.ok_or_else(not_found)?.require(min)?;
    if role.is_some() {
        if role == Some(ProjectRole::Admin) {
            return Err(ApiError::invalid(
                "role",
                "only the owner manages a personal project; choose member or viewer",
            ));
        }
        if space.owner.is_some_and(|o| o.id == person) {
            return Err(ApiError::invalid("user_id", "owns this project"));
        }
        // An administrator who got in on their own now has the role they are
        // given, not that of a visitor.
        super::admin::end_access(w.conn, id, Some(person)).await?;
    }
    w.tell(person, id).await
}

/// Only its owner sees who a space is shared with, also while spaces are
/// switched off and the owner can only read it.
pub async fn ensure_owner(conn: &mut PgConnection, user: Uuid, id: Uuid) -> ApiResult<()> {
    let owns: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND owner_id = $2)",
    )
    .bind(id)
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    if owns {
        Ok(())
    } else {
        Err(ApiError::Forbidden(
            "only its owner sees who a personal project is shared with".into(),
        ))
    }
}
