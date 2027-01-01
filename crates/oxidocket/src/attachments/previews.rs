// SPDX-License-Identifier: MPL-2.0

//! Previews: what the viewer draws for a file, always a PDF. A PDF is its own
//! preview. Documents, spreadsheets and presentations are converted, if there
//! is a [`converter`](crate::converter).
//!
//! * A conversion starts when somebody asks for the preview ([`request`]), not
//!   on upload: most files are never looked at here, and each conversion lets a
//!   program with a long history of holes read a file from someone.
//! * The result is stored sealed. It belongs to the content of the file:
//!   copies share it, and it goes with the last of them. It does not count in
//!   the quota of the project: people did not put it there, and it can be made
//!   again. Previews that nobody opened for [`KEPT_DAYS`] days are deleted.
//! * Whoever can read a file can read its preview: callers check that first.
//! * The rows are the queue ([`JOB`] takes the next one, not a certain one).
//!   The converter gets [`parallel`](converter::Converter::parallel) documents
//!   at once, for all pods together. People take turns, so nobody waits for all
//!   the files of someone else.
//! * What fails because of the document stays failed. If the converter breaks
//!   it is tried [`ATTEMPTS`] times. An attempt counts before it begins, so a
//!   document that kills the server itself is not tried again after
//!   [`CRASHES`], unless somebody asks a day later, once. If it is away nothing is tried again until
//!   somebody asks, after `retry_at`.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    media,
    store::{self, Attachment},
};
use crate::{
    admin::settings::{self, Settings},
    chunks::{CHUNK, ChunkTable, Turns},
    converter::{self, Converter, Document, Failure, Pdf, Safety},
    coord::{
        events::{self, Event},
        jobs::{self, Job},
    },
    crypto::SecretKey,
    error::ApiResult,
    state::AppState,
};

pub const JOB: &str = "attachments.convert";
/// Days a preview is kept after somebody opened it.
pub const KEPT_DAYS: i32 = 30;
/// How often a document may break the converter.
const ATTEMPTS: i32 = 3;
/// How many attempts a document has if the worker did not come back. It may
/// take this server down, not only the converter. Or the document is fine, and
/// the server was stopped: so one more is possible, if somebody asks after
/// [`CRASH_RETRY`].
const CRASHES: i32 = 2;
const CRASH_RETRY: Duration = Duration::from_hours(24);
/// How long after the converter was away somebody can ask again.
const RETRY: Duration = Duration::from_mins(1);
/// Longer than a conversion with what comes before (rebuilding, and finding a
/// free converter) and after: then the worker is dead.
const SLACK: Duration = Duration::from_secs(90);

