// SPDX-License-Identifier: MPL-2.0

//! Attachments in Postgres: one `attachments` row plus sealed chunks. The
//! only module that knows where the bytes are.

use std::{ops::Range, time::Duration};

use axum::body::Bytes;
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde::Serialize;
use sqlx::{PgConnection, PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{live_ref, media, name::NAME};
use crate::{
    chunks::ChunkTable,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    users::{self, UserRef},
};

const CHUNKS: ChunkTable = ChunkTable {
    table: "attachment_chunks",
    owner: "attachment_id",
};
/// Uploads one person can have in progress, on all pods together.
pub const MAX_PARALLEL: i64 = 4;
/// How long a file is kept after the last reference to it is gone.
const KEEP_UNUSED: Duration = Duration::from_hours(30 * 24);

/// A file in a project.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Attachment {
    pub id: Uuid,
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

/// The attachment `id`, if `user` may read it: they see its project, and
/// something live there refers to it, or nothing at all does and it is theirs.
pub async fn readable(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    user: Uuid,
    id: Uuid,
) -> ApiResult<Attachment> {
    let row: Row = sqlx::query_as(concat!(
        "SELECT a.id, a.project_id, a.name_ct, a.media_type, a.size_bytes, a.sha256, a.created_at, ",
        crate::user_ref_columns!("u", "uploader"),
        "  FROM attachments a LEFT JOIN users u ON u.id = a.uploaded_by
          WHERE a.id = $1 AND a.state = 'ready' AND project_role_of($2, a.project_id) IS NOT NULL
            AND (",
        live_ref!(),
        " OR (a.uploaded_by = $2
                 AND NOT EXISTS (SELECT 1 FROM attachment_refs r WHERE r.attachment_id = a.id)))"
    ))
    .bind(id)
    .bind(user)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| ApiError::not_found("attachment"))?;
    Ok(Attachment {
        name: NAME
            .open(key, row.id, &row.name_ct)
            .map_err(anyhow::Error::from)?,
        inline: media::is_inline(&row.media_type),
        content_url: format!("{}{}/content", super::PATH, row.id),
        uploaded_by: users::user_ref(
            key,
            row.uploader_id,
            row.uploader_username_ct,
            row.uploader_display_name_ct,
            row.uploader_avatar_url_ct,
        ),
        id: row.id,
        project_id: row.project_id,
        media_type: row.media_type,
        size_bytes: row.size_bytes,
        sha256: row.sha256,
        created_at: row.created_at,
    })
}

