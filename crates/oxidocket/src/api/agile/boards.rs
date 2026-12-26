// SPDX-License-Identifier: MPL-2.0

//! Boards: configuration, the board view, card moves and reordering.

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    agile::{
        boards::{self, Board, BoardChanges, ColumnSpec, NewBoard},
        filter,
        moves::{self, MoveCard, MoveError, Moved, RankCards, RankChange},
        sprints::{self, Backlog},
        view::{self, BoardView, CardPage, CardPageQuery},
        wip::WipViolation,
    },
    api::{
        body::{JsonBody, QueryParams},
        pagination::PageParams,
    },
    auth::{AuthUser, authz::ProjectRole},
    connections::Slot,
    error::{ApiError, ApiResult, Problem},
    search::{
        error::{OqlProblem, SearchError},
        guard,
    },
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
    let p = access::ticket_project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let ids = boards::list(&state.db, p.id).await?;
    let mut conn = state.db.acquire().await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(b) = boards::find(&mut conn, &state.config.secret_key, id).await? {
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
    responses((status = 201, body = Board), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = OqlProblem, description = "Invalid fields; `oql_error` locates a problem in `filter_oql`"))
)]
async fn create_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewBoard>,
) -> Result<(StatusCode, Json<Board>), SearchError> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let oql = body.filter_oql.clone();
    let mut tx = state.db.begin().await?;
    let board = boards::create(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        p.id,
        body,
    )
    .await
    .map_err(|e| oql_problem(e, oql.as_deref()))?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(board)))
}

/// Get a board's configuration.
#[utoipa::path(
    get, path = "/boards/{id}", tag = "boards", operation_id = "getBoard",
    params(("id" = Uuid, Path, description = "Board id")),
    responses((status = 200, body = Board, headers(("ETag" = String, description = "The board version, for If-Match"))), (status = 404, body = Problem))
)]
async fn get_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let b = boards::access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Viewer,
    )
    .await?;
    with_version(b.board)
}

/// A board response with `ETag: "<version>"` (send it back as `If-Match`).
fn with_version(board: Board) -> ApiResult<Response> {
    let etag =
        HeaderValue::from_str(&format!("\"{}\"", board.version)).map_err(|e| anyhow::anyhow!(e))?;
    Ok(([(header::ETAG, etag)], Json(board)).into_response())
}

/// Update a board's settings (project admins).
#[utoipa::path(
    patch, path = "/boards/{id}", tag = "boards", operation_id = "updateBoard",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = BoardChanges,
    responses((status = 200, body = Board, headers(("ETag" = String, description = "The board version, for If-Match"))), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = OqlProblem, description = "Invalid fields; `oql_error` locates a problem in `filter_oql`"))
)]
async fn update_board(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<BoardChanges>,
) -> Result<Response, SearchError> {
    let b = boards::active_access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Admin,
    )
    .await?;
    let oql = body.filter_oql.clone().flatten();
    let mut tx = state.db.begin().await?;
    let board = boards::update(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        b.board.id,
        body,
    )
    .await
    .map_err(|e| oql_problem(e, oql.as_deref()))?;
    tx.commit().await?;
    Ok(with_version(board)?)
}

/// A 422 on `filter_oql` gains the structured `oql_error` extension (message,
/// position, length, hint), as search endpoints return it.
fn oql_problem(e: ApiError, oql: Option<&str>) -> SearchError {
    match e {
        ApiError::Validation(map) if map.contains_key("filter_oql") => SearchError::with_oql(
            ApiError::Validation(map),
            oql.and_then(|q| crate::search::filters::validate(q.trim()).err()),
        ),
        e => SearchError::Api(e),
    }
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
    let b = boards::active_access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Admin,
    )
    .await?;
    let mut tx = state.db.begin().await?;
    boards::delete(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        b.board.id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ColumnLayout {
    /// The full layout, left to right.
    columns: Vec<ColumnSpec>,
}

/// The board version from an `If-Match` header (`"3"`, `W/"3"` or `3`).
fn if_match(headers: &HeaderMap) -> ApiResult<Option<i32>> {
    let Some(raw) = headers.get(header::IF_MATCH) else {
        return Ok(None);
    };
    if raw.as_bytes().trim_ascii() == b"*" {
        return Ok(None); // any version
    }
    raw.to_str()
        .ok()
        .map(|v| v.trim().trim_start_matches("W/").trim_matches('"'))
        .and_then(|v| v.parse().ok())
        .map(Some)
        .ok_or_else(|| ApiError::bad_request("If-Match must be the board's version, e.g. \"3\""))
}

/// Replace the column layout (project admins): rename, reorder, add, remove,
/// remap statuses and set WIP limits (`enforce`: `soft` or `hard`) in one
/// atomic call. Send `If-Match: "<version>"` to refuse (409) the change if
/// someone else changed the board since you read it.
#[utoipa::path(
    put, path = "/boards/{id}/columns", tag = "boards", operation_id = "setBoardColumns",
    params(
        ("id" = Uuid, Path, description = "Board id"),
        ("If-Match" = Option<String>, Header, description = "The board version you edited"),
    ),
    request_body = ColumnLayout,
    responses((status = 200, body = Board, headers(("ETag" = String, description = "The board version, for If-Match"))), (status = 400, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn set_board_columns(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<ColumnLayout>,
) -> ApiResult<Response> {
    let b = boards::active_access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Admin,
    )
    .await?;
    let version = if_match(&headers)?;
    let mut tx = state.db.begin().await?;
    let board = boards::set_columns(
        &mut tx,
        &state.config.secret_key,
        &state.events,
        user.id,
        b.board.id,
        body.columns,
        version,
    )
    .await?;
    tx.commit().await?;
    with_version(board)
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ViewQuery {
    /// Scrum: show this open sprint instead of the active one(s).
    sprint: Option<Uuid>,
    /// Most cards per column, 1-1000 (default 200). Counts are always totals.
    limit: Option<i64>,
}

/// `If-None-Match` matches `etag`.
fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',').any(|t| {
                t.trim() == "*"
                    || t.trim().trim_start_matches("W/") == etag.trim_start_matches("W/")
            })
        })
}