const CHUNKS: ChunkTable = ChunkTable {
    table: "attachment_preview_chunks",
    owner: "content_id",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreviewState {
    /// Files of this type have no preview.
    None,
    /// It could be converted, but this instance does not do that, or not for
    /// this type.
    NoConverter,
    /// The file is larger than what is converted.
    TooLarge,
    /// It can be converted: ask for it.
    Available,
    Waiting,
    Converting,
    /// `content_url` has the PDF.
    Ready,
    /// See `reason`.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case", type_name = "text")]
pub enum PreviewFailure {
    /// Damaged, protected by a password, or not what it seems.
    Unreadable,
    /// It took too long.
    Timeout,
    /// It needs too much memory.
    OutOfMemory,
    /// The PDF would be too large.
    ResultTooLarge,
    /// The converter did not answer, or the server stopped twice during the
    /// conversion. Ask again after `retry_at`.
    Unavailable,
}

/// The preview of an attachment.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Preview {
    pub state: PreviewState,
    /// Only with `failed`. All but `unavailable` are final.
    pub reason: Option<PreviewFailure>,
    /// Only with `ready`: where the PDF is.
    pub content_url: Option<String>,
    /// Only with `ready`.
    pub size_bytes: Option<i64>,
    /// The document has more than 200 pages, and the preview only the first.
    pub truncated: bool,
    /// The preview lacks something that people would see in the document, such
    /// as a chart, a form field or a control.
    pub incomplete: bool,
    /// Only with `unavailable`: when it can be asked for again.
    pub retry_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    pub sha256: String,
}

impl Preview {
    pub(crate) fn plain(state: PreviewState) -> Self {
        Self {
            state,
            reason: None,
            content_url: None,
            size_bytes: None,
            truncated: false,
            incomplete: false,
            retry_at: None,
            sha256: String::new(),
        }
    }

    /// For `unavailable` the database looks at the time.
    fn can_be_requested(&self) -> bool {
        self.state == PreviewState::Available || self.reason == Some(PreviewFailure::Unavailable)
    }
}

/// Which documents are converted now.
#[derive(Clone, Copy)]
struct Allowed {
    any: bool,
    /// Also the types that are sent as they are.
    all: bool,
}

impl Allowed {
    fn new(converter: Option<&Converter>, settings: &Settings) -> Self {
        let there = converter.is_some();
        Self {
            any: there && settings.office_previews_enabled,
            all: there && settings.unsafe_previews(),
        }
    }

    fn allows(self, safety: Safety) -> bool {
        match safety {
            Safety::Rebuilt => self.any,
            Safety::Unsafe => self.all,
        }
    }
}

async fn allowed(state: &AppState) -> ApiResult<Allowed> {
    let current = settings::current(state).await?;
    Ok(Allowed::new(
        state.config.converter.as_ref(),
        &current.settings,
    ))
}

#[derive(sqlx::FromRow)]
struct Row {
    state: String,
    reason: Option<PreviewFailure>,
    retry_at: Option<DateTime<Utc>>,
    size_bytes: i64,
    sha256: String,
    truncated: bool,
    incomplete: bool,
}

/// The preview of `file`, which the caller may read.
pub async fn of(state: &AppState, file: &Attachment) -> ApiResult<Preview> {
    if file.media_type == media::PDF {
        return Ok(Preview {
            content_url: Some(file.content_url.clone()),
            size_bytes: Some(file.size_bytes),
            sha256: file.sha256.clone(),
            ..Preview::plain(PreviewState::Ready)
        });
    }
    let Some(safety) = converter::safety(&file.media_type) else {
        return Ok(Preview::plain(PreviewState::None));
    };
    if !allowed(state).await?.allows(safety) {
        return Ok(Preview::plain(PreviewState::NoConverter));
    }
    if file.size_bytes.unsigned_abs() > converter::MAX_SOURCE {
        return Ok(Preview::plain(PreviewState::TooLarge));
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT state, reason, retry_at, size_bytes, sha256, truncated, incomplete
           FROM attachment_previews WHERE content_id = $1",
    )
    .bind(file.content_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(row) = row else {
        return Ok(Preview::plain(PreviewState::Available));
    };
    Ok(match (row.state.as_str(), row.reason) {
        ("waiting", _) => Preview::plain(PreviewState::Waiting),
        ("converting", _) => Preview::plain(PreviewState::Converting),
        ("ready", _) => Preview {
            content_url: Some(format!("{}{}/preview/content", super::PATH, file.id)),
            size_bytes: Some(row.size_bytes),
            truncated: row.truncated,
            incomplete: row.incomplete,
            sha256: row.sha256,
            ..Preview::plain(PreviewState::Ready)
        },
        (_, reason) => Preview {
            reason,
            retry_at: row.retry_at,
            ..Preview::plain(PreviewState::Failed)
        },
    })
}

/// Ask for the preview of `file`, which the caller may read. Changes nothing
/// if it is there, on its way, or cannot be made.
pub async fn request(state: &AppState, user: Uuid, file: &Attachment) -> ApiResult<Preview> {
    let now = of(state, file).await?;
    if !now.can_be_requested() {
        return Ok(now);
    }
    let mut tx = state.db.begin().await?;
    // The file can be deleted at this moment: then there is nothing to add.
    // Whoever asked first stays the one whose turn it takes.
    let added = sqlx::query(
        "INSERT INTO attachment_previews AS p (content_id, requested_by)
         SELECT id, $2 FROM attachment_contents WHERE id = $1 FOR KEY SHARE
         ON CONFLICT (content_id) DO UPDATE
                SET state = 'waiting', reason = NULL, retry_at = NULL, requested_at = now()
              WHERE p.state = 'failed' AND p.reason = 'unavailable' AND p.retry_at <= now()",
    )
    .bind(file.content_id)
    .bind(user)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if added > 0 {
        // Who looks at which file is not for the administrators' list of jobs.
        jobs::enqueue_unnamed(&mut *tx, JOB, json!({}), user).await?;
        announce(&mut tx, file.content_id, PreviewState::Waiting, None).await?;
    }
    tx.commit().await?;
    of(state, file).await
}

/// Tell those who look at a file with this content.
async fn announce(
    conn: &mut PgConnection,
    content: Uuid,
    state: PreviewState,
    reason: Option<PreviewFailure>,
) -> sqlx::Result<()> {
    let files: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM attachments WHERE content_id = $1 AND state = 'ready'")
            .bind(content)
            .fetch_all(&mut *conn)
            .await?;
    let events: Vec<Event> = files
        .iter()
        .map(|id| {
            Event::new(
                format!("attachment:{id}"),
                "attachment.preview",
                json!({ "attachment_id": id, "state": state, "reason": reason }),
            )
        })
        .collect();
    events::notify(conn, &events).await
}

/// The bytes `range` of a preview that is ready.
pub fn stream(
    db: PgPool,
    key: SecretKey,
    content: Uuid,
    range: std::ops::Range<u64>,
    turns: Turns,
) -> impl futures_util::Stream<Item = sqlx::Result<axum::body::Bytes>> {
    CHUNKS.stream_in_turns(db, key, content, range, turns)
}

/// Somebody opened the preview. Written once a day at most.
pub async fn touch(db: &PgPool, content: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE attachment_previews SET last_used_at = now()
          WHERE content_id = $1 AND last_used_at < now() - interval '1 day'",
    )
    .bind(content)
    .execute(db)
    .await?;
    Ok(())
}

/// A document to convert now.
#[derive(sqlx::FromRow)]
struct Claimed {
    content_id: Uuid,
    claim: Uuid,
}

/// Take the next document, unless the converter has enough to do: the oldest
/// request of the person whose last turn was the longest ago.
async fn claim(db: &PgPool, converter: &Converter) -> sqlx::Result<Option<Claimed>> {
    let mut tx = db.begin().await?;
    // One at a time, on all pods: or two could take the last free place.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(JOB)
        .execute(&mut *tx)
        .await?;
    let busy: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM attachment_previews WHERE state = 'converting' AND lease_until > now()",
    )
    .fetch_one(&mut *tx)
    .await?;
    if busy >= i64::from(converter.parallel) {
        return Ok(None);
    }
    let claimed: Option<Claimed> = sqlx::query_as(
        "UPDATE attachment_previews SET state = 'converting', started_at = now(),
                attempts = attempts + 1, claim = $1,
                lease_until = now() + make_interval(secs => $2)
          WHERE state = 'waiting' AND content_id = (
              SELECT content_id
                FROM (SELECT DISTINCT ON (requested_by) requested_by, requested_at, content_id
                        FROM attachment_previews WHERE state = 'waiting'
                       ORDER BY requested_by, requested_at, content_id) first
               ORDER BY (SELECT max(started_at) FROM attachment_previews p
                          WHERE p.requested_by = first.requested_by) NULLS FIRST,
                        requested_at, content_id
               LIMIT 1)
          RETURNING content_id, claim",
    )
    .bind(Uuid::now_v7())
    .bind((converter.timeout + SLACK).as_secs_f64())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(it) = &claimed {
        announce(&mut tx, it.content_id, PreviewState::Converting, None).await?;
    }
    tx.commit().await?;
    Ok(claimed)
}

