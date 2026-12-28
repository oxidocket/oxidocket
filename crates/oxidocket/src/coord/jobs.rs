// SPDX-License-Identifier: MPL-2.0

//! Durable background jobs (imports, exports, notifications, LDAP sync, ...).
//!
//! * Enqueue inside your transaction with [`enqueue`]; the job becomes
//!   visible on commit and wakes workers on every pod via NOTIFY.
//! * Handlers are registered by `kind` in [`crate::app::job_registry`].
//! * Claims use `FOR UPDATE SKIP LOCKED`; a crashed pod's jobs are re-queued
//!   once their lease (`locked_until`) expires. Handlers must be idempotent.
//! * Workers take turns: next is a job of the person and kind that were
//!   served the longest ago, so a thousand jobs of one person hold up those of
//!   others by one job each time. And one person's jobs of a kind take at most
//!   half of a pod's workers, however long each of them is.
//! * Working out whose turn it is takes longer the more people wait (a few µs
//!   each), so with many a pod serves everyone on its list once before it asks again.

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor, PgPool};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::Viewer,
    crypto::SecretKey,
    portability::{EXPORT_JOB, IMPORT_JOB, format::ScopeKind, plan::ERROR_NOT_SHOWN},
    spaces::admin::knows_spaces,
    state::AppState,
};

pub const CHANNEL: &str = "oxidocket_jobs";
const LEASE: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_secs(5);
const BUSY_DELAY: Duration = Duration::from_secs(5);

static WAKE: Notify = Notify::const_new();

pub(crate) fn wake() {
    WAKE.notify_waiters();
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, ToSchema)]
pub struct Job {
    pub id: Uuid,
    pub kind: String,
    pub payload: Value,
    /// `queued` | `running` | `succeeded` | `failed` | `cancelled`
    pub status: String,
    pub progress: f32,
    pub attempts: i32,
    pub max_attempts: i32,
    pub last_error: Option<String>,
    pub result: Option<Value>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Queued jobs of a limited lane: what they are waiting for, e.g.
    /// `portability.import 0192… (42% done)` for administrators and
    /// `1 other export/import job` for others. Filled by [`explain_wait`].
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
}

/// Whether a job with this payload exports or imports one personal space, which not
/// everyone may know of. [`NO_SPACE`] is the same in SQL.
pub fn of_a_space(payload: &Value) -> bool {
    payload.get("scope").and_then(Value::as_str) == Some(ScopeKind::Space.as_str())
}

/// SQL for the jobs that everyone may know of. Whatever lists or counts jobs for an
/// administrator leaves out the others, unless [`knows_spaces`].
pub const NO_SPACE: &str = "payload ->> 'scope' IS DISTINCT FROM 'space'";

/// Whether an error of such a job could tell that there is a personal space: those of an
/// instance have them in the archive.
pub fn error_tells_of_spaces(kind: &str, payload: &Value) -> bool {
    kind == IMPORT_JOB
        || kind == EXPORT_JOB
            && payload.get("scope").and_then(Value::as_str) != Some(ScopeKind::Project.as_str())
}

