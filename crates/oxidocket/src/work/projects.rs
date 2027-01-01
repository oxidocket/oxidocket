// SPDX-License-Identifier: MPL-2.0

//! Projects: create (with default issue types and workflow), read, update and
//! archive.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

pub use crate::auth::Viewer;

use super::{FieldErrors, issue_types, publish_project, statuses};
use crate::{
    api::pagination::Read,
    audit,
    auth::authz::ProjectRole,
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    users::{self, UserRef},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Visibility {
    /// Members only.
    Private,
    /// Every signed-in user may view.
    Internal,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[expect(clippy::struct_excessive_bools)] // independent settings
pub struct Project {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub lead: Option<UserRef>,
    pub visibility: Visibility,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub is_archived: bool,
    /// When restricted, issues may only move along the workflow's transitions.
    pub transitions_restricted: bool,
    /// Whether the project has issues, and with them boards and sprints. While
    /// off they are hidden and kept. At least one of the two areas is on.
    pub tickets_enabled: bool,
    /// Whether the project has pages. While off they are hidden and kept.
    pub pages_enabled: bool,
    /// Whether people who are not signed on can read its issues, while the
    /// instance setting `public_access_enabled` is on. (`/public` has what they see.)
    pub tickets_public: bool,
    /// The same for its pages.
    pub pages_public: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The caller's effective role (`null` only for system-level listings).
    pub my_role: Option<ProjectRole>,
}

#[derive(sqlx::FromRow)]
#[expect(clippy::struct_excessive_bools)] // as in `Project`
struct Row {
    id: Uuid,
    key: String,
    name: String,
    description: String,
    visibility: Visibility,
    color: Option<String>,
    icon: Option<String>,
    is_archived: bool,
    transitions_restricted: bool,
    tickets_enabled: bool,
    pages_enabled: bool,
    tickets_public: bool,
    pages_public: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    lead_id: Option<Uuid>,
    lead_username_ct: Option<Vec<u8>>,
    lead_display_name_ct: Option<Vec<u8>>,
    lead_avatar_url_ct: Option<Vec<u8>>,
    my_role: Option<ProjectRole>,
    /// In lists only.
    #[sqlx(default)]
    found: i64,
}

impl Row {
    fn into_project(self, key: &SecretKey) -> Project {
        let r = self;
        Project {
            lead: users::user_ref(
                key,
                r.lead_id,
                r.lead_username_ct,
                r.lead_display_name_ct,
                r.lead_avatar_url_ct,
            ),
            id: r.id,
            key: r.key,
            name: r.name,
            description: r.description,
            visibility: r.visibility,
            color: r.color,
            icon: r.icon,
            is_archived: r.is_archived,
            transitions_restricted: r.transitions_restricted,
            tickets_enabled: r.tickets_enabled,
            pages_enabled: r.pages_enabled,
            tickets_public: r.tickets_public,
            pages_public: r.pages_public,
            created_at: r.created_at,
            updated_at: r.updated_at,
            my_role: r.my_role,
        }
    }
}

/// Projects with the role of user `$1` in each (`my_role`, null if hidden),
/// without personal projects.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT * FROM (
                 SELECT p.id, p.key, p.name, p.description, p.visibility, p.color, p.icon,
                        p.is_archived, p.transitions_restricted, p.tickets_enabled, p.pages_enabled,
                        p.tickets_public, p.pages_public,
                        p.created_at, p.updated_at,
                        ",
            crate::user_ref_columns!("l", "lead"),
            ",
                        project_role_of($1, p.id, 'none') AS my_role
                   FROM projects p
              LEFT JOIN users l ON l.id = p.lead_id
                  WHERE p.kind = 'team'
             ) p ",
            $rest
        )
    };
}

fn description_owner(id: Uuid) -> Owner {
    Owner::new("projects", id, "description")
}

/// Put the original descriptions (see `crate::pi`) into `projects`.
async fn interpolate(
    conn: &mut PgConnection,
    key: &SecretKey,
    projects: &mut [Project],
) -> ApiResult<()> {
    let mut batch = pi::Batch::new();
    for p in projects.iter_mut() {
        batch.text(description_owner(p.id), &mut p.description);
    }
    batch.resolve(conn, key).await
}

