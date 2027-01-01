// SPDX-License-Identifier: MPL-2.0

//! Background jobs console: list, inspect, retry, cancel, and queue stats.

use std::collections::{BTreeMap, HashMap};

use axum::{
    Json,
    extract::{Path, Query, State},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::CountedPage;
use crate::{
    api::pagination::{Page, PageParams},
    audit,
    auth::{AdminUser, AuthUser},
    coord::jobs::{self, JOB_COLUMNS, Job, NO_SPACE},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    users::{self, UserRef},
};

pub const STATUSES: [&str; 5] = ["queued", "running", "succeeded", "failed", "cancelled"];
const MAX_KIND: usize = 100;
/// Filter shared by the job list and its count.
const FILTER: &str = "($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR kind = $2)";

#[derive(Debug, sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    job: Job,
    run_at: DateTime<Utc>,
    locked_by: Option<String>,
    locked_until: Option<DateTime<Utc>>,
}

/// A job as the console shows it.
#[derive(Debug, Serialize, ToSchema)]
pub struct AdminJob {
    #[serde(flatten)]
    pub job: Job,
    /// When the job becomes (or became) runnable; later than `created_at`
    /// while it waits out a retry backoff.
    pub run_at: DateTime<Utc>,
    /// Worker (`<pod>#<n>`) running it.
    pub locked_by: Option<String>,
    pub locked_until: Option<DateTime<Utc>>,
    pub creator: Option<UserRef>,
    /// Whether this pod has a handler for the job's kind.
    pub handler_registered: bool,
    /// What the state means and what an administrator can do.
    pub hint: String,
    /// Whether `POST …/cancel` would succeed: queued, and not housekeeping.
    pub cancellable: bool,
    /// The kind in words ("Export"); the kind itself when it has none.
    pub kind_label: String,
    /// This job in words: the kind, made specific where the payload says
    /// more ("Instance export", "Project export (WR)").
    pub label: String,
}

/// Project ids a job's payload names (project exports).
fn payload_projects(payload: &Value) -> impl Iterator<Item = Uuid> + '_ {
    payload
        .get("project_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str()?.parse().ok())
}

/// A job in words; `keys` maps project ids to keys.
fn job_label(job: &Job, keys: &HashMap<Uuid, String>) -> String {
    if job.kind != crate::portability::EXPORT_JOB {
        return kind_label(&job.kind).to_owned();
    }
    match job.payload.get("scope").and_then(Value::as_str) {
        Some("instance") => "Instance export".to_owned(),
        Some("project") => {
            let named: Vec<&str> = payload_projects(&job.payload)
                .filter_map(|id| keys.get(&id).map(String::as_str))
                .collect();
            if named.is_empty() {
                "Project export".to_owned()
            } else {
                format!("Project export ({})", named.join(", "))
            }
        }
        _ => kind_label(&job.kind).to_owned(),
    }
}

/// Job kinds in words: the one vocabulary for the jobs console and the
/// audit log. Unknown kinds are shown as they are.
pub fn kind_label(kind: &str) -> &str {
    match kind {
        "portability.export" => "Export",
        "portability.import" => "Import",
        crate::portability::CLEANUP_JOB => "Clean up expired archives",
        "export.project" => "Project export",
        crate::invitations::JOB => "Invitation email",
        crate::token_warnings::JOB => "API token expiry email",
        crate::pages::trash::JOB => "Empty the trash of pages",
        crate::attachments::previews::JOB => "Office preview",
        other => other,
    }
}

/// What a housekeeping job does. The server schedules these itself; they
/// can't be cancelled (cancelling would leave expired data behind).
fn housekeeping(kind: &str) -> Option<&'static str> {
    match kind {
        crate::portability::CLEANUP_JOB => Some("deletes expired export and import archives"),
        crate::pages::trash::JOB => Some("deletes pages that were in the trash for 30 days"),
        _ => None,
    }
}

fn row_sql(where_clause: &str) -> String {
    format!("SELECT {JOB_COLUMNS}, run_at, locked_by, locked_until FROM jobs {where_clause}")
}

