// SPDX-License-Identifier: MPL-2.0

//! Pages: the tree of a project, page contents, versions and the trash.
//! Viewers read, members write, project admins delete permanently.

use axum::{
    Json,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgExecutor};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    admin::settings,
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page as ListPage, PageParams},
    },
    attachments::listed::{WithFiles, one_with_files},
    auth::{AuthUser, authz::ProjectRole},
    crypto::SecretKey,
    error::{ApiError, ApiResult, Problem, problem_response},
    pages::{
        Writer, access,
        moves::{self, MovePage},
        store::{self, ChildPage, Edited, NewPage, Page, PageNode, PagePatch, TextFrom},
        trash::{self, TrashedPage},
        versions::{self, PageVersion, PageVersionInfo},
    },
    state::AppState,
    work,
};

fn writer<'c>(state: &'c AppState, conn: &'c mut PgConnection, user: &AuthUser) -> Writer<'c> {
    Writer {
        conn,
        events: &state.events,
        secret: &state.config.secret_key,
        actor: Some(user.id),
    }
}

/// List a project's pages: the whole tree as one flat list, without the
/// trash. Children of one parent are in order.
#[utoipa::path(
    get, path = "/projects/{key}/pages", tag = "pages", operation_id = "listPages",
    params(("key" = String, Path, description = access::PLACE)),
    responses((status = 200, body = Vec<PageNode>), (status = 404, body = Problem))
)]
async fn list_pages(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Vec<PageNode>>> {
    let mut conn = state.db.acquire().await?;
    let p = access::project(
        &mut conn,
        &state.config.secret_key,
        &user,
        &key,
        ProjectRole::Viewer,
    )
    .await?;
    let nodes = store::tree(&mut conn, &state.config.secret_key, p.id).await?;
    Ok(Json(nodes))
}

/// List the pages at the top level of a project, in order.
#[utoipa::path(
    get, path = "/projects/{key}/pages/top", tag = "pages", operation_id = "listTopPages",
    params(("key" = String, Path, description = access::PLACE), PageParams),
    responses((status = 200, body = ListPage<ChildPage>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn list_top_pages(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(params): QueryParams<PageParams>,
) -> ApiResult<Json<ListPage<ChildPage>>> {
    let mut conn = state.db.acquire().await?;
    let secret = &state.config.secret_key;
    let p = access::project(&mut conn, secret, &user, &key, ProjectRole::Viewer).await?;
    Ok(Json(children(&mut conn, secret, p.id, &params).await?))
}

/// List the pages directly below a page, in order.
#[utoipa::path(
    get, path = "/pages/{page}/children", tag = "pages", operation_id = "listChildPages",
    params(("page" = String, Path, description = "Page id or short id"), PageParams),
    responses((status = 200, body = ListPage<ChildPage>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn list_child_pages(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
    QueryParams(params): QueryParams<PageParams>,
) -> ApiResult<Json<ListPage<ChildPage>>> {
    let mut conn = state.db.acquire().await?;
    let p = access::page(&mut conn, &user, &page, ProjectRole::Viewer).await?;
    let secret = &state.config.secret_key;
    Ok(Json(children(&mut conn, secret, p.id, &params).await?))
}

/// The live pages of `list`: a page, or a project for its top level.
async fn children(
    conn: &mut PgConnection,
    secret: &SecretKey,
    list: Uuid,
    params: &PageParams,
) -> ApiResult<ListPage<ChildPage>> {
    let rows = store::children(conn, secret, list, params.after()?, params.limit()).await?;
    Ok(ListPage::from_rows(rows, params.limit(), |c| {
        (c.page.rank.clone(), c.page.id)
    }))
}

/// Create a page (members).
#[utoipa::path(
    post, path = "/projects/{key}/pages", tag = "pages", operation_id = "createPage",
    params(("key" = String, Path, description = access::PLACE)),
    request_body = NewPage,
    responses((status = 201, body = WithFiles<Page>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewPage>,
) -> ApiResult<(StatusCode, Json<WithFiles<Page>>)> {
    let (mut tx, p) = access::begin_in_project(
        &state.db,
        &state.config.secret_key,
        &user,
        &key,
        ProjectRole::Member,
    )
    .await?;
    let id = store::create(&mut writer(&state, &mut tx, &user), p.id, body).await?;
    let page = store::get(&mut tx, &state.config.secret_key, user.viewer(), id).await?;
    let page = files(&mut *tx, &state, &user, page).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, page))
}

/// Get a page. Members also get one that is in the trash (`deleted_at` is
/// set); for viewers it does not exist.
#[utoipa::path(
    get, path = "/pages/{page}", tag = "pages", operation_id = "getPage",
    params(("page" = String, Path, description = "Page id or short id")),
    responses((status = 200, body = WithFiles<Page>), (status = 404, body = Problem))
)]
async fn get_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
) -> ApiResult<Response> {
    let mut conn = state.db.acquire().await?;
    let p = access::page(&mut conn, &user, &page, ProjectRole::Viewer).await?;
    drop(conn);
    whole_page(&state, &user, p.id).await
}

/// A changed page, with its files. Ask in the transaction of the change: once it is
/// saved, nothing may fail for want of a connection.
async fn files(
    db: impl PgExecutor<'_>,
    state: &AppState,
    user: &AuthUser,
    page: Page,
) -> ApiResult<Json<WithFiles<Page>>> {
    let key = &state.config.secret_key;
    let page = one_with_files(db, key, user.viewer(), page).await?;
    Ok(Json(page))
}

/// The answer with a page and its text, which the caller may see. Give back
/// your connection first: this can wait.
async fn whole_page(state: &AppState, user: &AuthUser, id: Uuid) -> ApiResult<Response> {
    let length = store::length(&state.db, id).await?;
    let room = state.answers.text(user, length).await?;
    let mut conn = state.db.acquire().await?;
    let key = &state.config.secret_key;
    let page = store::get(&mut conn, key, user.viewer(), id).await?;
    let page = one_with_files(&mut *conn, key, user.viewer(), page).await?;
    Ok(room.answer(&page))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ResolveParams {
    /// The path of a page in the web UI: `/projects/OXI/pages/guides/install-k7m2qx9a`,
    /// the same without the id, or `/p/k7m2qx9a`.
    path: String,
}

/// Find a page by its path. The short id at the end decides, so links work
/// after a page was renamed or moved: compare `path` in the answer. Without
/// one, or if that page is gone, the names in the path do.
#[utoipa::path(
    get, path = "/pages/resolve", tag = "pages", operation_id = "resolvePage",
    params(ResolveParams),
    responses((status = 200, body = WithFiles<Page>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn resolve_page(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(params): QueryParams<ResolveParams>,
) -> ApiResult<Response> {
    let mut conn = state.db.acquire().await?;
    let p = access::resolve(&mut conn, &state.config.secret_key, &user, &params.path).await?;
    drop(conn);
    whole_page(&state, &user, p.id).await
}

/// 409 body of a stale edit: the problem plus the page as it is now, so a
/// client can show both versions.
#[derive(Debug, Serialize, ToSchema)]
pub struct PageConflict {
    #[serde(flatten)]
    pub problem: Problem,
    pub current: WithFiles<Page>,
}

/// Edit a page (members). `version` is the one the edit started from: if the
/// page has another one by now, nothing is saved and the 409 body also
/// carries `current`, the page as it is now.
#[utoipa::path(
    patch, path = "/pages/{page}", tag = "pages", operation_id = "updatePage",
    params(("page" = String, Path, description = "Page id or short id")),
    request_body = PagePatch,
    responses((status = 200, body = WithFiles<Page>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = PageConflict, description = "Changed since `version`"), (status = 422, body = Problem))
)]
async fn update_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
    JsonBody(body): JsonBody<PagePatch>,
) -> ApiResult<Response> {
    let (mut tx, p) = access::begin(&state.db, &user, &page, ProjectRole::Member, None).await?;
    p.ensure_live()?;
    let edited = store::update(
        &mut writer(&state, &mut tx, &user),
        user.viewer(),
        p.id,
        body,
        TextFrom::Author,
    )
    .await?;
    Ok(match edited {
        Edited::Saved(page) => {
            let page = files(&mut *tx, &state, &user, page).await?;
            tx.commit().await?;
            page.into_response()
        }
        Edited::Stale(current) => {
            drop(tx);
            let current = files(&state.db, &state, &user, current).await?.0;
            let problem = Problem::stale("the page was changed since you opened it");
            problem_response(StatusCode::CONFLICT, &PageConflict { problem, current })
        }
    })
}

/// Move a page, with everything below it, to another place in its project or
/// to another project (admins of the project it leaves who are members of the
/// other one). Pages below that are in the trash stay in the old project.
///
/// Files that only the moved pages use go to the other project. Those that
/// something else uses too are copied, and the pages refer to the copies: that
/// raises the `version` of a page whose text changed.
#[utoipa::path(
    post, path = "/pages/{page}/move", tag = "pages", operation_id = "movePage",
    params(("page" = String, Path, description = "Page id or short id")),
    request_body = MovePage,
    responses((status = 200, body = WithFiles<Page>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem, description = "The page is in the trash, a project is archived or has no room for the pages; `page_text_quota_exceeded`, `attachment_quota_exceeded`: no room for their texts or files; `move_too_large`: too much text refers to files that have to be copied"), (status = 422, body = Problem))
)]
async fn move_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
    JsonBody(to): JsonBody<MovePage>,
) -> ApiResult<Json<WithFiles<Page>>> {
    let secret = &state.config.secret_key;
    let limits = settings::current(&state).await?;
    let other = match &to.project {
        Some(_) if user.is_tool() => {
            return Err(ApiError::forbidden(
                "a tool can move a page only within its project",
            ));
        }
        Some(ident) => {
            let mut conn = state.db.acquire().await?;
            // Nothing about the target before the page itself is known to be
            // the caller's to move.
            access::page(&mut conn, &user, &page, ProjectRole::Member).await?;
            Some(target_project(&mut conn, secret, &user, ident).await?.id)
        }
        None => None,
    };
    let (mut tx, p) = access::begin(&state.db, &user, &page, ProjectRole::Member, other).await?;
    p.ensure_live()?;
    // Again, under its lock.
    let target = match other {
        Some(id) => target_project(&mut tx, secret, &user, &id.to_string()).await?,
        None => p.project.clone(),
    };
    let quota = limits.settings.max_project_attachments_bytes();
    moves::move_page(&mut writer(&state, &mut tx, &user), &p, &target, &to, quota).await?;
    let page = store::get(&mut tx, secret, user.viewer(), p.id).await?;
    let page = files(&mut *tx, &state, &user, page).await?;
    tx.commit().await?;
    Ok(page)
}

