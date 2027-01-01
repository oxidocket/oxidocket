// SPDX-License-Identifier: MPL-2.0

//! What [`Analyzer`] checks about pages and attachments. Findings name a page
//! by its short id and a file by its id: never by a title or a name.

use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    analysis::{Analyzer, Finding},
    codec::At,
    format::{AttachmentDataRecord, AttachmentRecord, Entity, PageRecord, PageVersionRecord},
};
use crate::{
    attachments,
    chunks::CHUNK,
    pages::{self, import::check_text, paths},
    work::rank,
};

struct Page {
    project: Uuid,
    short_id: String,
    parent: Option<Uuid>,
    trash_root: Option<Uuid>,
    version: i32,
    /// Its current version is there.
    has_text: bool,
    line: u64,
}

#[derive(Default)]
pub(super) struct Pages {
    all: HashMap<Uuid, Page>,
    short_ids: HashSet<String>,
    ranks: HashSet<(Uuid, String)>,
    slugs: HashSet<(Uuid, String)>,
    /// Bytes of the texts of each project, as the database counts them.
    text: HashMap<Uuid, i64>,
    /// The page and number of the last version: they are in order.
    last_version: Option<(Uuid, i32)>,
}

struct Content {
    size: i64,
    sha256: String,
    line: u64,
    complete: bool,
}

/// The content that is being read.
struct Reading {
    content: Uuid,
    next: i32,
    size: i64,
    hash: Sha256,
    at: At,
}

#[derive(Default)]
pub(super) struct Files {
    /// The files that no text referred to so far, with their project.
    unused: HashMap<Uuid, Uuid>,
    all: HashMap<Uuid, Uuid>,
    contents: HashMap<Uuid, Content>,
    reading: Option<Reading>,
    last_content: Option<Uuid>,
}

impl Files {
    /// Note which files a text of `project` refers to.
    pub fn used_by(&mut self, project: Uuid, text: &str) {
        if self.unused.is_empty() {
            return;
        }
        for id in attachments::referenced(&[text]) {
            if self.unused.get(&id) == Some(&project) {
                self.unused.remove(&id);
            }
        }
    }
}

impl Analyzer {
    fn bad_field(&mut self, at: At, record: &str, field: &str, problem: &str) {
        self.error(Finding::at(
            "invalid_field",
            at,
            record,
            Some(field),
            problem,
        ));
    }

    /// How many pages a project or space has, and what its files take.
    fn sizes(&mut self, id: Uuid) -> Option<(&mut u64, &mut i64)> {
        let projects = (self.projects.iter_mut())
            .map(|p| (p.record.id, &mut p.pages, &mut p.attachment_bytes));
        let spaces =
            (self.spaces.iter_mut()).map(|s| (s.id, &mut s.pages, &mut s.attachment_bytes));
        projects
            .chain(spaces)
            .find(|(of, ..)| *of == id)
            .map(|(_, pages, bytes)| (pages, bytes))
    }

    /// Every project and space, what to call it, and how many pages it has.
    fn with_pages(&self) -> impl Iterator<Item = (Uuid, String, u64)> {
        let projects = (self.projects.iter()).map(|p| {
            let name = format!("project {}", super::format::clip(&p.record.key));
            (p.record.id, name, p.pages)
        });
        projects.chain(
            self.spaces
                .iter()
                .map(|s| (s.id, "the personal project".to_owned(), s.pages)),
        )
    }