enum Outcome {
    Ready {
        pdf: Pdf,
        /// See [`Document::incomplete`].
        incomplete: bool,
    },
    Failed(PreviewFailure),
    /// Such files were switched off while it waited.
    NotAllowed,
    /// Try again later; whether that counts as an attempt.
    Again {
        counts: bool,
    },
}

impl Outcome {
    fn label(&self) -> &'static str {
        match self {
            Self::Ready { .. } => "ready",
            Self::Failed(PreviewFailure::Unreadable) => "unreadable",
            Self::Failed(PreviewFailure::Timeout) => "timeout",
            Self::Failed(PreviewFailure::OutOfMemory) => "out_of_memory",
            Self::Failed(PreviewFailure::ResultTooLarge) => "result_too_large",
            Self::Failed(PreviewFailure::Unavailable) => "unavailable",
            Self::NotAllowed => "not_allowed",
            Self::Again { counts: true } => "broken",
            Self::Again { counts: false } => "interrupted",
        }
    }
}

/// Read the document and have it converted.
async fn convert(state: &AppState, converter: &Converter, content: Uuid) -> ApiResult<Outcome> {
    // All files with this content have the same type: it comes from the content.
    let media_type: Option<String> =
        sqlx::query_scalar("SELECT media_type FROM attachments WHERE content_id = $1 LIMIT 1")
            .bind(content)
            .fetch_optional(&state.db)
            .await?;
    let media_type = media_type.unwrap_or_default();
    let allowed = allowed(state).await?;
    if !converter::safety(&media_type).is_some_and(|safety| allowed.allows(safety)) {
        return Ok(Outcome::NotAllowed);
    }
    // All at once: growing it would take half as much again.
    let size: i64 = sqlx::query_scalar(
        "SELECT coalesce(max(size_bytes), 0) FROM attachments WHERE content_id = $1",
    )
    .bind(content)
    .fetch_one(&state.db)
    .await?;
    let size = usize::try_from(size.unsigned_abs().min(converter::MAX_SOURCE)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(size);
    for seq in 0.. {
        let chunk = store::CHUNKS
            .get(&state.db, &state.config.secret_key, content, seq)
            .await?;
        let Some(chunk) = chunk else { break };
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > converter::MAX_SOURCE {
            return Ok(Outcome::Failed(PreviewFailure::Unreadable));
        }
        if chunk.len() < CHUNK {
            break;
        }
    }
    let ready = tokio::task::spawn_blocking(move || Document::new(&media_type, bytes)).await;
    let conversion = async {
        let document = ready.map_err(|_| Failure::Unreadable)??;
        let incomplete = document.incomplete;
        let pdf = converter.convert(document).await?;
        Ok((pdf, incomplete))
    };
    let result = tokio::select! {
        result = conversion => result,
        () = state.shutdown.triggered() => return Ok(Outcome::Again { counts: false }),
    };
    Ok(match result {
        Ok((pdf, incomplete)) => Outcome::Ready { pdf, incomplete },
        Err(Failure::Unreadable) => Outcome::Failed(PreviewFailure::Unreadable),
        Err(Failure::Timeout) => Outcome::Failed(PreviewFailure::Timeout),
        Err(Failure::OutOfMemory) => Outcome::Failed(PreviewFailure::OutOfMemory),
        Err(Failure::ResultTooLarge) => Outcome::Failed(PreviewFailure::ResultTooLarge),
        Err(Failure::Unavailable) => Outcome::Failed(PreviewFailure::Unavailable),
        Err(Failure::Broken) => Outcome::Again { counts: true },
    })
}

/// Store the outcome, unless the file is gone or another worker took over.
async fn finish(state: &AppState, it: &Claimed, outcome: Outcome) -> sqlx::Result<()> {
    let mut tx = state.db.begin().await?;
    let attempts: Option<i32> = sqlx::query_scalar(
        "SELECT attempts FROM attachment_previews WHERE content_id = $1 AND claim = $2 FOR UPDATE",
    )
    .bind(it.content_id)
    .bind(it.claim)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(attempts) = attempts else {
        return Ok(());
    };
    let outcome = match outcome {
        Outcome::Again { counts: true } if attempts >= ATTEMPTS => {
            Outcome::Failed(PreviewFailure::Unreadable)
        }
        other => other,
    };
    let (now, reason) = match outcome {
        Outcome::Ready { pdf, incomplete } => {
            for (seq, chunk) in (0..).zip(pdf.bytes.chunks(CHUNK)) {
                CHUNKS
                    .put(
                        &mut *tx,
                        &state.config.secret_key,
                        it.content_id,
                        seq,
                        chunk,
                    )
                    .await?;
            }
            sqlx::query(
                "UPDATE attachment_previews
                    SET state = 'ready', claim = NULL, lease_until = NULL, last_used_at = now(),
                        size_bytes = $2, sha256 = $3, truncated = $4,
                        incomplete = $5
                  WHERE content_id = $1",
            )
            .bind(it.content_id)
            .bind(i64::try_from(pdf.bytes.len()).unwrap_or(i64::MAX))
            .bind(hex::encode(Sha256::digest(&pdf.bytes)))
            .bind(pdf.truncated)
            .bind(incomplete)
            .execute(&mut *tx)
            .await?;
            (PreviewState::Ready, None)
        }
        Outcome::Failed(reason) => {
            // That the converter is away says nothing about the document.
            let away = reason == PreviewFailure::Unavailable;
            sqlx::query(
                "UPDATE attachment_previews
                    SET state = 'failed', reason = $2, claim = NULL, lease_until = NULL,
                        attempts = attempts - $3::int,
                        retry_at = CASE WHEN $3::int = 1 THEN now() + make_interval(secs => $4) END
                  WHERE content_id = $1",
            )
            .bind(it.content_id)
            .bind(reason)
            .bind(i32::from(away))
            .bind(RETRY.as_secs_f64())
            .execute(&mut *tx)
            .await?;
            (PreviewState::Failed, Some(reason))
        }
        // As if nobody had asked.
        Outcome::NotAllowed => {
            sqlx::query("DELETE FROM attachment_previews WHERE content_id = $1")
                .bind(it.content_id)
                .execute(&mut *tx)
                .await?;
            (PreviewState::NoConverter, None)
        }
        Outcome::Again { counts } => {
            sqlx::query(
                "UPDATE attachment_previews
                    SET state = 'waiting', claim = NULL, lease_until = NULL,
                        attempts = attempts - $2::int
                  WHERE content_id = $1",
            )
            .bind(it.content_id)
            .bind(i32::from(!counts))
            .execute(&mut *tx)
            .await?;
            (PreviewState::Waiting, None)
        }
    };
    announce(&mut tx, it.content_id, now, reason).await?;
    tx.commit().await
}

/// Job handler: convert the next document. A document that cannot be converted
/// is not a failed job.
pub async fn run_job(state: AppState, _job: Job) -> anyhow::Result<Value> {
    let Some(converter) = state.config.converter.as_ref() else {
        return Ok(json!({ "converted": 0 }));
    };
    if !allowed(&state).await?.any {
        return Ok(json!({ "converted": 0 }));
    }
    let Some(it) = claim(&state.db, converter).await? else {
        return Ok(json!({ "converted": 0 }));
    };
    let started = Instant::now();
    let outcome = convert(&state, converter, it.content_id).await?;
    let label = outcome.label();
    // Which file, and what is wrong with it, is nobody's business here.
    tracing::info!(
        outcome = label,
        seconds = started.elapsed().as_secs_f64(),
        "document converted"
    );
    state.metrics.conversion(label, started.elapsed());
    finish(&state, &it, outcome).await?;
    // Another pod may have looked while this one had the last free place.
    queue_due(&state.db).await?;
    Ok(json!({ "converted": 1, "outcome": label }))
}

/// Queue a job if something waits and none is queued.
async fn queue_due(db: &PgPool) -> sqlx::Result<()> {
    let due: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM attachment_previews WHERE state = 'waiting')
            AND NOT EXISTS (SELECT 1 FROM jobs WHERE kind = $1 AND status = 'queued')",
    )
    .bind(JOB)
    .fetch_one(db)
    .await?;
    if due {
        jobs::enqueue(db, JOB, json!({}), None).await?;
    }
    Ok(())
}

