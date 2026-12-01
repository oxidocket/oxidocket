//! Archive storage in Postgres: one `portability_archives` row plus 1 MiB
//! `bytea` chunks, so any pod can serve or import any archive. Expired
//! archives are deleted by the cleanup job.

use axum::body::Bytes;
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::{CLEANUP_JOB, format::ScopeKind};
use crate::{coord::jobs::Job, error::ApiResult, state::AppState};

const CHUNK: usize = 1 << 20;

/// Metadata of a stored archive.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StoredArchive {
    pub id: Uuid,
    /// `export` | `upload`
    pub kind: String,
    /// `project` | `instance`
    pub scope: String,
    /// `oxidocket` | `jira_json` | `jira_csv`
    pub source: String,
    pub project_id: Option<Uuid>,
    pub created_by: Uuid,
    pub filename: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub apply_job_id: Option<Uuid>,
    pub applied_at: Option<DateTime<Utc>>,
    pub result: Option<Value>,
}

const COLUMNS: &str = "id, kind, scope, source, project_id, created_by, filename, size_bytes, \
                       sha256, created_at, expires_at, apply_job_id, applied_at, result";

pub struct NewArchive<'a> {
    pub id: Uuid,
    pub kind: &'a str,
    pub scope: ScopeKind,
    pub source: &'a str,
    pub project_id: Option<Uuid>,
    pub created_by: Uuid,
    pub filename: String,
}

/// Store an archive (replacing any partial copy with the same id, so retried
/// jobs are idempotent) and schedule its cleanup.
pub async fn save(
    conn: &mut PgConnection,
    new: NewArchive<'_>,
    bytes: &[u8],
) -> ApiResult<StoredArchive> {
    let expires_at = Utc::now()
        + chrono::Duration::from_std(*super::RETENTION).unwrap_or(chrono::Duration::hours(24));
    sqlx::query("DELETE FROM portability_archives WHERE id = $1")
        .bind(new.id)
        .execute(&mut *conn)
        .await?;
    let stored: StoredArchive = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO portability_archives
                (id, kind, scope, source, project_id, created_by, filename, size_bytes, sha256, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
      RETURNING {COLUMNS}"
    )))
    .bind(new.id)
    .bind(new.kind)
    .bind(new.scope.as_str())
    .bind(new.source)
    .bind(new.project_id)
    .bind(new.created_by)
    .bind(&new.filename)
    .bind(i64::try_from(bytes.len()).unwrap_or(i64::MAX))
    .bind(super::archive::sha256_hex(bytes))
    .bind(expires_at)
    .fetch_one(&mut *conn)
    .await?;
    for (seq, chunk) in (0i32..).zip(bytes.chunks(CHUNK)) {
        sqlx::query("INSERT INTO portability_chunks (archive_id, seq, data) VALUES ($1, $2, $3)")
            .bind(new.id)
            .bind(seq)
            .bind(chunk)
            .execute(&mut *conn)
            .await?;
    }
    schedule_cleanup(conn, expires_at).await?;
    Ok(stored)
}

pub async fn get<'e>(db: impl PgExecutor<'e>, id: Uuid) -> ApiResult<Option<StoredArchive>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM portability_archives WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?)
}

/// Lock an archive row for the rest of the transaction.
pub async fn lock(conn: &mut PgConnection, id: Uuid) -> ApiResult<Option<StoredArchive>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM portability_archives WHERE id = $1 FOR UPDATE"
    )))
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// The whole archive in memory (imports parse it at once; bounded by the
/// upload limit).
pub async fn load<'e>(db: impl PgExecutor<'e>, id: Uuid) -> ApiResult<Vec<u8>> {
    let chunks: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT data FROM portability_chunks WHERE archive_id = $1 ORDER BY seq",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    Ok(chunks.concat())
}

/// Stream an archive chunk by chunk (downloads hold one chunk at a time).
pub fn stream(db: PgPool, id: Uuid) -> impl Stream<Item = Result<Bytes, sqlx::Error>> {
    futures_util::stream::try_unfold(0i32, move |seq| {
        let db = db.clone();
        async move {
            let data: Option<Vec<u8>> = sqlx::query_scalar(
                "SELECT data FROM portability_chunks WHERE archive_id = $1 AND seq = $2",
            )
            .bind(id)
            .bind(seq)
            .fetch_optional(&db)
            .await?;
            Ok(data.map(|d| (Bytes::from(d), seq + 1)))
        }
    })
}

pub async fn delete<'e>(db: impl PgExecutor<'e>, id: Uuid) -> ApiResult<bool> {
    Ok(
        sqlx::query("DELETE FROM portability_archives WHERE id = $1")
            .bind(id)
            .execute(db)
            .await?
            .rows_affected()
            == 1,
    )
}

/// Queue a cleanup run shortly after `at`, unless one is already due then.
async fn schedule_cleanup(conn: &mut PgConnection, at: DateTime<Utc>) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO jobs (id, kind, payload, run_at)
         SELECT $1, $2, '{}'::jsonb, $3 + interval '1 minute'
          WHERE NOT EXISTS (SELECT 1 FROM jobs WHERE kind = $2 AND status = 'queued'
                               AND run_at BETWEEN $3 AND $3 + interval '1 hour')",
    )
    .bind(Uuid::now_v7())
    .bind(CLEANUP_JOB)
    .bind(at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Delete every expired archive (chunks cascade). Returns how many.
pub async fn cleanup(db: &PgPool) -> ApiResult<u64> {
    Ok(
        sqlx::query("DELETE FROM portability_archives WHERE expires_at <= now()")
            .execute(db)
            .await?
            .rows_affected(),
    )
}

pub async fn run_cleanup_job(state: AppState, _job: Job) -> anyhow::Result<Value> {
    let deleted = cleanup(&state.db).await.map_err(anyhow::Error::from)?;
    Ok(json!({ "deleted": deleted }))
}