    pub(super) fn attachment(&mut self, at: At, a: &AttachmentRecord) {
        let rec = format!("file {}", a.id);
        self.unique_id(at, &rec, a.id);
        self.user_ref(at, &rec, "uploaded_by", a.uploaded_by);
        if !self.project_ref(at, &rec, a.project_id) {
            return;
        }
        if a.size_bytes < 1 {
            self.bad_field(at, &rec, "size_bytes", "must be at least 1");
            return;
        }
        if a.sha256.len() != 64 || !a.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            self.bad_field(at, &rec, "sha256", "is not a SHA-256 hash");
        }
        if a.name.contains('\0') || a.name.chars().count() > 1000 {
            self.bad_field(at, &rec, "name", "is not a valid file name");
        }
        if let Some((_, bytes)) = self.sizes(a.project_id) {
            *bytes = bytes.saturating_add(a.size_bytes);
        }
        self.files.all.insert(a.id, a.project_id);
        self.files.unused.insert(a.id, a.project_id);
        let known = self.files.contents.entry(a.content_id).or_insert(Content {
            size: a.size_bytes,
            sha256: a.sha256.clone(),
            line: at.line,
            complete: false,
        });
        if known.size != a.size_bytes || known.sha256 != a.sha256 {
            self.bad_field(
                at,
                &rec,
                "content_id",
                "another file has the same content, but another size or hash",
            );
        }
    }

    pub(super) fn attachment_data(&mut self, at: At, d: &AttachmentDataRecord) {
        let rec = format!("content {}", d.content_id);
        if self.files.reading.as_ref().map(|r| r.content) != Some(d.content_id) {
            self.end_content();
            let known = self.files.contents.contains_key(&d.content_id);
            if !known || self.files.last_content.is_some_and(|l| l >= d.content_id) {
                self.bad_field(
                    at,
                    &rec,
                    "content_id",
                    "belongs to no file in attachments.ndjson, or is not in order",
                );
                // One problem for each content, not for each of its lines.
                self.files.last_content = self.files.last_content.max(Some(d.content_id));
            }
            self.files.reading = Some(Reading {
                content: d.content_id,
                next: 0,
                size: 0,
                hash: Sha256::new(),
                at,
            });
        }
        let Some(reading) = self.files.reading.as_mut() else {
            return;
        };
        let expected = reading.next;
        reading.next = reading.next.saturating_add(1);
        reading.size += i64::try_from(d.data.len()).unwrap_or(i64::MAX);
        reading.hash.update(&d.data);
        if d.seq != expected {
            self.bad_field(at, &rec, "seq", "is not the next number");
        }
        if !(1..=CHUNK).contains(&d.data.len()) {
            self.bad_field(at, &rec, "data", "must be 1 byte to 1 MiB");
        }
    }

    /// The last line of a content was read: is it what its files say?
    fn end_content(&mut self) {
        let Some(r) = self.files.reading.take() else {
            return;
        };
        self.files.last_content = self.files.last_content.max(Some(r.content));
        let Some(content) = self.files.contents.get_mut(&r.content) else {
            return;
        };
        content.complete = true;
        if content.size != r.size
            || !content
                .sha256
                .eq_ignore_ascii_case(&hex::encode(r.hash.finalize()))
        {
            let rec = format!("content {}", r.content);
            self.error(Finding::at(
                "damaged_file",
                r.at,
                &rec,
                None,
                "has another size or hash than attachments.ndjson says",
            ));
        }
    }

    pub(super) fn finish_files(&mut self) {
        self.end_content();
        let mut missing: Vec<(u64, Uuid)> = (self.files.contents.iter())
            .filter(|(_, c)| !c.complete)
            .map(|(id, c)| (c.line, *id))
            .collect();
        missing.sort_unstable();
        for (line, id) in missing {
            let at = At {
                entity: Entity::Attachments,
                line,
            };
            self.error(Finding::at(
                "missing_reference",
                at,
                &format!("content {id}"),
                Some("content_id"),
                "has no bytes in attachment_data.ndjson",
            ));
        }
        let unused = self.files.unused.len() as u64;
        if unused > 0 {
            self.warn(
                Finding::new(
                    "unused_files",
                    format!("{unused} files that no text refers to are left out"),
                )
                .count(unused),
            );
        }
    }

    pub(super) fn page(&mut self, at: At, p: PageRecord) {
        let rec = format!("page {}", super::format::clip(&p.short_id));
        self.unique_id(at, &rec, p.id);
        for (field, user) in [
            ("created_by", p.created_by),
            ("updated_by", p.updated_by),
            ("deleted_by", p.deleted_by),
        ] {
            self.user_ref(at, &rec, field, user);
        }
        if !self.project_ref(at, &rec, p.project_id) {
            return;
        }
        if let Some((pages, _)) = self.sizes(p.project_id) {
            *pages += 1;
        }
        if !paths::is_short_id(&p.short_id) {
            self.bad_field(at, &rec, "short_id", "is not a short id");
        }
        if !self.pages.short_ids.insert(p.short_id.clone()) {
            self.bad_field(at, &rec, "short_id", "another page has the same");
        }
        if !paths::is_slug(&p.slug) {
            self.bad_field(at, &rec, "slug", "cannot be part of an address");
        }
        let list = p.parent_id.unwrap_or(p.project_id);
        if p.deleted_at.is_none() && !self.pages.slugs.insert((list, p.slug)) {
            self.bad_field(at, &rec, "slug", "another page beside it has the same");
        }
        if !rank::is_valid(&p.rank) {
            self.bad_field(at, &rec, "rank", "is not a valid rank");
        }
        if !self.pages.ranks.insert((list, p.rank)) {
            self.bad_field(at, &rec, "rank", "another page beside it has the same");
        }
        if p.version < 1 {
            self.bad_field(at, &rec, "version", "must be at least 1");
        }
        if p.deleted_at.is_some() != p.trash_root_id.is_some() {
            self.bad_field(
                at,
                &rec,
                "trash_root_id",
                "must be set together with deleted_at",
            );
        }
        let page = Page {
            project: p.project_id,
            short_id: p.short_id,
            parent: p.parent_id,
            trash_root: p.trash_root_id,
            version: p.version,
            has_text: false,
            line: at.line,
        };
        self.pages.all.insert(p.id, page);
    }

    /// Every page is there: they are trees, and what is in the trash hangs
    /// together.
    pub(super) fn check_tree(&mut self) {
        let mut problems: Vec<(u64, String, &str, String)> = Vec::new();
        let all = &self.pages.all;
        for (id, page) in all {
            let mut problem = |field, text: &str| {
                let rec = format!("page {}", super::format::clip(&page.short_id));
                problems.push((page.line, rec, field, text.to_owned()));
            };
            let parent = page.parent.map(|p| all.get(&p));
            if let Some(parent) = parent {
                if parent.is_none_or(|p| p.project != page.project) {
                    problem("parent_id", "is not a page of the same project");
                    continue;
                }
                if page.trash_root.is_none() && parent.is_some_and(|p| p.trash_root.is_some()) {
                    problem("parent_id", "is in the trash, but the page is not");
                }
            }
            // Either the page itself, or its parent went with the same one.
            if let Some(root) = page.trash_root
                && root != *id
                && parent.flatten().and_then(|p| p.trash_root) != Some(root)
            {
                problem("trash_root_id", "is neither the page nor one above it");
            }
            // What is in the trash can hang below a page that is deep already.
            let most = pages::MAX_DEPTH * if page.trash_root.is_some() { 2 } else { 1 };
            let levels = std::iter::successors(Some(page), |p| all.get(&p.parent?))
                .take(most + 1)
                .count();
            if levels > most {
                problem("parent_id", "makes a circle, or too many levels");
            }
        }
        problems.sort_unstable();
        let most = u64::try_from(pages::MAX_PAGES).unwrap_or(u64::MAX);
        let full: Vec<Finding> = (self.with_pages())
            .filter(|(.., pages)| *pages > most)
            .map(|(_, name, _)| {
                Finding::new(
                    "too_many_pages",
                    format!("pages.ndjson: {name} has more than {most} pages"),
                )
            })
            .collect();
        for (line, rec, field, text) in problems {
            let at = At {
                entity: Entity::Pages,
                line,
            };
            self.bad_field(at, &rec, field, &text);
        }
        for f in full {
            self.error(f);
        }
    }

    pub(super) fn page_version(&mut self, at: At, v: &PageVersionRecord) {
        let page = self.pages.all.get_mut(&v.page_id);
        let rec = page.as_ref().map_or_else(
            || format!("version {}", v.id),
            |p| {
                format!(
                    "version {} of page {}",
                    v.version,
                    super::format::clip(&p.short_id)
                )
            },
        );
        let bytes = i64::try_from(v.title.len() + v.body.len()).unwrap_or(i64::MAX);
        let mut wrong_number = v.version < 1;
        let known = page.is_some();
        if let Some(page) = page {
            wrong_number |= v.version > page.version;
            let is_current = v.version == page.version;
            page.has_text |= is_current;
            *self.pages.text.entry(page.project).or_default() +=
                if is_current { 2 * bytes } else { bytes };
            self.files.used_by(page.project, &v.body);
        }
        self.unique_id(at, &rec, v.id);
        self.user_ref(at, &rec, "author_id", v.author_id);
        if !known {
            self.error(Finding::at(
                "missing_reference",
                at,
                &rec,
                Some("page_id"),
                "refers to a page that is not in pages.ndjson",
            ));
        }
        if wrong_number {
            self.bad_field(at, &rec, "version", "is not between 1 and that of its page");
        }
        let place = Some((v.page_id, v.version));
        if self.pages.last_version >= place {
            self.bad_field(at, &rec, "version", "appears twice, or is not in order");
        }
        self.pages.last_version = place;
        self.invalid(at, &rec, check_text(&v.title, &v.body));
    }

    pub(super) fn finish_pages(&mut self) {
        let mut without: Vec<(u64, String)> = (self.pages.all.values())
            .filter(|p| !p.has_text)
            .map(|p| (p.line, format!("page {}", super::format::clip(&p.short_id))))
            .collect();
        without.sort_unstable();
        for (line, rec) in without {
            let at = At {
                entity: Entity::Pages,
                line,
            };
            self.error(Finding::at(
                "missing_reference",
                at,
                &rec,
                Some("version"),
                "is not in page_versions.ndjson",
            ));
        }
        let text = &self.pages.text;
        let too_much: Vec<String> = (self.with_pages())
            .filter(|(id, ..)| text.get(id).is_some_and(|b| *b > pages::MAX_TEXT))
            .map(|(_, name, _)| name)
            .collect();
        for name in too_much {
            self.error(Finding::new(
                "too_much_text",
                format!(
                    "page_versions.ndjson: the pages of {name} and their versions take more than {} GiB",
                    pages::MAX_TEXT >> 30
                ),
            ));
        }
    }
}