pub async fn get(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    id: Uuid,
) -> ApiResult<Project> {
    let row: Row = sqlx::query_as(select!("WHERE p.id = $2"))
        .bind(viewer.user_id)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    let mut project = [row.into_project(key)];
    interpolate(conn, key, &mut project).await?;
    let [project] = project;
    Ok(project)
}

/// Visible projects ordered by key, after `after_key`, at most `limit` and
/// `max_texts` bytes of descriptions.
pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    include_archived: bool,
    after_key: Option<&str>,
    limit: u32,
    max_texts: i64,
) -> ApiResult<Read<Project>> {
    let rows: Vec<Row> = sqlx::query_as(crate::first_rows!(
        order: "x.key",
        bytes: "octet_length(x.description)",
        limit: "$4",
        max: "$5",
        rows: select!(
            "WHERE p.my_role IS NOT NULL
               AND ($2 OR NOT p.is_archived)
               AND ($3::text IS NULL OR p.key > $3)
             ORDER BY p.key LIMIT $4"
        )
    ))
    .bind(viewer.user_id)
    .bind(include_archived)
    .bind(after_key)
    .bind(i64::from(limit) + 1)
    .bind(max_texts)
    .fetch_all(&mut *conn)
    .await?;
    let mut projects = Read::new(rows, |r| r.found).map(|r| r.into_project(key));
    interpolate(conn, key, &mut projects.rows).await?;
    Ok(projects)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    /// 2-10 characters: an uppercase letter, then uppercase letters or digits.
    pub key: String,
    pub name: String,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub description: String,
    /// Defaults to the creator.
    pub lead_id: Option<Uuid>,
    /// Defaults to the instance setting `default_project_visibility`.
    pub visibility: Option<Visibility>,
    pub color: Option<String>,
    pub icon: Option<String>,
    /// Default true. At least one of the two areas must be on.
    pub tickets_enabled: Option<bool>,
    /// Default true.
    pub pages_enabled: Option<bool>,
}

