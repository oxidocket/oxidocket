// SPDX-License-Identifier: MPL-2.0

//! Saved filters: named OQL queries, private, shared with a project's
//! members or public to the instance, with per-user stars.
//!
//! A filter is only a query: running it applies the *caller's* access (and
//! `me()` is the caller), so sharing a filter never shares issues.
//!
//! A filter shared with a project stays shared only while its owner can see
//! that project: once the owner loses access (removed, deactivated, project
//! deleted) it is treated as private everywhere (listing, reading, stars),
//! and the owner must make it private or share it elsewhere before editing.
//! Project admins may delete filters shared with their project.
//!
//! Validity depends only on the OQL text, so it is computed when a filter is
//! read: reads never write.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    error::{SearchError, SearchResult},
    guard, names,
    oql::{
        OqlError,
        compile::{self, Ctx, NameRef},
    },
};
use crate::{
    audit,
    auth::{AuthUser, authz::ProjectRole},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    users::{UserRef, user_ref},
    work::{FieldErrors, access},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum FilterVisibility {
    /// Only the owner.
    Private,
    /// Everyone who can see the filter's project (while the owner can too).
    Project,
    /// Every signed-in user.
    Public,
}

/// Whether the filter's OQL is valid, checked when it was read.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Validation {
    pub valid: bool,
    pub error: Option<OqlError>,
    /// The query runs, but may not do what was meant: e.g. it names a status
    /// none of your projects has (renamed since it was saved?).
    pub warnings: Vec<OqlError>,
    pub validated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FilterProject {
    pub id: Uuid,
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SavedFilter {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub oql: String,
    /// Effective visibility: a `project` filter whose owner lost access to
    /// the project is `private`.
    pub visibility: FilterVisibility,
    /// The project a `project` filter is shared with (null if you cannot see it).
    pub project: Option<FilterProject>,
    pub owner: Option<UserRef>,
    /// Whether you may change it.
    pub is_owner: bool,
    /// Whether you starred it.
    pub starred: bool,
    /// How many users who can see it starred it.
    pub stars: i64,
    /// Whether you may delete it: its owner, a system administrator, or an
    /// admin of the project it is shared with.
    pub can_delete: bool,
    /// How many times it has been run (`GET /filters/{id}/issues`, first pages).
    pub run_count: i64,
    pub last_run_at: Option<DateTime<Utc>>,
    pub validation: Validation,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// `lower(name)` with addresses redacted (`name_sort`): the keyset sort key.
    #[serde(skip)]
    pub sort_name: String,
    /// The names its query uses, for [`add_name_warnings`].
    #[serde(skip)]
    pub names: Vec<NameRef>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    description: String,
    oql: String,
    visibility: FilterVisibility,
    owner_id: Uuid,
    owner_username_ct: Option<Vec<u8>>,
    owner_display_name_ct: Option<Vec<u8>>,
    owner_avatar_url_ct: Option<Vec<u8>>,
    project_id: Option<Uuid>,
    project_key: Option<String>,
    project_name: Option<String>,
    starred: bool,
    stars: i64,
    can_delete: bool,
    run_count: i64,
    last_run_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    caller: Uuid,
    sort_name: String,
}

impl Row {
    fn into_filter(self, secret: &SecretKey) -> SavedFilter {
        let r = self;
        let project = match (r.project_id, r.project_key, r.project_name) {
            (Some(id), Some(key), Some(name)) => Some(FilterProject { id, key, name }),
            _ => None,
        };
        let (error, warnings, names) = match plan_of(&r.oql) {
            Ok(plan) => (None, plan.warnings, plan.names),
            Err(e) => (Some(e), Vec::new(), Vec::new()),
        };
        SavedFilter {
            id: r.id,
            name: r.name,
            description: r.description,
            oql: r.oql,
            visibility: r.visibility,
            project,
            owner: user_ref(
                secret,
                Some(r.owner_id),
                r.owner_username_ct,
                r.owner_display_name_ct,
                r.owner_avatar_url_ct,
            ),
            is_owner: r.owner_id == r.caller,
            starred: r.starred,
            stars: r.stars,
            can_delete: r.can_delete,
            run_count: r.run_count,
            last_run_at: r.last_run_at,
            validation: Validation {
                valid: error.is_none(),
                error,
                warnings,
                validated_at: Utc::now(),
            },
            names,
            created_at: r.created_at,
            updated_at: r.updated_at,
            sort_name: r.sort_name,
        }
    }
}

/// `f` is visible to the user `$u` (an SQL expression).
macro_rules! visible_to {
    ($u:literal) => {
        concat!(
            "(f.owner_id = ",
            $u,
            " OR f.visibility = 'public'
              OR (f.visibility = 'project'
                  AND ticket_role_of(",
            $u,
            ", f.project_id) IS NOT NULL
                  AND ticket_role_of(f.owner_id, f.project_id) IS NOT NULL))"
        )
    };
}

/// Filters visible to the caller `$1`, with the caller-specific columns.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT f.id, f.name, f.description, f.oql,
                    CASE WHEN f.visibility = 'project'
                              AND ticket_role_of(f.owner_id, f.project_id) IS NULL
                         THEN 'private' ELSE f.visibility END AS visibility,
                    f.owner_id, o.username_ct AS owner_username_ct,
                    o.display_name_ct AS owner_display_name_ct,
                    o.avatar_url_ct AS owner_avatar_url_ct,
                    pr.id AS project_id, pr.key AS project_key, pr.name AS project_name,
                    EXISTS (SELECT 1 FROM saved_filter_stars st
                             WHERE st.filter_id = f.id AND st.user_id = $1) AS starred,
                    (SELECT count(*) FROM saved_filter_stars st
                      WHERE st.filter_id = f.id AND ",
            visible_to!("st.user_id"),
            ") AS stars,
                    (f.owner_id = $1
                     OR EXISTS (SELECT 1 FROM users me WHERE me.id = $1 AND me.is_admin)
                     OR (pr.id IS NOT NULL AND ticket_role_of($1, pr.id) = 'admin')) AS can_delete,
                    f.run_count, f.last_run_at,
                    f.created_at, f.updated_at,
                    $1::uuid AS caller, f.name_sort AS sort_name
               FROM saved_filters f
               JOIN users o ON o.id = f.owner_id
          LEFT JOIN projects pr ON pr.id = f.project_id AND f.visibility = 'project'
                               AND ticket_role_of($1, pr.id) IS NOT NULL
                               AND ticket_role_of(f.owner_id, pr.id) IS NOT NULL
              WHERE ",
            visible_to!("$1"),
            " ",
            $rest
        )
    };
}

