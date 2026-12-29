// SPDX-License-Identifier: MPL-2.0

//! Background job status (imports, exports, syncs): poll for progress.

use axum::{
    Json,
    extract::{Path, State},
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    coord::jobs::{self, Job},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
};

/// Get a background job. Visible to its creator and administrators.
#[utoipa::path(
    get, path = "/jobs/{id}", tag = "jobs", operation_id = "getJob",
    params(("id" = Uuid, Path, description = "Job id")),
    responses((status = 200, body = Job), (status = 404, body = Problem))
)]
async fn get_job(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Job>> {
    let mut job = jobs::get(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))?;
    if !user.is_admin && job.created_by != Some(user.id) {
        return Err(ApiError::not_found("job"));
    }
    jobs::explain_wait(
        &state.db,
        &state.jobs,
        &mut job,
        user.is_admin,
        user.viewer(),
    )
    .await?;
    seen(&state, &user, job)
}

fn seen(state: &AppState, user: &AuthUser, job: Job) -> ApiResult<Json<Job>> {
    job.for_viewer(&state.config.secret_key, Some(user.viewer()))
        .map(Json)
        .ok_or_else(|| ApiError::not_found("job"))
}

/// Cancel a queued job. Running jobs finish their current attempt.
#[utoipa::path(
    post, path = "/jobs/{id}/cancel", tag = "jobs", operation_id = "cancelJob",
    params(("id" = Uuid, Path, description = "Job id")),
    responses((status = 200, body = Job), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn cancel_job(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Job>> {
    let job = get_job(State(state.clone()), user.clone(), Path(id))
        .await?
        .0;
    if job.status != "queued" {
        return Err(ApiError::conflict(format!(
            "job is {}, only queued jobs can be cancelled",
            job.status
        )));
    }
    let mut tx = state.db.begin().await?;
    jobs::cancel(&mut *tx, id).await?;
    let job = jobs::get(&mut *tx, id)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))?;
    tx.commit().await?;
    seen(&state, &user, job)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_job))
        .routes(routes!(cancel_job))
}
