// SPDX-License-Identifier: MPL-2.0

//! Sprints. Members create and edit future sprints and manage sprint scope;
//! starting and completing (and editing started sprints) needs the board's
//! `sprint_manager_role` (default `member`); deleting needs a project admin.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    agile::{
        boards::{self, BoardAccess},
        filter,
        sprints::{
            self, AddTarget, CompleteSprint, NewSprint, Sprint, SprintChanges, SprintState,
            StartSprint,
        },
    },
    api::body::{JsonBody, QueryParams},
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
};

/// Resolve a sprint the caller can see with at least `min` (404 otherwise),
/// with its board access.
pub(super) async fn sprint_access(
    state: &AppState,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
    active: bool,
) -> ApiResult<(Sprint, BoardAccess)> {
    let not_found = || ApiError::not_found("sprint");
    let board_id = sprints::board_of(&state.db, ident)
        .await?
        .ok_or_else(not_found)?;
    let b = match boards::access(
        &state.db,
        &state.config.secret_key,
        user,
        &board_id.to_string(),
        min,
    )
    .await
    {
        Err(ApiError::NotFound(_)) => return Err(not_found()),
        other => other?,
    };
    if active {
        b.project.ensure_active()?;
    }
    let mut conn = state.db.acquire().await?;
    let id = Uuid::try_parse(ident).map_err(|_| not_found())?;
    Ok((
        sprints::get(&mut conn, &state.config.secret_key, id).await?,
        b,
    ))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SprintQuery {
    /// Only sprints in this state.
    state: Option<SprintState>,
}

/// A board's sprints: closed (oldest first), active, then future.
#[utoipa::path(
    get, path = "/boards/{id}/sprints", tag = "sprints", operation_id = "listSprints",
    params(("id" = Uuid, Path, description = "Board id"), SprintQuery),
    responses((status = 200, body = Vec<Sprint>), (status = 404, body = Problem))
)]
async fn list_sprints(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(q): QueryParams<SprintQuery>,
) -> ApiResult<Json<Vec<Sprint>>> {
    let b = boards::access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Viewer,
    )
    .await?;
    let mut conn = state.db.acquire().await?;
    let mut list = sprints::list(&mut conn, &state.config.secret_key, b.board.id).await?;
    if let Some(s) = q.state {
        list.retain(|x| x.state == s);
    }
    Ok(Json(list))
}

/// Create a future sprint on a scrum board (members).
#[utoipa::path(
    post, path = "/boards/{id}/sprints", tag = "sprints", operation_id = "createSprint",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = NewSprint,
    responses((status = 201, body = Sprint), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_sprint(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<NewSprint>,
) -> ApiResult<(StatusCode, Json<Sprint>)> {
    let b = boards::active_access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Member,
    )
    .await?;
    let mut tx = state.db.begin().await?;
    let sprint = sprints::create(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        &b.board,
        body,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(sprint)))
}