fn owner(id: Uuid, column: &'static str) -> Owner {
    Owner::new("saved_filters", id, column)
}

/// Put the original name, description and query (see `crate::pi`) into the
/// rows, with one query: the query must be plain before it is parsed.
async fn interpolate(
    conn: &mut PgConnection,
    secret: &SecretKey,
    rows: &mut [Row],
) -> ApiResult<()> {
    let mut batch = pi::Batch::new();
    for r in rows.iter_mut() {
        batch.text(owner(r.id, "name"), &mut r.name);
        batch.text(owner(r.id, "description"), &mut r.description);
        batch.text(owner(r.id, "oql"), &mut r.oql);
    }
    batch.resolve(conn, secret).await
}

/// A visible filter, or 404 (also when it exists but is not visible).
pub async fn get(
    conn: &mut PgConnection,
    secret: &SecretKey,
    caller: Uuid,
    id: Uuid,
) -> ApiResult<SavedFilter> {
    let row: Row = sqlx::query_as(select!("AND f.id = $2"))
        .bind(caller)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("filter"))?;
    let mut rows = [row];
    interpolate(conn, secret, &mut rows).await?;
    let [row] = rows;
    Ok(row.into_filter(secret))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Everything you can see.
    #[default]
    All,
    /// Your own filters.
    Mine,
    /// Filters you starred.
    Starred,
    /// Other people's filters shared with you (project or public).
    Shared,
}