impl Job {
    /// The job as `viewer` (`None`: the master key) may read it, if they may know of
    /// it at all: a token that does not include personal spaces is not told of an
    /// export or an import of one. Which space it is, only the person who asked for it
    /// is told: an administrator has another way in, which is audited.
    ///
    /// It opens the personal values sealed inside the result (an import names the
    /// accounts it created), and leaves out what a notification was about and how many
    /// got it, as administrators read jobs about pages that they cannot open.
    pub fn for_viewer(mut self, key: &SecretKey, viewer: Option<Viewer>) -> Option<Self> {
        let spaces = knows_spaces(viewer);
        if of_a_space(&self.payload) {
            if !spaces {
                return None;
            }
            let theirs = viewer.is_some_and(|v| self.created_by == Some(v.user_id));
            if let Some(payload) = self.payload.as_object_mut().filter(|_| !theirs) {
                payload.remove("space_id");
            }
        }
        if self.kind == crate::notifications::JOB {
            self.payload = serde_json::json!({});
            self.result = None;
        }
        if self.kind == IMPORT_JOB
            && let Some(result) = self.result.as_mut()
            && let Some(import_id) = self
                .payload
                .get("import_id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
        {
            crate::portability::apply::reveal_result(key, import_id, result);
        }
        if [EXPORT_JOB, IMPORT_JOB].contains(&self.kind.as_str())
            && !spaces
            && let Some(result) = self.result.as_mut()
        {
            crate::portability::plan::without_spaces(result);
        }
        // (Whatever it was, or this would tell.)
        if !spaces && error_tells_of_spaces(&self.kind, &self.payload) {
            self.last_error = self.last_error.map(|_| ERROR_NOT_SHOWN.to_owned());
        }
        Some(self)
    }
}

/// Columns matching [`Job`], for queries that select jobs.
pub const JOB_COLUMNS: &str = "id, kind, payload, status, progress, attempts, max_attempts, last_error, result, created_by, created_at, finished_at";

pub type HandlerFuture = Pin<Box<dyn Future<Output = anyhow::Result<Value>> + Send>>;
pub type Handler = Arc<dyn Fn(AppState, Job) -> HandlerFuture + Send + Sync>;

/// A job failure that retrying cannot fix (invalid input, a conflict): the
/// job fails at once instead of being retried with backoff. Return it (or wrap
/// it with `anyhow` context) from a handler.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Permanent(pub String);

/// Someone else holds what the job needs. It goes back to the queue for
/// [`BUSY_DELAY`], so that it does not keep a worker from others, and this does
/// not count as an attempt. Return it from a handler that did nothing yet.
#[derive(Debug, thiserror::Error)]
#[error("what the job needs is in use")]
pub struct Busy;

/// Whose job it is (nil: the server's own), and its kind.
type Turn = (Uuid, String);

/// The jobs that run on this pod, by whose they are.
#[derive(Default)]
struct Running {
    count: Mutex<HashMap<Turn, usize>>,
    /// Held while a worker claims, so that two do not take the last place.
    turns: tokio::sync::Mutex<Turns>,
}

/// Whose turn is next.
#[derive(Default)]
struct Turns {
    next: VecDeque<Turn>,
    /// How long that is good enough.
    until: Option<Instant>,
}

impl Turns {
    /// How much longer than it took to make, a list is used.
    const WORTH: u32 = 10;

    /// Claim the first job that is due of whoever is next, unless there is no
    /// room for the kind (`full`), or they have their share (`busy`).
    async fn claim(
        &mut self,
        conn: &mut PgConnection,
        worker: &str,
        full: &[&str],
        busy: &[Turn],
    ) -> sqlx::Result<Option<Claimed>> {
        loop {
            let started = Instant::now();
            let new = self.next.is_empty() || self.until.is_none_or(|until| until < started);
            if new {
                self.next = waiting(conn).await?.into();
                self.until = Some(Instant::now() + started.elapsed() * Self::WORTH);
            }
            while let Some(turn) = self.next.pop_front() {
                if full.contains(&turn.1.as_str()) || busy.contains(&turn) {
                    continue;
                }
                if let Some(job) = claim(conn, worker, &turn).await? {
                    return Ok(Some(job));
                }
            }
            if new {
                return Ok(None);
            }
        }
    }
}

impl Running {
    fn change(&self, turn: &Turn, change: impl FnOnce(&mut usize)) {
        let mut count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        let n = count.entry(turn.clone()).or_default();
        change(n);
        if *n == 0 {
            count.remove(turn);
        }
    }

    /// Those with `max` jobs or more. The server's own jobs have no limit.
    fn at_limit(&self, max: usize) -> Vec<Turn> {
        let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        count
            .iter()
            .filter(|((by, _), n)| !by.is_nil() && **n >= max)
            .map(|(turn, _)| turn.clone())
            .collect()
    }
}

/// A running job's place, until it is dropped.
struct Place<'a>(&'a Running, Turn);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.change(&self.1, |n| *n -= 1);
    }
}

/// Kinds that share a per-pod concurrency limit.
#[derive(Clone)]
struct Lane {
    kinds: Vec<&'static str>,
    permits: Arc<Semaphore>,
}

