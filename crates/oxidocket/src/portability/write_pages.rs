// SPDX-License-Identifier: MPL-2.0

//! What [`Writer`] does with pages and attachments.
//!
//! Files come first and get their ids, then pages without their texts, so that
//! every text after them can be rewritten to the new ids. The versions bring
//! the texts of the pages. Last are the bytes, for the files that are used.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::{
    apply::ApplyError,
    codec::At,
    format::{AttachmentDataRecord, AttachmentRecord, PageRecord, PageVersionRecord},
    write::{Writer, at_error, user_opt},
};
use crate::{
    attachments::{
        self,
        import::{ImportedFile, drop_unused, forget_missing, insert_files, put_chunk, share_kind},
    },
    chunks::Chunker,
    pages::{
        import::{ImportedPage, ImportedVersion, check_space, insert_pages, insert_versions},
        paths::new_short_id,
    },
    portability::text::{rekey_references, relink_pages},
};

/// Files or pages looked up or written at a time.
const BATCH: usize = 500;

/// State of a [`Writer`].
#[derive(Default)]
pub(super) struct Contents {
    files: Vec<(At, AttachmentRecord)>,
    pages: Vec<(At, PageRecord)>,
    /// Old short id -> new one.
    pub short_ids: HashMap<String, String>,
    /// The projects and spaces here that got pages.
    with_pages: Vec<Uuid>,
    /// Page id here -> its project here and its current version.
    current: HashMap<Uuid, (Uuid, i32)>,
    /// The files and contents that were written, by their ids here.
    file_ids: Vec<Uuid>,
    content_ids: HashSet<Uuid>,
    /// Archive content id -> its size and hash.
    known: HashMap<Uuid, (i64, String)>,
    /// The contents that have their bytes.
    written: HashSet<Uuid>,
    /// The contents that need their bytes. `None` until those come.
    wanted: Option<HashSet<Uuid>>,
    /// The content that is being written.
    writing: Option<(Uuid, Chunker)>,
}

