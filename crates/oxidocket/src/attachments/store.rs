// SPDX-License-Identifier: MPL-2.0

//! Attachments in Postgres: one `attachments` row for each file, and its
//! content as sealed chunks, which copies in other projects share
//! ([`super::moves`]). The only module that knows where the bytes are.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    time::Duration,
};

use axum::body::Bytes;
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde::Serialize;
use sqlx::{PgConnection, PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Reader, listed::FileSummary, live_ref, media, name::NAME, public_ref};
use crate::{
    auth::Viewer,
    chunks::{ChunkTable, Turns},
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    users::{self, UserRef},
};

pub(crate) const CHUNKS: ChunkTable = ChunkTable {
    table: "attachment_chunks",
    owner: "content_id",
};
/// Uploads one person can have in progress, on all pods together.
pub const MAX_PARALLEL: u32 = 4;
/// How long a file is kept after the last reference to it is gone.
const KEEP_UNUSED: Duration = Duration::from_hours(30 * 24);

/// A file in a project.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Attachment {
    pub id: Uuid,
    /// Where its bytes are, for [`stream`].
    #[serde(skip)]
    pub content_id: Uuid,
    /// The project it is in: another one after a page took it along.
    pub project_id: Uuid,
    pub name: String,
    /// Found from the content, whatever the name says.
    pub media_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    /// Browsers may show it (PNG, JPEG, GIF, WebP, AVIF); anything else is a
    /// download.
    pub inline: bool,
    /// Where the content is, and how Markdown refers to it.
    pub content_url: String,
    pub uploaded_by: Option<UserRef>,
    pub created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    content_id: Uuid,
    project_id: Uuid,
    name_ct: Vec<u8>,
    media_type: String,
    size_bytes: i64,
    sha256: String,
    created_at: DateTime<Utc>,
    uploader_id: Option<Uuid>,
    uploader_username_ct: Option<Vec<u8>>,
    uploader_display_name_ct: Option<Vec<u8>>,
    uploader_avatar_url_ct: Option<Vec<u8>>,
}

impl Row {
    fn open(self, key: &SecretKey, reader: Reader) -> ApiResult<Attachment> {
        let row = self;
        let name = NAME.open(key, row.id, &row.name_ct);
        Ok(Attachment {
            name: reader.name(name.map_err(anyhow::Error::from)?),
            inline: media::is_inline(&row.media_type),
            content_url: reader.content_url(row.id),
            uploaded_by: users::user_ref(
                key,
                row.uploader_id,
                row.uploader_username_ct,
                row.uploader_display_name_ct,
                row.uploader_avatar_url_ct,
            ),
            id: row.id,
            content_id: row.content_id,
            project_id: row.project_id,
            media_type: row.media_type,
            size_bytes: row.size_bytes,
            sha256: row.sha256,
            created_at: row.created_at,
        })
    }
}

/// SQL: nothing refers to attachment `a`.
macro_rules! unreferenced {
    () => {
        "NOT EXISTS (SELECT 1 FROM attachment_refs r WHERE r.attachment_id = a.id)"
    };
}

/// SQL: user `$2`, who reaches `$3` and sees the project of attachment `a`, can read it. A file
/// that is used only where they cannot look is not readable, not even for its
/// uploader, and not unused either.
macro_rules! readable {
    () => {
        concat!(
            "(",
            live_ref!("$2", "$3"),
            " OR (a.uploaded_by = $2 AND ",
            unreferenced!(),
            "))"
        )
    };
}

/// The attachment `id`, if `viewer` may read it: they see its project, and
/// something there that they can read refers to it, or nothing at all does and
/// it is theirs.
pub async fn readable(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    viewer: Viewer,
    id: Uuid,
) -> ApiResult<Attachment> {
    let row: Row = sqlx::query_as(concat!(
        "SELECT a.id, a.content_id, a.project_id, a.name_ct, a.media_type, a.size_bytes, a.sha256, a.created_at, ",
        crate::user_ref_columns!("u", "uploader"),
        "  FROM attachments a LEFT JOIN users u ON u.id = a.uploaded_by
          WHERE a.id = $1 AND a.state = 'ready' AND project_role_of($2, a.project_id, $3) IS NOT NULL
            AND ",
        readable!()
    ))
    .bind(id)
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| ApiError::not_found("attachment"))?;
    row.open(key, viewer.into())
}