#[derive(Default, Clone)]
pub struct JobRegistry {
    handlers: HashMap<&'static str, Handler>,
    lanes: Vec<Lane>,
    running: Arc<Running>,
}

impl JobRegistry {
    pub fn register<F, Fut>(&mut self, kind: &'static str, f: F) -> &mut Self
    where
        F: Fn(AppState, Job) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = anyhow::Result<Value>> + Send + 'static,
    {
        self.handlers
            .insert(kind, Arc::new(move |s, j| Box::pin(f(s, j))));
        self
    }

    /// Run at most `max` jobs of these kinds at once on this pod (heavy work
    /// such as imports and exports), so they cannot occupy every worker.
    /// Workers simply do not claim them while the lane is full.
    pub fn limit(&mut self, kinds: &[&'static str], max: usize) -> &mut Self {
        self.lanes.push(Lane {
            kinds: kinds.to_vec(),
            permits: Arc::new(Semaphore::new(max.max(1))),
        });
        self
    }

    /// Take a permit in every lane with room. Returns the permits and the
    /// kinds that must not be claimed now.
    fn reserve(&self) -> (Vec<(&Lane, OwnedSemaphorePermit)>, Vec<&'static str>) {
        let mut permits = Vec::new();
        let mut full = Vec::new();
        for lane in &self.lanes {
            match lane.permits.clone().try_acquire_owned() {
                Ok(p) => permits.push((lane, p)),
                Err(_) => full.extend(lane.kinds.iter().copied()),
            }
        }
        (permits, full)
    }

    /// The kinds that share `kind`'s lane, if it has one.
    pub fn lane_of(&self, kind: &str) -> Option<&[&'static str]> {
        self.lanes
            .iter()
            .find(|l| l.kinds.contains(&kind))
            .map(|l| l.kinds.as_slice())
    }

    pub fn kinds(&self) -> impl Iterator<Item = &&'static str> {
        self.handlers.keys()
    }

    fn get(&self, kind: &str) -> Option<Handler> {
        self.handlers.get(kind).cloned()
    }
}

/// How often a job is tried unless [`enqueue_with_attempts`] says otherwise.
const DEFAULT_ATTEMPTS: i32 = 3;

/// Seconds to wait after the `attempts`th failure: 10, 40, 90, 160, ...
fn backoff_secs(attempts: i32) -> f64 {
    10.0 * f64::from(attempts).powi(2)
}

/// Queue a job. Pass a transaction to make it atomic with your change.
pub async fn enqueue<'e>(
    db: impl PgExecutor<'e>,
    kind: &str,
    payload: Value,
    created_by: Option<Uuid>,
) -> sqlx::Result<Uuid> {
    enqueue_with_attempts(db, kind, payload, created_by, DEFAULT_ATTEMPTS).await
}

/// [`enqueue`] for work that depends on someone else's service, which can be
/// away for longer than a few minutes. The waits grow with each attempt, so
/// 10 attempts take about 50 minutes and 31 about 26 hours.
pub async fn enqueue_with_attempts<'e>(
    db: impl PgExecutor<'e>,
    kind: &str,
    payload: Value,
    created_by: Option<Uuid>,
    max_attempts: i32,
) -> sqlx::Result<Uuid> {
    insert(db, kind, payload, created_by, created_by, max_attempts).await
}

/// [`enqueue`] for a job that is nobody's to look up, although `caused_by`
/// caused it: it only takes its turn as theirs.
pub async fn enqueue_unnamed<'e>(
    db: impl PgExecutor<'e>,
    kind: &str,
    payload: Value,
    caused_by: Uuid,
) -> sqlx::Result<Uuid> {
    insert(db, kind, payload, None, Some(caused_by), DEFAULT_ATTEMPTS).await
}

async fn insert<'e>(
    db: impl PgExecutor<'e>,
    kind: &str,
    payload: Value,
    created_by: Option<Uuid>,
    caused_by: Option<Uuid>,
    max_attempts: i32,
) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "WITH j AS (INSERT INTO jobs (id, kind, payload, created_by, max_attempts, caused_by)
                    VALUES ($1, $2, $3, $4, $5, $7))
         SELECT pg_notify($6, '')",
    )
    .bind(id)
    .bind(kind)
    .bind(payload)
    .bind(created_by)
    .bind(max_attempts)
    .bind(CHANNEL)
    .bind(caused_by.unwrap_or_default())
    .execute(db)
    .await?;
    Ok(id)
}