/// Housekeeping, each minute on one pod: put back what a dead worker had, and
/// see that a job runs while something waits.
pub async fn housekeeping(state: &AppState) -> sqlx::Result<()> {
    let mut tx = state.db.begin().await?;
    let lost: Vec<(Uuid, Option<PreviewFailure>)> = sqlx::query_as(
        "UPDATE attachment_previews SET claim = NULL, lease_until = NULL,
                state = CASE WHEN attempts >= $1 THEN 'failed' ELSE 'waiting' END,
                reason = CASE WHEN attempts > $1 THEN 'unreadable'
                              WHEN attempts = $1 THEN 'unavailable' END,
                retry_at = CASE WHEN attempts = $1 THEN now() + make_interval(secs => $2) END
          WHERE content_id IN (SELECT content_id FROM attachment_previews
                                WHERE state = 'converting' AND lease_until < now()
                                ORDER BY content_id FOR UPDATE SKIP LOCKED)
          RETURNING content_id, reason",
    )
    .bind(CRASHES)
    .bind(CRASH_RETRY.as_secs_f64())
    .fetch_all(&mut *tx)
    .await?;
    for (content, reason) in lost {
        let now = if reason.is_some() {
            PreviewState::Failed
        } else {
            PreviewState::Waiting
        };
        announce(&mut tx, content, now, reason).await?;
    }
    jobs::prune(&mut *tx, JOB, &["succeeded", "failed"]).await?;
    tx.commit().await?;
    if state.config.converter.is_some() && settings_allow(state).await {
        queue_due(&state.db).await?;
    }
    Ok(())
}

async fn settings_allow(state: &AppState) -> bool {
    allowed(state).await.is_ok_and(|a| a.any)
}

/// Delete the previews that nobody opened for [`KEPT_DAYS`] days, and what is
/// known about files that failed: another converter may do better.
pub async fn remove_unused(db: &PgPool) -> sqlx::Result<u64> {
    let mut deleted = 0;
    loop {
        let batch = sqlx::query(
            "DELETE FROM attachment_previews WHERE content_id IN (
                 SELECT content_id FROM attachment_previews
                  WHERE last_used_at < now() - make_interval(days => $1) AND state <> 'converting'
                  ORDER BY last_used_at LIMIT 100 FOR UPDATE SKIP LOCKED)",
        )
        .bind(KEPT_DAYS)
        .execute(db)
        .await?
        .rows_affected();
        deleted += batch;
        if batch == 0 {
            return Ok(deleted);
        }
    }
}