/// Those of `ids` that `viewer` may read, as [`readable`] has it.
pub(super) async fn summaries(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    reader: Reader,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, FileSummary>> {
    macro_rules! select {
        ($readable:expr) => {
            concat!(
                "SELECT a.id, a.name_ct, a.media_type, a.size_bytes FROM attachments a
                  WHERE a.id = ANY($1) AND a.state = 'ready' AND ",
                $readable
            )
        };
    }
    let query = match reader {
        Reader::Person(viewer) => sqlx::query_as(select!(concat!(
            "project_role_of($2, a.project_id, $3) IS NOT NULL AND ",
            readable!()
        )))
        .bind(ids)
        .bind(viewer.user_id)
        .bind(viewer.reach)
        .persistent(false),
        Reader::Visitor => sqlx::query_as(select!(public_ref!()))
            .bind(ids)
            .persistent(false),
    };
    let rows: Vec<(Uuid, Vec<u8>, String, i64)> = query.fetch_all(db).await?;
    rows.into_iter()
        .map(|(id, name_ct, media_type, size)| {
            let name = NAME.open(key, id, &name_ct).map_err(anyhow::Error::from)?;
            Ok((id, FileSummary::new(id, name, media_type, size, reader)))
        })
        .collect()
}

/// The attachment `id`, if a text that is public now refers to it. Without who
/// uploaded it, and without email addresses in its name.
pub async fn public(db: impl PgExecutor<'_>, key: &SecretKey, id: Uuid) -> ApiResult<Attachment> {
    let row: Row = sqlx::query_as(concat!(
        "SELECT a.id, a.content_id, a.project_id, a.name_ct, a.media_type, a.size_bytes, a.sha256, a.created_at,
                NULL::uuid AS uploader_id, NULL::bytea AS uploader_username_ct,
                NULL::bytea AS uploader_display_name_ct, NULL::bytea AS uploader_avatar_url_ct
           FROM attachments a WHERE a.id = $1 AND a.state = 'ready' AND ",
        public_ref!()
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| ApiError::not_found("attachment"))?;
    row.open(key, Reader::Visitor)
}

/// The bytes `range` of `file`, one piece at a time, each in its turn.
pub fn stream(
    db: PgPool,
    key: SecretKey,
    file: &Attachment,
    range: Range<u64>,
    turns: Turns,
) -> impl Stream<Item = sqlx::Result<Bytes>> + use<> {
    CHUNKS.stream_in_turns(db, key, file.content_id, range, turns)
}

/// The files of a project and the bytes they take, uploads in progress
/// included.
pub async fn usage(db: impl PgExecutor<'_>, project_id: Uuid) -> sqlx::Result<(i64, i64)> {
    let used = sqlx::query_as("SELECT files, bytes FROM attachment_usage WHERE project_id = $1")
        .bind(project_id)
        .fetch_optional(db)
        .await?;
    Ok(used.unwrap_or_default())
}

/// Refuse files that were just added to a project if all of its files take
/// more than `quota` bytes. `problem` says what does not fit.
pub(super) async fn check_quota(
    conn: &mut PgConnection,
    project_id: Uuid,
    quota: u64,
    problem: &str,
) -> ApiResult<()> {
    let (_, bytes) = usage(conn, project_id).await?;
    if bytes.unsigned_abs() > quota {
        return Err(ApiError::ConflictOf(
            "attachment_quota_exceeded",
            format!(
                "the project's attachments may take {} MiB, and {problem}",
                quota >> 20
            ),
        ));
    }
    Ok(())
}

/// The files of all projects, and with `spaces` those of the personal spaces.
pub async fn total(db: impl PgExecutor<'_>, spaces: bool) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT COALESCE(sum(files), 0)::bigint FROM attachment_usage u JOIN projects p ON p.id = u.project_id
          WHERE $1 OR p.kind = 'team'",
    )
    .bind(spaces)
    .fetch_one(db)
    .await
}

/// An upload in progress. Its row holds the space it needs in the project.
/// Dropped before [`finish`](Self::finish) succeeds, whatever the reason, it
/// is removed; if the pod dies, [`remove_abandoned`] does that later.
pub struct Upload {
    db: PgPool,
    pub id: Uuid,
    finished: bool,
}

/// How much space files may take, in bytes.
#[derive(Debug, Clone, Copy)]
pub struct Quota {
    /// All files of a project.
    pub project: u64,
    /// The files of one person in a project that no text ever referred to,
    /// uploads in progress included. So nobody can fill a project with files
    /// that its other members do not see. A file that was used once does not
    /// count, or others could block a person by editing a text.
    pub unused: u64,
}

/// Start an upload of at most `size` bytes. Fails if it would exceed a
/// `quota`, or `user` already sends [`MAX_PARALLEL`] files.
pub async fn begin(
    db: &PgPool,
    key: &SecretKey,
    project_id: Uuid,
    user: Uuid,
    name: &str,
    size: u64,
    quota: Quota,
) -> ApiResult<Upload> {
    let id = Uuid::now_v7();
    let mut tx = db.begin().await?;
    // One at a time per person, so that the count and the sum below are right.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('attachments.upload:' || $1, 0))")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await?;
    let running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM attachments WHERE uploaded_by = $1 AND state = 'uploading'",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if running >= i64::from(MAX_PARALLEL) {
        return Err(ApiError::RateLimited);
    }
    sqlx::query(
        "WITH content AS (INSERT INTO attachment_contents (id) VALUES ($1))
         INSERT INTO attachments (id, content_id, project_id, uploaded_by, name_ct, media_type, size_bytes)
         VALUES ($1, $1, $2, $3, $4, '', $5)",
    )
    .bind(id)
    .bind(project_id)
    .bind(user)
    .bind(NAME.seal(key, id, name))
    .bind(i64::try_from(size).map_err(anyhow::Error::from)?)
    .execute(&mut *tx)
    .await?;
    let unused: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(size_bytes), 0)::bigint FROM attachments
          WHERE project_id = $1 AND uploaded_by = $2 AND NOT was_used",
    )
    .bind(project_id)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if unused.unsigned_abs() > quota.unused {
        return Err(ApiError::ConflictOf(
            "unused_quota_exceeded",
            format!(
                "your files in this project that no text has used yet would take more than {} MiB; use or delete some first",
                quota.unused >> 20
            ),
        ));
    }
    // The insert added the file to the project's usage and locked that row:
    // uploads that start at the same moment see each other here.
    check_quota(&mut tx, project_id, quota.project, "this file does not fit").await?;
    tx.commit().await?;
    Ok(Upload {
        db: db.clone(),
        id,
        finished: false,
    })
}

