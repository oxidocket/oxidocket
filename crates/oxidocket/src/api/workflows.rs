// SPDX-License-Identifier: MPL-2.0

//! Workflows: statuses (ordered, categorised) and transitions.

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        issue_types::Replacement,
    },
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiResult, Problem},
    state::AppState,
    work::{
        access,
        statuses::{self, NewStatus, Status, StatusPatch, TransitionsUpdate, Workflow},
    },
};

/// Get a project's workflow: statuses in order and transitions.
#[utoipa::path(
    get, path = "/projects/{key}/workflow", tag = "workflows", operation_id = "getWorkflow",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 200, body = Workflow, headers(("ETag" = String, description = "The workflow version, for If-Match"))), (status = 404, body = Problem))
)]
async fn get_workflow(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Response> {
    let p = access::ticket_project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let mut conn = state.db.acquire().await?;
    with_version(statuses::workflow(&mut conn, p.id).await?)
}

/// A workflow response with `ETag: "<version>"` (send it back as `If-Match`).
fn with_version(w: Workflow) -> ApiResult<Response> {
    let etag =
        HeaderValue::from_str(&format!("\"{}\"", w.version)).map_err(|e| anyhow::anyhow!(e))?;
    Ok(([(header::ETAG, etag)], Json(w)).into_response())
}

/// The version from an `If-Match` header (`"v"`, `W/"v"` or `v`); `*` or
/// none means any version.
fn if_match(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::IF_MATCH)?.to_str().ok()?.trim();
    (raw != "*").then(|| raw.trim_start_matches("W/").trim_matches('"').to_owned())
}

/// Replace the transitions (project admins). `restricted: false` allows any → any.
/// Send `If-Match: "<version>"` (from the workflow) to refuse (409) the
/// change if someone saved it meanwhile.
#[utoipa::path(
    put, path = "/projects/{key}/workflow/transitions", tag = "workflows", operation_id = "setWorkflowTransitions",
    params(
        ("key" = String, Path, description = "Project key or id"),
        ("If-Match" = Option<String>, Header, description = "The workflow version you edited"),
    ),
    request_body = TransitionsUpdate,
    responses((status = 200, body = Workflow, headers(("ETag" = String, description = "The workflow version, for If-Match"))), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn set_transitions(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<TransitionsUpdate>,
) -> ApiResult<Response> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let version = if_match(&headers);
    let w = statuses::set_transitions(
        &mut tx,
        &state.events,
        user.id,
        p.id,
        body,
        version.as_deref(),
    )
    .await?;
    tx.commit().await?;
    with_version(w)
}

/// List a project's statuses in workflow order.
#[utoipa::path(
    get, path = "/projects/{key}/statuses", tag = "workflows", operation_id = "listStatuses",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 200, body = Vec<Status>), (status = 404, body = Problem))
)]
async fn list_statuses(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Vec<Status>>> {
    let p = access::ticket_project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    Ok(Json(statuses::list(&state.db, p.id).await?))
}

/// Create a status (project admins).
#[utoipa::path(
    post, path = "/projects/{key}/statuses", tag = "workflows", operation_id = "createStatus",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = NewStatus,
    responses((status = 201, body = Status), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn create_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewStatus>,
) -> ApiResult<(StatusCode, Json<Status>)> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let s = statuses::create(&mut tx, &state.events, user.id, p.id, body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(s)))
}

/// Update a status (project admins).
#[utoipa::path(
    patch, path = "/projects/{key}/statuses/{status_id}", tag = "workflows", operation_id = "updateStatus",
    params(("key" = String, Path, description = "Project key or id"), ("status_id" = Uuid, Path, description = "Status id")),
    request_body = StatusPatch,
    responses((status = 200, body = Status), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn update_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path((key, status_id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody<StatusPatch>,
) -> ApiResult<Json<Status>> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let s = statuses::update(&mut tx, &state.events, user.id, p.id, status_id, body).await?;
    tx.commit().await?;
    Ok(Json(s))
}

/// Delete a status (project admins). If issues are in it, pass `replacement`.
#[utoipa::path(
    delete, path = "/projects/{key}/statuses/{status_id}", tag = "workflows", operation_id = "deleteStatus",
    params(("key" = String, Path, description = "Project key or id"), ("status_id" = Uuid, Path, description = "Status id"), Replacement),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn delete_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path((key, status_id)): Path<(String, Uuid)>,
    QueryParams(q): QueryParams<Replacement>,
) -> ApiResult<StatusCode> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    statuses::delete(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        status_id,
        q.replacement,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct StatusOrder {
    /// Every status id of the project, in the new order.
    status_ids: Vec<Uuid>,
}

/// Reorder the statuses (project admins).
#[utoipa::path(
    put, path = "/projects/{key}/statuses/order", tag = "workflows", operation_id = "reorderStatuses",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = StatusOrder,
    responses((status = 200, body = Vec<Status>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn reorder_statuses(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<StatusOrder>,
) -> ApiResult<Json<Vec<Status>>> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let list = statuses::reorder(&mut tx, &state.events, user.id, p.id, &body.status_ids).await?;
    tx.commit().await?;
    Ok(Json(list))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_workflow))
        .routes(routes!(set_transitions))
        .routes(routes!(list_statuses, create_status))
        .routes(routes!(reorder_statuses))
        .routes(routes!(update_status, delete_status))
}