pub async fn get<'e>(db: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<Option<Job>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} FROM jobs WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// For a queued job of a limited lane, say what it waits for. With `detail`
/// (administrators) the running jobs are named with their progress; others
/// only learn how many there are, e.g. `2 other export/import jobs`. Those that `viewer`
/// may not know of are left out: then it waits for a free worker, like any other.
pub async fn explain_wait(
    db: &PgPool,
    registry: &JobRegistry,
    job: &mut Job,
    detail: bool,
    viewer: Viewer,
) -> sqlx::Result<()> {
    if job.status != "queued" {
        return Ok(());
    }
    let Some(kinds) = registry.lane_of(&job.kind) else {
        return Ok(());
    };
    let running: Vec<(Uuid, String, f32)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, kind, progress FROM jobs
          WHERE status = 'running' AND kind = ANY($1) AND ($2 OR {NO_SPACE})
          ORDER BY created_at"
    )))
    .bind(kinds)
    .bind(knows_spaces(Some(viewer)))
    .fetch_all(db)
    .await?;
    if running.is_empty() {
        return Ok(());
    }
    job.waiting_for = Some(if detail {
        running
            .iter()
            .take(3)
            .map(|(id, kind, p)| format!("{kind} {id} ({:.0}% done)", p * 100.0))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        // `portability.export`, `portability.import` -> `export/import`.
        let lane: Vec<&str> = kinds
            .iter()
            .map(|k| k.rsplit('.').next().unwrap_or(k))
            .collect();
        others_waiting(running.len(), &lane.join("/"))
    });
    Ok(())
}

/// `1 other export/import job`, `2 other export/import jobs`.
fn others_waiting(n: usize, lane: &str) -> String {
    format!("{n} other {lane} job{}", if n == 1 { "" } else { "s" })
}

/// Cancel a job that has not started yet. Returns whether it was cancelled.
pub async fn cancel<'e>(db: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE jobs SET status = 'cancelled', finished_at = now() WHERE id = $1 AND status = 'queued'")
        .bind(id)
        .execute(db)
        .await?
        .rows_affected()
        == 1)
}

/// Delete jobs of a kind that ended in one of these ways more than a week
/// ago (jobs are retried within hours, never weeks).
pub async fn prune<'e>(db: impl PgExecutor<'e>, kind: &str, statuses: &[&str]) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM jobs WHERE id IN (
             SELECT id FROM jobs WHERE kind = $1 AND status = ANY($2)
                AND finished_at < now() - interval '7 days' LIMIT 500)",
    )
    .bind(kind)
    .bind(statuses)
    .execute(db)
    .await?;
    Ok(())
}

/// Report progress (0..=1) from inside a handler; drives UI progress bars.
pub async fn set_progress(db: &PgPool, id: Uuid, progress: f32) -> sqlx::Result<()> {
    sqlx::query("UPDATE jobs SET progress = $2, locked_until = now() + make_interval(secs => $3) WHERE id = $1")
        .bind(id)
        .bind(progress.clamp(0.0, 1.0))
        .bind(LEASE.as_secs_f64())
        .execute(db)
        .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Claimed {
    #[sqlx(flatten)]
    job: Job,
    caused_by: Uuid,
}

/// How many of a pod's `workers` one person's jobs of a kind get.
fn share(workers: usize) -> usize {
    (workers / 2).max(1)
}

/// Everyone who has a job that is due, and its kind, those served the longest
/// ago first. Jumps from one to the next, so a long queue of one costs nothing.
async fn waiting(conn: &mut PgConnection) -> sqlx::Result<Vec<Turn>> {
    sqlx::query_as(
        "WITH RECURSIVE turn AS (
             (SELECT caused_by, kind FROM jobs WHERE status = 'queued' ORDER BY caused_by, kind LIMIT 1)
             UNION ALL
             SELECT n.caused_by, n.kind FROM turn t CROSS JOIN LATERAL (
                 SELECT caused_by, kind FROM jobs
                  WHERE status = 'queued' AND (caused_by, kind) > (t.caused_by, t.kind)
                  ORDER BY caused_by, kind LIMIT 1) n
         )
         SELECT t.caused_by, t.kind
           FROM turn t CROSS JOIN LATERAL (
                SELECT run_at FROM jobs
                 WHERE status = 'queued' AND caused_by = t.caused_by AND kind = t.kind AND run_at <= now()
                 ORDER BY caused_by, kind, run_at LIMIT 1) j
          ORDER BY (SELECT max(s.claimed_at) FROM jobs s
                     WHERE s.caused_by = t.caused_by AND s.kind = t.kind AND s.claimed_at IS NOT NULL) NULLS FIRST,
                   j.run_at",
    )
    .fetch_all(conn)
    .await
}

