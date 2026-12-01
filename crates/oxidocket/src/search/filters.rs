//! Saved filters: named OQL queries, private, shared with a project's
//! members or public to the instance, with per-user stars.
//!
//! A filter is only a query: running it applies the *caller's* access (and
//! `me()` is the caller), so sharing a filter never shares issues.
//! Validity does not depend on who runs it, so the stored "last validated"
//! status is the same for everyone.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgExecutor, PgPool, types::Json};
use utoipa::ToSchema;
use uuid::Uuid;

use super::oql::{
    OqlError,
    compile::{self, Ctx},
};
use crate::{
    audit,
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult},
    users::UserRef,
    work::{FieldErrors, access, user_ref},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum FilterVisibility {
    /// Only the owner.
    Private,
    /// Everyone who can see the filter's project.
    Project,
    /// Every signed-in user.
    Public,
}

/// The outcome of the last validation of the filter's OQL.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Validation {
    pub valid: bool,
    pub error: Option<OqlError>,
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
    pub visibility: FilterVisibility,
    /// The project a `project` filter is shared with (null if you cannot see it).
    pub project: Option<FilterProject>,
    pub owner: Option<UserRef>,
    /// Whether you may change or delete it.
    pub is_owner: bool,
    /// Whether you starred it.
    pub starred: bool,
    /// How many users starred it.
    pub stars: i64,
    pub validation: Validation,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// `lower(name)` as the database computes it: the keyset sort key.
    #[serde(skip)]
    pub sort_name: String,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    description: String,
    oql: String,
    visibility: FilterVisibility,
    owner_id: Uuid,
    owner_username: Option<String>,
    owner_display_name: Option<String>,
    owner_avatar_url: Option<String>,
    project_id: Option<Uuid>,
    project_key: Option<String>,
    project_name: Option<String>,
    starred: bool,
    stars: i64,
    valid: bool,
    validation_error: Option<Json<OqlError>>,
    validated_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    caller: Uuid,
    sort_name: String,
}

impl From<Row> for SavedFilter {
    fn from(r: Row) -> Self {
        let project = match (r.project_id, r.project_key, r.project_name) {
            (Some(id), Some(key), Some(name)) => Some(FilterProject { id, key, name }),
            _ => None,
        };
        Self {
            id: r.id,
            name: r.name,
            description: r.description,
            oql: r.oql,
            visibility: r.visibility,
            project,
            owner: user_ref(
                Some(r.owner_id),
                r.owner_username,
                r.owner_display_name,
                r.owner_avatar_url,
            ),
            is_owner: r.owner_id == r.caller,
            starred: r.starred,
            stars: r.stars,
            validation: Validation {
                valid: r.valid,
                error: r.validation_error.map(|j| j.0),
                validated_at: r.validated_at,
            },
            created_at: r.created_at,
            updated_at: r.updated_at,
            sort_name: r.sort_name,
        }
    }
}

/// Filters visible to the caller `$1`, with the caller-specific columns.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT f.id, f.name, f.description, f.oql, f.visibility,
                    f.owner_id, o.username AS owner_username,
                    o.display_name AS owner_display_name, o.avatar_url AS owner_avatar_url,
                    pr.id AS project_id, pr.key AS project_key, pr.name AS project_name,
                    EXISTS (SELECT 1 FROM saved_filter_stars st
                             WHERE st.filter_id = f.id AND st.user_id = $1) AS starred,
                    (SELECT count(*) FROM saved_filter_stars st WHERE st.filter_id = f.id) AS stars,
                    f.valid, f.validation_error, f.validated_at, f.created_at, f.updated_at,
                    $1::uuid AS caller, lower(f.name) AS sort_name
               FROM saved_filters f
               JOIN users o ON o.id = f.owner_id
          LEFT JOIN projects pr ON pr.id = f.project_id AND project_role_of($1, pr.id) IS NOT NULL
              WHERE (f.owner_id = $1 OR f.visibility = 'public'
                     OR (f.visibility = 'project' AND project_role_of($1, f.project_id) IS NOT NULL)) ",
            $rest
        )
    };
}

/// A visible filter, or 404 (also when it exists but is not visible).
pub async fn get<'e>(db: impl PgExecutor<'e>, caller: Uuid, id: Uuid) -> ApiResult<SavedFilter> {
    let row: Row = sqlx::query_as(select!("AND f.id = $2"))
        .bind(caller)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| ApiError::not_found("filter"))?;
    Ok(row.into())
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

