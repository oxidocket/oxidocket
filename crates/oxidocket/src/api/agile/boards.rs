//! Boards: configuration, the board view, card moves and reordering.

use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    agile::{
        boards::{self, Board, BoardChanges, ColumnSpec, NewBoard},
        filter,
        moves::{self, MoveCard, MoveError, Moved, RankCards, RankChange, WipViolation},
        sprints::{self, Backlog},
        view::{self, BoardView},
    },
    api::body::{JsonBody, QueryParams},
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiResult, Problem},
    state::AppState,
    work::access,
};

/// A project's boards (viewers).
#[utoipa::path(
    get, path = "/projects/{key}/boards", tag = "boards", operation_id = "listBoards",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 200, body = Vec<Board>), (status = 404, body = Problem))
)]
async fn list_boards(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Vec<Board>>> {
    let p = access::project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let ids = boards::list(&state.db, p.id).await?;
    let mut conn = state.db.acquire().await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(b) = boards::find(&mut conn, id).await? {
            out.push(b);
        }
    }
    Ok(Json(out))
}

/// Create a board (project admins). Without `columns`, it gets one column
/// per workflow status.
#[utoipa::path(
    post, path = "/projects/{key}/boards", tag = "boards", operation_id = "createBoard",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = NewBoard,
    responses((status = 201, body = Board), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewBoard>,
) -> ApiResult<(StatusCode, Json<Board>)> {
    let p = access::active_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let board = boards::create(&mut tx, &state.events, user.id, p.id, body).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(board)))
}

/// Get a board's configuration.
#[utoipa::path(
    get, path = "/boards/{id}", tag = "boards", operation_id = "getBoard",
    params(("id" = Uuid, Path, description = "Board id")),
    responses((status = 200, body = Board), (status = 404, body = Problem))
)]
async fn get_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Board>> {
    Ok(Json(
        boards::access(&state.db, &user, &id, ProjectRole::Viewer)
            .await?
            .board,
    ))
}

