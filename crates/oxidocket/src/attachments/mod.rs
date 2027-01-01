// SPDX-License-Identifier: MPL-2.0

//! Attachments: files in a project that issue descriptions, comments and pages
//! show or link to by path (`/api/v1/attachments/<id>/content`) or in a
//! `::file[Report.pdf]{ref=<id>}` line.
//!
//! * **Storage** ([`store`]): sealed chunks in Postgres. Uploads and downloads
//!   hold one chunk in memory and no database connection while the client
//!   sends or receives. An upload reserves its space first, so the project's
//!   quota holds for parallel uploads.
//! * **References** ([`sync_refs`]): every save of a text records which
//!   attachments of the same project it refers to.
//! * **Access** ([`store::readable`]): who can read something live that refers
//!   to an attachment can read it. Until something does, only its uploader can.
//!   Project administrators can list and delete what nothing refers to, but not
//!   read it or its name ([`store::unused`]).
//!   So a file is in one of three states for a person: readable; used, but only
//!   where they cannot look (the trash, for a viewer; an area that is off, for
//!   everyone), which is a 404 and keeps the file; or unused.
//! * **Moves** ([`moves`]): files go along with the pages that use them, or are
//!   copied without copying bytes.
//! * **Cleanup** ([`run_cleanup_job`]): a job deletes files that nothing has
//!   referred to for 30 days. Housekeeping removes uploads that never finished.
//!
//! * **Previews** ([`previews`]): office documents as PDF, by an optional
//!   converter.
//!
//! The server never decodes or unpacks a file (previews read the list of types
//! in an office document). The [`media`] type comes from
//! its first bytes, the [`name`] is personal data and sealed.

pub mod import;
pub mod listed;
pub mod media;
pub mod moves;
pub mod name;
pub mod previews;
pub mod store;

use std::{collections::BTreeSet, ops::Range};

use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use crate::{
    coord::jobs::{self, Job},
    pi,
    state::AppState,
};

pub const CLEANUP_JOB: &str = "attachments.cleanup";

/// The path of an attachment, before its id.
const PATH: &str = "/api/v1/attachments/";
/// What follows the id in the address of the bytes.
const CONTENT: &str = "/content";
/// The start of a line that shows a file: `::file[Name]{ref=<id>}`.
const FILE_BLOCK: &str = "::file";

/// Where the bytes of a file are, and how Markdown refers to it.
pub fn content_url(id: Uuid) -> String {
    format!("{PATH}{id}{CONTENT}")
}

/// A row whose text can refer to attachments. A new kind needs:
/// 1. a branch in [`live_ref!`], which says when it can be read;
/// 2. the `attachment_refs_owned_delete` trigger on its table (migrations 0903
///    and 1004);
/// 3. a call to [`sync_refs`] wherever its text is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Issue(Uuid),
    Comment(Uuid),
    /// A page as it is now, in the trash or not.
    Page(Uuid),
    /// A saved version of a page, the current one included.
    PageVersion(Uuid),
}

impl Owner {
    /// Only pages move to other projects.
    fn moves(self) -> bool {
        matches!(self, Self::Page(_) | Self::PageVersion(_))
    }

    fn parts(self) -> (&'static str, Uuid) {
        match self {
            Self::Issue(id) => ("issues", id),
            Self::Comment(id) => ("comments", id),
            Self::Page(id) => ("pages", id),
            Self::PageVersion(id) => ("page_versions", id),
        }
    }
}

