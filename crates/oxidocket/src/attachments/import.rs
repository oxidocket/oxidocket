// SPDX-License-Identifier: MPL-2.0

//! Files from an archive: rows first, so that texts can refer to them, and
//! their bytes later, for the files that a text does refer to.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{
    Owner, media,
    name::{self, NAME},
    referenced,
    store::{self, CHUNKS},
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

/// Record which files new `texts` refer to, each with its project and its owner.
/// Whoever wrote them could read the files then, so a file of the same project
/// counts. The others that a page names are noted, those that are not there too:
/// they can come later, with another project ([`forget_missing`]).
///
/// Nothing here is one query per text: PostgreSQL plans for what the tables held
/// before the import, and could look through all files for each of them (see
/// docs/ARCHITECTURE.md, Database).
pub async fn refer(conn: &mut PgConnection, texts: &[(Uuid, Owner, &str)]) -> sqlx::Result<()> {
    let named: Vec<(Uuid, Owner, Uuid)> = (texts.iter())
        .flat_map(|(project, owner, text)| {
            let files = referenced(&[text]).into_iter();
            files.map(move |file| (*project, *owner, file))
        })
        .collect();
    if named.is_empty() {
        return Ok(());
    }
    let ids: BTreeSet<Uuid> = named.iter().map(|n| n.2).collect();
    let files: HashMap<Uuid, (Uuid, bool)> = sqlx::query_as(
        "SELECT id, project_id, was_used AND unused_since IS NULL FROM attachments
          WHERE id = ANY($1) AND state = 'ready'",
    )
    .persistent(false)
    .bind(ids.into_iter().collect::<Vec<_>>())
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|(id, project, in_use)| (id, (project, in_use)))
    .collect();
    let mut used = BTreeSet::new();
    let (refs, mentions): (Vec<_>, Vec<_>) = named.into_iter().partition(|(project, _, file)| {
        let same = files.get(file).filter(|(of, _)| of == project);
        if same.is_some_and(|(_, in_use)| !in_use) {
            used.insert(*file);
        }
        same.is_some()
    });
    if !used.is_empty() {
        sqlx::query(
            "UPDATE attachments SET unused_since = NULL, was_used = true WHERE id = ANY($1)",
        )
        .persistent(false)
        .bind(used.into_iter().collect::<Vec<_>>())
        .execute(&mut *conn)
        .await?;
    }
    let mentions = (mentions.into_iter()).filter(|(_, owner, _)| owner.moves());
    for (table, rows) in [
        ("attachment_refs", refs),
        ("attachment_mentions", mentions.collect()),
    ] {
        if rows.is_empty() {
            continue;
        }
        let (tables, owners): (Vec<&str>, Vec<Uuid>) = rows.iter().map(|r| r.1.parts()).unzip();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {table} (owner_table, owner_id, attachment_id)
             SELECT * FROM unnest($1::text[], $2::uuid[], $3::uuid[]) ON CONFLICT DO NOTHING"
        )))
        .bind(tables)
        .bind(owners)
        .bind(rows.iter().map(|r| r.2).collect::<Vec<_>>())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Forget those of the imported `files` that no text refers to. Returns which
/// of `contents` still need their bytes.
pub async fn drop_unused(
    conn: &mut PgConnection,
    files: &[Uuid],
    contents: &[Uuid],
) -> sqlx::Result<HashSet<Uuid>> {
    let used = store::referred_to(&mut *conn, files).await?;
    let unused = files.iter().filter(|f| !used.contains(f));
    sqlx::query("DELETE FROM attachments WHERE id = ANY($1)")
        .persistent(false)
        .bind(unused.copied().collect::<Vec<_>>())
        .execute(&mut *conn)
        .await?;
    let left: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM attachment_contents WHERE id = ANY($1)")
            .persistent(false)
            .bind(contents)
            .fetch_all(conn)
            .await?;
    Ok(left.into_iter().collect())
}

/// Everything is written: forget which files the pages of the imported
/// `projects` name that are not there.
pub async fn forget_missing(conn: &mut PgConnection, projects: &[Uuid]) -> sqlx::Result<()> {
    let pages: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM pages WHERE project_id = ANY($1)")
        .persistent(false)
        .bind(projects)
        .fetch_all(&mut *conn)
        .await?;
    let texts = super::moves::texts_of(conn, &pages).await?;
    let named = super::moves::mentioned_by(conn, &texts).await?;
    if named.is_empty() {
        return Ok(());
    }
    let there: HashSet<Uuid> = sqlx::query_scalar("SELECT id FROM attachments WHERE id = ANY($1)")
        .persistent(false)
        .bind(&named)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();
    let missing: Vec<Uuid> = (named.into_iter()).filter(|f| !there.contains(f)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    super::moves::forget_mentions(conn, &texts, &missing).await
}

/// Imported `files` whose bytes are here already, for other files of the same
/// import: they are of the same kind.
pub async fn share_kind(conn: &mut PgConnection, files: &[Uuid]) -> sqlx::Result<()> {
    let contents: Vec<Uuid> =
        sqlx::query_scalar("SELECT content_id FROM attachments WHERE id = ANY($1)")
            .persistent(false)
            .bind(files)
            .fetch_all(&mut *conn)
            .await?;
    let kinds: HashMap<Uuid, String> = sqlx::query_as(
        "SELECT content_id, media_type FROM attachments
          WHERE content_id = ANY($1) AND id <> ALL($2)",
    )
    .persistent(false)
    .bind(&contents)
    .bind(files)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    if kinds.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE attachments SET media_type = $2 ->> content_id::text
          WHERE id = ANY($1) AND content_id = ANY($3)",
    )
    .persistent(false)
    .bind(files)
    .bind(Json(&kinds))
    .bind(kinds.keys().copied().collect::<Vec<_>>())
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
