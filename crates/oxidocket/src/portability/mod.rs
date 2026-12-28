// SPDX-License-Identifier: MPL-2.0

//! Data portability: lossless export and import of projects or the whole
//! instance as versioned `.tar.zst` archives (see `docs/export-format.md`),
//! plus importers for Jira exports.
//!
//! Pipeline (memory stays bounded whatever the archive size):
//! * **Export** ([`export`]): a background job streams one consistent
//!   snapshot through the [`codec`] into the chunk table ([`store`]).
//! * **Upload**: the request body is streamed into the chunk table and,
//!   at the same time, read once by the [`analysis`] (format, integrity,
//!   field validation). Jira exports are converted to an archive first
//!   ([`jira`]).
//! * **Dry run** ([`plan`]): the stored analysis plus the instance's current
//!   state: conflicts, user mapping, privileges granted.
//! * **Apply** ([`apply`]): a job streams the archive again into one
//!   transaction.
//! * **Cleanup**: expired archives are deleted by the `portability.cleanup`
//!   job, scheduled whenever an archive is stored.
//!
//! Exports and imports share a per-pod job lane (`OXIDOCKET_PORTABILITY_JOBS`,
//! default 1), so they never occupy every worker; their CPU work runs on
//! blocking threads, never on the async runtime.

pub mod analysis;
mod analysis_pages;
pub mod analysis_spaces;
pub mod apply;
pub mod codec;
#[cfg(test)]
pub(crate) mod examples;
pub mod export;
pub mod format;
mod html;
pub mod jira;
pub(crate) mod layout;
mod lists;
pub(crate) mod look;
pub mod oql;
pub mod plan;
mod plan_spaces;
pub(crate) mod references;
pub mod sealed;
pub mod staged;
pub mod store;
pub mod text;
pub mod write;
mod write_pages;

use std::{
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use serde_json::Value;
use sqlx::{PgPool, Postgres, pool::PoolConnection};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::{
    coord::jobs::{self, Job, JobRegistry, Permanent},
    error::{ApiError, ApiResult},
    state::AppState,
};

pub const EXPORT_JOB: &str = "portability.export";
pub const IMPORT_JOB: &str = "portability.import";
pub const CLEANUP_JOB: &str = "portability.cleanup";

/// Size limits for uploads and archive decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `OXIDOCKET_IMPORT_MAX_BYTES` (default 100 MiB), or [`export_limit`] if
    /// that is more: an instance takes its own exports back. Uploads stream to
    /// the database, so this bounds storage, not memory.
    pub max_upload_bytes: u64,
    /// `OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES` (default 64 GiB): the most
    /// an archive may expand to (bounds work, not memory).
    pub max_uncompressed_bytes: u64,
    /// `OXIDOCKET_IMPORT_MAX_RATIO` (default 200): the most an archive may
    /// expand relative to its compressed size...
    pub max_ratio: u64,
    /// ...once it is larger than this (16 MiB), so tiny archives of empty
    /// files are not flagged. The versions of a page repeat each other, and a
    /// file can be anything: neither counts (`Entity::is_bulk`).
    pub ratio_floor_bytes: u64,
    /// `OXIDOCKET_IMPORT_MAX_RECORDS` (default 20 million): the most records,
    /// apart from history. The check remembers a little of each (bounds memory).
    pub max_records: u64,
    /// `OXIDOCKET_JIRA_MAX_BYTES` (default 32 MiB): largest Jira export.
    /// Jira files are converted in memory (several times their size).
    pub max_jira_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_upload_bytes: 100 << 20,
            max_uncompressed_bytes: 64 << 30,
            max_ratio: 200,
            ratio_floor_bytes: 16 << 20,
            max_records: 20_000_000,
            max_jira_bytes: 32 << 20,
        }
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v.trim().parse().unwrap_or_else(|_| {
            tracing::warn!(%name, value = %v, default, "invalid value; using the default");
            default
        }),
        _ => default,
    }
}

impl Limits {
    pub fn from_env() -> Self {
        let d = Self::default();
        Self {
            max_upload_bytes: env_u64("OXIDOCKET_IMPORT_MAX_BYTES", d.max_upload_bytes)
                .max(export_limit()),
            max_uncompressed_bytes: env_u64(
                "OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES",
                d.max_uncompressed_bytes,
            ),
            max_ratio: env_u64("OXIDOCKET_IMPORT_MAX_RATIO", d.max_ratio),
            ratio_floor_bytes: d.ratio_floor_bytes,
            max_records: env_u64("OXIDOCKET_IMPORT_MAX_RECORDS", d.max_records),
            max_jira_bytes: env_u64("OXIDOCKET_JIRA_MAX_BYTES", d.max_jira_bytes),
        }
    }
}