/// SQL: something that the user `$user` (a parameter, `"$2"`), who reaches `$reach`
/// (see [`Reach`](crate::auth::Reach)), can read refers to attachment `a`. The one place that knows what owners are and who reads
/// them, as `work::access` and `pages::access` decide it: nobody while the
/// area is off, and only members what is in the trash. Versions are read by
/// whoever reads their page.
macro_rules! live_ref {
    ($user:literal, $reach:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM attachment_refs r,
                 LATERAL (SELECT ticket_role_of(", $user, ", a.project_id) AS tickets,
                                 page_role_of(", $user, ", a.project_id, ", $reach, ") AS pages OFFSET 0) role
              WHERE r.attachment_id = a.id AND CASE r.owner_table
                WHEN 'issues' THEN role.tickets IS NOT NULL AND EXISTS (
                    SELECT 1 FROM issues i WHERE i.id = r.owner_id AND i.project_id = a.project_id)
                WHEN 'comments' THEN role.tickets IS NOT NULL AND EXISTS (
                    SELECT 1 FROM comments c JOIN issues i ON i.id = c.issue_id
                     WHERE c.id = r.owner_id AND i.project_id = a.project_id)
                WHEN 'pages' THEN role.pages IS NOT NULL AND EXISTS (
                    SELECT 1 FROM pages g WHERE g.id = r.owner_id AND g.project_id = a.project_id
                       AND (g.deleted_at IS NULL OR role.pages <> 'viewer'))
                WHEN 'page_versions' THEN role.pages IS NOT NULL AND EXISTS (
                    SELECT 1 FROM page_versions v JOIN pages g ON g.id = v.page_id
                     WHERE v.id = r.owner_id AND g.project_id = a.project_id
                       AND (g.deleted_at IS NULL OR role.pages <> 'viewer'))
                ELSE false END)"
        )
    };
}
pub(crate) use live_ref;

/// SQL: a text that is public now refers to attachment `a`. Fewer than those of
/// [`live_ref!`]: an old version of a page can have what was taken out before
/// the page became public.
macro_rules! public_ref {
    () => {
        "EXISTS (SELECT 1 FROM attachment_refs r
              WHERE r.attachment_id = a.id AND CASE r.owner_table
                WHEN 'issues' THEN tickets_are_public(a.project_id) AND EXISTS (
                    SELECT 1 FROM issues i WHERE i.id = r.owner_id AND i.project_id = a.project_id)
                WHEN 'comments' THEN tickets_are_public(a.project_id) AND EXISTS (
                    SELECT 1 FROM comments c JOIN issues i ON i.id = c.issue_id
                     WHERE c.id = r.owner_id AND i.project_id = a.project_id)
                WHEN 'pages' THEN pages_are_public(a.project_id) AND EXISTS (
                    SELECT 1 FROM pages g WHERE g.id = r.owner_id AND g.project_id = a.project_id
                       AND g.deleted_at IS NULL)
                ELSE false END)"
    };
}
pub(crate) use public_ref;

/// Who reads a text or a file.
#[derive(Debug, Clone, Copy)]
pub enum Reader {
    Person(crate::auth::Viewer),
    /// Someone who is not signed on: see [`crate::public`].
    Visitor,
}

impl From<crate::auth::Viewer> for Reader {
    fn from(viewer: crate::auth::Viewer) -> Self {
        Self::Person(viewer)
    }
}

impl Reader {
    /// The name of a file, for them.
    fn name(self, name: String) -> String {
        match self {
            Self::Person(_) => name,
            Self::Visitor => pi::redact(&name),
        }
    }

    /// Where they get the content of a file.
    fn content_url(self, id: Uuid) -> String {
        match self {
            Self::Person(_) => content_url(id),
            Self::Visitor => format!("{PUBLIC_PATH}{id}/content"),
        }
    }
}

/// [`PATH`] for people who are not signed on.
pub const PUBLIC_PATH: &str = "/api/v1/public/attachments/";

/// Who writes a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    User(Uuid),
    /// An import, which writes new rows only and brings the files itself.
    Import,
}

/// Whether `text` may refer to an attachment: a cheap first look.
pub fn mentioned(text: &str) -> bool {
    text.contains(PATH) || text.contains(FILE_BLOCK)
}

/// The attachments `texts` refer to: every id after the path, and after
/// `ref=` in a line with a file block. The raw text decides, not what Markdown
/// makes of it: a reference that is missed loses the file, one too many (in
/// code, or in a block that is not valid) only keeps it. The one exception is an
/// id inside an email address (`<id>@example.com`): that is stored sealed, where
/// a move could not replace it, and no link leads to a file that way.
pub(crate) fn referenced(texts: &[&str]) -> BTreeSet<Uuid> {
    let all = texts.iter().flat_map(|text| positions(text));
    all.map(|(_, id)| id).collect()
}