/// Visible filters by name, after `(name_sort, id)`, at most `limit + 1`.
pub async fn list(
    conn: &mut PgConnection,
    secret: &SecretKey,
    caller: Uuid,
    scope: Scope,
    q: Option<&str>,
    after: Option<(String, Uuid)>,
    limit: u32,
) -> ApiResult<Vec<SavedFilter>> {
    let pattern = q
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(crate::work::issues::like_pattern);
    // An address typed whole is found through its blind index.
    let address = q
        .and_then(|q| pi::search::whole_value(secret, q))
        .map(|(_, bidx)| bidx);
    let (after_name, after_id) = after.unzip();
    let mut rows: Vec<Row> = sqlx::query_as(select!(
        "AND ($2 <> 'mine' OR f.owner_id = $1)
         AND ($2 <> 'shared' OR f.owner_id <> $1)
         AND ($2 <> 'starred' OR EXISTS (SELECT 1 FROM saved_filter_stars st
                                          WHERE st.filter_id = f.id AND st.user_id = $1))
         AND ($3::text IS NULL OR f.name ILIKE $3 OR f.description ILIKE $3
              OR ($7::bytea IS NOT NULL AND EXISTS (
                    SELECT 1 FROM pi_values v
                     WHERE v.owner_table = 'saved_filters' AND v.owner_id = f.id::text
                       AND v.owner_column IN ('name', 'description')
                       AND (v.value_bidx = $7
                            OR EXISTS (SELECT 1 FROM pi_value_aliases a
                                        WHERE a.value_id = v.id AND a.alias_bidx = $7)))))
         AND ($4::text IS NULL OR (f.name_sort, f.id) > ($4, $5::uuid))
         ORDER BY f.name_sort, f.id LIMIT $6"
    ))
    .bind(caller)
    .bind(match scope {
        Scope::All => "all",
        Scope::Mine => "mine",
        Scope::Starred => "starred",
        Scope::Shared => "shared",
    })
    .bind(pattern)
    .bind(after_name)
    .bind(after_id)
    .bind(i64::from(limit) + 1)
    .bind(address)
    .fetch_all(&mut *conn)
    .await?;
    interpolate(conn, secret, &mut rows).await?;
    Ok(rows.into_iter().map(|r| r.into_filter(secret)).collect())
}

/// The keyset cursor of a filter in [`list`] order.
pub fn cursor_of(f: &SavedFilter) -> (String, Uuid) {
    (f.sort_name.clone(), f.id)
}

/// Validate OQL independently of who runs it.
pub fn validate(oql: &str) -> Result<(), OqlError> {
    plan_of(oql).map(|_| ())
}

fn plan_of(oql: &str) -> Result<compile::Plan, OqlError> {
    // Validation never runs the query: a throwaway key will do.
    let ctx = Ctx::new(Uuid::nil(), &SecretKey::from_bytes([0; 32]));
    compile::check(oql, &ctx).map(|(plan, _)| plan)
}

/// Add to each filter's validation the names it uses that none of
/// `caller`'s projects has (see `search::names`), in one query for all.
pub async fn add_name_warnings(
    conn: &mut PgConnection,
    caller: Uuid,
    filters: &mut [SavedFilter],
) -> ApiResult<()> {
    let refs: Vec<NameRef> = filters
        .iter()
        .flat_map(|f| f.names.iter().cloned())
        .collect();
    if refs.is_empty() {
        return Ok(());
    }
    let scope = guard::scope(conn, caller).await?;
    let found = names::found(conn, &scope, &refs).await?;
    for f in filters {
        f.validation
            .warnings
            .extend(names::warnings(&f.names, &found));
    }
    Ok(())
}

/// The filter `id` with those warnings.
pub async fn annotated(
    conn: &mut PgConnection,
    secret: &SecretKey,
    caller: Uuid,
    id: Uuid,
) -> ApiResult<SavedFilter> {
    let mut filter = get(conn, secret, caller, id).await?;
    add_name_warnings(conn, caller, std::slice::from_mut(&mut filter)).await?;
    Ok(filter)
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewFilter {
    /// 1-100 characters, unique among your filters.
    pub name: String,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub description: String,
    /// Must be valid OQL.
    #[schema(example = "assignee = currentUser() AND category != done")]
    pub oql: String,
    /// Defaults to `private`.
    pub visibility: Option<FilterVisibility>,
    /// For `project` visibility: the project key or id to share with.
    pub project: Option<String>,
}

/// A partial update. `project` only matters for `project` visibility.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FilterPatch {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::null_clears")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub oql: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub visibility: Option<FilterVisibility>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub project: Option<String>,
}

/// The validated, stored fields of a filter.
struct Fields {
    name: String,
    description: String,
    oql: String,
    visibility: FilterVisibility,
    project_id: Option<Uuid>,
}