pub fn valid_key(key: &str) -> bool {
    (2..=10).contains(&key.len())
        && key.starts_with(|c: char| c.is_ascii_uppercase())
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

pub(super) fn check_common(
    errors: &mut FieldErrors,
    description: Option<&str>,
    color: Option<&str>,
    icon: Option<&str>,
) {
    if let Some(d) = description {
        errors.no_nul("description", d);
    }
    if description.is_some_and(|d| d.chars().count() > 10_000) {
        errors.add("description", "must be at most 10000 characters");
    }
    if let Some(c) = color {
        errors.color("color", c);
    }
    if let Some(i) = icon {
        errors.icon("icon", i);
    }
}

/// At least one area must be on: an error on each field that switches the
/// last one off.
fn check_areas(errors: &mut FieldErrors, areas: [(&str, Option<bool>, bool); 2]) {
    if areas.iter().any(|(_, asked, now)| asked.unwrap_or(*now)) {
        return;
    }
    for (field, asked, _) in areas {
        if asked == Some(false) {
            errors.add(
                field,
                "a project needs issues or pages: leave one of them on",
            );
        }
    }
}

async fn check_lead(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    lead: Uuid,
) -> ApiResult<()> {
    if !super::is_active_user(&mut *conn, lead).await? {
        errors.add("lead_id", "no such active user");
    }
    Ok(())
}

/// Create a project; the creator becomes its admin. Seeds the default issue
/// types and workflow.
pub async fn create(
    conn: &mut PgConnection,
    events: &Events,
    secret: &SecretKey,
    actor: Viewer,
    new: NewProject,
) -> ApiResult<Project> {
    let mut errors = FieldErrors::default();
    let key = new.key.trim().to_owned();
    if !valid_key(&key) {
        errors.add(
            "key",
            "must be 2-10 characters: an uppercase letter followed by uppercase letters or digits",
        );
    }
    let name = errors.text("name", &new.name, 1, 80);
    check_common(
        &mut errors,
        Some(&new.description),
        new.color.as_deref(),
        new.icon.as_deref(),
    );
    check_areas(
        &mut errors,
        [
            ("tickets_enabled", new.tickets_enabled, true),
            ("pages_enabled", new.pages_enabled, true),
        ],
    );
    let lead = new.lead_id.unwrap_or(actor.user_id);
    check_lead(conn, &mut errors, lead).await?;
    errors.finish()?;

    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)")
        .bind(&key)
        .fetch_one(&mut *conn)
        .await?;
    if taken {
        return Err(ApiError::Validation(
            [("key".to_owned(), vec!["is already in use".to_owned()])].into(),
        ));
    }

    let id = Uuid::now_v7();
    let description = pi::tokenise(
        conn,
        secret,
        &description_owner(id),
        pi::Scope::Project(id),
        pi::Mode::New,
        new.description.trim(),
    )
    .await?;
    sqlx::query(
        "INSERT INTO projects (id, key, name, description, lead_id, visibility, color, icon, created_by,
                               tickets_enabled, pages_enabled)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(&key)
    .bind(&name)
    .bind(&description)
    .bind(lead)
    .bind(new.visibility.unwrap_or(Visibility::Private))
    .bind(&new.color)
    .bind(&new.icon)
    .bind(actor.user_id)
    .bind(new.tickets_enabled.unwrap_or(true))
    .bind(new.pages_enabled.unwrap_or(true))
    .execute(&mut *conn)
    .await
    .map_err(|e| match ApiError::from(e) {
        ApiError::Conflict(_) => ApiError::invalid("key", "is already in use"),
        other => other,
    })?;
    sqlx::query("INSERT INTO project_members (project_id, user_id, role) VALUES ($1, $2, 'admin')")
        .bind(id)
        .bind(actor.user_id)
        .execute(&mut *conn)
        .await?;
    issue_types::seed_defaults(conn, id).await?;
    statuses::seed_defaults(conn, id).await?;

    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor.user_id),
            action: "project.create",
            target_type: "project",
            target_id: id.to_string(),
            project_id: Some(id),
            data: json!({ "key": key, "name": name }),
        },
    )
    .await?;
    publish_project(
        conn,
        events,
        id,
        "project.created",
        json!({ "id": id, "key": key }),
    )
    .await?;
    get(&mut *conn, secret, actor, id).await
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectPatch {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::null_clears")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<Uuid>)]
    pub lead_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub visibility: Option<Visibility>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub color: Option<Option<String>>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub icon: Option<Option<String>>,
    /// `false` unarchives the project.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub is_archived: Option<bool>,
    /// `false` hides the project's issues everywhere and keeps them. At
    /// least one of the two areas must stay on.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub tickets_enabled: Option<bool>,
    /// `false` hides the project's pages everywhere and keeps them.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub pages_enabled: Option<bool>,
    /// `true` lets people read the project's issues without signing on: 409
    /// `public_access_off` unless the instance setting `public_access_enabled` is on.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub tickets_public: Option<bool>,
    /// The same for its pages.
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub pages_public: Option<bool>,
}

async fn check_public_access(conn: &mut PgConnection) -> ApiResult<()> {
    let on: bool = sqlx::query_scalar("SELECT public_access_on()")
        .fetch_one(conn)
        .await?;
    if on {
        return Ok(());
    }
    Err(ApiError::ConflictOf(
        "public_access_off",
        "an administrator has to allow access without signing on first, in the instance settings"
            .into(),
    ))
}