/// The same with what says how they follow each other in `text`.
fn positions(text: &str) -> Vec<(usize, Uuid)> {
    /// In `part`, which begins at `start`.
    fn after<'a>(
        part: &'a str,
        start: usize,
        marker: &'a str,
    ) -> impl Iterator<Item = (usize, Uuid)> {
        part.match_indices(marker).filter_map(move |(at, _)| {
            let rest = &part[at + marker.len()..];
            let id = rest.trim_start_matches(['"', '\'']).get(..36)?;
            Some((start + at, Uuid::try_parse(id).ok()?))
        })
    }
    if !mentioned(text) {
        return Vec::new();
    }
    let text = pi::redact(text);
    let text = text.as_str();
    let mut found: Vec<_> = after(text, 0, PATH).collect();
    let mut start = 0;
    for line in text.split_inclusive(['\n', '\r']) {
        if let Some(block) = line.find(FILE_BLOCK) {
            found.extend(after(&line[block..], start + block, "ref="));
        }
        start += line.len();
    }
    found
}

/// Where `text` names a file that it refers to: each of the ids of
/// [`referenced`], wherever it is, with the path around it. That is how a file
/// is found, not something people wrote: the search leaves it out, so the words
/// of a page stay right when a move puts the ids of copies there.
pub fn addresses(text: &str) -> Vec<Range<usize>> {
    if !mentioned(text) {
        return Vec::new();
    }
    let ids = referenced(&[text]);
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(id) = text.as_bytes().get(at..at + 36) {
        let is_file = id[8] == b'-'
            && id[23] == b'-'
            && Uuid::try_parse_ascii(id).is_ok_and(|id| ids.contains(&id));
        if !is_file {
            at += 1;
            continue;
        }
        let start = text.as_bytes()[..at]
            .strip_suffix(PATH.as_bytes())
            .map_or(at, <[u8]>::len);
        at += 36;
        if text.as_bytes()[at..].starts_with(CONTENT.as_bytes()) {
            at += CONTENT.len();
        }
        found.push(start..at);
    }
    found
}