/// Check every field. A `project` filter's project, new or kept, must be
/// visible to the owner (`user`) now.
async fn check(
    db: &PgPool,
    user: &AuthUser,
    f: Fields,
    project: Option<&str>,
) -> SearchResult<Fields> {
    let mut errors = FieldErrors::default();
    let name = errors.text("name", &f.name, 1, 100);
    errors.no_nul("description", &f.description);
    if f.description.chars().count() > 1000 {
        errors.add("description", "must be at most 1000 characters");
    }
    errors.no_nul("oql", &f.oql);
    let oql_error = validate(&f.oql).err();
    if let Some(e) = &oql_error {
        errors.add("oql", e.to_string());
    }
    let mut project_id = f.project_id;
    match (f.visibility, project) {
        (FilterVisibility::Project, Some(ident)) => {
            match access::ticket_project(db, user, ident, ProjectRole::Viewer).await {
                Ok(p) => project_id = Some(p.id),
                Err(ApiError::NotFound(_) | ApiError::Forbidden(_)) => {
                    errors.add("project", "no such project");
                }
                Err(e @ ApiError::NotFoundOf(..)) => errors.add("project", e.to_string()),
                Err(e) => return Err(e.into()),
            }
        }
        (FilterVisibility::Project, None) => match project_id {
            None => errors.add("project", "choose the project to share the filter with"),
            Some(id) if access::ticket_role_of(db, user.id, id).await?.is_none() => errors.add(
                "project",
                "you no longer have access to this project's issues: share the filter with another project or make it private",
            ),
            Some(_) => {}
        },
        (_, Some(_)) => errors.add("project", "only filters shared with a project have one"),
        (_, None) => project_id = None,
    }
    errors
        .finish()
        .map_err(|e| SearchError::with_oql(e, oql_error))?;
    Ok(Fields {
        name,
        description: f.description.trim().to_owned(),
        oql: f.oql.trim().to_owned(),
        visibility: f.visibility,
        project_id,
    })
}

fn name_conflict(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(db) = &e
        && db.is_unique_violation()
    {
        return ApiError::invalid("name", "you already have a filter with this name");
    }
    e.into()
}

async fn audit(
    conn: &mut PgConnection,
    user: Uuid,
    action: &str,
    id: Uuid,
    data: serde_json::Value,
) -> ApiResult<()> {
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(user),
            action,
            target_type: "saved_filter",
            target_id: id.to_string(),
            project_id: None,
            data,
        },
    )
    .await?;
    Ok(())
}

