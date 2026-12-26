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

use sqlx::PgConnection;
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

/// SQL: what the pages `$1` and their versions have in a table with an owner
/// (the references, or the mentions), and the length of the text each is in.
macro_rules! of_pages {
    ($table:literal) => {
        concat!(
            "SELECT r.*, octet_length(g.body) AS bytes
               FROM pages g JOIN ",
            $table,
            " r ON r.owner_table = 'pages' AND r.owner_id = g.id
              WHERE g.id = ANY($1)
             UNION ALL
             SELECT r.*, octet_length(v.body)
               FROM page_versions v JOIN ",
            $table,
            " r ON r.owner_table = 'page_versions' AND r.owner_id = v.id
              WHERE v.page_id = ANY($1)"
        )
    };
}

/// Lock the files of pages that are about to be deleted with their versions,
/// all at once and by id: see the lock order.
pub async fn lock_files_of(conn: &mut PgConnection, pages: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(concat!(
        "SELECT 1 FROM attachments WHERE id IN (SELECT attachment_id FROM (",
        of_pages!("attachment_refs"),
        ") r) ORDER BY id FOR KEY SHARE"
    ))
    .bind(pages)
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
             SELECT a.id FROM attachments a WHERE a.id = ANY($3) AND NOT EXISTS (
                 SELECT 1 FROM attachment_refs r
                  WHERE r.attachment_id = a.id AND r.owner_table = $1 AND r.owner_id = $2)),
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
/// its uploader, because someone else may have written the id. The caller holds the locks of both projects and has not
/// changed the pages yet: files are locked before the pages here, as
/// everything that waits for a page has to wait for its project first.
///
/// Nothing here is one query per file or page.
pub async fn with_pages(
    conn: &mut PgConnection,
    key: &SecretKey,
    mover: Uuid,
    target: Uuid,
    pages: &[Uuid],
    quota: u64,
) -> ApiResult<Moved> {
    #[derive(sqlx::FromRow)]
    struct File {
        id: Uuid,
        name_ct: Vec<u8>,
        is_shared: bool,
        text_bytes: i64,
    }
    // By id, and so that nobody can add or remove a reference: what is looked
    // at next stays true.
    sqlx::query(concat!(
        "SELECT 1 FROM attachments WHERE id IN (SELECT attachment_id FROM (",
        of_pages!("attachment_refs"),
        ") r) OR (project_id = $2 AND id IN (SELECT attachment_id FROM (",
        of_pages!("attachment_mentions"),
        ") m)) ORDER BY id FOR UPDATE"
    ))
    .bind(pages)
    .bind(target)
    .execute(&mut *conn)
    .await?;
    let files: Vec<File> = sqlx::query_as(concat!(
        "SELECT a.id, a.name_ct, m.text_bytes,
                (SELECT count(*) FROM attachment_refs r WHERE r.attachment_id = a.id) > m.refs AS is_shared
           FROM (SELECT attachment_id, count(*) AS refs, sum(bytes)::bigint AS text_bytes FROM (",
        of_pages!("attachment_refs"),
        ") r GROUP BY attachment_id) m JOIN attachments a ON a.id = m.attachment_id"
    ))
    .bind(pages)
    .fetch_all(&mut *conn)
    .await?;
    refer_to_mentioned(conn, mover, target, pages).await?;
    if files.is_empty() {
        return Ok(Moved::default());
    }
    let (shared, own): (Vec<File>, Vec<File>) = files.into_iter().partition(|f| f.is_shared);
    if shared.iter().map(|f| f.text_bytes).sum::<i64>() > MAX_REWRITE {
        return Err(ApiError::ConflictOf(
            "move_too_large",
            "too much text refers to files that are also used by what stays in the project; \
             move fewer pages at once, or remove the files from what stays first"
                .into(),
        ));
    }

    // The copies first: they lock contents, which come before the counters.
    let old: Vec<Uuid> = shared.iter().map(|f| f.id).collect();
    let copies: Vec<Uuid> = old.iter().map(|_| Uuid::now_v7()).collect();
    let names = shared
        .iter()
        .zip(&copies)
        .map(|(f, copy)| Ok(NAME.seal(key, *copy, &NAME.open(key, f.id, &f.name_ct)?)))
        .collect::<Result<Vec<_>, crate::crypto::SecretError>>()
        .map_err(anyhow::Error::from)?;
    if !old.is_empty() {
        sqlx::query(
            "INSERT INTO attachments (id, content_id, project_id, uploaded_by, name_ct, media_type,
                                      size_bytes, sha256, created_at, was_used, unused_since, state)
             SELECT c.id, a.content_id, $4, a.uploaded_by, c.name_ct, a.media_type,
                    a.size_bytes, a.sha256, a.created_at, true, NULL, a.state
               FROM unnest($1::uuid[], $2::uuid[], $3::bytea[]) AS c(old, id, name_ct)
               JOIN attachments a ON a.id = c.old ORDER BY a.content_id",
        )
        .bind(&old)
        .bind(&copies)
        .bind(&names)
        .bind(target)
        .execute(&mut *conn)
        .await?;
    }
    if !own.is_empty() {
        sqlx::query("UPDATE attachments SET project_id = $2 WHERE id = ANY($1)")
            .bind(own.iter().map(|f| f.id).collect::<Vec<_>>())
            .bind(target)
            .execute(&mut *conn)
            .await?;
    }
    store::check_quota(conn, target, quota, "the files of these pages do not fit").await?;
    let rewritten = if old.is_empty() {
        Vec::new()
    } else {
        use_copies(conn, pages, &old, &copies).await?
    };
    Ok(Moved {
        files: own.len(),
        copied: copies.len(),
        rewritten,
    })
}

/// Let `pages` and their versions refer to the files of `target` that they
/// name, if `mover` can read them.
async fn refer_to_mentioned(
    conn: &mut PgConnection,
    mover: Uuid,
    target: Uuid,
    pages: &[Uuid],
) -> ApiResult<()> {
    let readable: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT a.id FROM attachments a
          WHERE a.project_id = $2 AND a.state = 'ready' AND a.id IN (SELECT attachment_id FROM (",
        of_pages!("attachment_mentions"),
        ") m) AND ",
        live_ref!("$3")
    ))
    .bind(pages)
    .bind(target)
    .bind(mover)
    .fetch_all(&mut *conn)
    .await?;
    if readable.is_empty() {
        return Ok(());
    }
    sqlx::query(concat!(
        "WITH found AS (SELECT owner_table, owner_id, attachment_id FROM (",
        of_pages!("attachment_mentions"),
        ") m WHERE attachment_id = ANY($2)),
         noted AS (
             DELETE FROM attachment_mentions m USING found f
              WHERE (m.owner_table, m.owner_id, m.attachment_id)
                    = (f.owner_table, f.owner_id, f.attachment_id))
         INSERT INTO attachment_refs (attachment_id, owner_table, owner_id)
         SELECT attachment_id, owner_table, owner_id FROM found ON CONFLICT DO NOTHING"
    ))
    .bind(pages)
    .bind(&readable)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Let `pages` and their versions refer to `copies` instead of the files `old`
/// at the same places. Returns the pages whose current text changed.
///
/// Every occurrence of an id outside sealed addresses counts, so this
/// cannot miss one that `sync_refs` found. All ids are equally long: the texts take the space they
/// took.
///
/// The version of a changed page goes up, so an edit that someone started
/// before the move is told that the text changed, and cannot bring the old ids
/// back. It is the current version that gets the new number, not one more: a
/// history has a gap there.
async fn use_copies(
    conn: &mut PgConnection,
    pages: &[Uuid],
    old: &[Uuid],
    copies: &[Uuid],
) -> ApiResult<Vec<Uuid>> {
    sqlx::query(
        "UPDATE attachment_refs r SET attachment_id = c.new
           FROM unnest($2::uuid[], $3::uuid[]) AS c(old, new)
          WHERE r.attachment_id = c.old
            AND ((r.owner_table = 'pages' AND r.owner_id = ANY($1))
              OR (r.owner_table = 'page_versions' AND EXISTS (
                     SELECT 1 FROM page_versions v WHERE v.id = r.owner_id AND v.page_id = ANY($1))))",
    )
    .bind(pages)
    .bind(old)
    .bind(copies)
    .execute(&mut *conn)
    .await?;
    // Only the moved texts refer to the copies: these are the rows to change.
    macro_rules! changed {
        ($table:literal) => {
            concat!(
                "(SELECT r.owner_id AS id, array_agg(c.old) AS old, array_agg(c.new) AS new
                    FROM unnest($1::uuid[], $2::uuid[]) AS c(old, new)
                    JOIN attachment_refs r ON r.attachment_id = c.new AND r.owner_table = '",
                $table,
                "' GROUP BY r.owner_id) c"
            )
        };
    }
    let rewritten: Vec<Uuid> = sqlx::query_scalar(concat!(
        "UPDATE pages g SET body = attachment_ids_replace(g.body, c.old, c.new), version = g.version + 1
           FROM ",
        changed!("pages"),
        " WHERE g.id = c.id RETURNING g.id"
    ))
    .bind(old)
    .bind(copies)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query(concat!(
        "UPDATE page_versions v SET body = attachment_ids_replace(v.body, c.old, c.new) FROM ",
        changed!("page_versions"),
        " WHERE v.id = c.id"
    ))
    .bind(old)
    .bind(copies)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE page_versions v SET version = g.version
           FROM pages g WHERE g.id = ANY($1) AND v.page_id = g.id AND v.version = g.version - 1",
    )
    .bind(&rewritten)
    .execute(&mut *conn)
    .await?;
    Ok(rewritten)
}