/// "in 30 s", "in 3 min", "in 2 h", "in 3 days" (the UI's wording).
fn in_words(d: chrono::TimeDelta) -> String {
    let s = d.num_seconds().max(0);
    let round = |n: i64, unit: i64| (n + unit / 2) / unit;
    let m = round(s, 60);
    let h = round(m, 60);
    if s < 60 {
        format!("in {s} s")
    } else if m < 60 {
        format!("in {m} min")
    } else if h < 48 {
        format!("in {h} h")
    } else {
        format!("in {} days", round(h, 24))
    }
}

fn hint(r: &Row, registered: bool, now: DateTime<Utc>) -> String {
    let j = &r.job;
    if let (Some(what), "queued") = (housekeeping(&j.kind), j.status.as_str()) {
        let when = if r.run_at > now {
            "runs on its own schedule"
        } else {
            "runs as soon as a worker is free"
        };
        return format!("Housekeeping: {what}. It {when} and can't be cancelled.");
    }
    if !registered {
        match j.status.as_str() {
            "queued" => {
                return format!(
                    "No handler for {:?} in this release, so it will fail. Deploy a release that provides it, or cancel the job.",
                    j.kind
                );
            }
            "running" => {
                return format!(
                    "No handler for {:?} in this release; this attempt will fail. Once a release provides it, retry the job.",
                    j.kind
                );
            }
            _ => {}
        }
    }
    match j.status.as_str() {
        "queued" if r.run_at > now && j.attempts > 0 => format!(
            "Attempt {} of {} failed; next attempt {}.",
            j.attempts,
            j.max_attempts,
            in_words(r.run_at - now)
        ),
        "queued" if r.run_at > now => {
            format!("Waiting: its next run is {}.", in_words(r.run_at - now))
        }
        "queued" => "Waiting for a free worker. You can cancel it.".into(),
        "running" if r.locked_until.is_some_and(|t| t < now) => {
            "Its worker stopped responding; the job will be re-queued shortly.".into()
        }
        "running" => format!(
            "Running on {} (attempt {} of {}). Running jobs cannot be cancelled.",
            r.locked_by.as_deref().unwrap_or("a worker"),
            j.attempts,
            j.max_attempts
        ),
        "succeeded" => "Done: it finished successfully.".into(),
        "failed" => format!(
            "Failed after {} attempt(s){}. Retry re-queues it with fresh attempts.",
            j.attempts,
            j.last_error
                .as_deref()
                .map(|e| format!(": {}", e.chars().take(200).collect::<String>()))
                .unwrap_or_default()
        ),
        "cancelled" => "Cancelled before it ran. Retry re-queues it.".into(),
        other => format!("Status {other}."),
    }
}

async fn to_admin(
    conn: &mut PgConnection,
    state: &AppState,
    admin: &AdminUser,
    rows: Vec<Row>,
) -> ApiResult<Vec<AdminJob>> {
    let ids: Vec<Uuid> = rows.iter().filter_map(|r| r.job.created_by).collect();
    let refs = users::refs_by_ids(&mut *conn, &state.config.secret_key, &ids).await?;
    let mut project_ids: Vec<Uuid> = rows
        .iter()
        .flat_map(|r| payload_projects(&r.job.payload))
        .collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    let keys: HashMap<Uuid, String> = if project_ids.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as::<_, (Uuid, String)>(
            "SELECT id, key FROM projects WHERE id = ANY($1) AND kind = 'team'",
        )
        .bind(&project_ids)
        .fetch_all(conn)
        .await?
        .into_iter()
        .collect()
    };
    let now = Utc::now();
    let viewer = admin.user().map(AuthUser::viewer);
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let job = r.job.for_viewer(&state.config.secret_key, viewer)?;
            Some(Row { job, ..r })
        })
        .map(|r| {
            let registered = state.jobs.kinds().any(|k| *k == r.job.kind);
            AdminJob {
                hint: hint(&r, registered, now),
                cancellable: r.job.status == "queued" && housekeeping(&r.job.kind).is_none(),
                kind_label: kind_label(&r.job.kind).to_owned(),
                label: job_label(&r.job, &keys),
                creator: r.job.created_by.and_then(|id| refs.get(&id).cloned()),
                handler_registered: registered,
                run_at: r.run_at,
                locked_by: r.locked_by,
                locked_until: r.locked_until,
                job: r.job,
            }
        })
        .collect())
}

