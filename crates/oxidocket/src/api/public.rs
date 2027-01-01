// SPDX-License-Identifier: MPL-2.0

//! What people can read without signing on ([`crate::public`]). Read only. A
//! credential that comes along changes nothing.

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, Method},
    response::Response,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        attachments::{To, send_file, send_preview},
        body::QueryParams,
        pagination::{Page as ListPage, PageParams, Read},
    },
    attachments::{
        PUBLIC_PATH, Reader,
        listed::{WithFiles, one_with_files, with_files},
        media,
        previews::{self, Preview, PreviewState},
        store::{self, Attachment},
    },
    error::{ApiResult, Problem},
    pages::store::PageNode,
    public::{self, Comment, Found, Issue, Page, Project, Visitor},
    state::AppState,
};

const TAG: &str = "public";

/// A project of which the issues or the pages are public.
#[utoipa::path(
    get, path = "/public/projects/{key}", tag = TAG, operation_id = "getPublicProject",
    security(()),
    params(("key" = String, Path, description = "Project key")),
    responses((status = 200, body = Project), (status = 404, body = Problem), (status = 429, body = Problem))
)]
async fn get_project(
    State(state): State<AppState>,
    _visitor: Visitor,
    Path(key): Path<String>,
) -> ApiResult<Json<Project>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(public::project(&mut conn, &key).await?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct IssueParams {
    /// `true`: only open issues. `false`: only those that are done.
    open: Option<bool>,
    /// At most this many, 1..=200 (default 50).
    limit: Option<u32>,
    /// Opaque cursor from a previous page's `next_cursor`.
    cursor: Option<String>,
}

/// The public issues of a project, the newest first, without their descriptions.
#[utoipa::path(
    get, path = "/public/projects/{key}/issues", tag = TAG, operation_id = "listPublicIssues",
    security(()),
    params(("key" = String, Path, description = "Project key"), IssueParams),
    responses((status = 200, body = ListPage<Issue>), (status = 404, body = Problem), (status = 422, body = Problem), (status = 429, body = Problem))
)]
async fn list_issues(
    State(state): State<AppState>,
    _visitor: Visitor,
    Path(key): Path<String>,
    QueryParams(params): QueryParams<IssueParams>,
) -> ApiResult<Json<ListPage<Issue>>> {
    let page = PageParams {
        limit: params.limit,
        cursor: params.cursor,
    };
    let mut conn = state.db.acquire().await?;
    let issues = public::issues(&mut conn, &key, params.open, page.after()?, page.limit()).await?;
    Ok(Json(ListPage::from_read(issues, |i| i.number)))
}

/// A public issue, without the people in it.
#[utoipa::path(
    get, path = "/public/issues/{issue_key}", tag = TAG, operation_id = "getPublicIssue",
    security(()),
    params(("issue_key" = String, Path, description = "Issue key")),
    responses((status = 200, body = WithFiles<Issue>), (status = 404, body = Problem), (status = 429, body = Problem))
)]
async fn get_issue(
    State(state): State<AppState>,
    visitor: Visitor,
    Path(issue_key): Path<String>,
) -> ApiResult<Response> {
    let mut conn = state.db.acquire().await?;
    let found = public::find_issue(&mut conn, &issue_key).await?;
    drop(conn);
    let room = state
        .visitors
        .rooms
        .text_for(visitor.id, found.bytes)
        .await?;
    let mut conn = state.db.acquire().await?;
    let issue = public::issue(&mut conn, found.id).await?;
    let key = &state.config.secret_key;
    let issue = one_with_files(&mut *conn, key, Reader::Visitor, issue).await?;
    Ok(room.answer(&issue))
}

/// The comments on a public issue, the oldest first, without who wrote them.
#[utoipa::path(
    get, path = "/public/issues/{issue_key}/comments", tag = TAG, operation_id = "listPublicComments",
    security(()),
    params(("issue_key" = String, Path, description = "Issue key"), PageParams),
    responses((status = 200, body = ListPage<WithFiles<Comment>>), (status = 404, body = Problem), (status = 422, body = Problem), (status = 429, body = Problem))
)]
async fn list_comments(
    State(state): State<AppState>,
    visitor: Visitor,
    Path(issue_key): Path<String>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Response> {
    let after: Option<(DateTime<Utc>, Uuid)> = page.after()?;
    let mut conn = state.db.acquire().await?;
    let issue = public::find_issue(&mut conn, &issue_key).await?.id;
    drop(conn);
    let (room, max_texts) = state.visitors.rooms.list_for(visitor.id).await;
    let mut conn = state.db.acquire().await?;
    let Read { rows, more } =
        public::comments(&mut conn, issue, after, page.limit(), max_texts).await?;
    let key = &state.config.secret_key;
    let rows = with_files(&mut *conn, key, Reader::Visitor, rows).await?;
    let page = ListPage::from_read(Read { rows, more }, |c| (c.item.created_at, c.item.id));
    Ok(room.answer(&page))
}

/// The public pages of a project: the whole tree as one flat list. Children of
/// one parent are in order.
#[utoipa::path(
    get, path = "/public/projects/{key}/pages", tag = TAG, operation_id = "listPublicPages",
    security(()),
    params(("key" = String, Path, description = "Project key")),
    responses((status = 200, body = Vec<PageNode>), (status = 404, body = Problem), (status = 429, body = Problem))
)]
async fn list_pages(
    State(state): State<AppState>,
    _visitor: Visitor,
    Path(key): Path<String>,
) -> ApiResult<Json<Vec<PageNode>>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(public::pages(&mut conn, &key).await?))
}

