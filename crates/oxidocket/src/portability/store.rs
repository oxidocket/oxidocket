//! Archive storage in Postgres: one `portability_archives` row plus 1 MiB
//! `bytea` chunks, so any pod can serve or import any archive. Archives are
//! written and read chunk by chunk; nothing holds a whole archive in memory.
//! Expired archives are deleted by the cleanup job.

use std::io::{self, Read};

use axum::body::Bytes;
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::{CLEANUP_JOB, codec::CHUNK, format::ScopeKind};
use crate::{coord::jobs::Job, crypto::SecretKey, error::ApiResult, state::AppState};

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
    pub project_ids: Vec<Uuid>,
    pub created_by: Uuid,
    pub filename: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub analysis: Option<Value>,
    pub apply_job_id: Option<Uuid>,
    pub failure: Option<Value>,
    pub applied_at: Option<DateTime<Utc>>,
    pub result: Option<Value>,
}

impl StoredArchive {
    pub fn scope_kind(&self) -> ScopeKind {
        ScopeKind::parse(&self.scope)
    }
}

const COLUMNS: &str = "id, kind, scope, source, project_ids, created_by, filename, size_bytes, \
                       sha256, created_at, expires_at, analysis, apply_job_id, failure, applied_at, result";

pub struct NewArchive<'a> {
    pub id: Uuid,
    pub kind: &'a str,
    pub scope: ScopeKind,
    pub source: &'a str,
    pub project_ids: Vec<Uuid>,
    pub created_by: Uuid,
    pub filename: String,
}

