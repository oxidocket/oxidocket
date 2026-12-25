// SPDX-License-Identifier: MPL-2.0

//! Issue types per project.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::body::{JsonBody, QueryParams},
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiResult, Problem},
    state::AppState,
    work::{
        access,
        issue_types::{self, IssueType, IssueTypePatch, NewIssueType},
    },
};

/// Moving issues off a deleted type or status.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Replacement {
    /// Where to move issues that use the deleted item (required if any do).
    pub replacement: Option<Uuid>,
}

/// List a project's issue types.
#[utoipa::path(
    get, path = "/projects/{key}/issue-types", tag = "issue-types", operation_id = "listIssueTypes",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 200, body = Vec<IssueType>), (status = 404, body = Problem))
)]
async fn list_issue_types(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Vec<IssueType>>> {
    let p = access::ticket_project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    Ok(Json(issue_types::list(&state.db, p.id).await?))
}

/// Create an issue type (project admins).
#[utoipa::path(
    post, path = "/projects/{key}/issue-types", tag = "issue-types", operation_id = "createIssueType",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = NewIssueType,
    responses((status = 201, body = IssueType), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn create_issue_type(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewIssueType>,
) -> ApiResult<(StatusCode, Json<IssueType>)> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let t = issue_types::create(&mut tx, &state.events, user.id, p.id, body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(t)))
}

/// Update an issue type (project admins).
#[utoipa::path(
    patch, path = "/projects/{key}/issue-types/{type_id}", tag = "issue-types", operation_id = "updateIssueType",
    params(("key" = String, Path, description = "Project key or id"), ("type_id" = Uuid, Path, description = "Issue type id")),
    request_body = IssueTypePatch,
    responses((status = 200, body = IssueType), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn update_issue_type(
    State(state): State<AppState>,
    user: AuthUser,
    Path((key, type_id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody<IssueTypePatch>,
) -> ApiResult<Json<IssueType>> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let t = issue_types::update(&mut tx, &state.events, user.id, p.id, type_id, body).await?;
    tx.commit().await?;
    Ok(Json(t))
}

/// Delete an issue type (project admins). If issues use it, pass `replacement`.
#[utoipa::path(
    delete, path = "/projects/{key}/issue-types/{type_id}", tag = "issue-types", operation_id = "deleteIssueType",
    params(("key" = String, Path, description = "Project key or id"), ("type_id" = Uuid, Path, description = "Issue type id"), Replacement),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn delete_issue_type(
    State(state): State<AppState>,
    user: AuthUser,
    Path((key, type_id)): Path<(String, Uuid)>,
    QueryParams(q): QueryParams<Replacement>,
) -> ApiResult<StatusCode> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    issue_types::delete(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        type_id,
        q.replacement,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_issue_types, create_issue_type))
        .routes(routes!(update_issue_type, delete_issue_type))
}