/// The first job of this person and kind that is due, and that no other pod is
/// claiming.
async fn claim(
    conn: &mut PgConnection,
    worker: &str,
    (caused_by, kind): &Turn,
) -> sqlx::Result<Option<Claimed>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE jobs SET status = 'running', attempts = attempts + 1, locked_by = $1,
                locked_until = now() + make_interval(secs => $2), claimed_at = clock_timestamp()
          WHERE id = (SELECT id FROM jobs
                       WHERE status = 'queued' AND caused_by = $3 AND kind = $4 AND run_at <= now()
                       ORDER BY caused_by, kind, run_at LIMIT 1 FOR UPDATE SKIP LOCKED)
      RETURNING {JOB_COLUMNS}, caused_by"
    )))
    .bind(worker)
    .bind(LEASE.as_secs_f64())
    .bind(caused_by)
    .bind(kind)
    .fetch_optional(conn)
    .await
}

/// Undo a claim for a job that did nothing (the attempt is not counted) and wake
/// workers on other pods so it is picked up without waiting for a poll. With
/// `delay` it is due only then.
async fn release(
    db: &PgPool,
    job: &Job,
    worker: &str,
    delay: Option<Duration>,
) -> sqlx::Result<()> {
    sqlx::query(
        "WITH r AS (UPDATE jobs SET status = 'queued', attempts = attempts - 1,
                           locked_by = NULL, locked_until = NULL,
                           run_at = COALESCE(now() + make_interval(secs => $4), run_at)
                     WHERE id = $1 AND status = 'running' AND locked_by = $2)
         SELECT pg_notify($3, '')",
    )
    .bind(job.id)
    .bind(worker)
    .bind(CHANNEL)
    .bind(delay.map(|d| d.as_secs_f64()))
    .execute(db)
    .await?;
    Ok(())
}

/// Re-queue jobs whose worker died mid-run.
async fn reap_expired(db: &PgPool) -> sqlx::Result<u64> {
    Ok(sqlx::query(
        "UPDATE jobs SET status = 'queued', locked_by = NULL, locked_until = NULL
          WHERE status = 'running' AND locked_until < now()",
    )
    .execute(db)
    .await?
    .rows_affected())
}

/// Record the outcome of this worker's run. Only the run that still holds
/// the lease is updated: once it expired and another worker took the job
/// over, a late outcome is dropped (`Ok(false)`) rather than written over
/// the new run.
async fn finish(
    db: &PgPool,
    job: &Job,
    worker: &str,
    outcome: &anyhow::Result<Value>,
) -> sqlx::Result<bool> {
    let updated = match outcome {
        Ok(result) => sqlx::query(
            "UPDATE jobs SET status = 'succeeded', progress = 1, result = $2, finished_at = now(),
                        locked_by = NULL, locked_until = NULL
                  WHERE id = $1 AND status = 'running' AND locked_by = $3",
        )
        .bind(job.id)
        .bind(crate::pi::redact_json(result))
        .bind(worker)
        .execute(db)
        .await?,
        Err(err) if err.is::<Busy>() => {
            tracing::debug!(job = %job.id, kind = %job.kind, "job goes back to the queue: {err}");
            release(db, job, worker, Some(BUSY_DELAY)).await?;
            return Ok(true);
        }
        Err(err) => {
            let retry = job.attempts < job.max_attempts && !err.is::<Permanent>();
            // The error may quote what it choked on: never log an address.
            let described = crate::pi::redact(&format!("{err:#}"));
            tracing::warn!(job = %job.id, kind = %job.kind, retry, error = %described, "job failed");
            sqlx::query(
                "UPDATE jobs SET status = CASE WHEN $2 THEN 'queued' ELSE 'failed' END,
                        last_error = $3, run_at = now() + make_interval(secs => $4),
                        finished_at = CASE WHEN $2 THEN NULL ELSE now() END,
                        locked_by = NULL, locked_until = NULL
                  WHERE id = $1 AND status = 'running' AND locked_by = $5",
            )
            .bind(job.id)
            .bind(retry)
            // Errors quote what they choke on: never an address.
            .bind(&described)
            .bind(backoff_secs(job.attempts))
            .bind(worker)
            .execute(db)
            .await?
        }
    };
    Ok(updated.rows_affected() > 0)
}

