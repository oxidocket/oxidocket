// SPDX-License-Identifier: MPL-2.0

//! Issue links and watchers.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::body::JsonBody,
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    users::UserRef,
    work::{
        access::{self, IssueAccess},
        links::{self, End, Link, LinkKind},
        projects::Viewer,
        watchers,
    },
};

fn end(i: &IssueAccess) -> End {
    End {
        id: i.id,
        project_id: i.project.id,
        key: i.key.clone(),
    }
}

/// List an issue's links (only to issues you can see).
#[utoipa::path(
    get, path = "/issues/{issue_key}/links", tag = "links", operation_id = "listIssueLinks",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    responses((status = 200, body = Vec<Link>), (status = 404, body = Problem))
)]
async fn list_links(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
) -> ApiResult<Json<Vec<Link>>> {
    let i = access::issue(&state.db, &user, &issue_key, ProjectRole::Viewer).await?;
    Ok(Json(
        links::list(
            &mut *state.db.acquire().await?,
            &state.config.secret_key,
            Viewer::from(&user),
            i.id,
        )
        .await?,
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewLink {
    /// The relation from this issue to `issue`.
    kind: LinkKind,
    /// The other issue's key or id (any project you can see).
    issue: String,
}

/// Link two issues (members of this issue's project; you must see the other issue).
#[utoipa::path(
    post, path = "/issues/{issue_key}/links", tag = "links", operation_id = "createIssueLink",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    request_body = NewLink,
    responses((status = 201, body = Link), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_link(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
    JsonBody(body): JsonBody<NewLink>,
) -> ApiResult<(StatusCode, Json<Link>)> {
    let this = access::active_issue(&state.db, &user, &issue_key, ProjectRole::Member).await?;
    let other = access::issue(&state.db, &user, &body.issue, ProjectRole::Viewer)
        .await
        .map_err(|e| match e {
            ApiError::NotFound(_) | ApiError::NotFoundOf(..) => {
                ApiError::invalid("issue", "no such issue")
            }
            other => other,
        })?;
    let mut tx = state.db.begin().await?;
    let link = links::create(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        Viewer::from(&user),
        &end(&this),
        body.kind,
        &end(&other),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(link)))
}

/// Remove a link (members of this issue's project).
#[utoipa::path(
    delete, path = "/issues/{issue_key}/links/{link_id}", tag = "links", operation_id = "deleteIssueLink",
    params(("issue_key" = String, Path, description = "Issue key or id"), ("link_id" = Uuid, Path, description = "Link id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn delete_link(
    State(state): State<AppState>,
    user: AuthUser,
    Path((issue_key, link_id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    let this = access::active_issue(&state.db, &user, &issue_key, ProjectRole::Member).await?;
    let mut tx = state.db.begin().await?;
    links::delete(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        Viewer::from(&user),
        &end(&this),
        link_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// List an issue's watchers.
#[utoipa::path(
    get, path = "/issues/{issue_key}/watchers", tag = "watchers", operation_id = "listWatchers",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    responses((status = 200, body = Vec<UserRef>), (status = 404, body = Problem))
)]
async fn list_watchers(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
) -> ApiResult<Json<Vec<UserRef>>> {
    let i = access::issue(&state.db, &user, &issue_key, ProjectRole::Viewer).await?;
    Ok(Json(
        watchers::list(&state.db, &state.config.secret_key, i.id).await?,
    ))
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewWatcher {
    /// Defaults to yourself. Adding someone else requires the Member role.
    user_id: Option<Uuid>,
}

/// Watch an issue (yourself, or someone else if you are a member).
#[utoipa::path(
    post, path = "/issues/{issue_key}/watchers", tag = "watchers", operation_id = "addWatcher",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    request_body = NewWatcher,
    responses((status = 200, body = Vec<UserRef>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn add_watcher(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
    JsonBody(body): JsonBody<NewWatcher>,
) -> ApiResult<Json<Vec<UserRef>>> {
    let target = body.user_id.unwrap_or(user.id);
    let min = if target == user.id {
        ProjectRole::Viewer
    } else {
        ProjectRole::Member
    };
    // No new watchers on archived projects (unwatching stays possible).
    let i = access::active_issue(&state.db, &user, &issue_key, min).await?;
    if target != user.id
        && access::ticket_role_of(&state.db, target, i.project.id)
            .await?
            .is_none()
    {
        return Err(ApiError::invalid(
            "user_id",
            "the user cannot see this project",
        ));
    }
    let mut tx = state.db.begin().await?;
    watchers::add(&mut tx, &state.events, i.project.id, i.id, target).await?;
    let list = watchers::list(&mut *tx, &state.config.secret_key, i.id).await?;
    tx.commit().await?;
    Ok(Json(list))
}

/// Stop watching (yourself, or remove someone else if you are a member).
#[utoipa::path(
    delete, path = "/issues/{issue_key}/watchers/{user_id}", tag = "watchers", operation_id = "removeWatcher",
    params(("issue_key" = String, Path, description = "Issue key or id"), ("user_id" = Uuid, Path, description = "User id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn remove_watcher(
    State(state): State<AppState>,
    user: AuthUser,
    Path((issue_key, user_id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    let min = if user_id == user.id {
        ProjectRole::Viewer
    } else {
        ProjectRole::Member
    };
    let i = access::issue(&state.db, &user, &issue_key, min).await?;
    let mut tx = state.db.begin().await?;
    watchers::remove(&mut tx, &state.events, i.project.id, i.id, user_id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_links, create_link))
        .routes(routes!(delete_link))
        .routes(routes!(list_watchers, add_watcher))
        .routes(routes!(remove_watcher))
}