/// Start an archive (replacing any partial copy with the same id, so retried
/// jobs are idempotent). Add chunks with [`put_chunk`], then [`complete`].
pub async fn create(conn: &mut PgConnection, new: NewArchive<'_>) -> ApiResult<()> {
    let expires_at = Utc::now()
        + chrono::Duration::from_std(*super::RETENTION).unwrap_or(chrono::Duration::hours(24));
    sqlx::query("DELETE FROM portability_archives WHERE id = $1")
        .bind(new.id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO portability_archives
                (id, kind, scope, source, project_ids, created_by, filename, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(new.id)
    .bind(new.kind)
    .bind(new.scope.as_str())
    .bind(new.source)
    .bind(&new.project_ids)
    .bind(new.created_by)
    .bind(&new.filename)
    .bind(expires_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Archives hold personal data (an instance export carries every email
/// address), so each chunk is sealed before it is stored. The associated data
/// names the table, column, archive and position: chunks cannot be swapped,
/// reordered or moved to another archive. Downloads return the original bytes.
fn chunk_aad(archive_id: Uuid, seq: i32) -> Vec<u8> {
    let mut aad = b"portability_chunks.data:".to_vec();
    aad.extend_from_slice(archive_id.as_bytes());
    aad.extend_from_slice(&seq.to_be_bytes());
    aad
}

/// The ids of archives that are **not** sealed: some chunk does not start with
/// the version byte 1 (a plain archive from before the encryption is zstd,
/// whose first byte is never 1, but its later chunks start with any byte, one
/// in 256 with 1). An archive is sealed only if every chunk is. The one
/// definition, used by the purge and by the key probe.
pub const UNSEALED_ARCHIVE_IDS: &str = "SELECT archive_id FROM portability_chunks
      WHERE substring(data FROM 1 FOR 1) <> '\x01'::bytea";

/// Open a stored chunk of `archive_id` at position `seq`.
pub fn open_chunk(
    key: &SecretKey,
    archive_id: Uuid,
    seq: i32,
    sealed: &[u8],
) -> Result<Vec<u8>, crate::crypto::SecretError> {
    key.open(&chunk_aad(archive_id, seq), sealed)
}

pub async fn put_chunk(
    conn: &mut PgConnection,
    key: &SecretKey,
    id: Uuid,
    seq: i32,
    data: &[u8],
) -> ApiResult<()> {
    let sealed = key.seal(&chunk_aad(id, seq), data);
    sqlx::query("INSERT INTO portability_chunks (archive_id, seq, data) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(seq)
        .bind(sealed)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Record the final size and hash and schedule the archive's cleanup.
pub async fn complete(
    conn: &mut PgConnection,
    id: Uuid,
    size: u64,
    sha256: &str,
) -> ApiResult<StoredArchive> {
    let stored: StoredArchive = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE portability_archives SET size_bytes = $2, sha256 = $3 WHERE id = $1 RETURNING {COLUMNS}"
    )))
    .bind(id)
    .bind(i64::try_from(size).unwrap_or(i64::MAX))
    .bind(sha256)
    .fetch_one(&mut *conn)
    .await?;
    schedule_cleanup(conn, stored.expires_at).await?;
    Ok(stored)
}

/// Store a small in-memory archive in one go.
pub async fn save(
    conn: &mut PgConnection,
    key: &SecretKey,
    new: NewArchive<'_>,
    bytes: &[u8],
) -> ApiResult<StoredArchive> {
    let id = new.id;
    create(conn, new).await?;
    for (seq, chunk) in (0i32..).zip(bytes.chunks(CHUNK)) {
        put_chunk(conn, key, id, seq, chunk).await?;
    }
    complete(
        conn,
        id,
        bytes.len() as u64,
        &super::codec::sha256_hex(bytes),
    )
    .await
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

async fn chunk(db: &PgPool, key: &SecretKey, id: Uuid, seq: i32) -> sqlx::Result<Option<Vec<u8>>> {
    let sealed: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT data FROM portability_chunks WHERE archive_id = $1 AND seq = $2",
    )
    .bind(id)
    .bind(seq)
    .fetch_optional(db)
    .await?;
    sealed
        .map(|s| open_chunk(key, id, seq, &s))
        .transpose()
        .map_err(|e| sqlx::Error::Decode(Box::new(e)))
}

/// Whether the first chunk of an archive opens. Checked before a download
/// starts: once the headers are out, a failure can only be a broken body. An
/// archive an older pod staged unsealed (or sealed under another key) is a
/// 409 with what to do, not a 200 with nothing in it.
pub async fn ensure_readable(db: &PgPool, key: &SecretKey, id: Uuid) -> ApiResult<()> {
    match chunk(db, key, id, 0).await {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Decode(_)) => Err(crate::error::ApiError::conflict(
            "this archive cannot be read any more (it was stored before archives were \
             encrypted, or under another key): export it again",
        )),
        Err(e) => Err(e.into()),
    }
}

/// Stream an archive chunk by chunk (downloads hold one chunk at a time).
pub fn stream(
    db: PgPool,
    key: SecretKey,
    id: Uuid,
) -> impl Stream<Item = Result<Bytes, sqlx::Error>> {
    futures_util::stream::try_unfold(0i32, move |seq| {
        let (db, key) = (db.clone(), key.clone());
        async move {
            Ok(chunk(&db, &key, id, seq)
                .await?
                .map(|d| (Bytes::from(d), seq + 1)))
        }
    })
}

/// A blocking [`Read`] over a stored archive, for codec threads. Create it on
/// the async runtime, use it from `spawn_blocking`.
pub struct ChunkReader {
    runtime: tokio::runtime::Handle,
    db: PgPool,
    key: SecretKey,
    /// The database error that stopped reading, if one did (the codec only
    /// passes a message on).
    cause: ReadCause,
    id: Uuid,
    seq: i32,
    buf: Vec<u8>,
    pos: usize,
}

/// Where a [`ChunkReader`] leaves the database error that stopped it.
pub type ReadCause = std::sync::Arc<std::sync::Mutex<Option<sqlx::Error>>>;

impl ChunkReader {
    pub fn new(db: PgPool, key: SecretKey, id: Uuid) -> Self {
        Self {
            runtime: tokio::runtime::Handle::current(),
            db,
            key,
            cause: ReadCause::default(),
            id,
            seq: 0,
            buf: Vec::new(),
            pos: 0,
        }
    }

    /// The database error that stopped reading, once reading has stopped.
    pub fn cause(&self) -> ReadCause {
        self.cause.clone()
    }
}

impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.buf.len() {
            let next = self
                .runtime
                .block_on(chunk(&self.db, &self.key, self.id, self.seq))
                .map_err(|e| {
                    let error = io::Error::other(e.to_string());
                    if let Ok(mut cause) = self.cause.lock() {
                        *cause = Some(e);
                    }
                    error
                })?;
            let Some(next) = next else { return Ok(0) };
            self.buf = next;
            self.pos = 0;
            self.seq += 1;
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// A blocking [`Read`] fed from async code through a bounded channel (an
/// upload being received). Ends when the sender is dropped.
pub struct ChannelReader {
    rx: tokio::sync::mpsc::Receiver<Bytes>,
    buf: Bytes,
}

impl ChannelReader {
    pub fn new(rx: tokio::sync::mpsc::Receiver<Bytes>) -> Self {
        Self {
            rx,
            buf: Bytes::new(),
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.buf.is_empty() {
            match self.rx.blocking_recv() {
                Some(b) => self.buf = b,
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len());
        out[..n].copy_from_slice(&self.buf.split_to(n));
        Ok(n)
    }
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