/// The board in one round trip: columns → lanes → cards, true counts and
/// WIP status, and lookups (users, types, statuses, parents) for every id
/// the cards use. Each column returns at most `limit` cards; continue with
/// `GET /boards/{id}/columns/{column}/cards`. Send `If-None-Match` with the
/// `ETag` to get a 304 when nothing changed.
#[utoipa::path(
    get, path = "/boards/{id}/view", tag = "boards", operation_id = "getBoardView",
    params(
        ("id" = Uuid, Path, description = "Board id"),
        ViewQuery,
        ("If-None-Match" = Option<String>, Header, description = "ETag of a previous response"),
    ),
    responses(
        (status = 200, body = BoardView, headers(("ETag" = String, description = "Weak validator"))),
        (status = 304, description = "Not modified"),
        (status = 404, body = Problem),
        (status = 422, body = Problem),
    )
)]
async fn get_board_view(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    QueryParams(q): QueryParams<ViewQuery>,
) -> ApiResult<Response> {
    let b = boards::access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Viewer,
    )
    .await?;
    let limit = view::column_limit(q.limit)?;
    // One pooled connection for the whole view.
    // Evaluate the scope (OQL) before taking a connection: see `view::prepare`.
    let scope = filter::Scope::of_board(&state.db, state.people(), user.id, &b.board).await?;
    let mut conn = state.db.acquire().await?;
    let prepared = view::prepare(
        &mut conn,
        &state.config.secret_key,
        b.board,
        scope,
        q.sprint,
    )
    .await?;
    let extra = format!("{}|{limit}|{}", q.sprint.unwrap_or_default(), user.id);
    let etag = view::etag(&mut conn, &prepared, &extra).await?;
    let etag_header = HeaderValue::from_str(&etag).map_err(|e| anyhow::anyhow!(e))?;
    if not_modified(&headers, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag_header)]).into_response());
    }
    let v = view::render(
        &mut conn,
        &state.config.secret_key,
        prepared,
        &b.project.key,
        limit,
    )
    .await?;
    Ok(([(header::ETAG, etag_header)], Json(v)).into_response())
}

/// The next cards of a column (optionally of one lane), in board order,
/// after a `next_cursor` from the board view or a previous page.
///
/// Cursors are keyset positions in board order (board rank, then project
/// rank, then id), not offsets: a page continues after the last card you
/// have, so cards moved or added meanwhile are neither skipped nor repeated
/// unless they move across your position. Cards that move behind it are not
/// refetched, so keep loaded cards current from realtime events: apply
/// `board.card_moved` (status, column, lane, rank and changed fields) and
/// `board.reranked` / `issues.reranked` (`{id, rank}` lists) to the cards you
/// hold, and refetch the view when an event arrives with `data: null`.
#[utoipa::path(
    get, path = "/boards/{id}/columns/{column_id}/cards", tag = "boards", operation_id = "listColumnCards",
    params(
        ("id" = Uuid, Path, description = "Board id"),
        ("column_id" = Uuid, Path, description = "Column id"),
        CardPageQuery,
    ),
    responses((status = 200, body = CardPage), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn list_column_cards(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, column_id)): Path<(String, Uuid)>,
    QueryParams(q): QueryParams<CardPageQuery>,
) -> ApiResult<Json<CardPage>> {
    let b = boards::access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Viewer,
    )
    .await?;
    // Evaluate the scope (OQL) before taking a connection: see `view::prepare`.
    let scope = filter::Scope::of_board(&state.db, state.people(), user.id, &b.board).await?;
    let mut conn = state.db.acquire().await?;
    let prepared = view::prepare(
        &mut conn,
        &state.config.secret_key,
        b.board,
        scope,
        q.sprint,
    )
    .await?;
    Ok(Json(
        view::column_cards(
            &mut conn,
            &state.config.secret_key,
            &prepared,
            &b.project.key,
            column_id,
            &q,
        )
        .await?,
    ))
}