/// `text` with other ids for the files it names, wherever they are and in any
/// case, as `attachment_ids_replace` (migration 1008) does it. `new` says which.
pub fn replace_ids(text: &str, new: impl Fn(Uuid) -> Option<Uuid>) -> String {
    if !mentioned(text) {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while let Some(id) = bytes.get(at..at + 36) {
        let known = (id[8] == b'-' && id[23] == b'-')
            .then(|| Uuid::try_parse_ascii(id).ok().and_then(&new))
            .flatten();
        if let Some(new) = known {
            out.push_str(&text[copied..at]);
            out.push_str(&new.to_string());
            at += 36;
            copied = at;
        } else {
            at += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Lock the files of the project that `text` refers to, and all that `owners`
/// refer to, by id. A transaction that writes or deletes the texts of several
/// owners calls this for all of them before the first: see the lock order in
/// docs/ARCHITECTURE.md.
pub async fn lock_files(
    conn: &mut PgConnection,
    project_id: Uuid,
    text: &str,
    owners: &[Owner],
) -> sqlx::Result<()> {
    let wanted: Vec<Uuid> = referenced(&[text]).into_iter().collect();
    lock_named(conn, project_id, &wanted, owners).await?;
    Ok(())
}

async fn lock_named(
    conn: &mut PgConnection,
    project_id: Uuid,
    wanted: &[Uuid],
    owners: &[Owner],
) -> sqlx::Result<Vec<Uuid>> {
    let (tables, ids): (Vec<&str>, Vec<Uuid>) = owners.iter().map(|o| o.parts()).unzip();
    // On its own, so that a text without files never looks at `attachments`,
    // and a text with some finds each by its id.
    let used: Vec<Uuid> = sqlx::query_scalar(
        "SELECT attachment_id FROM attachment_refs WHERE owner_table = ANY($1) AND owner_id = ANY($2)",
    )
    .persistent(false)
    .bind(&tables)
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    if wanted.is_empty() && used.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT id FROM attachments
          WHERE id = ANY($1 || $2) AND (project_id = $3 OR id = ANY($2))
          ORDER BY id FOR KEY SHARE",
    )
    .persistent(false)
    .bind(wanted)
    .bind(&used)
    .bind(project_id)
    .fetch_all(conn)
    .await
}

/// Record which attachments the `text` of `owner` refers to now, replacing
/// what was recorded. Call it in the transaction that writes the text, after
/// the owner's row is written or locked, with the text as people wrote it.
///
/// A new reference counts only for an attachment of the same project that
/// something the writer can read already refers to, or that the writer
/// uploaded and names with this very change. `before` is what the owner said
/// until now, and for a restored version that version as well: an id in there
/// may have been written by someone else, who wants the file. The same goes for
/// an id that an earlier version of the page only mentions: the writer may save
/// a text from before it was removed. So writing down the id of someone's unused
/// upload neither gives access to it nor keeps it, whoever saves the text next.
///
/// A file that was in use before (`was_used`) is no secret any more: it counts
/// whenever its uploader saves a text with it. So a picture comes back after
/// someone else cleared the text and put it back.
pub async fn sync_refs(
    conn: &mut PgConnection,
    project_id: Uuid,
    owner: Owner,
    by: By,
    before: &[&str],
    text: &str,
) -> sqlx::Result<()> {
    let By::User(writer) = by else {
        return import::refer(conn, &[(project_id, owner, text)]).await;
    };
    let wanted: Vec<Uuid> = referenced(&[text]).into_iter().collect();
    let seen: Vec<Uuid> = referenced(before).into_iter().collect();
    replace_refs(conn, project_id, owner, writer, &wanted, &seen).await?;
    if owner.moves() && !(wanted.is_empty() && seen.is_empty()) {
        moves::note_mentions(conn, owner, &wanted).await?;
    }
    Ok(())
}

async fn replace_refs(
    conn: &mut PgConnection,
    project_id: Uuid,
    owner: Owner,
    writer: Uuid,
    wanted: &[Uuid],
    seen: &[Uuid],
) -> sqlx::Result<()> {
    let (table, id) = owner.parts();
    let locked = lock_named(conn, project_id, wanted, &[owner]).await?;
    if locked.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "DELETE FROM attachment_refs
          WHERE owner_table = $1 AND owner_id = $2 AND attachment_id <> ALL($3)",
    )
    .persistent(false)
    .bind(table)
    .bind(id)
    .bind(wanted)
    .execute(&mut *conn)
    .await?;
    let new: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT a.id FROM attachments a
          WHERE a.id = ANY($1) AND a.id = ANY($6) AND a.project_id = $2 AND a.state = 'ready'
            AND ((a.uploaded_by = $3 AND (a.was_used OR (a.id <> ALL($7) AND NOT EXISTS (
                     SELECT 1 FROM attachment_mentions m JOIN page_versions v ON v.id = m.owner_id
                      WHERE m.owner_table = 'page_versions' AND m.attachment_id = a.id
                        AND v.page_id IN (SELECT id FROM pages WHERE id = $5 UNION ALL
                                          SELECT page_id FROM page_versions WHERE id = $5))))) OR ",
        // Whoever writes the text reaches this project.
        live_ref!("$3", "'in_person'"),
        ") AND NOT EXISTS (SELECT 1 FROM attachment_refs own WHERE own.attachment_id = a.id
                              AND own.owner_table = $4 AND own.owner_id = $5)"
    ))
    .persistent(false)
    .bind(wanted)
    .bind(project_id)
    .bind(writer)
    .bind(table)
    .bind(id)
    .bind(&locked)
    .bind(seen)
    .fetch_all(&mut *conn)
    .await?;
    if new.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE attachments SET unused_since = NULL, was_used = true WHERE id IN (
             SELECT id FROM attachments
              WHERE id = ANY($1) AND (unused_since IS NOT NULL OR NOT was_used)
              ORDER BY id FOR NO KEY UPDATE)",
    )
    .persistent(false)
    .bind(&new)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO attachment_refs (attachment_id, owner_table, owner_id)
         SELECT id, $2, $3 FROM unnest($1::uuid[]) AS u(id) ON CONFLICT DO NOTHING",
    )
    .bind(&new)
    .bind(table)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Housekeeping, each minute on one pod: queue the cleanup job once an hour.
pub async fn housekeeping(conn: &mut PgConnection) -> sqlx::Result<()> {
    let mut savepoint = conn.begin().await?;
    jobs::prune(&mut *savepoint, CLEANUP_JOB, &["succeeded", "failed"]).await?;
    let due: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM jobs WHERE kind = $1
                               AND (status IN ('queued', 'running')
                                    OR created_at > now() - interval '1 hour'))",
    )
    .bind(CLEANUP_JOB)
    .fetch_one(&mut *savepoint)
    .await?;
    if due {
        jobs::enqueue(&mut *savepoint, CLEANUP_JOB, json!({}), None).await?;
    }
    savepoint.commit().await
}

