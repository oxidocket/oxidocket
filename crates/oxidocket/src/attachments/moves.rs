// SPDX-License-Identifier: MPL-2.0

//! The files of pages that move to another project.
//!
//! A file that only the moved pages and their versions refer to goes along: it
//! gets the other project. One that something else refers to as well, in the
//! trash or in an area that is off too, stays, and the moved pages get a copy
//! of it. A copy is a file of its own (id, name, project, deletion) that shares
//! the content, so no bytes are read or written, however large it is. It
//! counts with its full size in the project it is in.
//!
//! The moved texts then name the copies. That work is what takes long, so it
//! has a limit ([`MAX_REWRITE`]).

use std::collections::HashMap;

use serde_json::json;
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{Owner, live_ref, name::NAME, store};
use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// The most text, in bytes, that one move searches for the ids of copied
/// files. A text counts once for each of them it refers to. Both projects wait
/// meanwhile.
pub const MAX_REWRITE: i64 = 32 << 20;

/// What became of the files.
#[derive(Debug, Default)]
pub struct Moved {
    /// Files that belong to the other project now.
    pub files: usize,
    /// Files that were copied to it.
    pub copied: usize,
    /// The pages whose text names copies now. Their version went up by one.
    pub rewritten: Vec<Uuid>,
}

/// SQL: the rows in a table with an owner (the references, or the mentions) of
/// the pages and versions with the ids `$1`.
macro_rules! of_texts {
    () => {
        " owner_table IN ('pages', 'page_versions') AND owner_id = ANY($1) "
    };
}

/// The versions of `pages`, and the pages themselves.
pub(crate) async fn texts_of(conn: &mut PgConnection, pages: &[Uuid]) -> sqlx::Result<Vec<Uuid>> {
    let mut texts: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM page_versions WHERE page_id = ANY($1)")
            .persistent(false)
            .bind(pages)
            .fetch_all(conn)
            .await?;
    texts.extend(pages);
    Ok(texts)
}

/// The files that `texts` name but do not refer to.
pub(super) async fn mentioned_by(
    conn: &mut PgConnection,
    texts: &[Uuid],
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(concat!(
        "SELECT DISTINCT attachment_id FROM attachment_mentions WHERE",
        of_texts!()
    ))
    .persistent(false)
    .bind(texts)
    .fetch_all(conn)
    .await
}

/// Forget that `texts` name `files`.
pub(super) async fn forget_mentions(
    conn: &mut PgConnection,
    texts: &[Uuid],
    files: &[Uuid],
) -> sqlx::Result<()> {
    sqlx::query(concat!(
        "DELETE FROM attachment_mentions WHERE",
        of_texts!(),
        "AND attachment_id = ANY($2)"
    ))
    .persistent(false)
    .bind(texts)
    .bind(files)
    .execute(conn)
    .await?;
    Ok(())
}

/// Note which of the files that a text names it does not refer to.
pub(super) async fn note_mentions(
    conn: &mut PgConnection,
    owner: Owner,
    named: &[Uuid],
) -> sqlx::Result<()> {
    let (table, id) = owner.parts();
    sqlx::query(
        "WITH named AS (
             SELECT n.id FROM unnest($3::uuid[]) AS n(id)
              WHERE EXISTS (SELECT 1 FROM attachments a WHERE a.id = n.id) AND NOT EXISTS (
                 SELECT 1 FROM attachment_refs r
                  WHERE r.attachment_id = n.id AND r.owner_table = $1 AND r.owner_id = $2)),
         gone AS (
             DELETE FROM attachment_mentions WHERE owner_table = $1 AND owner_id = $2
                AND attachment_id NOT IN (SELECT id FROM named))
         INSERT INTO attachment_mentions (owner_table, owner_id, attachment_id)
         SELECT $1, $2, id FROM named ON CONFLICT DO NOTHING",
    )
    .bind(table)
    .bind(id)
    .bind(named)
    .execute(conn)
    .await?;
    Ok(())
}