/// The bytes `range` of an attachment, one chunk at a time.
pub fn stream(
    db: PgPool,
    key: SecretKey,
    id: Uuid,
    range: Range<u64>,
) -> impl Stream<Item = sqlx::Result<Bytes>> {
    CHUNKS.stream(db, key, id, range)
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

/// An upload in progress. Its row holds the space it needs in the project.
/// Dropped before [`finish`](Self::finish) succeeds, whatever the reason, it
/// is removed; if the pod dies, [`remove_abandoned`] does that later.
pub struct Upload {
    db: PgPool,
    pub id: Uuid,
    finished: bool,
}

/// Start an upload of at most `size` bytes. Fails if the project would hold
/// more than `quota`, or `user` already sends [`MAX_PARALLEL`] files.
pub async fn begin(
    db: &PgPool,
    key: &SecretKey,
    project_id: Uuid,
    user: Uuid,
    name: &str,
    size: u64,
    quota: u64,
) -> ApiResult<Upload> {
    let id = Uuid::now_v7();
    let mut tx = db.begin().await?;
    // One at a time per person, so the count below is right.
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
    if running >= MAX_PARALLEL {
        return Err(ApiError::RateLimited);
    }
    sqlx::query(
        "INSERT INTO attachments (id, project_id, uploaded_by, name_ct, media_type, size_bytes)
         VALUES ($1, $2, $3, $4, '', $5)",
    )
    .bind(id)
    .bind(project_id)
    .bind(user)
    .bind(NAME.seal(key, id, name))
    .bind(i64::try_from(size).map_err(anyhow::Error::from)?)
    .execute(&mut *tx)
    .await?;
    // The insert added the file to the project's usage and locked that row:
    // uploads that start at the same moment see each other here.
    let (_, bytes) = usage(&mut *tx, project_id).await?;
    if bytes.unsigned_abs() > quota {
        return Err(ApiError::ConflictOf(
            "attachment_quota_exceeded",
            format!(
                "the project's attachments may take {} MiB, and this file does not fit",
                quota >> 20
            ),
        ));
    }
    tx.commit().await?;
    Ok(Upload {
        db: db.clone(),
        id,
        finished: false,
    })
}

impl Upload {
    pub async fn put(&self, key: &SecretKey, seq: i32, data: &[u8]) -> sqlx::Result<()> {
        CHUNKS.put(&self.db, key, self.id, seq, data).await
    }

    /// Make the file available, with what is known now that all of it is here.
    pub async fn finish(
        mut self,
        media_type: &'static str,
        size: u64,
        sha256: &str,
    ) -> ApiResult<Uuid> {
        let done = sqlx::query(
            "UPDATE attachments SET state = 'ready', media_type = $2, size_bytes = $3, sha256 = $4,
                    unused_since = now()
              WHERE id = $1 AND state = 'uploading'",
        )
        .bind(self.id)
        .bind(media_type)
        .bind(i64::try_from(size).map_err(anyhow::Error::from)?)
        .bind(sha256)
        .execute(&self.db)
        .await?;
        self.finished = done.rows_affected() == 1;
        if self.finished {
            Ok(self.id)
        } else {
            Err(ApiError::conflict("the upload took too long; try again"))
        }
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let (db, id) = (self.db.clone(), self.id);
        tokio::spawn(async move {
            // Not a file that became ready while its request was cut off.
            let removed =
                sqlx::query("DELETE FROM attachments WHERE id = $1 AND state = 'uploading'")
                    .bind(id)
                    .execute(&db)
                    .await;
            if let Err(e) = removed {
                tracing::warn!(error = %e, "an unfinished upload is left for housekeeping");
            }
        });
    }
}

/// Remove uploads whose request must have ended: requests that upload are cut
/// off after `upload_timeout`.
pub(super) async fn remove_abandoned(conn: &mut PgConnection) -> sqlx::Result<()> {
    let limit = crate::portability::upload_timeout() + Duration::from_mins(1);
    sqlx::query(
        "DELETE FROM attachments
          WHERE state = 'uploading' AND created_at < now() - make_interval(secs => $1)",
    )
    .bind(limit.as_secs_f64())
    .execute(conn)
    .await?;
    Ok(())
}

/// Note which files lost their last reference, and which have one again. A
/// file whose reference is written at the same moment is seen the next time:
/// waiting for it, in no particular order, could end in a deadlock.
pub(super) async fn mark_unused(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE attachments a SET unused_since = CASE WHEN unused_since IS NULL THEN now() END
          WHERE id IN (
             SELECT id FROM attachments f
              WHERE state = 'ready' AND (unused_since IS NULL)
                    = NOT EXISTS (SELECT 1 FROM attachment_refs r WHERE r.attachment_id = f.id)
                FOR NO KEY UPDATE SKIP LOCKED)",
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Some files that nothing has referred to for [`KEEP_UNUSED`].
pub(super) async fn expired(db: &PgPool) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT id FROM attachments a
          WHERE state = 'ready' AND unused_since < now() - make_interval(secs => $1)
            AND NOT EXISTS (SELECT 1 FROM attachment_refs r WHERE r.attachment_id = a.id)
          LIMIT 100",
    )
    .bind(KEEP_UNUSED.as_secs_f64())
    .fetch_all(db)
    .await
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

/// Lock an attachment for its deletion. Returns whether anything refers to it.
pub async fn lock(conn: &mut PgConnection, id: Uuid) -> ApiResult<bool> {
    sqlx::query("SELECT 1 FROM attachments WHERE id = $1 FOR UPDATE")
        .bind(id)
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