/// The 409 body of a move blocked by a hard WIP limit.
#[derive(Debug, Serialize, ToSchema)]
pub struct WipProblem {
    /// `wip_limit`.
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    pub detail: String,
    pub wip: WipViolation,
}

fn wip_conflict(v: WipViolation) -> Response {
    let detail = if v.can_override {
        format!(
            "{}. Pass \"override\": true to move it anyway.",
            v.message()
        )
    } else {
        format!(
            "{}. Only a project admin moving the card on board {:?} can override it.",
            v.message(),
            v.board
        )
    };
    let body = WipProblem {
        kind: "wip_limit".to_owned(),
        title: "Conflict".to_owned(),
        status: 409,
        detail,
        wip: v,
    };
    (
        StatusCode::CONFLICT,
        [(header::CONTENT_TYPE, "application/problem+json")],
        Json(body),
    )
        .into_response()
}

/// Move a card (members): change its status (respecting the workflow), rank
/// and optionally lane in one transaction, with one `board.card_moved`
/// event. WIP limits are soft by default: a move into a full column succeeds
/// with `wip_warning`. A column with a hard limit (on this or any board
/// showing the target status) refuses with a 409 of type `wip_limit` and a
/// `wip` object; project admins may pass `override: true`.
#[utoipa::path(
    post, path = "/boards/{id}/move", tag = "boards", operation_id = "moveCard",
    params(("id" = Uuid, Path, description = "Board id")),
    request_body = MoveCard,
    responses((status = 200, body = Moved), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = WipProblem), (status = 422, body = Problem))
)]
async fn move_card(
    State(state): State<AppState>,
    user: AuthUser,
    slot: Slot,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<MoveCard>,
) -> Response {
    let run = async {
        let b = boards::active_access(
            &state.db,
            &state.config.secret_key,
            &user,
            &id,
            ProjectRole::Member,
        )
        .await?;
        // OQL is evaluated before the transaction takes the project lock.
        let (oql, _) = filter::oql_ids(&state.db, state.people(), user.id, &b.board).await?;
        let turn = guard::acquire_project(&state.db, user.id, b.project.id);
        let _turn = slot.after(turn).await?;
        let mut tx = state.db.begin().await?;
        let moved = moves::move_card(
            &mut tx,
            &state.events,
            &state.config.secret_key,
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
        Err(MoveError::Wip(v)) => wip_conflict(v),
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
    slot: Slot,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<RankCards>,
) -> ApiResult<Json<Vec<RankChange>>> {
    let b = boards::active_access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Member,
    )
    .await?;
    let turn = guard::acquire_project(&state.db, user.id, b.project.id);
    let _turn = slot.after(turn).await?;
    let mut tx = state.db.begin().await?;
    let board = boards::get(&mut tx, &state.config.secret_key, b.board.id).await?;
    let changes = moves::rank_cards(&mut tx, &state.events, &board, &body).await?;
    tx.commit().await?;
    Ok(Json(changes))
}

/// A scrum board's backlog: open sprints with all their cards, then the
/// first page of issues in no open sprint (not done), each in board order.
/// Further pages: `?cursor=<backlog.next_cursor>` (sprints come with the
/// first page only).
#[utoipa::path(
    get, path = "/boards/{id}/backlog", tag = "boards", operation_id = "getBoardBacklog",
    params(("id" = Uuid, Path, description = "Board id"), PageParams),
    responses((status = 200, body = Backlog), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn get_board_backlog(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Json<Backlog>> {
    let b = boards::access(
        &state.db,
        &state.config.secret_key,
        &user,
        &id,
        ProjectRole::Viewer,
    )
    .await?;
    Ok(Json(
        sprints::backlog(
            &state.db,
            state.people(),
            user.id,
            &b.board,
            &b.project.key,
            &page,
        )
        .await?,
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_boards, create_board))
        .routes(routes!(get_board, update_board, delete_board))
        .routes(routes!(set_board_columns))
        .routes(routes!(get_board_view))
        .routes(routes!(list_column_cards))
        .routes(routes!(move_card))
        .routes(routes!(rank_cards))
        .routes(routes!(get_board_backlog))
}