/// Bring the files of `pages` to the project `target`, whose files may take
/// `quota` bytes. A file that is there already, and that a page only names,
/// becomes a reference if `mover` can read it: through another reference, not as
/// its uploader, because someone else may have written the id. The caller holds
/// the locks of both projects and has not changed the pages yet: files are locked
/// before the pages here, as everything that waits for a page has to wait for
/// its project first.
///
/// Nothing here is one query per file or page, and nothing joins what can be
/// many: see docs/ARCHITECTURE.md, Database.
pub async fn with_pages(
    conn: &mut PgConnection,
    key: &SecretKey,
    mover: Uuid,
    target: Uuid,
    pages: &[Uuid],
    quota: u64,
) -> ApiResult<Moved> {
    let texts = texts_of(conn, pages).await?;
    // Nobody adds one to these texts meanwhile: that needs the project's lock.
    let used: Vec<(Uuid, i64)> = sqlx::query_as(concat!(
        "SELECT attachment_id, count(*) FROM attachment_refs WHERE",
        of_texts!(),
        "GROUP BY 1"
    ))
    .persistent(false)
    .bind(&texts)
    .fetch_all(&mut *conn)
    .await?;
    let mentioned = mentioned_by(conn, &texts).await?;
    let files: Vec<Uuid> = used.iter().map(|(id, _)| *id).collect();
    // By id, and so that nobody can add or remove a reference: what is looked
    // at next stays true.
    sqlx::query(
        "SELECT 1 FROM attachments WHERE id = ANY($1 || $2) AND (project_id = $3 OR id = ANY($1))
          ORDER BY id FOR UPDATE",
    )
    .persistent(false)
    .bind(&files)
    .bind(&mentioned)
    .bind(target)
    .execute(&mut *conn)
    .await?;
    let all: HashMap<Uuid, i64> = sqlx::query_as(
        "SELECT attachment_id, count(*) FROM attachment_refs WHERE attachment_id = ANY($1) GROUP BY 1",
    )
    .persistent(false)
    .bind(&files)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    refer_to_mentioned(conn, mover, target, &texts, &mentioned).await?;
    if files.is_empty() {
        return Ok(Moved::default());
    }
    // One that nothing refers to was deleted before it was locked.
    let (shared, own): (Vec<_>, Vec<_>) = used
        .into_iter()
        .filter(|(id, _)| all.contains_key(id))
        .partition(|(id, refs)| all[id] > *refs);
    let ids = |files: Vec<(Uuid, i64)>| files.into_iter().map(|(id, _)| id).collect();
    let (old, own): (Vec<Uuid>, Vec<Uuid>) = (ids(shared), ids(own));
    if text_to_search(conn, &texts, &old).await? > MAX_REWRITE {
        return Err(ApiError::ConflictOf(
            "move_too_large",
            "too much text refers to files that something else in the project uses too; \
             put the pages that share files under one page and move that one, and remove \
             the files from issues and comments that use them"
                .into(),
        ));
    }

    // The copies first: they lock contents, which come before the counters.
    let copies = copy_files(conn, key, target, &old).await?;
    if !own.is_empty() {
        sqlx::query("UPDATE attachments SET project_id = $2 WHERE id = ANY($1)")
            .persistent(false)
            .bind(&own)
            .bind(target)
            .execute(&mut *conn)
            .await?;
    }
    store::check_quota(conn, target, quota, "the files of these pages do not fit").await?;
    let rewritten = if old.is_empty() {
        Vec::new()
    } else {
        use_copies(conn, &texts, &old, &copies).await?
    };
    Ok(Moved {
        files: own.len(),
        copied: copies.len(),
        rewritten,
    })
}

/// Copies of the files `old` for the project `target`. Returns the id of each.
async fn copy_files(
    conn: &mut PgConnection,
    key: &SecretKey,
    target: Uuid,
    old: &[Uuid],
) -> ApiResult<HashMap<Uuid, Uuid>> {
    if old.is_empty() {
        return Ok(HashMap::new());
    }
    let names: Vec<(Uuid, Vec<u8>)> =
        sqlx::query_as("SELECT id, name_ct FROM attachments WHERE id = ANY($1)")
            .persistent(false)
            .bind(old)
            .fetch_all(&mut *conn)
            .await?;
    // {old id: {id, name}}: see `use_copies`.
    let (mut copies, mut new) = (HashMap::new(), HashMap::new());
    for (old, name) in names {
        let copy = Uuid::now_v7();
        let name = NAME.open(key, old, &name).map_err(anyhow::Error::from)?;
        let name = hex::encode(NAME.seal(key, copy, &name));
        new.insert(old, json!({ "id": copy, "name": name }));
        copies.insert(old, copy);
    }
    sqlx::query(
        "INSERT INTO attachments (id, content_id, project_id, uploaded_by, name_ct, media_type,
                                  size_bytes, sha256, created_at, was_used, unused_since, state)
         SELECT ($2 -> id::text ->> 'id')::uuid, content_id, $3, uploaded_by,
                decode($2 -> id::text ->> 'name', 'hex'), media_type,
                size_bytes, sha256, created_at, true, NULL, state
           FROM attachments WHERE id = ANY($1)
          ORDER BY content_id",
    )
    .persistent(false)
    .bind(old)
    .bind(Json(new))
    .bind(target)
    .execute(&mut *conn)
    .await?;
    Ok(copies)
}

/// How many bytes `texts` have that refer to `files`: a text counts for each.
async fn text_to_search(
    conn: &mut PgConnection,
    texts: &[Uuid],
    files: &[Uuid],
) -> sqlx::Result<i64> {
    if files.is_empty() {
        return Ok(0);
    }
    let refs: Vec<(Uuid, i64)> = sqlx::query_as(concat!(
        "SELECT owner_id, count(*) FROM attachment_refs WHERE",
        of_texts!(),
        "AND attachment_id = ANY($2) GROUP BY 1"
    ))
    .persistent(false)
    .bind(texts)
    .bind(files)
    .fetch_all(&mut *conn)
    .await?;
    let lengths: HashMap<Uuid, i64> = sqlx::query_as(
        "SELECT id, octet_length(body)::bigint FROM pages WHERE id = ANY($1)
          UNION ALL
         SELECT id, octet_length(body)::bigint FROM page_versions WHERE id = ANY($1)",
    )
    .persistent(false)
    .bind(refs.iter().map(|(text, _)| *text).collect::<Vec<_>>())
    .fetch_all(conn)
    .await?
    .into_iter()
    .collect();
    Ok(refs
        .iter()
        .map(|(text, n)| n * lengths.get(text).copied().unwrap_or(0))
        .sum())
}

