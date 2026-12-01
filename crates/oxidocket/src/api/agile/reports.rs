//! Agile reports (viewers): sprint burndown/burnup, velocity, cumulative
//! flow and cycle/lead time. All are derived from issue history.

use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    agile::{
        boards,
        reports::{self, Cfd, CycleTime, Range, SprintChart, Unit, Velocity},
        sprints,
    },
    api::body::QueryParams,
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct UnitQuery {
    /// `points` (default) or `count`.
    unit: Option<Unit>,
}

async fn chart(
    state: &AppState,
    user: &AuthUser,
    ident: &str,
    unit: Option<Unit>,
) -> ApiResult<SprintChart> {
    let not_found = || ApiError::not_found("sprint");
    let board_id = sprints::board_of(&state.db, ident)
        .await?
        .ok_or_else(not_found)?;
    match boards::access(&state.db, user, &board_id.to_string(), ProjectRole::Viewer).await {
        Err(ApiError::NotFound(_)) => return Err(not_found()),
        other => other?,
    };
    let id = Uuid::try_parse(ident).map_err(|_| not_found())?;
    let mut conn = state.db.acquire().await?;
    let sprint = sprints::get(&mut conn, id).await?;
    reports::sprint_chart(&mut conn, &sprint, unit.unwrap_or_default()).await
}

#[derive(Debug, Serialize, ToSchema)]
struct BurndownPoint {
    date: chrono::NaiveDate,
    /// `null` for days still to come.
    remaining: Option<f64>,
    ideal: f64,
}

#[derive(Debug, Serialize, ToSchema)]
struct Burndown {
    sprint_id: Uuid,
    unit: Unit,
    committed: f64,
    remaining: f64,
    points: Vec<BurndownPoint>,
}

/// Sprint burndown: remaining work per day (end of UTC day) against the
/// ideal line from the committed scope to zero.
#[utoipa::path(
    get, path = "/sprints/{id}/burndown", tag = "reports", operation_id = "getSprintBurndown",
    params(("id" = Uuid, Path, description = "Sprint id"), UnitQuery),
    responses((status = 200, body = Burndown), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn get_sprint_burndown(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(q): QueryParams<UnitQuery>,
) -> ApiResult<Json<Burndown>> {
    let c = chart(&state, &user, &id, q.unit).await?;
    Ok(Json(Burndown {
        sprint_id: c.sprint_id,
        unit: c.unit,
        committed: c.committed,
        remaining: c.scope - c.completed,
        points: c
            .points
            .into_iter()
            .map(|p| BurndownPoint {
                date: p.date,
                remaining: p.remaining,
                ideal: p.ideal,
            })
            .collect(),
    }))
}

#[derive(Debug, Serialize, ToSchema)]
struct BurnupPoint {
    date: chrono::NaiveDate,
    scope: Option<f64>,
    completed: Option<f64>,
}

#[derive(Debug, Serialize, ToSchema)]
struct Burnup {
    sprint_id: Uuid,
    unit: Unit,
    committed: f64,
    scope: f64,
    completed: f64,
    points: Vec<BurnupPoint>,
}

/// Sprint burnup: scope and completed work per day (end of UTC day).
#[utoipa::path(
    get, path = "/sprints/{id}/burnup", tag = "reports", operation_id = "getSprintBurnup",
    params(("id" = Uuid, Path, description = "Sprint id"), UnitQuery),
    responses((status = 200, body = Burnup), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn get_sprint_burnup(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(q): QueryParams<UnitQuery>,
) -> ApiResult<Json<Burnup>> {
    let c = chart(&state, &user, &id, q.unit).await?;
    Ok(Json(Burnup {
        sprint_id: c.sprint_id,
        unit: c.unit,
        committed: c.committed,
        scope: c.scope,
        completed: c.completed,
        points: c
            .points
            .into_iter()
            .map(|p| BurnupPoint {
                date: p.date,
                scope: p.scope,
                completed: p.completed,
            })
            .collect(),
    }))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct VelocityQuery {
    /// How many of the last closed sprints (1-50, default 7).
    sprints: Option<u32>,
}

/// Velocity: committed vs completed work of the board's last closed sprints.
#[utoipa::path(
    get, path = "/boards/{id}/velocity", tag = "reports", operation_id = "getBoardVelocity",
    params(("id" = Uuid, Path, description = "Board id"), VelocityQuery),
    responses((status = 200, body = Velocity), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn get_board_velocity(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(q): QueryParams<VelocityQuery>,
) -> ApiResult<Json<Velocity>> {
    let b = boards::access(&state.db, &user, &id, ProjectRole::Viewer).await?;
    let n = q.sprints.unwrap_or(7);
    if !(1..=reports::MAX_VELOCITY_SPRINTS).contains(&n) {
        return Err(ApiError::invalid(
            "sprints",
            format!("must be between 1 and {}", reports::MAX_VELOCITY_SPRINTS),
        ));
    }
    let mut conn = state.db.acquire().await?;
    Ok(Json(reports::velocity(&mut conn, &b.board, n).await?))
}

/// Cumulative flow: issues per status and per column at the end of each UTC
/// day (default: the last 30 days; at most 366).
#[utoipa::path(
    get, path = "/boards/{id}/cfd", tag = "reports", operation_id = "getBoardCfd",
    params(("id" = Uuid, Path, description = "Board id"), Range),
    responses((status = 200, body = Cfd), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn get_board_cfd(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(range): QueryParams<Range>,
) -> ApiResult<Json<Cfd>> {
    let b = boards::access(&state.db, &user, &id, ProjectRole::Viewer).await?;
    Ok(Json(
        reports::cfd(&state.db, user.id, &b.board, &range).await?,
    ))
}

/// Cycle and lead time percentiles (hours) of the board's issues finished
/// in the range (default: the last 90 days), with one point per issue.
#[utoipa::path(
    get, path = "/boards/{id}/cycle-time", tag = "reports", operation_id = "getBoardCycleTime",
    params(("id" = Uuid, Path, description = "Board id"), Range),
    responses((status = 200, body = CycleTime), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn get_board_cycle_time(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(range): QueryParams<Range>,
) -> ApiResult<Json<CycleTime>> {
    let b = boards::access(&state.db, &user, &id, ProjectRole::Viewer).await?;
    Ok(Json(
        reports::cycle_time(&state.db, user.id, &b.board, &range).await?,
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_sprint_burndown))
        .routes(routes!(get_sprint_burnup))
        .routes(routes!(get_board_velocity))
        .routes(routes!(get_board_cfd))
        .routes(routes!(get_board_cycle_time))
}
