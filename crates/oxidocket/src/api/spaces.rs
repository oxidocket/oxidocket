// SPDX-License-Identifier: MPL-2.0

//! Personal spaces: your own, those shared with you, and what administrators
//! can do with them. The pages of a space are at `/projects/{id}/pages`, the
//! people it is shared with at `/projects/{id}/members`.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use sqlx::PgConnection;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams},
    },
    auth::{AdminAccount, AdminUser, AuthUser},
    error::{ApiResult, Problem},
    spaces::{
        self, Writer,
        admin::{self, AccessRequest, AdminSpace, NewOwner},
        store::{self, NewSpace, SharedWith, Space, SpacePatch},
    },
    state::AppState,
};

fn writer<'c>(state: &'c AppState, conn: &'c mut PgConnection) -> Writer<'c> {
    Writer {
        conn,
        events: &state.events,
        secret: &state.config.secret_key,
    }
}

/// Get your personal space (404 `no_space` before you create it).
#[utoipa::path(
    get, path = "/me/space", tag = "spaces", operation_id = "getMySpace",
    responses((status = 200, body = Space), (status = 401, body = Problem), (status = 404, body = Problem))
)]
async fn my_space(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Space>> {
    let mut conn = state.db.acquire().await?;
    let space = store::own(&mut conn, &state.config.secret_key, user.id).await?;
    Ok(Json(space))
}

/// Create your personal space. Everyone can have one (409 `space_exists`),
/// unless they are switched off (409 `personal_spaces_off`).
#[utoipa::path(
    post, path = "/me/space", tag = "spaces", operation_id = "createMySpace",
    request_body = NewSpace,
    responses((status = 201, body = Space), (status = 401, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_my_space(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<NewSpace>,
) -> ApiResult<(StatusCode, Json<Space>)> {
    let mut tx = state.db.begin().await?;
    let space = store::create(&mut writer(&state, &mut tx), user.id, body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(space)))
}

/// Rename your personal space, or change whether everyone who is signed on can
/// read it. Share it with single people as members of `/projects/{id}`.
#[utoipa::path(
    patch, path = "/me/space", tag = "spaces", operation_id = "updateMySpace",
    request_body = SpacePatch,
    responses((status = 200, body = Space), (status = 401, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn update_my_space(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<SpacePatch>,
) -> ApiResult<Json<Space>> {
    let mut tx = state.db.begin().await?;
    let space = store::update(&mut writer(&state, &mut tx), user.id, body).await?;
    tx.commit().await?;
    Ok(Json(space))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SpaceFilter {
    /// Part of the name of the space or of its owner.
    q: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SharedFilter {
    /// `me`: only those shared with you by name. Default `any`: also those that
    /// everyone can read.
    #[serde(default)]
    #[param(inline)]
    shared_with: SharedWith,
}

/// List the personal spaces of others that you can open, by name.
#[utoipa::path(
    get, path = "/spaces", tag = "spaces", operation_id = "listSpaces",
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
    let after: Option<store::Cursor> = page.after()?;
    let mut conn = state.db.acquire().await?;
    let secret = &state.config.secret_key;
    let found = store::shared(&mut conn, secret, user.id, shared.shared_with).await?;
    let rows = store::page(found, filter.q.as_deref(), after.as_ref(), page.limit());
    Ok(Json(Page::from_rows(rows, page.limit(), store::cursor)))
}

/// Get a personal space by name (any case). One you cannot open is the same
/// 404 as a name that no space has.
#[utoipa::path(
    get, path = "/spaces/{name}", tag = "spaces", operation_id = "getSpace",
    params(("name" = String, Path, description = "Name of the space, as in `/u/<name>`")),
    responses((status = 200, body = Space), (status = 401, body = Problem), (status = 404, body = Problem))
)]
async fn get_space(
    State(state): State<AppState>,
    user: AuthUser,
    Path(name): Path<String>,
) -> ApiResult<Json<Space>> {
    let mut conn = state.db.acquire().await?;
    let secret = &state.config.secret_key;
    let id = spaces::id_by_name(&mut *conn, secret, &name)
        .await?
        .ok_or_else(store::not_found)?;
    Ok(Json(store::get(&mut conn, secret, user.id, id).await?))
}

/// List all personal spaces, by name: whose they are, not how they are shared
/// or what is in them.
#[utoipa::path(
    get, path = "/admin/spaces", tag = "spaces", operation_id = "listAllSpaces",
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
    let after: Option<store::Cursor> = page.after()?;
    let mut conn = state.db.acquire().await?;
    let viewer = admin.actor().user_id();
    let found = admin::list(&mut conn, &state.config.secret_key, viewer).await?;
    let rows = store::page(found, filter.q.as_deref(), after.as_ref(), page.limit());
    Ok(Json(Page::from_rows(rows, page.limit(), store::cursor)))
}

/// Read someone's personal space for one hour. The reason goes to the audit
/// log and, with your name, to the owner.
#[utoipa::path(
    post, path = "/admin/spaces/{id}/access", tag = "spaces", operation_id = "openSpaceAsAdmin",
    params(("id" = Uuid, Path, description = "Space id")),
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
    let space = admin::open(&mut writer(&state, &mut tx), admin.id, id, &body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(space)))
}

/// Give a personal space to someone else. Only while its owner is deactivated
/// or deleted (409 `owner_active`).
#[utoipa::path(
    post, path = "/admin/spaces/{id}/owner", tag = "spaces", operation_id = "reassignSpace",
    params(("id" = Uuid, Path, description = "Space id")),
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
    let space = admin::reassign(&mut writer, admin.actor(), id, body.user_id).await?;
    tx.commit().await?;
    Ok(Json(space))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(my_space, create_my_space, update_my_space))
        .routes(routes!(list_spaces))
        .routes(routes!(get_space))
        .routes(routes!(list_all_spaces))
        .routes(routes!(open_space))
        .routes(routes!(reassign_space))
}