/// Let `texts` refer to the files of `target` among those that they `name`, if
/// `mover` can read them.
async fn refer_to_mentioned(
    conn: &mut PgConnection,
    mover: Uuid,
    target: Uuid,
    texts: &[Uuid],
    named: &[Uuid],
) -> ApiResult<()> {
    let readable: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT a.id FROM attachments a
          WHERE a.project_id = $2 AND a.state = 'ready' AND a.id = ANY($1) AND ",
        live_ref!("$3", "'in_person'")
    ))
    .persistent(false)
    .bind(named)
    .bind(target)
    .bind(mover)
    .fetch_all(&mut *conn)
    .await?;
    if readable.is_empty() {
        return Ok(());
    }
    sqlx::query(concat!(
        "WITH noted AS (DELETE FROM attachment_mentions WHERE",
        of_texts!(),
        "AND attachment_id = ANY($2) RETURNING *)
         INSERT INTO attachment_refs (attachment_id, owner_table, owner_id)
         SELECT attachment_id, owner_table, owner_id FROM noted ON CONFLICT DO NOTHING"
    ))
    .persistent(false)
    .bind(texts)
    .bind(&readable)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Let `texts` (pages and versions) refer to `copies` instead of the files `old`
/// at the same places. Returns the pages whose current text changed.
///
/// Every occurrence of an id outside sealed addresses counts, so this cannot
/// miss one that `sync_refs` found. All ids are equally long: the texts take the
/// space they took.
///
/// Only the ids of files that a text refers to change in it. One that it only
/// names (`attachment_mentions`) stays, and so does the note of it, even if the
/// file is copied for another of these texts: the copy would give the text a
/// file that its writer could not read, and the text could not refer to the
/// file again when it comes to its project ([`refer_to_mentioned`]). So a text
/// names exactly what is recorded of it, before and after.
///
/// The version of a changed page goes up, so an edit that someone started
/// before the move is told that the text changed, and cannot bring the old ids
/// back. It is the current version that gets the new number, not one more: a
/// history has a gap there.
async fn use_copies(
    conn: &mut PgConnection,
    texts: &[Uuid],
    old: &[Uuid],
    copies: &HashMap<Uuid, Uuid>,
) -> ApiResult<Vec<Uuid>> {
    let refs: Vec<(String, Uuid, Uuid)> = sqlx::query_as(concat!(
        "UPDATE attachment_refs SET attachment_id = ($3 ->> attachment_id::text)::uuid WHERE",
        of_texts!(),
        "AND attachment_id = ANY($2) RETURNING owner_table, owner_id, attachment_id"
    ))
    .persistent(false)
    .bind(texts)
    .bind(old)
    .bind(Json(copies))
    .fetch_all(&mut *conn)
    .await?;
    let original: HashMap<Uuid, Uuid> = copies.iter().map(|(old, copy)| (*copy, *old)).collect();
    // {text: {old id: new id}}: PostgreSQL finds a text in it without a search
    // through all of them.
    let (mut pages, mut versions) = (NewIds::new(), NewIds::new());
    for (table, text, copy) in refs {
        let of = if table == "pages" {
            &mut pages
        } else {
            &mut versions
        };
        if let Some(old) = original.get(&copy) {
            of.entry(text).or_default().insert(*old, copy);
        }
    }
    let rewritten: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE pages SET body = attachment_ids_replace(body, $2 -> id::text), version = version + 1
          WHERE id = ANY($1) RETURNING id",
    )
    .persistent(false)
    .bind(pages.keys().copied().collect::<Vec<_>>())
    .bind(Json(&pages))
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE page_versions SET body = attachment_ids_replace(body, $2 -> id::text)
          WHERE id = ANY($1)",
    )
    .persistent(false)
    .bind(versions.keys().copied().collect::<Vec<_>>())
    .bind(Json(&versions))
    .execute(&mut *conn)
    .await?;
    // The current version is the newest one.
    let current: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT ON (page_id) id FROM page_versions
          WHERE page_id = ANY($1) ORDER BY page_id, version DESC",
    )
    .persistent(false)
    .bind(&rewritten)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query("UPDATE page_versions SET version = version + 1 WHERE id = ANY($1)")
        .persistent(false)
        .bind(&current)
        .execute(&mut *conn)
        .await?;
    Ok(rewritten)
}

/// For each text, the ids that change in it.
type NewIds = HashMap<Uuid, HashMap<Uuid, Uuid>>;