impl Upload {
    /// Store a chunk of the content, which has the id of its first file.
    pub async fn put(&self, key: &SecretKey, seq: i32, data: &[u8]) -> sqlx::Result<()> {
        CHUNKS.put(&self.db, key, self.id, seq, data).await
    }

    /// Make the file available, with what is known now that all of it is here.
    pub async fn finish(
        mut self,
        key: &SecretKey,
        viewer: Viewer,
        media_type: &'static str,
        size: u64,
        sha256: &str,
    ) -> ApiResult<Attachment> {
        let mut tx = self.db.begin().await?;
        let done = sqlx::query(
            "UPDATE attachments SET state = 'ready', media_type = $2, size_bytes = $3, sha256 = $4,
                    unused_since = now()
              WHERE id = $1 AND state = 'uploading'",
        )
        .bind(self.id)
        .bind(media_type)
        .bind(i64::try_from(size).map_err(anyhow::Error::from)?)
        .bind(sha256)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Err(ApiError::conflict("the upload took too long; try again"));
        }
        let file = readable(&mut *tx, key, viewer, self.id).await?;
        tx.commit().await?;
        self.finished = true;
        Ok(file)
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let (db, id) = (self.db.clone(), self.id);
        tokio::spawn(async move {
            if let Err(e) = remove_unfinished(&db, id).await {
                tracing::warn!(error = %e, "an unfinished upload is left for housekeeping");
            }
        });
    }
}