async fn load(
    conn: &mut PgConnection,
    state: &AppState,
    admin: &AdminUser,
    id: Uuid,
) -> ApiResult<AdminJob> {
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(row_sql("WHERE id = $1")))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))?;
    let mut seen = to_admin(conn, state, admin, vec![row]).await?;
    seen.pop().ok_or_else(|| ApiError::not_found("job"))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JobFilter {
    /// `queued`, `running`, `succeeded`, `failed` or `cancelled`.
    pub status: Option<String>,
    /// Exact job kind, e.g. `export.project`.
    pub kind: Option<String>,
}

impl JobFilter {
    fn validated(self) -> ApiResult<(Option<String>, Option<String>)> {
        let status = self.status.filter(|s| !s.is_empty());
        if let Some(s) = &status
            && !STATUSES.contains(&s.as_str())
        {
            return Err(ApiError::invalid(
                "status",
                format!("must be one of {}", STATUSES.join(", ")),
            ));
        }
        let kind = self.kind.filter(|k| !k.is_empty());
        if kind
            .as_ref()
            .is_some_and(|k| k.len() > MAX_KIND || k.chars().any(char::is_control))
        {
            return Err(ApiError::invalid(
                "kind",
                format!("must be at most {MAX_KIND} characters, without control characters"),
            ));
        }
        Ok((status, kind))
    }
}

/// List background jobs, newest first, with a hint for each.
#[utoipa::path(
    get, path = "/admin/jobs", tag = "admin", operation_id = "listJobs",
    params(JobFilter, PageParams),
    responses(
        (status = 200, body = CountedPage<AdminJob>),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_jobs(
    State(state): State<AppState>,
    admin: AdminUser,
    Query(filter): Query<JobFilter>,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<CountedPage<AdminJob>>> {
    let (status, kind) = filter.validated()?;
    let after: Option<(DateTime<Utc>, Uuid)> = page.after()?;
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(row_sql(&format!(
        "WHERE {FILTER} AND ($3 OR {NO_SPACE})
           AND ($4::timestamptz IS NULL OR (created_at, id) < ($4, $5))
         ORDER BY created_at DESC, id DESC LIMIT $6"
    ))))
    .bind(&status)
    .bind(&kind)
    .bind(admin.knows_spaces())
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(i64::from(page.limit()) + 1)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM jobs WHERE {FILTER} AND ($3 OR {NO_SPACE})"
    )))
    .bind(&status)
    .bind(&kind)
    .bind(admin.knows_spaces())
    .fetch_one(&state.db)
    .await?;
    let rows = Page::from_rows(rows, page.limit(), |r| (r.job.created_at, r.job.id));
    let items = to_admin(&mut *state.db.acquire().await?, &state, &admin, rows.items).await?;
    Ok(Json(CountedPage::new(
        Page {
            items,
            next_cursor: rows.next_cursor,
        },
        total,
    )))
}

/// One job with its console details.
#[utoipa::path(
    get, path = "/admin/jobs/{id}", tag = "admin", operation_id = "getAdminJob",
    params(("id" = Uuid, Path, description = "Job id")),
    responses(
        (status = 200, body = AdminJob),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_job(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminJob>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(load(&mut conn, &state, &admin, id).await?))
}

async fn status_of(state: &AppState, id: Uuid) -> ApiResult<String> {
    sqlx::query_scalar("SELECT status FROM jobs WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| ApiError::not_found("job"))
}

/// An entry about a job in the audit log. That it is of a personal project is said there,
/// so who may not know of the job is not shown the entry either.
fn entry(
    admin: &AdminUser,
    action: &'static str,
    id: Uuid,
    kind: &str,
    payload: &Value,
    mut data: Value,
) -> audit::Entry<'static> {
    data["kind"] = kind.into();
    if jobs::of_a_space(payload) {
        data["scope"] = payload["scope"].clone();
    }
    admin.actor().entry(action, "job", &id, data)
}