impl Writer<'_> {
    /// `text` with the ids that files and pages have here.
    pub(super) fn rewrite_ids(&self, text: &str) -> String {
        let text = relink_pages(text, &self.contents.short_ids);
        attachments::replace_ids(&text, |id| self.ids.changed(id))
    }

    pub(super) async fn queue_file(
        &mut self,
        at: At,
        a: AttachmentRecord,
    ) -> Result<(), ApplyError> {
        self.contents.files.push((at, a));
        if self.contents.files.len() >= BATCH {
            self.write_files().await?;
        }
        Ok(())
    }

    /// Write the queued files, with new ids where theirs are in use here. An id
    /// from the archive never stands for a file that was here before.
    pub(super) async fn write_files(&mut self) -> Result<(), ApplyError> {
        let files = std::mem::take(&mut self.contents.files);
        let Some((at, _)) = files.first() else {
            return Ok(());
        };
        let at = *at;
        let ids: Vec<Uuid> = files.iter().map(|(_, a)| a.id).collect();
        let taken = self.existing("attachments", &ids).await?;
        let contents: Vec<Uuid> = files.iter().map(|(_, a)| a.content_id).collect();
        let contents_taken = self.existing("attachment_contents", &contents).await?;
        let mut rows = Vec::with_capacity(files.len());
        for (_, a) in files {
            let copy = self.ids.is_copy(a.project_id);
            if taken.contains(&a.id) && !copy {
                self.regenerated += 1;
            }
            // The files of an archive share a content, but not with older ones.
            // Those of a sealed space can only have the same one as a project if
            // it is the same: the project's could have been changed.
            let is = (a.size_bytes, a.sha256.to_ascii_lowercase());
            let known = (self.contents.known)
                .entry(a.content_id)
                .or_insert_with(|| is.clone());
            if *known != is {
                *known = is;
                self.ids.fresh(a.content_id);
            }
            let content_id = if let Some(new) = self.ids.changed(a.content_id) {
                new
            } else if self.contents.content_ids.contains(&a.content_id) {
                a.content_id
            } else {
                let taken = contents_taken.contains(&a.content_id);
                self.ids.own(copy || taken, a.content_id)
            };
            self.contents.content_ids.insert(content_id);
            let id = self.ids.own(copy || taken.contains(&a.id), a.id);
            self.contents.file_ids.push(id);
            rows.push(ImportedFile {
                id,
                content_id,
                project_id: self.ids.get(a.project_id),
                uploaded_by: user_opt(self.res, a.uploaded_by),
                name: a.name,
                size_bytes: a.size_bytes,
                sha256: a.sha256.to_ascii_lowercase(),
                created_at: a.created_at,
            });
        }
        insert_files(self.conn, self.key, &rows)
            .await
            .map_err(|e| at_error(at, "files")(e.into()))
    }

    /// Queue a page: those of a project go in together.
    pub(super) async fn queue_page(&mut self, at: At, p: PageRecord) -> Result<(), ApplyError> {
        let same = |(_, q): &(At, PageRecord)| q.project_id == p.project_id;
        if !self.contents.pages.last().is_none_or(same) {
            self.write_pages().await?;
        }
        self.contents.pages.push((at, p));
        Ok(())
    }

    pub(super) async fn write_pages(&mut self) -> Result<(), ApplyError> {
        let pages = std::mem::take(&mut self.contents.pages);
        let Some((at, first)) = pages.first() else {
            return Ok(());
        };
        let (at, project) = (*at, first.project_id);
        let ids: Vec<Uuid> = pages.iter().map(|(_, p)| p.id).collect();
        let taken = self.existing("pages", &ids).await?;
        let short_ids: Vec<&str> = pages.iter().map(|(_, p)| p.short_id.as_str()).collect();
        let short_taken: Vec<String> =
            sqlx::query_scalar("SELECT short_id FROM pages WHERE short_id = ANY($1)")
                .persistent(false)
                .bind(&short_ids)
                .fetch_all(&mut *self.conn)
                .await?;
        let short_taken: HashSet<String> = short_taken.into_iter().collect();
        let copy = self.ids.is_copy(project);
        for (_, p) in &pages {
            let again = taken.contains(&p.id) || short_taken.contains(&p.short_id);
            if again && !copy {
                self.regenerated += 1;
            }
            self.ids.own(copy || taken.contains(&p.id), p.id);
            if copy || short_taken.contains(&p.short_id) {
                // 8 random characters of 31: the unique index refuses the rest.
                let new = new_short_id();
                self.contents.short_ids.insert(p.short_id.clone(), new);
            }
        }
        let project = self.ids.get(project);
        self.contents.with_pages.push(project);
        let rows: Vec<ImportedPage> = pages
            .into_iter()
            .map(|(_, p)| ImportedPage {
                id: self.ids.get(p.id),
                short_id: (self.contents.short_ids.get(&p.short_id).cloned()).unwrap_or(p.short_id),
                parent_id: p.parent_id.map(|id| self.ids.get(id)),
                slug: p.slug,
                slug_is_custom: p.slug_is_custom,
                rank: p.rank,
                version: p.version,
                created_by: user_opt(self.res, p.created_by),
                updated_by: user_opt(self.res, p.updated_by),
                created_at: p.created_at,
                updated_at: p.updated_at,
                deleted_at: p.deleted_at,
                deleted_by: user_opt(self.res, p.deleted_by),
                trash_root_id: p.trash_root_id.map(|id| self.ids.get(id)),
            })
            .collect();
        for p in &rows {
            self.contents.current.insert(p.id, (project, p.version));
        }
        insert_pages(self.conn, project, &rows)
            .await
            .map_err(|e| at_error(at, "pages")(e.into()))
    }

    /// The version as it is written here. `None`: its page is not there.
    pub(super) fn version(&mut self, v: &PageVersionRecord) -> Option<ImportedVersion> {
        let page_id = self.ids.get(v.page_id);
        let (project_id, current) = *self.contents.current.get(&page_id)?;
        let copy = self.ids.remapped(v.page_id);
        Some(ImportedVersion {
            id: self.ids.own(copy, v.id),
            page_id,
            project_id,
            version: v.version,
            title: rekey_references(&v.title, &self.renamed),
            body: self.rewrite(&v.body),
            author_id: user_opt(self.res, v.author_id),
            created_at: v.created_at,
            is_current: v.version == current,
        })
    }

    pub(super) async fn versions(
        &mut self,
        mut rows: Vec<(At, String, ImportedVersion)>,
    ) -> Result<(), ApplyError> {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.2.id).collect();
        let taken = self.existing("page_versions", &ids).await?;
        for (_, _, v) in &mut rows {
            if taken.contains(&v.id) {
                v.id = Uuid::now_v7();
                self.regenerated += 1;
            }
        }
        let first = rows.first().map(|r| (r.0, r.1.clone()));
        let all: Vec<ImportedVersion> = rows.iter().map(|r| r.2.clone()).collect();
        self.savepoint().await?;
        let written = insert_versions(self.conn, self.key, &all).await;
        let result = self.settle(written, first).await;
        if result.is_err() {
            // Name the row: retry one by one.
            for (at, what, v) in rows {
                insert_versions(self.conn, self.key, &[v])
                    .await
                    .map_err(at_error(at, &what))?;
            }
        }
        result
    }

    /// Every text is written: forget the files that none refers to, and check
    /// the space that the pages of each project take.
    async fn finish_texts(&mut self) -> Result<(), ApplyError> {
        let contents: Vec<Uuid> = self.contents.content_ids.iter().copied().collect();
        let mut wanted = drop_unused(self.conn, &self.contents.file_ids, &contents).await?;
        wanted.retain(|c| !self.contents.written.contains(c));
        share_kind(self.conn, &self.contents.file_ids).await?;
        self.contents.wanted = Some(wanted);
        let projects: HashSet<Uuid> = self.contents.current.values().map(|c| c.0).collect();
        for project in projects {
            check_space(self.conn, project).await?;
        }
        Ok(())
    }

    /// The pieces are cut anew: how the archive cuts them means nothing here.
    pub(super) async fn file_data(&mut self, d: AttachmentDataRecord) -> Result<(), ApplyError> {
        if self.contents.wanted.is_none() {
            self.finish_texts().await?;
        }
        let content = self.ids.get(d.content_id);
        if self.contents.writing.as_ref().map(|w| w.0) != Some(content) {
            self.end_file_data().await?;
            self.contents.writing = Some((content, Chunker::default()));
        }
        let wanted = self.contents.wanted.as_ref();
        if !wanted.is_some_and(|w| w.contains(&content)) {
            return Ok(());
        }
        self.contents.written.insert(content);
        let Some((_, chunker)) = self.contents.writing.as_mut() else {
            return Ok(());
        };
        let mut data = axum::body::Bytes::from(d.data);
        while chunker.fill(&mut data) {
            let (seq, chunk) = chunker.chunk();
            put_chunk(self.conn, self.key, content, seq, chunk).await?;
            chunker.next();
        }
        Ok(())
    }

    async fn end_file_data(&mut self) -> Result<(), ApplyError> {
        if let Some((content, chunker)) = self.contents.writing.take() {
            let (seq, rest) = chunker.chunk();
            if !rest.is_empty() {
                put_chunk(self.conn, self.key, content, seq, rest).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn finish_contents(&mut self) -> Result<(), ApplyError> {
        if self.contents.wanted.is_none() {
            self.finish_texts().await?;
        }
        self.end_file_data().await
    }

    /// Every project and space is written, with its files.
    pub(super) async fn finish_mentions(&mut self) -> Result<(), ApplyError> {
        Ok(forget_missing(self.conn, &self.contents.with_pages).await?)
    }

    /// Everything before is written, and a personal space begins. Its files and
    /// pages come after the texts and files of the projects.
    pub(super) async fn begin_space(&mut self) -> Result<(), ApplyError> {
        self.flush().await?;
        self.finish_contents().await?;
        self.contents.current.clear();
        self.contents.file_ids.clear();
        self.contents.wanted = None;
        Ok(())
    }
}