/// Update a board's settings (project admins).
#[utoipa::path(
    patch, path = "/boards/{id}", tag = "boards", operation_id = "updateBoard",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = BoardChanges,
    responses((status = 200, body = Board), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn update_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<BoardChanges>,
) -> ApiResult<Json<Board>> {
    let b = boards::active_access(&state.db, &user, &id, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let board = boards::update(&mut tx, &state.events, user.id, b.board.id, body).await?;
    tx.commit().await?;
    Ok(Json(board))
}

/// Delete a board with its sprints (project admins). Issues are untouched.
#[utoipa::path(
    delete, path = "/boards/{id}", tag = "boards", operation_id = "deleteBoard",
    params(("id" = Uuid, Path, description = "Board id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn delete_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let b = boards::active_access(&state.db, &user, &id, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    boards::delete(&mut tx, &state.events, user.id, b.board.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ColumnLayout {
    /// The full layout, left to right.
    columns: Vec<ColumnSpec>,
}

/// Replace the column layout (project admins): rename, reorder, add, remove,
/// remap statuses and set WIP limits in one atomic call.
#[utoipa::path(
    put, path = "/boards/{id}/columns", tag = "boards", operation_id = "setBoardColumns",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = ColumnLayout,
    responses((status = 200, body = Board), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn set_board_columns(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<ColumnLayout>,
) -> ApiResult<Json<Board>> {
    let b = boards::active_access(&state.db, &user, &id, ProjectRole::Admin).await?;
    let mut tx = state.db.begin().await?;
    let board =
        boards::set_columns(&mut tx, &state.events, user.id, b.board.id, body.columns).await?;
    tx.commit().await?;
    Ok(Json(board))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ViewQuery {
    /// Scrum: show this open sprint instead of the active one(s).
    sprint: Option<Uuid>,
}

/// The board in one round trip: columns → lanes → cards, WIP status and
/// lookups (users, types, statuses, parents) for every id the cards use.
#[utoipa::path(
    get, path = "/boards/{id}/view", tag = "boards", operation_id = "getBoardView",
    params(("id" = Uuid, Path, description = "Board id"), ViewQuery),
    responses((status = 200, body = BoardView), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn get_board_view(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(q): QueryParams<ViewQuery>,
) -> ApiResult<Json<BoardView>> {
    let b = boards::access(&state.db, &user, &id, ProjectRole::Viewer).await?;
    Ok(Json(
        view::view(&state.db, user.id, b.board, &b.project.key, q.sprint).await?,
    ))
}

/// 409 problem+json with the machine-readable `wip` details.
fn wip_conflict(v: &WipViolation) -> Response {
    let detail = format!(
        "WIP limit reached: column {:?} allows at most {} issues and has {}.{}",
        v.column,
        v.max_wip,
        v.count,
        if v.can_override {
            " Pass \"override\": true to move it anyway."
        } else {
            " A project admin can override the limit."
        }
    );
    let body = json!({
        "type": "wip_limit",
        "title": "Conflict",
        "status": 409,
        "detail": detail,
        "wip": v,
    });
    (
        StatusCode::CONFLICT,
        [(header::CONTENT_TYPE, "application/problem+json")],
        Json(body),
    )
        .into_response()
}

/// Move a card (members): change its status (respecting the workflow), rank
/// and optionally lane in one transaction, with one `board.card_moved`
/// event. A full column (`max_wip`) is a 409 of type `wip_limit` with a
/// `wip` object; project admins may pass `override: true`.
#[utoipa::path(
    post, path = "/boards/{id}/move", tag = "boards", operation_id = "moveCard",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = MoveCard,
    responses((status = 200, body = Moved), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn move_card(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<MoveCard>,
) -> Response {
    let run = async {
        let b = boards::active_access(&state.db, &user, &id, ProjectRole::Member).await?;
        // OQL is evaluated before the transaction takes the project lock.
        let (oql, _) = filter::oql_ids(&state.db, user.id, &b.board).await?;
        let mut tx = state.db.begin().await?;
        let moved = moves::move_card(
            &mut tx,
            &state.events,
            user.id,
            b.project.role,
            b.board.id,
            &b.project.key,
            oql,
            body,
        )
        .await?;
        tx.commit().await?;
        Ok::<_, MoveError>(moved)
    };
    match run.await {
        Ok(m) => Json(m).into_response(),
        Err(MoveError::Wip(v)) => wip_conflict(&v),
        Err(MoveError::Api(e)) => e.into_response(),
    }
}

/// Reorder cards (members): put one or more cards, contiguous and in the
/// given order, before or after another card. Uses the board's own order or
/// the project rank, depending on the board's `ordering`.
#[utoipa::path(
    post, path = "/boards/{id}/rank", tag = "boards", operation_id = "rankCards",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = RankCards,
    responses((status = 200, body = Vec<RankChange>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn rank_cards(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<RankCards>,
) -> ApiResult<Json<Vec<RankChange>>> {
    let b = boards::active_access(&state.db, &user, &id, ProjectRole::Member).await?;
    let mut tx = state.db.begin().await?;
    let board = boards::get(&mut tx, b.board.id).await?;
    let changes = moves::rank_cards(&mut tx, &state.events, &board, &body).await?;
    tx.commit().await?;
    Ok(Json(changes))
}

/// A scrum board's backlog: open sprints with their cards, then the issues
/// in no open sprint (not done), each in board order.
#[utoipa::path(
    get, path = "/boards/{id}/backlog", tag = "boards", operation_id = "getBoardBacklog",
    params(("id" = Uuid, Path, description = "Board id")),
    responses((status = 200, body = Backlog), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn get_board_backlog(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Backlog>> {
    let b = boards::access(&state.db, &user, &id, ProjectRole::Viewer).await?;
    Ok(Json(
        sprints::backlog(&state.db, user.id, &b.board, &b.project.key).await?,
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_boards, create_board))
        .routes(routes!(get_board, update_board, delete_board))
        .routes(routes!(set_board_columns))
        .routes(routes!(get_board_view))
        .routes(routes!(move_card))
        .routes(routes!(rank_cards))
        .routes(routes!(get_board_backlog))
}
