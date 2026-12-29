// SPDX-License-Identifier: MPL-2.0

//! Personal spaces: your own, those shared with you, and what administrators
//! can do with them. The pages of a space are at `/projects/{id}/pages`, the
//! people it is shared with at `/projects/{id}/members`.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams},
    },
    auth::{AdminAccount, AdminUser, AuthUser},
    error::{ApiError, ApiResult, Problem},
    spaces::{
        Writer,
        admin::{self, AccessRequest, AdminSpace, NewOwner},
        names,
        store::{self, NewSpace, SharedWith, Space, SpacePatch},
    },
    state::AppState,
    users,
};

fn writer<'c>(state: &'c AppState, conn: &'c mut PgConnection) -> Writer<'c> {
    Writer {
        conn,
        events: &state.events,
        secret: &state.config.secret_key,
    }
}

/// Get your personal project (404 `no_space` before you create it).
#[utoipa::path(
    get, path = "/me/space", tag = "personal-projects", operation_id = "getMySpace",
    responses((status = 200, body = Space), (status = 401, body = Problem), (status = 404, body = Problem))
)]
async fn my_space(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Space>> {
    let mut conn = state.db.acquire().await?;
    let space = store::own(&mut conn, &state.config.secret_key, user.viewer()).await?;
    Ok(Json(space))
}

/// Create your personal project. Everyone can have one (409 `space_exists`),
/// unless they are switched off (409 `personal_spaces_off`). While someone else
/// takes or gives up the name, or an import adds an account with it, the answer
/// is 409 `name_busy`: try again in a few minutes. An administrator can read it
/// for an hour, which you are told. One who resets your password,
/// links your account to another sign-on identity or runs the server can act as
/// you, and you are not told of that.
#[utoipa::path(
    post, path = "/me/space", tag = "personal-projects", operation_id = "createMySpace",
    request_body = NewSpace,
    responses((status = 201, body = Space), (status = 401, body = Problem), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_my_space(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<NewSpace>,
) -> ApiResult<(StatusCode, Json<Space>)> {
    let mut tx = state.db.begin().await?;
    let space = store::create(&mut writer(&state, &mut tx), user.viewer(), body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(space)))
}

/// Rename your personal project, or change whether everyone who is signed on can
/// read it. Share it with single people as members of `/projects/{id}`. The new
/// name can be busy for a few minutes (409 `name_busy`), as in `createMySpace`.
#[utoipa::path(
    patch, path = "/me/space", tag = "personal-projects", operation_id = "updateMySpace",
    request_body = SpacePatch,
    responses((status = 200, body = Space), (status = 401, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn update_my_space(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<SpacePatch>,
) -> ApiResult<Json<Space>> {
    let mut tx = state.db.begin().await?;
    let space = store::update(&mut writer(&state, &mut tx), user.viewer(), body).await?;
    tx.commit().await?;
    Ok(Json(space))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct NameQuery {
    name: String,
}

#[derive(Debug, Serialize, ToSchema)]
struct NameCheck {
    available: bool,
}

/// Find out whether your personal project could have a name, for a form to say so
/// while you type (422 if none can be called that).
#[utoipa::path(
    get, path = "/me/space/name", tag = "personal-projects", operation_id = "checkSpaceName",
    params(NameQuery),
    responses((status = 200, body = NameCheck), (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem))
)]
async fn check_name(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(query): QueryParams<NameQuery>,
) -> ApiResult<Json<NameCheck>> {
    store::ensure_reach(user.viewer())?;
    let name = query.name.trim();
    let errors = users::username_errors(name);
    if !errors.is_empty() {
        return Err(ApiError::Validation([("name".to_owned(), errors)].into()));
    }
    let secret = &state.config.secret_key;
    let available = names::available(&state.db, secret, Some(user.id), name).await?;
    Ok(Json(NameCheck { available }))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SpaceFilter {
    /// Part of the name of the personal project or of its owner.
    q: Option<String>,
}

fn search<'a>(page: &PageParams, filter: &'a SpaceFilter) -> ApiResult<store::Search<'a>> {
    Ok(store::Search {
        q: filter.q.as_deref(),
        after: page.after()?,
        limit: page.limit(),
    })
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SharedFilter {
    /// `me`: only those shared with you by name. Default `any`: also those that
    /// everyone can read.
    #[serde(default)]
    #[param(inline)]
    shared_with: SharedWith,
    /// Also your own, if you have one (default `false`).
    #[serde(default)]
    own: bool,
}

/// List the personal projects of others that you can open, newest first.
#[utoipa::path(
    get, path = "/spaces", tag = "personal-projects", operation_id = "listSpaces",
    params(PageParams, SpaceFilter, SharedFilter),
    responses((status = 200, body = Page<Space>), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn list_spaces(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(page): QueryParams<PageParams>,
    QueryParams(filter): QueryParams<SpaceFilter>,
    QueryParams(shared): QueryParams<SharedFilter>,
) -> ApiResult<Json<Page<Space>>> {
    let search = search(&page, &filter)?;
    let mut conn = state.db.acquire().await?;
    let (with, own) = (shared.shared_with, shared.own);
    let rows = store::shared(&mut conn, state.people(), user.viewer(), with, own, search).await?;
    Ok(Json(Page::from_rows(rows, page.limit(), |s| s.id)))
}

/// Get a personal project by name (any case). One you cannot open is the same
/// 404 as a name that none has.
#[utoipa::path(
    get, path = "/spaces/{name}", tag = "personal-projects", operation_id = "getSpace",
    params(("name" = String, Path, description = "Name of the personal project, as in `/u/<name>`")),
    responses((status = 200, body = Space), (status = 401, body = Problem), (status = 404, body = Problem))
)]
async fn get_space(
    State(state): State<AppState>,
    user: AuthUser,
    Path(name): Path<String>,
) -> ApiResult<Json<Space>> {
    let mut conn = state.db.acquire().await?;
    let secret = &state.config.secret_key;
    Ok(Json(
        store::by_name(&mut conn, secret, user.viewer(), &name).await?,
    ))
}

/// List all personal projects, newest first: whose they are, not how they are shared
/// or what is in them.
#[utoipa::path(
    get, path = "/admin/spaces", tag = "personal-projects", operation_id = "listAllSpaces",
    params(PageParams, SpaceFilter),
    responses((status = 200, body = Page<AdminSpace>), (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_all_spaces(
    State(state): State<AppState>,
    admin: AdminUser,
    QueryParams(page): QueryParams<PageParams>,
    QueryParams(filter): QueryParams<SpaceFilter>,
) -> ApiResult<Json<Page<AdminSpace>>> {
    let search = search(&page, &filter)?;
    let mut conn = state.db.acquire().await?;
    let viewer = admin.user().map(AuthUser::viewer);
    let rows = admin::list(&mut conn, state.people(), viewer, search).await?;
    Ok(Json(Page::from_rows(rows, page.limit(), |s| s.id)))
}

/// Read someone's personal project for one hour, signed on: no token can ask for
/// this, or read the project by it. The reason goes to the audit
/// log and, with your name, to the owner.
#[utoipa::path(
    post, path = "/admin/spaces/{id}/access", tag = "personal-projects", operation_id = "openSpaceAsAdmin",
    params(("id" = Uuid, Path, description = "Id of the personal project")),
    request_body = AccessRequest,
    responses((status = 201, body = Space), (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn open_space(
    State(state): State<AppState>,
    admin: AdminAccount,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody<AccessRequest>,
) -> ApiResult<(StatusCode, Json<Space>)> {
    let mut tx = state.db.begin().await?;
    let space = admin::open(&mut writer(&state, &mut tx), admin.viewer(), id, &body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(space)))
}

/// Give the personal project of someone who left to someone else. Only when its
/// owner is deleted, or has been deactivated for 7 days without a break (409
/// `owner_recently_active`). If it needs a new name, that can be busy for a few
/// minutes (409 `name_busy`). The former owner gets a notification that waits for
/// them.
#[utoipa::path(
    post, path = "/admin/spaces/{id}/owner", tag = "personal-projects", operation_id = "reassignSpace",
    params(("id" = Uuid, Path, description = "Id of the personal project")),
    request_body = NewOwner,
    responses((status = 200, body = AdminSpace), (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn reassign_space(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody<NewOwner>,
) -> ApiResult<Json<AdminSpace>> {
    let mut tx = state.db.begin().await?;
    let mut writer = writer(&state, &mut tx);
    let viewer = admin.user().map(AuthUser::viewer);
    let space = admin::reassign(&mut writer, admin.actor(), viewer, id, body.user_id).await?;
    tx.commit().await?;
    Ok(Json(space))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(my_space, create_my_space, update_my_space))
        .routes(routes!(check_name))
        .routes(routes!(list_spaces))
        .routes(routes!(get_space))
        .routes(routes!(list_all_spaces))
        .routes(routes!(open_space))
        .routes(routes!(reassign_space))
}