/// Visible filters by name, after `(lower(name), id)`, at most `limit + 1`.
pub async fn list(
    db: &PgPool,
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
    let (after_name, after_id) = after.unzip();
    let rows: Vec<Row> = sqlx::query_as(select!(
        "AND ($2 <> 'mine' OR f.owner_id = $1)
         AND ($2 <> 'shared' OR f.owner_id <> $1)
         AND ($2 <> 'starred' OR EXISTS (SELECT 1 FROM saved_filter_stars st
                                          WHERE st.filter_id = f.id AND st.user_id = $1))
         AND ($3::text IS NULL OR f.name ILIKE $3 OR f.description ILIKE $3)
         AND ($4::text IS NULL OR (lower(f.name), f.id) > ($4, $5::uuid))
         ORDER BY lower(f.name), f.id LIMIT $6"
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
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

/// The keyset cursor of a filter in [`list`] order.
pub fn cursor_of(f: &SavedFilter) -> (String, Uuid) {
    (f.sort_name.clone(), f.id)
}

/// Validate OQL independently of who runs it.
pub fn validate(oql: &str) -> Result<(), OqlError> {
    let ctx = Ctx {
        user_id: Uuid::nil(),
        now: Utc::now(),
    };
    compile::check(oql, &ctx).map(|_| ())
}

/// Store the outcome of validating a filter's OQL now.
pub async fn record_validation<'e>(
    db: impl PgExecutor<'e>,
    id: Uuid,
    result: &Result<(), OqlError>,
) -> ApiResult<()> {
    sqlx::query(
        "UPDATE saved_filters SET valid = $2, validation_error = $3, validated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(result.is_ok())
    .bind(result.as_ref().err().map(Json))
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewFilter {
    /// 1-100 characters, unique among your filters.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Must be valid OQL.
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
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    pub oql: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    pub visibility: Option<FilterVisibility>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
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

/// Check every field; the project must be visible to the owner.
async fn check(
    db: &PgPool,
    user: &AuthUser,
    f: Fields,
    project: Option<&str>,
) -> ApiResult<Fields> {
    let mut errors = FieldErrors::default();
    let name = errors.text("name", &f.name, 1, 100);
    errors.no_nul("description", &f.description);
    if f.description.chars().count() > 1000 {
        errors.add("description", "must be at most 1000 characters");
    }
    errors.no_nul("oql", &f.oql);
    if let Err(e) = validate(&f.oql) {
        errors.add("oql", e.to_string());
    }
    let mut project_id = f.project_id;
    match (f.visibility, project) {
        (FilterVisibility::Project, Some(ident)) => {
            match access::project(db, user, ident, ProjectRole::Viewer).await {
                Ok(p) => project_id = Some(p.id),
                Err(ApiError::NotFound(_) | ApiError::Forbidden(_)) => {
                    errors.add("project", "no such project");
                }
                Err(e) => return Err(e),
            }
        }
        (FilterVisibility::Project, None) if project_id.is_none() => {
            errors.add("project", "choose the project to share the filter with");
        }
        (FilterVisibility::Project, None) => {}
        (_, Some(_)) => errors.add("project", "only filters shared with a project have one"),
        (_, None) => project_id = None,
    }
    errors.finish()?;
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

pub async fn create(db: &PgPool, user: &AuthUser, new: NewFilter) -> ApiResult<SavedFilter> {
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
    sqlx::query(
        "INSERT INTO saved_filters (id, owner_id, name, description, oql, visibility, project_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(user.id)
    .bind(&f.name)
    .bind(&f.description)
    .bind(&f.oql)
    .bind(f.visibility)
    .bind(f.project_id)
    .execute(&mut *tx)
    .await
    .map_err(name_conflict)?;
    audit(
        &mut tx,
        user.id,
        "filter.create",
        id,
        json!({ "name": f.name, "visibility": f.visibility }),
    )
    .await?;
    let filter = get(&mut *tx, user.id, id).await?;
    tx.commit().await?;
    Ok(filter)
}

/// Require the caller to own a visible filter (404 if invisible, 403 if not theirs).
async fn owned(db: &PgPool, user: &AuthUser, id: Uuid) -> ApiResult<SavedFilter> {
    let filter = get(db, user.id, id).await?;
    if !filter.is_owner {
        return Err(ApiError::forbidden("only the filter's owner can change it"));
    }
    Ok(filter)
}

pub async fn update(
    db: &PgPool,
    user: &AuthUser,
    id: Uuid,
    patch: FilterPatch,
) -> ApiResult<SavedFilter> {
    let current = owned(db, user, id).await?;
    let current_project: Option<Uuid> =
        sqlx::query_scalar("SELECT project_id FROM saved_filters WHERE id = $1")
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
            visibility: patch.visibility.unwrap_or(current.visibility),
            project_id: current_project,
        },
        patch.project.as_deref(),
    )
    .await?;
    let mut tx = db.begin().await?;
    sqlx::query(
        "UPDATE saved_filters SET name = $2, description = $3, oql = $4, visibility = $5,
                project_id = $6, valid = true, validation_error = NULL, validated_at = now(),
                updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(&f.name)
    .bind(&f.description)
    .bind(&f.oql)
    .bind(f.visibility)
    .bind(f.project_id)
    .execute(&mut *tx)
    .await
    .map_err(name_conflict)?;
    audit(
        &mut tx,
        user.id,
        "filter.update",
        id,
        json!({ "name": f.name, "visibility": f.visibility }),
    )
    .await?;
    let filter = get(&mut *tx, user.id, id).await?;
    tx.commit().await?;
    Ok(filter)
}

/// Delete: the owner, or a system administrator (moderating shared filters).
pub async fn delete(db: &PgPool, user: &AuthUser, id: Uuid) -> ApiResult<()> {
    let filter = get(db, user.id, id).await?;
    if !filter.is_owner && !user.is_admin {
        return Err(ApiError::forbidden("only the filter's owner can delete it"));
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
        json!({ "name": filter.name }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Star (or unstar) a visible filter for the caller. Idempotent.
pub async fn set_star(
    db: &PgPool,
    user: &AuthUser,
    id: Uuid,
    starred: bool,
) -> ApiResult<SavedFilter> {
    get(db, user.id, id).await?;
    if starred {
        sqlx::query(
            "INSERT INTO saved_filter_stars (user_id, filter_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(user.id)
        .bind(id)
        .execute(db)
        .await?;
    } else {
        sqlx::query("DELETE FROM saved_filter_stars WHERE user_id = $1 AND filter_id = $2")
            .bind(user.id)
            .bind(id)
            .execute(db)
            .await?;
    }
    get(db, user.id, id).await
}