/// Claim and run one job if available. Returns whether a job ran.
pub async fn run_once(state: &AppState, worker: &str) -> sqlx::Result<bool> {
    let running = &*state.jobs.running;
    let (job, _permit, _place) = {
        // One at a time: a worker that only tries for a permit or a place must
        // not make another one believe that it is taken.
        let mut turns = running.turns.lock().await;
        let (mut permits, full) = state.jobs.reserve();
        let busy = running.at_limit(share(state.config.workers));
        let mut conn = state.db.acquire().await?;
        let claimed = turns.claim(&mut conn, worker, &full, &busy).await?;
        let Some(Claimed { job, caused_by }) = claimed else {
            return Ok(false);
        };
        // Keep only the permit of the claimed job's lane (held until it ends).
        permits.retain(|(lane, _)| lane.kinds.contains(&job.kind.as_str()));
        let turn = (caused_by, job.kind.clone());
        running.change(&turn, |n| *n += 1);
        (job, permits.pop(), Place(running, turn))
    };
    // The worker loop checks for shutdown before claiming, but a claim already
    // under way when SIGTERM arrives can still land. Never *start* a job once
    // shutdown has begun: hand it back untouched for another pod.
    if state.shutdown.is_triggered() {
        release(&state.db, &job, worker, None).await?;
        return Ok(false);
    }
    let outcome = match state.jobs.get(&job.kind) {
        Some(handler) => {
            // Run in its own task so a panicking handler fails the job, not the worker.
            match tokio::spawn(handler(state.clone(), job.clone())).await {
                Ok(res) => res,
                // Its message can quote what it stopped at.
                Err(_) => Err(anyhow::anyhow!("job handler panicked")),
            }
        }
        None => Err(anyhow::anyhow!(
            "no handler registered for job kind {:?}",
            job.kind
        )),
    };
    record_outcome(&state.db, &job, worker, &outcome, &state.shutdown).await?;
    Ok(true)
}

/// Waits between attempts to record a job's outcome while the database is
/// unreachable: 0.5 s, doubling up to 30 s.
fn record_delays() -> impl Iterator<Item = Duration> {
    std::iter::successors(Some(Duration::from_millis(500)), |d| {
        Some((*d * 2).min(Duration::from_secs(30)))
    })
}

/// Record how a job ended. While the database is unreachable the write is
/// retried ([`record_delays`]), so the job is requeued or finished as soon
/// as it is back, rather than staying `running` until its lease expires.
/// It gives up once the lease would have expired anyway (the reaper then
/// requeues the job) or when the pod shuts down.
pub async fn record_outcome(
    db: &PgPool,
    job: &Job,
    worker: &str,
    outcome: &anyhow::Result<Value>,
    shutdown: &crate::coord::shutdown::Shutdown,
) -> sqlx::Result<()> {
    let started = std::time::Instant::now();
    let mut delays = record_delays();
    loop {
        let e = match finish(db, job, worker, outcome).await {
            Ok(true) => return Ok(()),
            Ok(false) => {
                tracing::warn!(job = %job.id, worker, "job outcome dropped: another worker owns the job now");
                return Ok(());
            }
            Err(e) => e,
        };
        let delay = delays.next().unwrap_or(Duration::from_secs(30));
        if started.elapsed() + delay > LEASE || shutdown.is_triggered() {
            return Err(e);
        }
        tracing::warn!(job = %job.id, error = %e, retry_in = ?delay, "could not record the job outcome");
        tokio::time::sleep(delay).await;
    }
}