/// The project a page moves to. One that the caller cannot see is a wrong
/// value of `project`, like one that does not exist.
async fn target_project(
    conn: &mut PgConnection,
    secret: &SecretKey,
    user: &AuthUser,
    ident: &str,
) -> ApiResult<work::access::ProjectAccess> {
    access::active_project(conn, secret, user, ident, ProjectRole::Member)
        .await
        .map_err(|e| match e {
            ApiError::NotFound(_) => ApiError::invalid("project", "no such project"),
            ApiError::NotFoundOf(_, detail) => ApiError::invalid("project", detail),
            other => other,
        })
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct DeleteParams {
    /// Delete a page that is in the trash for good (project admins).
    #[serde(default)]
    permanent: bool,
}

/// Move a page, with everything below it, to the trash (members). It is
/// deleted for good after 30 days, or at once with `permanent=true` when it
/// is in the trash (project admins).
#[utoipa::path(
    delete, path = "/pages/{page}", tag = "pages", operation_id = "deletePage",
    params(("page" = String, Path, description = "Page id or short id"), DeleteParams),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn delete_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
    QueryParams(params): QueryParams<DeleteParams>,
) -> ApiResult<StatusCode> {
    if params.permanent && user.is_tool() {
        return Err(ApiError::forbidden("a tool cannot delete a page for good"));
    }
    let min = if params.permanent {
        ProjectRole::Admin
    } else {
        ProjectRole::Member
    };
    let (mut tx, p) = access::begin(&state.db, &user, &page, min, None).await?;
    let mut writer = writer(&state, &mut tx, &user);
    if params.permanent {
        trash::delete(&mut writer, &p).await?;
    } else {
        trash::trash(&mut writer, &p).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// List the deleted pages of a project, last deleted first (members). Pages
/// that went along with the page above them are counted, not listed.
#[utoipa::path(
    get, path = "/projects/{key}/pages/trash", tag = "pages", operation_id = "listTrashedPages",
    params(("key" = String, Path, description = access::PLACE), PageParams),
    responses((status = 200, body = ListPage<TrashedPage>), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn list_trash(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(params): QueryParams<PageParams>,
) -> ApiResult<Json<ListPage<TrashedPage>>> {
    let mut conn = state.db.acquire().await?;
    let p = access::project(
        &mut conn,
        &state.config.secret_key,
        &user,
        &key,
        ProjectRole::Member,
    )
    .await?;
    let after: Option<(DateTime<Utc>, Uuid)> = params.after()?;
    let secret = &state.config.secret_key;
    let rows = trash::list(&mut conn, secret, p.id, after, params.limit()).await?;
    Ok(Json(ListPage::from_rows(rows, params.limit(), |t| {
        (t.deleted_at, t.id)
    })))
}

/// Restore a page from the trash, with the pages that went along with it
/// (members). If the page above it is still in the trash, it moves to the
/// nearest one that is not, or to the top level.
#[utoipa::path(
    post, path = "/pages/{page}/restore", tag = "pages", operation_id = "restorePage",
    params(("page" = String, Path, description = "Page id or short id")),
    responses((status = 200, body = WithFiles<Page>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn restore_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
) -> ApiResult<Json<WithFiles<Page>>> {
    let (mut tx, p) = access::begin(&state.db, &user, &page, ProjectRole::Member, None).await?;
    trash::restore(&mut writer(&state, &mut tx, &user), &p).await?;
    let page = store::get(&mut tx, &state.config.secret_key, user.viewer(), p.id).await?;
    let page = files(&mut *tx, &state, &user, page).await?;
    tx.commit().await?;
    Ok(page)
}

/// List a page's versions, newest first, without their bodies. The newest
/// 1,000 are kept, and all from the last 30 days.
#[utoipa::path(
    get, path = "/pages/{page}/versions", tag = "pages", operation_id = "listPageVersions",
    params(("page" = String, Path, description = "Page id or short id"), PageParams),
    responses((status = 200, body = ListPage<PageVersionInfo>), (status = 404, body = Problem))
)]
async fn list_versions(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
    QueryParams(params): QueryParams<PageParams>,
) -> ApiResult<Json<ListPage<PageVersionInfo>>> {
    let mut conn = state.db.acquire().await?;
    let p = access::page(&mut conn, &user, &page, ProjectRole::Viewer).await?;
    let secret = &state.config.secret_key;
    let rows = versions::list(&mut conn, secret, p.id, params.after()?, params.limit()).await?;
    Ok(Json(ListPage::from_rows(rows, params.limit(), |v| {
        v.version
    })))
}

/// Get one version of a page.
#[utoipa::path(
    get, path = "/pages/{page}/versions/{version}", tag = "pages", operation_id = "getPageVersion",
    params(("page" = String, Path, description = "Page id or short id"), ("version" = i32, Path, description = "Version number")),
    responses((status = 200, body = WithFiles<PageVersion>), (status = 404, body = Problem))
)]
async fn get_version(
    State(state): State<AppState>,
    user: AuthUser,
    Path((page, version)): Path<(String, i32)>,
) -> ApiResult<Response> {
    let mut conn = state.db.acquire().await?;
    let p = access::page(&mut conn, &user, &page, ProjectRole::Viewer).await?;
    drop(conn);
    let length = versions::length(&state.db, p.id, version).await?;
    let room = state.answers.text(&user, length).await?;
    let mut conn = state.db.acquire().await?;
    let key = &state.config.secret_key;
    let version = versions::get(&mut conn, key, p.id, version).await?;
    let version = one_with_files(&mut *conn, key, user.viewer(), version).await?;
    Ok(room.answer(&version))
}