/// Re-queue a failed or cancelled job with a fresh set of attempts.
#[utoipa::path(
    post, path = "/admin/jobs/{id}/retry", tag = "admin", operation_id = "retryJob",
    params(("id" = Uuid, Path, description = "Job id")),
    responses(
        (status = 200, body = AdminJob),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem, description = "The job is not failed or cancelled"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn retry_job(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminJob>> {
    // Not for whoever may not know of it.
    load(&mut *state.db.acquire().await?, &state, &admin, id).await?;
    let mut tx = state.db.begin().await?;
    // Attempts restart at 0 (`finish` retries only while attempts < max), also
    // those that an email provider did not answer.
    // The old error is cleared from the job and kept in the audit log.
    let previous: Option<(String, String, Value, Option<String>, i32)> = sqlx::query_as(
        "UPDATE jobs j SET status = 'queued', attempts = 0, progress = 0, run_at = now(),
                payload = CASE jsonb_typeof(j.payload) WHEN 'object' THEN j.payload - $2 ELSE j.payload END,
                finished_at = NULL, locked_by = NULL, locked_until = NULL, last_error = NULL
           FROM (SELECT id, status, payload, last_error, attempts FROM jobs WHERE id = $1 FOR UPDATE) old
          WHERE j.id = old.id AND old.status IN ('failed', 'cancelled')
      RETURNING old.status, j.kind, old.payload, old.last_error, old.attempts",
    )
    .bind(id)
    .bind(crate::email::UNANSWERED)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((previous, kind, payload, last_error, attempts)) = previous else {
        let status = status_of(&state, id).await?;
        return Err(ApiError::conflict(format!(
            "job is {status}; only failed or cancelled jobs can be retried"
        )));
    };
    sqlx::query("SELECT pg_notify($1, '')")
        .bind(jobs::CHANNEL)
        .execute(&mut *tx)
        .await?;
    let error = json!({ "previous_error": last_error });
    let mut data = json!({
        "previous_status": previous,
        "previous_attempts": attempts,
    });
    if jobs::error_tells_of_spaces(&kind, &payload) {
        data[audit::IN_SPACES] = error;
    } else {
        data["previous_error"] = error["previous_error"].clone();
    }
    let entry = entry(&admin, "job.retry", id, &kind, &payload, data);
    audit::record(&mut *tx, entry).await?;
    let job = load(&mut tx, &state, &admin, id).await?;
    tx.commit().await?;
    Ok(Json(job))
}

/// Cancel a queued job. Running jobs cannot be stopped (409).
#[utoipa::path(
    post, path = "/admin/jobs/{id}/cancel", tag = "admin", operation_id = "cancelAdminJob",
    params(("id" = Uuid, Path, description = "Job id")),
    responses(
        (status = 200, body = AdminJob),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem, description = "The job is not queued, or is housekeeping"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn cancel_job(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminJob>> {
    // Not for whoever may not know of it.
    load(&mut *state.db.acquire().await?, &state, &admin, id).await?;
    let mut tx = state.db.begin().await?;
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM jobs WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(what) = kind.as_deref().and_then(housekeeping) {
        return Err(ApiError::conflict(format!(
            "this is a housekeeping job that {what}; it can't be cancelled"
        )));
    }
    if !jobs::cancel(&mut *tx, id).await? {
        let status = status_of(&state, id).await?;
        let why = if status == "running" {
            "job is running; it will finish its current attempt and cannot be cancelled".to_owned()
        } else {
            format!("job is {status}; only queued jobs can be cancelled")
        };
        return Err(ApiError::conflict(why));
    }
    let (kind, payload): (String, Value) =
        sqlx::query_as("SELECT kind, payload FROM jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let entry = entry(&admin, "job.cancel", id, &kind, &payload, json!({}));
    audit::record(&mut *tx, entry).await?;
    let job = load(&mut tx, &state, &admin, id).await?;
    tx.commit().await?;
    Ok(Json(job))
}

#[derive(Debug, Default, Serialize, ToSchema)]
pub struct KindStats {
    pub kind: String,
    /// The kind in words, as on each job.
    pub kind_label: String,
    /// Count per status (every status present, possibly 0).
    pub by_status: BTreeMap<String, i64>,
    pub total: i64,
    pub handler_registered: bool,
}

/// Queue health at a glance.
#[derive(Debug, Serialize, ToSchema)]
pub struct JobStats {
    /// Count per status across all kinds (every status present).
    pub by_status: BTreeMap<String, i64>,
    /// Per kind, sorted by kind.
    pub by_kind: Vec<KindStats>,
    pub total: i64,
    /// Seconds the oldest runnable queued job has waited (0 if none).
    pub oldest_queued_age_seconds: f64,
    /// Running jobs whose worker lease expired (they will be re-queued).
    pub expired_leases: i64,
    pub failed_last_24h: i64,
}

fn zeroed() -> BTreeMap<String, i64> {
    STATUSES.iter().map(|s| ((*s).to_owned(), 0)).collect()
}

/// The numbers for `admin`: without jobs that they may not know of.
pub async fn stats(state: &AppState, admin: &AdminUser) -> ApiResult<JobStats> {
    let spaces = admin.knows_spaces();
    let rows: Vec<(String, String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT kind, status, count(*) FROM jobs WHERE $1 OR {NO_SPACE}
          GROUP BY kind, status ORDER BY kind"
    )))
    .bind(spaces)
    .fetch_all(&state.db)
    .await?;
    let mut by_status = zeroed();
    let mut by_kind: BTreeMap<String, KindStats> = BTreeMap::new();
    for (kind, status, n) in rows {
        *by_status.entry(status.clone()).or_default() += n;
        let k = by_kind.entry(kind.clone()).or_insert_with(|| KindStats {
            handler_registered: state.jobs.kinds().any(|r| *r == kind),
            kind_label: kind_label(&kind).to_owned(),
            kind,
            by_status: zeroed(),
            total: 0,
        });
        *k.by_status.entry(status).or_default() += n;
        k.total += n;
    }
    let (_, _, oldest) = crate::metrics::queue_depth(&state.db, spaces).await?;
    let (expired_leases, failed_last_24h): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FILTER (WHERE status = 'running' AND locked_until < now()),
                count(*) FILTER (WHERE status = 'failed' AND finished_at > now() - interval '24 hours')
           FROM jobs WHERE status IN ('running', 'failed') AND ($1 OR {NO_SPACE})"
    )))
    .bind(spaces)
    .fetch_one(&state.db)
    .await?;
    Ok(JobStats {
        total: by_status.values().sum(),
        by_status,
        by_kind: by_kind.into_values().collect(),
        oldest_queued_age_seconds: oldest,
        expired_leases,
        failed_last_24h,
    })
}

/// Job counts by status and kind, the oldest queued job's age, and more.
#[utoipa::path(
    get, path = "/admin/jobs/stats", tag = "admin", operation_id = "getJobStats",
    responses(
        (status = 200, body = JobStats),
        (status = 401, body = Problem), (status = 403, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn job_stats(State(state): State<AppState>, admin: AdminUser) -> ApiResult<Json<JobStats>> {
    Ok(Json(stats(&state, &admin).await?))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_jobs))
        .routes(routes!(job_stats))
        .routes(routes!(get_job))
        .routes(routes!(retry_job))
        .routes(routes!(cancel_job))
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::in_words;

    #[test]
    fn waits_read_as_relative_times() {
        assert_eq!(in_words(TimeDelta::seconds(30)), "in 30 s");
        assert_eq!(in_words(TimeDelta::seconds(170)), "in 3 min");
        assert_eq!(in_words(TimeDelta::hours(24)), "in 24 h");
        assert_eq!(in_words(TimeDelta::days(3)), "in 3 days");
        assert_eq!(in_words(TimeDelta::seconds(-5)), "in 0 s");
    }
}