/// Remove an upload, unless it became a file while its request was cut off.
async fn remove_unfinished(db: &PgPool, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM attachments WHERE id = $1 AND state = 'uploading'")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Housekeeping: remove uploads whose request must have ended, because requests
/// that upload are cut off after `upload_timeout`. One at a time, so this never
/// has the space counter of one project while it waits for another's.
pub async fn remove_abandoned(db: &PgPool) -> sqlx::Result<()> {
    let limit = crate::portability::upload_timeout() + Duration::from_mins(1);
    let abandoned: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM attachments
          WHERE state = 'uploading' AND created_at < now() - make_interval(secs => $1)",
    )
    .bind(limit.as_secs_f64())
    .fetch_all(db)
    .await?;
    for id in abandoned {
        remove_unfinished(db, id).await?;
    }
    Ok(())
}

/// Note which files lost their last reference, and which have one again. A
/// file whose reference is written at the same moment is seen the next time:
/// waiting for it, in no particular order, could end in a deadlock.
pub(super) async fn mark_unused(db: &PgPool) -> sqlx::Result<()> {
    let mut last = Uuid::nil();
    loop {
        let files: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT id, unused_since IS NULL FROM attachments
              WHERE state = 'ready' AND id > $1 ORDER BY id LIMIT $2",
        )
        .bind(last)
        .bind(MARKED_AT_ONCE)
        .fetch_all(db)
        .await?;
        let Some((id, _)) = files.last() else {
            return Ok(());
        };
        last = *id;
        let ids: Vec<Uuid> = files.iter().map(|f| f.0).collect();
        let used = referred_to(db, &ids).await?;
        for in_use in [true, false] {
            let wrong: Vec<Uuid> = (files.iter())
                .filter(|(id, marked_used)| *marked_used != in_use && used.contains(id) == in_use)
                .map(|f| f.0)
                .collect();
            if !wrong.is_empty() {
                mark(db, &wrong, in_use).await?;
            }
        }
    }
}

/// How many files [`mark_unused`] looks at in one step.
const MARKED_AT_ONCE: i64 = 10_000;

/// Mark `files` as used or not, except those that someone has locked.
async fn mark(db: &PgPool, files: &[Uuid], in_use: bool) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    let files: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM attachments WHERE id = ANY($1) AND (unused_since IS NULL) <> $2
            FOR NO KEY UPDATE SKIP LOCKED",
    )
    .persistent(false)
    .bind(files)
    .bind(in_use)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE attachments SET unused_since = CASE WHEN NOT $2 THEN now() END WHERE id = ANY($1)",
    )
    .persistent(false)
    .bind(files)
    .bind(in_use)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Some files that nothing has referred to for [`KEEP_UNUSED`]. This is asked
/// again and again, so it does not compare all of them with all references (see
/// docs/ARCHITECTURE.md, Database).
pub(super) async fn expired(db: &PgPool) -> sqlx::Result<Vec<Uuid>> {
    let mut files: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM attachments
          WHERE state = 'ready' AND unused_since < now() - make_interval(secs => $1) LIMIT 100",
    )
    .bind(KEEP_UNUSED.as_secs_f64())
    .fetch_all(db)
    .await?;
    let used = referred_to(db, &files).await?;
    files.retain(|f| !used.contains(f));
    Ok(files)
}

/// Those of `files` that a text refers to.
pub async fn referred_to(db: impl PgExecutor<'_>, files: &[Uuid]) -> sqlx::Result<HashSet<Uuid>> {
    let used: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT attachment_id FROM attachment_refs WHERE attachment_id = ANY($1)",
    )
    .persistent(false)
    .bind(files)
    .fetch_all(db)
    .await?;
    Ok(used.into_iter().collect())
}

/// Delete one of the [`expired`] files, unless a text refers to it since:
/// `sync_refs` clears `unused_since` first, and a delete that waited for it
/// looks at the row again. Returns how many were deleted.
pub(super) async fn remove_expired(db: &PgPool, id: Uuid) -> sqlx::Result<u64> {
    let removed = sqlx::query(
        "DELETE FROM attachments
          WHERE id = $1 AND unused_since < now() - make_interval(secs => $2)",
    )
    .bind(id)
    .bind(KEEP_UNUSED.as_secs_f64())
    .execute(db)
    .await?;
    Ok(removed.rows_affected())
}