/// Save an old version's title and body again, as a new version (members).
#[utoipa::path(
    post, path = "/pages/{page}/versions/{version}/restore", tag = "pages", operation_id = "restorePageVersion",
    params(("page" = String, Path, description = "Page id or short id"), ("version" = i32, Path, description = "Version number")),
    responses((status = 200, body = WithFiles<Page>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn restore_version(
    State(state): State<AppState>,
    user: AuthUser,
    Path((page, version)): Path<(String, i32)>,
) -> ApiResult<Json<WithFiles<Page>>> {
    let (mut tx, p) = access::begin(&state.db, &user, &page, ProjectRole::Member, None).await?;
    p.ensure_live()?;
    let page = versions::restore(
        &mut writer(&state, &mut tx, &user),
        user.viewer(),
        p.id,
        version,
    )
    .await?;
    let page = files(&mut *tx, &state, &user, page).await?;
    tx.commit().await?;
    Ok(page)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_pages, create_page))
        .routes(routes!(list_top_pages))
        .routes(routes!(list_child_pages))
        .routes(routes!(list_trash))
        .routes(routes!(resolve_page))
        .routes(routes!(get_page, update_page, delete_page))
        .routes(routes!(move_page))
        .routes(routes!(restore_page))
        .routes(routes!(list_versions))
        .routes(routes!(get_version))
        .routes(routes!(restore_version))
        .layer(DefaultBodyLimit::max(crate::pages::MAX_REQUEST))
}