/// A public page, without who wrote it.
#[utoipa::path(
    get, path = "/public/pages/{page}", tag = TAG, operation_id = "getPublicPage",
    security(()),
    params(("page" = String, Path, description = "Short id")),
    responses((status = 200, body = WithFiles<Page>), (status = 404, body = Problem), (status = 429, body = Problem))
)]
async fn get_page(
    State(state): State<AppState>,
    visitor: Visitor,
    Path(page): Path<String>,
) -> ApiResult<Response> {
    let mut conn = state.db.acquire().await?;
    let found = public::find_page(&mut conn, &page).await?;
    drop(conn);
    whole_page(&state, &visitor, found).await
}

async fn whole_page(state: &AppState, visitor: &Visitor, found: Found) -> ApiResult<Response> {
    let rooms = &state.visitors.rooms;
    let room = rooms.text_for(visitor.id, found.bytes).await?;
    let mut conn = state.db.acquire().await?;
    let page = public::page(&mut conn, found.id).await?;
    let key = &state.config.secret_key;
    let page = one_with_files(&mut *conn, key, Reader::Visitor, page).await?;
    Ok(room.answer(&page))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ResolveParams {
    /// The path of a page in the web UI, as for `GET /pages/resolve`.
    path: String,
}

/// Find a public page by its path.
#[utoipa::path(
    get, path = "/public/pages/resolve", tag = TAG, operation_id = "resolvePublicPage",
    security(()),
    params(ResolveParams),
    responses((status = 200, body = WithFiles<Page>), (status = 404, body = Problem), (status = 422, body = Problem), (status = 429, body = Problem))
)]
async fn resolve_page(
    State(state): State<AppState>,
    visitor: Visitor,
    QueryParams(params): QueryParams<ResolveParams>,
) -> ApiResult<Response> {
    let mut conn = state.db.acquire().await?;
    let found = public::resolve(&mut conn, &params.path).await?;
    drop(conn);
    whole_page(&state, &visitor, found).await
}

async fn file(state: &AppState, id: Uuid) -> ApiResult<Attachment> {
    store::public(&state.db, &state.config.secret_key, id).await
}

fn to<'a>(state: &'a AppState, visitor: &Visitor) -> To<'a> {
    To {
        pieces: &state.visitors.rooms.pieces,
        id: visitor.id,
    }
}

/// The content of a file that a public issue, comment or page refers to. As
/// `GET /attachments/{id}/content`.
#[utoipa::path(
    get, path = "/public/attachments/{id}/content", tag = TAG, operation_id = "getPublicAttachmentContent",
    security(()),
    params(("id" = Uuid, Path, description = "Attachment id")),
    responses(
        (status = 200, body = Vec<u8>, content_type = "application/octet-stream"),
        (status = 206, body = Vec<u8>, content_type = "application/octet-stream", description = "The range"),
        (status = 304, description = "Not modified"),
        (status = 404, body = Problem),
        (status = 416, body = Problem, description = "The file has no such bytes"),
        (status = 429, body = Problem),
    )
)]
async fn attachment_content(
    State(state): State<AppState>,
    visitor: Visitor,
    Path(id): Path<Uuid>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let file = file(&state, id).await?;
    send_file(&state, &file, &method, &headers, to(&state, &visitor))
}

/// Whether there is a PDF to show of such a file, and where. Only those that were
/// made already, as conversions are started by people who are signed on: anything
/// else is `none`.
#[utoipa::path(
    get, path = "/public/attachments/{id}/preview", tag = TAG, operation_id = "getPublicAttachmentPreview",
    security(()),
    params(("id" = Uuid, Path, description = "Attachment id")),
    responses((status = 200, body = Preview), (status = 404, body = Problem), (status = 429, body = Problem))
)]
async fn get_preview(
    State(state): State<AppState>,
    _visitor: Visitor,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Preview>> {
    let file = file(&state, id).await?;
    let preview = previews::of(&state, &file).await?;
    if preview.state != PreviewState::Ready {
        return Ok(Json(Preview::plain(PreviewState::None)));
    }
    let part = if file.media_type == media::PDF {
        "content"
    } else {
        "preview/content"
    };
    Ok(Json(Preview {
        content_url: Some(format!("{PUBLIC_PATH}{id}/{part}")),
        ..preview
    }))
}

/// The PDF of such a preview. As `GET /attachments/{id}/preview/content`.
#[utoipa::path(
    get, path = "/public/attachments/{id}/preview/content", tag = TAG, operation_id = "getPublicAttachmentPreviewContent",
    security(()),
    params(("id" = Uuid, Path, description = "Attachment id")),
    responses(
        (status = 200, body = Vec<u8>, content_type = "application/pdf"),
        (status = 206, body = Vec<u8>, content_type = "application/pdf", description = "The range"),
        (status = 304, description = "Not modified"),
        (status = 404, body = Problem),
        (status = 416, body = Problem, description = "The preview has no such bytes"),
        (status = 429, body = Problem),
    )
)]
async fn preview_content(
    State(state): State<AppState>,
    visitor: Visitor,
    Path(id): Path<Uuid>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let file = file(&state, id).await?;
    send_preview(&state, &file, &method, &headers, to(&state, &visitor)).await
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_project))
        .routes(routes!(list_issues))
        .routes(routes!(get_issue))
        .routes(routes!(list_comments))
        .routes(routes!(list_pages))
        .routes(routes!(get_page))
        .routes(routes!(resolve_page))
        .routes(routes!(attachment_content))
        .routes(routes!(get_preview))
        .routes(routes!(preview_content))
}