/// Apply a partial update. Keys are immutable (issue keys derive from them).
pub async fn update(
    conn: &mut PgConnection,
    events: &Events,
    secret: &SecretKey,
    actor: Viewer,
    id: Uuid,
    patch: ProjectPatch,
) -> ApiResult<Project> {
    let mut errors = FieldErrors::default();
    let name = patch.name.as_deref().map(|n| errors.text("name", n, 1, 80));
    check_common(
        &mut errors,
        patch.description.as_deref(),
        patch.color.as_ref().and_then(Option::as_deref),
        patch.icon.as_ref().and_then(Option::as_deref),
    );
    if let Some(Some(lead)) = patch.lead_id {
        check_lead(conn, &mut errors, lead).await?;
    }
    errors.finish()?;

    // The project row first (see `comments::update`): then its values.
    super::lock_project(conn, id).await?;
    let before = get(&mut *conn, secret, actor, id).await?;
    // Under the lock: another request may just have switched the other one off.
    let mut errors = FieldErrors::default();
    check_areas(
        &mut errors,
        [
            (
                "tickets_enabled",
                patch.tickets_enabled,
                before.tickets_enabled,
            ),
            ("pages_enabled", patch.pages_enabled, before.pages_enabled),
        ],
    );
    errors.finish()?;
    if (patch.tickets_public == Some(true) && !before.tickets_public)
        || (patch.pages_public == Some(true) && !before.pages_public)
    {
        check_public_access(conn).await?;
    }
    let description = match patch.description.as_deref() {
        Some(d) => Some(
            pi::tokenise(
                conn,
                secret,
                &description_owner(id),
                pi::Scope::Project(id),
                pi::Mode::Replace,
                d.trim(),
            )
            .await?,
        ),
        None => None,
    };
    sqlx::query(
        "UPDATE projects SET
            name = COALESCE($2, name),
            description = COALESCE($3, description),
            lead_id = CASE WHEN $4 THEN $5 ELSE lead_id END,
            visibility = COALESCE($6, visibility),
            color = CASE WHEN $7 THEN $8 ELSE color END,
            icon = CASE WHEN $9 THEN $10 ELSE icon END,
            is_archived = COALESCE($11, is_archived),
            tickets_enabled = COALESCE($12, tickets_enabled),
            pages_enabled = COALESCE($13, pages_enabled),
            tickets_public = COALESCE($14, tickets_public),
            pages_public = COALESCE($15, pages_public),
            updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(&description)
    .bind(patch.lead_id.is_some())
    .bind(patch.lead_id.flatten())
    .bind(patch.visibility)
    .bind(patch.color.is_some())
    .bind(patch.color.clone().flatten())
    .bind(patch.icon.is_some())
    .bind(patch.icon.clone().flatten())
    .bind(patch.is_archived)
    .bind(patch.tickets_enabled)
    .bind(patch.pages_enabled)
    .bind(patch.tickets_public)
    .bind(patch.pages_public)
    .execute(&mut *conn)
    .await?;
    let after = get(&mut *conn, secret, actor, id).await?;

    announce_update(conn, events, actor, &before, &after).await?;
    Ok(after)
}

/// The audit entry and the event of an update that changed something.
async fn announce_update(
    conn: &mut PgConnection,
    events: &Events,
    actor: Viewer,
    before: &Project,
    after: &Project,
) -> ApiResult<()> {
    let changed = changed_fields(before, after);
    if changed.is_empty() {
        return Ok(());
    }
    let action = match (before.is_archived, after.is_archived) {
        (false, true) => "project.archive",
        (true, false) => "project.unarchive",
        _ => "project.update",
    };
    let mut data = json!({ "fields": changed });
    if changed.iter().any(|f| f.ends_with("_public")) {
        // Who opened something to everyone has to show in the log.
        data["public"] = json!({ "issues": after.tickets_public, "pages": after.pages_public });
    }
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor.user_id),
            action,
            target_type: "project",
            target_id: after.id.to_string(),
            project_id: Some(after.id),
            data,
        },
    )
    .await?;
    publish_project(
        conn,
        events,
        after.id,
        "project.updated",
        json!({ "id": after.id, "fields": changed }),
    )
    .await
}

/// Archive (the API's "delete"): hides the project from default listings and
/// freezes its content.
pub async fn archive(
    conn: &mut PgConnection,
    events: &Events,
    secret: &SecretKey,
    actor: Viewer,
    id: Uuid,
) -> ApiResult<Project> {
    let patch = ProjectPatch {
        is_archived: Some(true),
        ..ProjectPatch::default()
    };
    update(conn, events, secret, actor, id, patch).await
}

fn changed_fields(before: &Project, after: &Project) -> Vec<&'static str> {
    let (b, a) = (
        serde_json::to_value(before).unwrap_or_default(),
        serde_json::to_value(after).unwrap_or_default(),
    );
    [
        "name",
        "description",
        "lead",
        "visibility",
        "color",
        "icon",
        "is_archived",
        "tickets_enabled",
        "pages_enabled",
        "tickets_public",
        "pages_public",
    ]
    .into_iter()
    .filter(|f| b[f] != a[f])
    .collect()
}

#[cfg(test)]
mod tests {
    use super::valid_key;

    #[test]
    fn validates_keys() {
        for ok in ["OX", "OXI", "A1", "ABCDEFGHIJ", "Q2PLAN"] {
            assert!(valid_key(ok), "{ok}");
        }
        for bad in ["", "O", "ox", "1X", "OX-1", "ABCDEFGHIJK", "OX I", "ÖX"] {
            assert!(!valid_key(bad), "{bad}");
        }
    }
}
