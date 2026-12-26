// SPDX-License-Identifier: MPL-2.0

//! Files from an archive: rows first, so that texts can refer to them, and
//! their bytes later, for the files that a text does refer to.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    media,
    name::{self, NAME},
    store::CHUNKS,
};
use crate::crypto::SecretKey;

#[derive(Debug, Clone)]
pub struct ImportedFile {
    pub id: Uuid,
    pub content_id: Uuid,
    pub project_id: Uuid,
    pub uploaded_by: Option<Uuid>,
    pub name: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub created_at: DateTime<Utc>,
}

/// Files and their contents, without bytes. The ids are new here.
pub async fn insert_files(
    conn: &mut PgConnection,
    key: &SecretKey,
    files: &[ImportedFile],
) -> sqlx::Result<()> {
    let names = files
        .iter()
        .map(|f| NAME.seal(key, f.id, &name::clean(&f.name)));
    let contents: Vec<Uuid> = files.iter().map(|f| f.content_id).collect();
    sqlx::query(
        "INSERT INTO attachment_contents (id) SELECT DISTINCT unnest($1::uuid[]) ON CONFLICT DO NOTHING",
    )
    .bind(&contents)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO attachments (id, content_id, project_id, uploaded_by, name_ct, media_type,
                                  size_bytes, sha256, created_at, state)
         SELECT id, content_id, project_id, uploaded_by, name_ct, $9, size_bytes, sha256, created_at, 'ready'
           FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[], $5::bytea[], $6::int8[],
                       $7::text[], $8::timestamptz[])
                AS x(id, content_id, project_id, uploaded_by, name_ct, size_bytes, sha256, created_at)",
    )
    .bind(files.iter().map(|f| f.id).collect::<Vec<_>>())
    .bind(&contents)
    .bind(files.iter().map(|f| f.project_id).collect::<Vec<_>>())
    .bind(files.iter().map(|f| f.uploaded_by).collect::<Vec<_>>())
    .bind(names.collect::<Vec<_>>())
    .bind(files.iter().map(|f| f.size_bytes).collect::<Vec<_>>())
    .bind(files.iter().map(|f| f.sha256.as_str()).collect::<Vec<_>>())
    .bind(files.iter().map(|f| f.created_at).collect::<Vec<_>>())
    .bind(media::detect(&[]))
    .execute(conn)
    .await?;
    Ok(())
}

/// Forget those of the imported `files` that no text refers to. Returns which
/// of `contents` still need their bytes.
pub async fn drop_unused(
    conn: &mut PgConnection,
    files: &[Uuid],
    contents: &[Uuid],
) -> sqlx::Result<HashSet<Uuid>> {
    sqlx::query(
        "DELETE FROM attachments a WHERE id = ANY($1)
            AND NOT EXISTS (SELECT 1 FROM attachment_refs r WHERE r.attachment_id = a.id)",
    )
    .bind(files)
    .execute(&mut *conn)
    .await?;
    let left: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM attachment_contents WHERE id = ANY($1)")
            .bind(contents)
            .fetch_all(conn)
            .await?;
    Ok(left.into_iter().collect())
}

/// Everything is written: forget which files the pages of the imported
/// `projects` name that are not there.
pub async fn forget_missing(conn: &mut PgConnection, projects: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM attachment_mentions m USING (
             SELECT 'pages' AS owner_table, id FROM pages WHERE project_id = ANY($1)
             UNION ALL
             SELECT 'page_versions', v.id FROM page_versions v JOIN pages g ON g.id = v.page_id
              WHERE g.project_id = ANY($1)) o
          WHERE m.owner_table = o.owner_table AND m.owner_id = o.id
            AND NOT EXISTS (SELECT 1 FROM attachments a WHERE a.id = m.attachment_id)",
    )
    .bind(projects)
    .execute(conn)
    .await?;
    Ok(())
}

/// Imported `files` whose bytes are here already, for other files of the same
/// import: they are of the same kind.
pub async fn share_kind(conn: &mut PgConnection, files: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE attachments a SET media_type = b.media_type FROM attachments b
          WHERE a.id = ANY($1) AND b.content_id = a.content_id AND b.id <> ALL($1)",
    )
    .bind(files)
    .execute(conn)
    .await?;
    Ok(())
}

/// Store the chunk `seq` of a content. The first says what kind of file it is.
pub async fn put_chunk(
    conn: &mut PgConnection,
    key: &SecretKey,
    content_id: Uuid,
    seq: i32,
    data: &[u8],
) -> sqlx::Result<()> {
    CHUNKS.put(&mut *conn, key, content_id, seq, data).await?;
    if seq == 0 {
        sqlx::query("UPDATE attachments SET media_type = $2 WHERE content_id = $1")
            .bind(content_id)
            .bind(media::detect(data))
            .execute(conn)
            .await?;
    }
    Ok(())
}