/// Job handler: delete the files that nothing has referred to for 30 days, and
/// the previews that nobody opened for as long.
pub async fn run_cleanup_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    store::mark_unused(&state.db).await?;
    let previews = previews::remove_unused(&state.db).await?;
    let mut deleted = 0;
    loop {
        let batch = store::expired(&state.db).await?;
        if batch.is_empty() || state.shutdown.is_triggered() {
            return Ok(json!({ "deleted": deleted, "previews": previews }));
        }
        for id in batch {
            deleted += store::remove_expired(&state.db, id).await?;
        }
        jobs::set_progress(&state.db, job.id, 0.5).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_of_a_file_is_found_with_all_that_belongs_to_it() {
        let (a, b) = (Uuid::from_u128(0xa), Uuid::from_u128(0xb));
        let text = format!(
            "é ![x]({PATH}{a}/content) {b} {} ::file[R]{{ref={a} view=card}} {PATH}{a}",
            a.to_string().to_uppercase()
        );
        let cut: Vec<&str> = addresses(&text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(
            cut,
            [
                format!("{PATH}{a}/content"),
                a.to_string().to_uppercase(),
                a.to_string(),
                format!("{PATH}{a}")
            ]
        );
        assert_eq!(addresses(&format!("{a} {b}")).len(), 0);
    }

    #[test]
    fn ids_are_replaced_once_wherever_they_are() {
        let [a, b, c] = [0xa, 0xb, 0xc].map(Uuid::from_u128);
        let new = |id: Uuid| (id == a).then_some(b).or((id == b).then_some(c));
        let text = |a: &str, b: &str| format!("é ![x]({PATH}{a}/content) `{b}` {a}");
        assert_eq!(
            replace_ids(&text(&a.to_string().to_uppercase(), &b.to_string()), new),
            text(&b.to_string(), &c.to_string())
        );
        assert_eq!(
            replace_ids(&a.to_string(), new),
            a.to_string(),
            "names no file"
        );
    }

    #[test]
    fn a_reference_is_an_id_after_the_path_or_in_a_file_line() {
        let (a, b) = (Uuid::from_u128(0xa), Uuid::from_u128(0xb));
        let found = |text: &str| referenced(&[text]).into_iter().collect::<Vec<_>>();
        for text in [
            format!("![x]({PATH}{b}/content) [y]({PATH}{a}/content \"t\") {PATH}{a}"),
            // The raw text counts: code, broken blocks, any case, any attributes.
            format!("```\n{PATH}{a}\n```\n`{PATH}{b}`x"),
            format!("::file[R.pdf]{{ref={a}}}\r\n::file[S.pdf]{{view=card ref={b} width=50}}"),
            format!("    ::file[R.pdf]{{ref=\"{a}\"\n> - :::file{{ref={b} ref={a}"),
            format!("{PATH}{a}/content ::file{{ref={b}")
                .to_uppercase()
                .replace("/API/V1/ATTACHMENTS/", PATH)
                .replace("::FILE{REF=", "::file{ref="),
        ] {
            assert_eq!(found(&text), [a, b], "{text}");
            assert!(mentioned(&text));
        }
        assert_eq!(
            referenced(&[&format!("{PATH}{a}"), &format!("::file[]{{ref={b}}}")]).len(),
            2
        );
        for no in [
            format!("{a}"),
            format!("/api/v1/attachment/{a}"),
            format!("{PATH}{}", a.simple()),
            format!("{PATH}{{{a}}}"),
            format!("{PATH}é{a}"),
            format!("{PATH}{}é", &a.to_string()[..35]),
            PATH.to_owned(),
            // Sealed with the address it is part of.
            format!("{PATH}{a}@example.com ::file[x]{{ref={a}@example.com}}"),
            // Only on the line of the block.
            format!("ref={a}"),
            format!("::file[x]\n{{ref={a}}}"),
            format!("{{ref={a}}} ::file[x]"),
        ] {
            assert_eq!(found(&no), Vec::<Uuid>::new(), "{no}");
        }
    }
}