/// Spawn `n` workers for this pod. Once `state.shutdown` begins, each worker
/// finishes its current job and exits without claiming another; await the
/// returned handles with [`drain`].
pub fn spawn_workers(state: &AppState, n: usize) -> Vec<JoinHandle<()>> {
    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "local".into());
    (0..n)
        .map(|i| {
            let state = state.clone();
            let worker = format!("{host}#{i}");
            tokio::spawn(async move {
                while !state.shutdown.is_triggered() {
                    if i == 0
                        && let Err(e) = reap_expired(&state.db).await
                    {
                        tracing::warn!(error = %e, "job reaper failed");
                    }
                    match run_once(&state, &worker).await {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(e) => tracing::warn!(error = %e, "job worker error"),
                    }
                    tokio::select! {
                        _ = tokio::time::timeout(POLL, WAKE.notified()) => {}
                        () = state.shutdown.triggered() => {}
                    }
                }
            })
        })
        .collect()
}

/// Wait for workers to finish their in-flight jobs. Bound it with a timeout:
/// a job cut off by SIGKILL is re-queued when its lease expires.
pub async fn drain(workers: Vec<JoinHandle<()>>) {
    for worker in workers {
        if let Err(e) = worker.await {
            tracing::warn!(error = %e, "job worker ended abnormally");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long queue of one person holds up nobody, and does not make claiming
    /// slower. What takes their turn is the person and the kind.
    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn people_take_turns_however_much_one_of_them_queued(db: PgPool) {
        let [many, one] = [Uuid::now_v7(), Uuid::now_v7()];
        let queue = async |by: Uuid, kind: &str, n: i32| {
            sqlx::query(
                "INSERT INTO jobs (id, kind, caused_by, run_at)
                 SELECT gen_random_uuid(), $1, $2, now() - interval '1 hour' FROM generate_series(1, $3)",
            )
            .bind(kind)
            .bind(by)
            .bind(n)
            .execute(&db)
            .await
            .expect("queued");
        };
        let next = async |full: &[&str], busy: &[Turn]| {
            let mut tx = db.begin().await.expect("tx");
            let claimed = Turns::default().claim(&mut tx, "w", full, busy).await;
            let claimed = claimed.expect("claim");
            let read: i64 = sqlx::query_scalar(
                "SELECT sum(pg_stat_get_xact_tuples_returned(oid))::bigint FROM pg_class
                  WHERE oid = 'jobs'::regclass
                     OR oid IN (SELECT indexrelid FROM pg_index WHERE indrelid = 'jobs'::regclass)",
            )
            .fetch_one(&mut *tx)
            .await
            .expect("rows read");
            tx.commit().await.expect("commit");
            (claimed.map(|c| (c.caused_by, c.job.kind)), read)
        };
        queue(many, "news", 20).await;
        queue(many, "export", 1).await;
        let (_, few) = next(&[], &[]).await;
        queue(many, "news", 5_000).await;
        let (_, much) = next(&[], &[]).await;
        assert!(
            few > 0 && much < 100,
            "{much} rows, {few} with a short queue"
        );
        // Both kinds had their turn. Someone new is next, however late.
        enqueue_unnamed(&db, "news", serde_json::json!({}), one)
            .await
            .expect("queued");
        let news = |by| Some((by, "news".to_owned()));
        assert_eq!(next(&[], &[]).await.0, news(one));
        assert_eq!(next(&[], &[]).await.0, news(many));
        // Not beyond their share, and not what has no room now.
        queue(one, "news", 1).await;
        let busy = [(many, "news".to_owned())];
        assert_eq!(next(&["news"], &[]).await.0, None);
        assert_eq!(next(&[], &busy).await.0, news(one));
        assert_eq!(next(&[], &busy).await.0, None);
        assert_eq!(next(&[], &[]).await.0, news(many));
    }

    /// With many people a list of them is used for a while. Everyone on it is
    /// served once, and what is not due is not.
    #[sqlx::test(migrator = "crate::db::MIGRATOR")]
    async fn a_list_of_turns_serves_everyone_once(db: PgPool) {
        let [first, second, late] = [1, 2, 3].map(Uuid::from_u128);
        let kind = || "news".to_owned();
        let queue = async |by: Uuid, wait: i32| {
            sqlx::query(
                "INSERT INTO jobs (id, kind, caused_by, run_at)
                 VALUES (gen_random_uuid(), 'news', $1, now() + make_interval(secs => $2))",
            )
            .bind(by)
            .bind(wait)
            .execute(&db)
            .await
            .expect("queued");
        };
        for wait in [-30, -20, 60] {
            queue(first, wait).await;
        }
        queue(second, -10).await;
        let mut conn = db.acquire().await.expect("conn");
        let mut turns = Turns {
            next: waiting(&mut conn).await.expect("turns").into(),
            until: Some(Instant::now() + LEASE),
        };
        queue(late, -40).await;
        let mut served = Vec::new();
        while let Some(c) = turns.claim(&mut conn, "w", &[], &[]).await.expect("claim") {
            served.push(c.caused_by);
        }
        // `late` was not on the first list, and is the first of the next one.
        assert_eq!(served, [first, second, late, first]);
        queue(second, 60).await;
        assert_eq!(waiting(&mut conn).await.expect("turns"), Vec::new());
        queue(second, -1).await;
        assert_eq!(waiting(&mut conn).await.expect("turns"), [(second, kind())]);
    }

    #[test]
    fn the_server_has_no_limit_and_everyone_a_place() {
        let running = Running::default();
        let turn = |by| (Uuid::from_u128(by), "news".to_owned());
        for by in [0, 0, 1] {
            running.change(&turn(by), |n| *n += 1);
        }
        assert_eq!(running.at_limit(1), [turn(1)]);
        assert_eq!(running.at_limit(2), []);
        running.change(&turn(1), |n| *n -= 1);
        assert_eq!(running.at_limit(1), []);
    }

    #[test]
    fn attempts_are_spread_as_documented() {
        let total = |attempts: i32| (1..attempts).map(backoff_secs).sum::<f64>();
        let near = |secs: f64, documented: f64| (secs - documented).abs() < 1.0;
        assert!(near(total(DEFAULT_ATTEMPTS), 50.0));
        assert!(near(total(10) / 60.0, 47.5));
        assert!(near(total(31) / 3600.0, 26.3));
    }

    #[test]
    fn recording_backs_off_to_thirty_seconds() {
        let secs: Vec<f64> = record_delays().take(9).map(|d| d.as_secs_f64()).collect();
        assert_eq!(secs, [0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0, 30.0]);
    }

    #[test]
    fn waiting_counts_are_plural_only_when_more_than_one() {
        assert_eq!(
            others_waiting(1, "export/import"),
            "1 other export/import job"
        );
        assert_eq!(
            others_waiting(2, "export/import"),
            "2 other export/import jobs"
        );
    }

    #[test]
    fn one_person_gets_half_of_the_workers_but_always_one() {
        assert_eq!([1, 2, 3, 8].map(share), [1, 1, 1, 4]);
    }

    #[test]
    fn a_full_lane_excludes_its_kinds_until_a_permit_is_returned() {
        let mut reg = JobRegistry::default();
        reg.limit(&["export", "import"], 1);
        let (permits, full) = reg.reserve();
        assert_eq!(permits.len(), 1);
        assert_eq!(full, Vec::<&str>::new());
        let (none, full_now) = reg.reserve();
        assert_eq!(none.len(), 0);
        assert_eq!(full_now, ["export", "import"]);
        drop(permits);
        assert_eq!(reg.reserve().1, Vec::<&str>::new());
    }

    #[test]
    fn permanent_failures_are_recognised_through_context() {
        let err = anyhow::Error::new(Permanent("bad input".into())).context("import");
        assert!(err.is::<Permanent>());
        assert!(!anyhow::anyhow!("network").is::<Permanent>());
    }
}