/// Limits for this process, read once from the environment.
pub static LIMITS: LazyLock<Limits> = LazyLock::new(Limits::from_env);

/// Decoding limits for an archive from `source`. Archives converted from
/// Jira were written by this server from a size-limited file, so the
/// compression-ratio check (meant for foreign archives) does not apply.
pub fn limits_for(source: &str) -> Limits {
    if source.starts_with("jira") {
        Limits {
            max_ratio: u64::MAX,
            ..*LIMITS
        }
    } else {
        *LIMITS
    }
}

/// `OXIDOCKET_EXPORT_RETENTION_HOURS` (default 24): how long finished exports
/// and pending uploads are kept before cleanup deletes them.
pub static RETENTION: LazyLock<Duration> = LazyLock::new(|| {
    Duration::from_secs(env_u64("OXIDOCKET_EXPORT_RETENTION_HOURS", 24).max(1) * 3600)
});

/// `OXIDOCKET_JIRA_CONVERSIONS` (default 1): Jira files converted at once per
/// pod. Each holds several times its size in memory, so others wait.
pub static JIRA_CONVERSIONS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| {
    tokio::sync::Semaphore::new(
        usize::try_from(env_u64("OXIDOCKET_JIRA_CONVERSIONS", 1))
            .unwrap_or(1)
            .max(1),
    )
});

/// `OXIDOCKET_EXPORT_MAX_BYTES` (default 16 GiB): the largest export archive
/// (compressed). Larger exports fail with a clear message.
pub fn export_limit() -> u64 {
    static LIMIT: LazyLock<u64> = LazyLock::new(|| env_u64("OXIDOCKET_EXPORT_MAX_BYTES", 16 << 30));
    *LIMIT
}

/// `OXIDOCKET_UPLOAD_TIMEOUT_SECS` (default 900): how long an upload request
/// may take (other requests keep the 60-second limit).
pub fn upload_timeout() -> Duration {
    static SECS: LazyLock<u64> = LazyLock::new(|| env_u64("OXIDOCKET_UPLOAD_TIMEOUT_SECS", 900));
    Duration::from_secs(*SECS)
}

/// How long the upload of an archive of `size` bytes may take: more than
/// [`upload_timeout`] if it is large, down to 2 MiB in a second.
pub fn archive_timeout(size: u64) -> Duration {
    upload_timeout() + Duration::from_secs(size.min(LIMITS.max_upload_bytes) >> 21)
}

/// `OXIDOCKET_PORTABILITY_JOBS` (default 1): exports and imports run at once
/// per pod.
pub fn lane_size() -> usize {
    usize::try_from(env_u64("OXIDOCKET_PORTABILITY_JOBS", 1))
        .unwrap_or(1)
        .max(1)
}

/// Connections each running export or import may hold at once: an export's
/// snapshot reader and writer, or an import's transaction and the reader of
/// its stored upload, plus the heartbeat that renews the job's lease.
pub const CONNECTIONS_PER_JOB: u32 = 3;

/// The pool exports and imports use, apart from the one serving requests:
/// [`CONNECTIONS_PER_JOB`] per job slot (`OXIDOCKET_PORTABILITY_JOBS`), so
/// jobs never take connections requests need, nor starve each other. It
/// connects lazily: a server that runs no export holds no extra sessions.
pub fn job_pool(db: &PgPool) -> PgPool {
    let slots = u32::try_from(lane_size()).unwrap_or(u32::MAX);
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(slots.saturating_mul(CONNECTIONS_PER_JOB))
        .min_connections(0)
        .acquire_timeout(std::time::Duration::from_secs(30))
        .idle_timeout(std::time::Duration::from_secs(60))
        .connect_lazy_with(db.connect_options().as_ref().clone())
}

/// A pool connection for one export or import that is closed afterwards
/// instead of returned. Its buffers grow to the job's largest rows (a
/// multi-megabyte history value, an 8 MiB batch), and back in the pool it
/// would keep them for good. It counts against the pool's
/// `max_connections` like any other, so jobs never open extra sessions.
/// The job closes it ([`close_job_connection`]); if the job fails, it is
/// closed when dropped.
pub async fn job_connection(db: &PgPool) -> sqlx::Result<PoolConnection<Postgres>> {
    let mut conn = db.acquire().await?;
    conn.close_on_drop();
    Ok(conn)
}