/// A file that nothing refers to: enough to decide whether to delete it. Its
/// name is not here, because nobody but its uploader may read the file.
#[derive(Debug, Serialize, ToSchema)]
pub struct UnusedAttachment {
    pub id: Uuid,
    pub size_bytes: i64,
    pub uploaded_by: Option<UserRef>,
    pub created_at: DateTime<Utc>,
}

/// The files of a project that nothing refers to, oldest first: at most
/// `limit`, after the id `after`, and only those of `uploader` if given.
pub async fn unused(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    project_id: Uuid,
    uploader: Option<Uuid>,
    after: Option<Uuid>,
    limit: i64,
) -> sqlx::Result<Vec<UnusedAttachment>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        size_bytes: i64,
        created_at: DateTime<Utc>,
        uploader_id: Option<Uuid>,
        uploader_username_ct: Option<Vec<u8>>,
        uploader_display_name_ct: Option<Vec<u8>>,
        uploader_avatar_url_ct: Option<Vec<u8>>,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT a.id, a.size_bytes, a.created_at, ",
        crate::user_ref_columns!("u", "uploader"),
        "  FROM attachments a LEFT JOIN users u ON u.id = a.uploaded_by
          WHERE a.project_id = $1 AND a.state = 'ready' AND ($2::uuid IS NULL OR a.id > $2)
            AND ($4::uuid IS NULL OR a.uploaded_by = $4) AND ",
        unreferenced!(),
        " ORDER BY a.id LIMIT $3"
    ))
    .bind(project_id)
    .bind(after)
    .bind(limit)
    .bind(uploader)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| UnusedAttachment {
            uploaded_by: users::user_ref(
                key,
                r.uploader_id,
                r.uploader_username_ct,
                r.uploader_display_name_ct,
                r.uploader_avatar_url_ct,
            ),
            id: r.id,
            size_bytes: r.size_bytes,
            created_at: r.created_at,
        })
        .collect())
}

/// What a deletion has to know about a file.
#[derive(Debug, sqlx::FromRow)]
pub struct Known {
    pub project_id: Uuid,
    pub uploaded_by: Option<Uuid>,
    pub media_type: String,
    pub size_bytes: i64,
    /// They may delete it only because nothing refers to it: they cannot read
    /// it, and someone may start to use it.
    pub only_unused: bool,
}

/// The attachment `id`, if `viewer` may know of it: they may read it, or they
/// administer its project and nothing refers to it (see [`unused`]).
pub async fn known(db: impl PgExecutor<'_>, viewer: Viewer, id: Uuid) -> ApiResult<Known> {
    sqlx::query_as(concat!(
        "SELECT a.project_id, a.uploaded_by, a.media_type, a.size_bytes, NOT ",
        readable!(),
        " AS only_unused FROM attachments a
          WHERE a.id = $1 AND a.state = 'ready' AND project_role_of($2, a.project_id, $3) IS NOT NULL
            AND (",
        readable!(),
        " OR (project_role_of($2, a.project_id, $3) = 'admin' AND ",
        unreferenced!(),
        "))"
    ))
    .bind(id)
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| ApiError::not_found("attachment"))
}

/// Lock an attachment of a project for its deletion. The caller holds the
/// project's lock. Returns whether anything refers to the attachment. It is not
/// found if it went to another project meanwhile, where the caller may have no
/// access.
pub async fn lock(conn: &mut PgConnection, project_id: Uuid, id: Uuid) -> ApiResult<bool> {
    sqlx::query("SELECT 1 FROM attachments WHERE id = $1 AND project_id = $2 FOR UPDATE")
        .bind(id)
        .bind(project_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("attachment"))?;
    Ok(
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM attachment_refs WHERE attachment_id = $1)",
        )
        .bind(id)
        .fetch_one(conn)
        .await?,
    )
}

/// Delete an attachment, its content and the record of what refers to it.
pub async fn remove(conn: &mut PgConnection, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}
