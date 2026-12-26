// SPDX-License-Identifier: MPL-2.0

//! Projects and project membership.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use serde::Deserialize;
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams},
    },
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiResult, Problem},
    spaces,
    state::AppState,
    work::{
        access::{self, ProjectAccess, ProjectKind},
        members::{self, Member},
        projects::{self, NewProject, Project, ProjectPatch, Viewer},
    },
};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ProjectFilter {
    /// Include archived projects (default false).
    #[serde(default)]
    archived: bool,
}

/// List the projects you can see, ordered by key.
#[utoipa::path(
    get, path = "/projects", tag = "projects", operation_id = "listProjects",
    params(PageParams, ProjectFilter),
    responses((status = 200, body = Page<Project>), (status = 401, body = Problem))
)]
async fn list_projects(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(page): QueryParams<PageParams>,
    QueryParams(filter): QueryParams<ProjectFilter>,
) -> ApiResult<Response> {
    let after: Option<String> = page.after()?;
    let (room, max_texts) = state.answers.list(&user).await;
    let rows = projects::list(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        Viewer::from(&user),
        filter.archived,
        after.as_deref(),
        page.limit(),
        max_texts,
    )
    .await?;
    Ok(room.answer(&Page::from_read(rows, |p| p.key.clone())))
}

/// Create a project. You become its admin; default issue types and workflow are added.
#[utoipa::path(
    post, path = "/projects", tag = "projects", operation_id = "createProject",
    request_body = NewProject,
    responses((status = 201, body = Project), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn create_project(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(mut body): JsonBody<NewProject>,
) -> ApiResult<(StatusCode, Json<Project>)> {
    if body.visibility.is_none() {
        body.visibility = Some(crate::admin::settings::default_project_visibility(&state).await?);
    }
    let mut tx = state.db.begin().await?;
    let project = projects::create(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        Viewer::from(&user),
        body,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(project)))
}

/// Get a project by key or id.
#[utoipa::path(
    get, path = "/projects/{key}", tag = "projects", operation_id = "getProject",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 200, body = Project), (status = 404, body = Problem))
)]
async fn get_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Project>> {
    let p = access::project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    Ok(Json(
        projects::get(
            &mut *state.db.acquire().await?,
            &state.config.secret_key,
            Viewer::from(&user),
            p.id,
        )
        .await?,
    ))
}

/// Update a project (project admins). Set `is_archived: false` to unarchive.
#[utoipa::path(
    patch, path = "/projects/{key}", tag = "projects", operation_id = "updateProject",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = ProjectPatch,
    responses((status = 200, body = Project), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn update_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<ProjectPatch>,
) -> ApiResult<Json<Project>> {
    let p = access::project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let project = projects::update(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        Viewer::from(&user),
        p.id,
        body,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(project))
}

/// Archive a project (project admins). Archived projects are read-only and
/// hidden from default listings; nothing is deleted.
#[utoipa::path(
    delete, path = "/projects/{key}", tag = "projects", operation_id = "archiveProject",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn archive_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let p = access::project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    projects::archive(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        Viewer::from(&user),
        p.id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// List the members of a project, or the people a personal space is shared with
/// (by its id). Only its owner sees those; the owner is not among them.
#[utoipa::path(
    get, path = "/projects/{key}/members", tag = "projects", operation_id = "listProjectMembers",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 200, body = Vec<Member>), (status = 404, body = Problem))
)]
async fn list_members(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Vec<Member>>> {
    let p = access::project_or_space(&state.db, &user, &key, ProjectRole::Viewer).await?;
    if p.kind == ProjectKind::Personal {
        let mut conn = state.db.acquire().await?;
        spaces::store::ensure_owner(&mut conn, user.id, p.id).await?;
    }
    Ok(Json(
        members::list(&state.db, &state.config.secret_key, p.id).await?,
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewMember {
    user_id: Uuid,
    role: ProjectRole,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct MemberPatch {
    role: ProjectRole,
}

/// What the people of a personal space need beyond those of a project.
async fn share(
    state: &AppState,
    conn: &mut PgConnection,
    project: &ProjectAccess,
    actor: Viewer,
    person: Uuid,
    role: Option<ProjectRole>,
) -> ApiResult<()> {
    if project.kind == ProjectKind::Team {
        return Ok(());
    }
    let mut writer = spaces::Writer {
        conn,
        events: &state.events,
        secret: &state.config.secret_key,
    };
    spaces::store::share(&mut writer, project.id, actor, person, role).await
}

/// Add a member (project admins), or share a personal space (its owner; as
/// `member` or `viewer`).
#[utoipa::path(
    post, path = "/projects/{key}/members", tag = "projects", operation_id = "addProjectMember",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = NewMember,
    responses((status = 201, body = Member), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn add_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewMember>,
) -> ApiResult<(StatusCode, Json<Member>)> {
    let p = access::project_or_space(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    share(
        &state,
        &mut tx,
        &p,
        user.viewer(),
        body.user_id,
        Some(body.role),
    )
    .await?;
    let m = members::add(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        body.user_id,
        body.role,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(m)))
}

/// Change a member's role (project admins). The last admin cannot be demoted.
#[utoipa::path(
    patch, path = "/projects/{key}/members/{user_id}", tag = "projects", operation_id = "updateProjectMember",
    params(("key" = String, Path, description = "Project key or id"), ("user_id" = Uuid, Path, description = "User id")),
    request_body = MemberPatch,
    responses((status = 200, body = Member), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn update_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path((key, user_id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody<MemberPatch>,
) -> ApiResult<Json<Member>> {
    let p = access::project_or_space(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    share(&state, &mut tx, &p, user.viewer(), user_id, Some(body.role)).await?;
    let m = members::change_role(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        user_id,
        body.role,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(m))
}

/// Remove a member (project admins, or members leaving). The last admin cannot
/// be removed. Also stops sharing a personal space.
#[utoipa::path(
    delete, path = "/projects/{key}/members/{user_id}", tag = "projects", operation_id = "removeProjectMember",
    params(("key" = String, Path, description = "Project key or id"), ("user_id" = Uuid, Path, description = "User id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn remove_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path((key, user_id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    let min = if user_id == user.id {
        ProjectRole::Viewer
    } else {
        ProjectRole::Admin
    };
    let p = access::project_or_space(&state.db, &user, &key, min).await?;
    let mut tx = state.db.begin().await?;
    share(&state, &mut tx, &p, user.viewer(), user_id, None).await?;
    members::remove(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        user_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_projects, create_project))
        .routes(routes!(get_project, update_project, archive_project))
        .routes(routes!(list_members, add_member))
        .routes(routes!(update_member, remove_member))
}