/// Remove the stars of users who can no longer see the filter.
async fn prune_stars(conn: &mut PgConnection, id: Uuid) -> ApiResult<()> {
    sqlx::query(concat!(
        "DELETE FROM saved_filter_stars st USING saved_filters f
          WHERE f.id = st.filter_id AND f.id = $1 AND NOT ",
        visible_to!("st.user_id")
    ))
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// What is stored of a filter: its texts tokenised, and the columns that
/// stand for the name where the text cannot (see migration 0603).
struct Stored {
    name: String,
    description: String,
    oql: String,
    name_bidx: Vec<u8>,
    name_sort: String,
}

/// The keyed index of a filter name (case-insensitive), unique per owner.
pub fn name_index(key: &SecretKey, name: &str) -> Vec<u8> {
    key.mac("saved_filters.name.bidx.v1", name.to_lowercase().as_bytes())
        .to_vec()
}

/// The name, description and query of `f` in the form to store: addresses
/// tokenised for the filter `id`.
async fn store(
    conn: &mut PgConnection,
    secret: &SecretKey,
    id: Uuid,
    f: &Fields,
    mode: pi::Mode,
) -> ApiResult<Stored> {
    // Not scoped to the project: a filter outlives it (it turns private).
    let scope = pi::Scope::None;
    let mut out = Vec::with_capacity(3);
    for (column, text) in [
        ("name", &f.name),
        ("description", &f.description),
        ("oql", &f.oql),
    ] {
        out.push(pi::tokenise(conn, secret, &owner(id, column), scope, mode, text).await?);
    }
    let oql = out.pop().unwrap_or_default();
    let description = out.pop().unwrap_or_default();
    let name = out.pop().unwrap_or_default();
    Ok(Stored {
        name_bidx: name_index(secret, &f.name),
        name_sort: pi::redact(&f.name).to_lowercase(),
        name,
        description,
        oql,
    })
}

pub async fn create(
    db: &PgPool,
    secret: &SecretKey,
    user: &AuthUser,
    new: NewFilter,
) -> SearchResult<SavedFilter> {
    let f = check(
        db,
        user,
        Fields {
            name: new.name,
            description: new.description,
            oql: new.oql,
            visibility: new.visibility.unwrap_or(FilterVisibility::Private),
            project_id: None,
        },
        new.project.as_deref(),
    )
    .await?;
    let id = Uuid::now_v7();
    let mut tx = db.begin().await?;
    let stored = store(&mut tx, secret, id, &f, pi::Mode::New).await?;
    sqlx::query(
        "INSERT INTO saved_filters (id, owner_id, name, description, oql, visibility, project_id,
                                    name_bidx, name_sort)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(user.id)
    .bind(&stored.name)
    .bind(&stored.description)
    .bind(&stored.oql)
    .bind(f.visibility)
    .bind(f.project_id)
    .bind(&stored.name_bidx)
    .bind(&stored.name_sort)
    .execute(&mut *tx)
    .await
    .map_err(name_conflict)?;
    audit(
        &mut tx,
        user.id,
        "filter.create",
        id,
        json!({ "name": pi::redact(&f.name), "visibility": f.visibility }),
    )
    .await?;
    let filter = annotated(&mut tx, secret, user.id, id).await?;
    tx.commit().await?;
    Ok(filter)
}

pub async fn update(
    db: &PgPool,
    secret: &SecretKey,
    user: &AuthUser,
    id: Uuid,
    patch: FilterPatch,
) -> SearchResult<SavedFilter> {
    let current = get(&mut *db.acquire().await?, secret, user.id, id).await?;
    if !current.is_owner {
        return Err(ApiError::forbidden("only the filter's owner can change it").into());
    }
    // The stored visibility and project (the effective ones may be demoted).
    let (stored, current_project): (FilterVisibility, Option<Uuid>) =
        sqlx::query_as("SELECT visibility, project_id FROM saved_filters WHERE id = $1")
            .bind(id)
            .fetch_one(db)
            .await?;
    let f = check(
        db,
        user,
        Fields {
            name: patch.name.unwrap_or(current.name),
            description: patch.description.unwrap_or(current.description),
            oql: patch.oql.unwrap_or(current.oql),
            visibility: patch.visibility.unwrap_or(stored),
            project_id: current_project,
        },
        patch.project.as_deref(),
    )
    .await?;
    let mut tx = db.begin().await?;
    // The filter row first, as a delete takes it: then its values.
    sqlx::query("SELECT 1 FROM saved_filters WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::not_found("filter"))?;
    let stored = store(&mut tx, secret, id, &f, pi::Mode::Replace).await?;
    sqlx::query(
        "UPDATE saved_filters SET name = $2, description = $3, oql = $4, visibility = $5,
                project_id = $6, name_bidx = $7, name_sort = $8, updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(&stored.name)
    .bind(&stored.description)
    .bind(&stored.oql)
    .bind(f.visibility)
    .bind(f.project_id)
    .bind(&stored.name_bidx)
    .bind(&stored.name_sort)
    .execute(&mut *tx)
    .await
    .map_err(name_conflict)?;
    prune_stars(&mut tx, id).await?;
    audit(
        &mut tx,
        user.id,
        "filter.update",
        id,
        json!({ "name": pi::redact(&f.name), "visibility": f.visibility }),
    )
    .await?;
    let filter = annotated(&mut tx, secret, user.id, id).await?;
    tx.commit().await?;
    Ok(filter)
}

/// Delete: the owner, a system administrator, or an admin of the project
/// the filter is shared with.
pub async fn delete(db: &PgPool, secret: &SecretKey, user: &AuthUser, id: Uuid) -> ApiResult<()> {
    let filter = get(&mut *db.acquire().await?, secret, user.id, id).await?;
    if !filter.can_delete {
        return Err(ApiError::forbidden(
            "only the filter's owner or an admin of its project can delete it",
        ));
    }
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM saved_filters WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        user.id,
        "filter.delete",
        id,
        json!({ "name": pi::redact(&filter.name) }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Count a run of a filter (the first page of `GET /filters/{id}/issues`).
pub async fn record_run(db: &PgPool, id: Uuid) -> ApiResult<()> {
    sqlx::query(
        "UPDATE saved_filters SET run_count = run_count + 1, last_run_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Star (or unstar) a visible filter for the caller. Idempotent.
pub async fn set_star(
    db: &PgPool,
    secret: &SecretKey,
    user: &AuthUser,
    id: Uuid,
    starred: bool,
) -> ApiResult<SavedFilter> {
    let mut tx = db.begin().await?;
    get(&mut tx, secret, user.id, id).await?;
    if starred {
        sqlx::query(
            "INSERT INTO saved_filter_stars (user_id, filter_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(user.id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM saved_filter_stars WHERE user_id = $1 AND filter_id = $2")
            .bind(user.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    let filter = annotated(&mut tx, secret, user.id, id).await?;
    tx.commit().await?;
    Ok(filter)
}