/// Get a sprint.
#[utoipa::path(
    get, path = "/sprints/{id}", tag = "sprints", operation_id = "getSprint",
    params(("id" = Uuid, Path, description = "Sprint id")),
    responses((status = 200, body = Sprint), (status = 404, body = Problem))
)]
async fn get_sprint(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Sprint>> {
    Ok(Json(
        sprint_access(&state, &user, &id, ProjectRole::Viewer, false)
            .await?
            .0,
    ))
}

/// Update a sprint's name, goal or dates: members for future sprints, the
/// board's sprint manager role for started ones.
#[utoipa::path(
    patch, path = "/sprints/{id}", tag = "sprints", operation_id = "updateSprint",
    params(("id" = Uuid, Path, description = "Sprint id")),
    request_body = SprintChanges,
    responses((status = 200, body = Sprint), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn update_sprint(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<SprintChanges>,
) -> ApiResult<Json<Sprint>> {
    let (s, b) = sprint_access(&state, &user, &id, ProjectRole::Member, true).await?;
    let mut tx = state.db.begin().await?;
    let actor = (user.id, b.project.role);
    let sprint = sprints::update(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        actor,
        s.id,
        body,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(sprint))
}

/// Delete a future sprint (project admins); its issues return to the backlog.
#[utoipa::path(
    delete, path = "/sprints/{id}", tag = "sprints", operation_id = "deleteSprint",
    params(("id" = Uuid, Path, description = "Sprint id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn delete_sprint(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let (s, _) = sprint_access(&state, &user, &id, ProjectRole::Admin, true).await?;
    let mut tx = state.db.begin().await?;
    sprints::delete(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        s.id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Start a future sprint (the board's `sprint_manager_role`, default members): `future → active`. Records the
/// committed scope. One active sprint per board unless the board allows
/// parallel sprints.
#[utoipa::path(
    post, path = "/sprints/{id}/start", tag = "sprints", operation_id = "startSprint",
    params(("id" = Uuid, Path, description = "Sprint id")),
    request_body = StartSprint,
    responses((status = 200, body = Sprint), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn start_sprint(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<StartSprint>,
) -> ApiResult<Json<Sprint>> {
    let (s, b) = sprint_access(&state, &user, &id, ProjectRole::Member, true).await?;
    let mut tx = state.db.begin().await?;
    let actor = (user.id, b.project.role);
    let sprint = sprints::start(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        &state.config.secret_key,
        actor,
        b.board.id,
        s.id,
        body,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(sprint))
}

/// Complete an active sprint (the board's `sprint_manager_role`): `active → closed`. Records
/// completed/incomplete snapshots and moves unfinished issues to the
/// backlog, the next sprint or a given sprint.
#[utoipa::path(
    post, path = "/sprints/{id}/complete", tag = "sprints", operation_id = "completeSprint",
    params(("id" = Uuid, Path, description = "Sprint id")),
    request_body = CompleteSprint,
    responses((status = 200, body = Sprint), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn complete_sprint(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<CompleteSprint>,
) -> ApiResult<Json<Sprint>> {
    let (s, b) = sprint_access(&state, &user, &id, ProjectRole::Member, true).await?;
    let mut tx = state.db.begin().await?;
    let actor = (user.id, b.project.role);
    let sprint = sprints::complete(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        actor,
        b.board.id,
        s.id,
        body,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(sprint))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct SprintIssues {
    /// Issue keys or ids of the board's project (1-500).
    issues: Vec<String>,
    /// Adding: also rank the issues (in order) before this issue.
    before: Option<String>,
    /// Adding: also rank the issues (in order) after this issue.
    after: Option<String>,
    /// Take issues out of another board's active sprint (otherwise 409).
    #[serde(default)]
    force: bool,
}

/// Add issues to an open sprint (members), moving them out of any other
/// open sprint. Issues outside the board's filter are refused (422), and
/// so are issues in another board's active sprint (409) unless `force`.
/// Optionally ranks them next to `before`/`after`, atomically.
#[utoipa::path(
    post, path = "/sprints/{id}/issues", tag = "sprints", operation_id = "addSprintIssues",
    params(("id" = Uuid, Path, description = "Sprint id")),
    request_body = SprintIssues,
    responses((status = 200, body = Sprint), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn add_sprint_issues(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<SprintIssues>,
) -> ApiResult<Json<Sprint>> {
    let (s, b) = sprint_access(&state, &user, &id, ProjectRole::Member, true).await?;
    let (oql_ids, _) = filter::oql_ids(&state.db, state.people(), user.id, &b.board).await?;
    let mut tx = state.db.begin().await?;
    let target = AddTarget {
        board_id: b.board.id,
        sprint_id: s.id,
        oql_ids,
        force: body.force,
    };
    let sprint = sprints::add_issues_at(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        &state.config.secret_key,
        user.id,
        target,
        &body.issues,
        body.before.as_deref(),
        body.after.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(sprint))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RemoveIssues {
    /// Issue keys or ids (1-500). Issues not in the sprint are ignored.
    issues: Vec<String>,
}

/// Remove issues from an open sprint (members); they return to the backlog.
#[utoipa::path(
    post, path = "/sprints/{id}/issues/remove", tag = "sprints", operation_id = "removeSprintIssues",
    params(("id" = Uuid, Path, description = "Sprint id")),
    request_body = RemoveIssues,
    responses((status = 200, body = Sprint), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn remove_sprint_issues(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<RemoveIssues>,
) -> ApiResult<Json<Sprint>> {
    let (s, _) = sprint_access(&state, &user, &id, ProjectRole::Member, true).await?;
    let mut tx = state.db.begin().await?;
    crate::work::lock_project(&mut tx, s.project_id).await?;
    let ids = sprints::resolve_issues(&mut tx, s.project_id, &body.issues).await?;
    let sprint = sprints::remove_issues(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        s.id,
        &ids,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(sprint))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_sprints, create_sprint))
        .routes(routes!(get_sprint, update_sprint, delete_sprint))
        .routes(routes!(start_sprint))
        .routes(routes!(complete_sprint))
        .routes(routes!(add_sprint_issues))
        .routes(routes!(remove_sprint_issues))
}