/// Two [`job_connection`]s (an export's snapshot reader and its writer),
/// taken together by one job at a time, so jobs never each hold one while
/// waiting for a second.
pub async fn job_connection_pair(
    db: &PgPool,
) -> sqlx::Result<(PoolConnection<Postgres>, PoolConnection<Postgres>)> {
    static TAKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = TAKING.lock().await;
    Ok((job_connection(db).await?, job_connection(db).await?))
}

/// Close a [`job_connection`] (politely; it is gone either way).
pub async fn close_job_connection(conn: PoolConnection<Postgres>) {
    if let Err(e) = conn.close().await {
        tracing::debug!(error = %e, "closing a portability job connection");
    }
}

/// Map codec I/O errors: the export size cap is the caller's problem (409),
/// anything else is ours.
pub fn io_err(e: std::io::Error) -> ApiError {
    let msg = e.to_string();
    if msg.contains("export limit") {
        ApiError::conflict(msg)
    } else {
        ApiError::Internal(e.into())
    }
}

/// Run CPU-bound work on a blocking thread, off the async runtime.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::Internal(e.into()))?
}

/// Reports job progress and renews the job's lease every few seconds while
/// work runs, so long imports and exports are never re-queued as dead.
pub struct Heartbeat {
    progress: Arc<AtomicU32>,
    task: Option<JoinHandle<()>>,
}

impl Heartbeat {
    pub fn start(db: PgPool, job: Uuid) -> Self {
        let progress = Arc::new(AtomicU32::new(0f32.to_bits()));
        let shared = progress.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            loop {
                tick.tick().await;
                let p = f32::from_bits(shared.load(Ordering::Relaxed));
                if let Err(e) = jobs::set_progress(&db, job, p).await {
                    tracing::warn!(error = %e, %job, "could not report job progress");
                }
            }
        });
        Self {
            progress,
            task: Some(task),
        }
    }

    /// A heartbeat that reports nowhere (direct calls, tests).
    pub fn none() -> Self {
        Self {
            progress: Arc::new(AtomicU32::new(0)),
            task: None,
        }
    }

    pub fn set(&self, p: f32) {
        self.progress
            .store(p.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

/// Job failures from bad input or conflicts are permanent (no retries). The job
/// and the log keep the text: it has nothing that the database quotes.
pub fn job_error(e: ApiError) -> anyhow::Error {
    if !transient(&e) {
        return Permanent(match &e {
            // (Nor what a panic was about.)
            ApiError::Internal(err)
                if err.is::<sqlx::Error>() || err.is::<tokio::task::JoinError>() =>
            {
                apply::internal_words(err)
            }
            other => apply::describe(other),
        })
        .into();
    }
    match e {
        ApiError::Internal(err) => err,
        other => anyhow::anyhow!(apply::describe(&other)),
    }
}

/// Whether a job that failed with `e` may succeed later, so the queue
/// retries it with backoff: the database was busy (pool exhausted:
/// `Overloaded`) or unreachable, the connection was lost, the server is
/// shutting down, or a deadlock, serialization or resource error. Invalid
/// data and conflicts are permanent.
pub fn transient(e: &ApiError) -> bool {
    match e {
        ApiError::Overloaded => true,
        ApiError::Internal(e) => match e.downcast_ref::<sqlx::Error>() {
            Some(sqlx::Error::Database(db)) => db.code().is_some_and(|c| {
                ["08", "40", "53", "57", "58"]
                    .iter()
                    .any(|class| c.starts_with(class))
            }),
            Some(_) => true,
            None => e.is::<std::io::Error>(),
        },
        _ => false,
    }
}

async fn run_export_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let req: export::ExportJob = serde_json::from_value(job.payload.clone())?;
    let requester = job
        .created_by
        .ok_or_else(|| Permanent("the requesting user no longer exists".into()))?;
    let beat = Heartbeat::start(state.portability_db.clone(), job.id);
    export::run(&state, job.id, requester, &req, &beat)
        .await
        .map_err(job_error)
}

/// Register the portability job handlers and their lane.
pub fn register_jobs(reg: &mut JobRegistry) {
    reg.register(EXPORT_JOB, run_export_job)
        .register(IMPORT_JOB, apply::run_job)
        .register(CLEANUP_JOB, store::run_cleanup_job)
        .limit(&[EXPORT_JOB, IMPORT_JOB], lane_size());
}
