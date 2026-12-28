// SPDX-License-Identifier: MPL-2.0

//! Issue comments (Markdown). Authors edit and delete their own; project
//! admins moderate.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use chrono::{DateTime, Utc};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams, Read},
    },
    attachments::listed::{WithFiles, one_with_files, with_files},
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    work::{
        access::{self, IssueAccess},
        comments::{self, Comment, CommentBody},
    },
};

/// List an issue's comments, oldest first.
#[utoipa::path(
    get, path = "/issues/{issue_key}/comments", tag = "comments", operation_id = "listComments",
    params(("issue_key" = String, Path, description = "Issue key or id"), PageParams),
    responses((status = 200, body = Page<WithFiles<Comment>>), (status = 404, body = Problem))
)]
async fn list_comments(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Response> {
    let i = access::issue(&state.db, &user, &issue_key, ProjectRole::Viewer).await?;
    let after: Option<(DateTime<Utc>, Uuid)> = page.after()?;
    let (room, max_texts) = state.answers.list(&user).await;
    let key = &state.config.secret_key;
    let mut conn = state.db.acquire().await?;
    let Read { rows, more } =
        comments::list(&mut conn, key, i.id, after, page.limit(), max_texts).await?;
    let rows = with_files(&mut *conn, key, user.viewer(), rows).await?;
    let page = Page::from_read(Read { rows, more }, |c| (c.item.created_at, c.item.id));
    Ok(room.answer(&page))
}

/// Comment on an issue (members).
#[utoipa::path(
    post, path = "/issues/{issue_key}/comments", tag = "comments", operation_id = "createComment",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    request_body = CommentBody,
    responses((status = 201, body = WithFiles<Comment>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn create_comment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
    JsonBody(body): JsonBody<CommentBody>,
) -> ApiResult<(StatusCode, Json<WithFiles<Comment>>)> {
    let i = access::active_issue(&state.db, &user, &issue_key, ProjectRole::Member).await?;
    let mut tx = state.db.begin().await?;
    let c = comments::create(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        i.project.id,
        i.id,
        &body.body,
    )
    .await?;
    tx.commit().await?;
    let c = one_with_files(&state.db, &state.config.secret_key, user.viewer(), c).await?;
    Ok((StatusCode::CREATED, Json(c)))
}

/// The comment, if the caller is its author or a project admin.
async fn own_comment(
    state: &AppState,
    user: &AuthUser,
    issue_key: &str,
    id: Uuid,
) -> ApiResult<IssueAccess> {
    let i = access::active_issue(&state.db, user, issue_key, ProjectRole::Viewer).await?;
    let c = comments::get(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        i.id,
        id,
    )
    .await?;
    let is_author = c.author.is_some_and(|a| a.id == user.id);
    if !is_author && i.project.role < ProjectRole::Admin {
        return Err(ApiError::forbidden(
            "only the author or a project admin can change this comment",
        ));
    }
    Ok(i)
}

/// Edit a comment (its author or a project admin).
#[utoipa::path(
    patch, path = "/issues/{issue_key}/comments/{comment_id}", tag = "comments", operation_id = "updateComment",
    params(("issue_key" = String, Path, description = "Issue key or id"), ("comment_id" = Uuid, Path, description = "Comment id")),
    request_body = CommentBody,
    responses((status = 200, body = WithFiles<Comment>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn update_comment(
    State(state): State<AppState>,
    user: AuthUser,
    Path((issue_key, comment_id)): Path<(String, Uuid)>,
    JsonBody(body): JsonBody<CommentBody>,
) -> ApiResult<Json<WithFiles<Comment>>> {
    let i = own_comment(&state, &user, &issue_key, comment_id).await?;
    let mut tx = state.db.begin().await?;
    let c = comments::update(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        i.project.id,
        i.id,
        comment_id,
        &body.body,
    )
    .await?;
    tx.commit().await?;
    let c = one_with_files(&state.db, &state.config.secret_key, user.viewer(), c).await?;
    Ok(Json(c))
}

/// Delete a comment (its author or a project admin).
#[utoipa::path(
    delete, path = "/issues/{issue_key}/comments/{comment_id}", tag = "comments", operation_id = "deleteComment",
    params(("issue_key" = String, Path, description = "Issue key or id"), ("comment_id" = Uuid, Path, description = "Comment id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn delete_comment(
    State(state): State<AppState>,
    user: AuthUser,
    Path((issue_key, comment_id)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    let i = own_comment(&state, &user, &issue_key, comment_id).await?;
    let mut tx = state.db.begin().await?;
    comments::delete(
        &mut tx,
        &state.events,
        user.id,
        i.project.id,
        i.id,
        comment_id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_comments, create_comment))
        .routes(routes!(update_comment, delete_comment))
}
