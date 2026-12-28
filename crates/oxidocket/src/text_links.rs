// SPDX-License-Identifier: MPL-2.0

//! What the texts of pages and tickets mention: pages (by the short id in their
//! address) and tickets (`OXI-42`, or the address), and the way back.
//!
//! **Writing.** Every save of a page's body, a ticket's description or a
//! comment calls [`sync`] (an import, [`add`]) with the text as stored, in its
//! transaction, after the row itself. Only what the text says is kept: whether
//! the target exists, and who may see it, is found out by whoever reads.
//!
//! **Reading.** The lists hold only what the reader can open: neither the
//! trash nor an area that is off. They say nothing about what was left out,
//! and look only at texts in projects the reader can see, so not even the time
//! they take tells of others.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use url::Origin;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::Viewer,
    crypto::SecretKey,
    error::ApiResult,
    pages::cards::{self, PageCard},
    search::guard,
    work::{
        issues::projects_of,
        links::{LinkedIssue, linked_issues},
        markdown_refs::{issue_on, page_on, refs},
    },
};

/// The most things one text links to. More are left out, tickets first: a text
/// can hold tens of thousands of keys.
pub const MAX_LINKS: usize = 500;
/// Rows per statement of an import.
const BATCH: usize = 10_000;

/// Whose text it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Page(Uuid),
    /// Its description.
    Issue(Uuid),
    Comment(Uuid),
}

/// Something a text mentions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A page, by its short id. In a row, one of a full address is what
    /// [`page_on`] makes of it, and a ticket by a full address what [`issue_on`]
    /// does: whether it is one of ours, whoever reads the row finds out.
    Page(String),
    /// A ticket, by the key of its project and its number.
    Issue(String, i64),
}

/// The columns of the rows to write.
#[derive(Default)]
struct Rows {
    page: Vec<Option<Uuid>>,
    issue: Vec<Option<Uuid>>,
    comment: Vec<Option<Uuid>>,
    to_page: Vec<Option<String>>,
    to_key: Vec<Option<String>>,
    to_number: Vec<Option<i64>>,
}

impl Rows {
    /// `text` as stored: an address is a reference there, so a key in one
    /// (`OXI-42@example.com`) is not found, and no part of it kept.
    fn add(&mut self, source: Source, text: &str) {
        let (page, issue, comment) = match source {
            Source::Page(id) => (Some(id), None, None),
            Source::Issue(id) => (None, Some(id), None),
            Source::Comment(id) => (None, None, Some(id)),
        };
        let found = refs(text);
        let addresses = found.pages.into_iter().chain(found.issues_elsewhere);
        let pages = addresses.map(Target::Page);
        let issues = found.issues.iter().filter_map(|key| {
            let (project, number) = key.rsplit_once('-')?;
            Some(Target::Issue(project.to_owned(), number.parse().ok()?))
        });
        for target in pages.chain(issues).take(MAX_LINKS) {
            let (to_page, to_key, to_number) = match target {
                Target::Page(id) => (Some(id), None, None),
                Target::Issue(key, number) => (None, Some(key), Some(number)),
            };
            self.page.push(page);
            self.issue.push(issue);
            self.comment.push(comment);
            self.to_page.push(to_page);
            self.to_key.push(to_key);
            self.to_number.push(to_number);
        }
    }

    /// The project of each row. An import writes many: see "No joins for
    /// thousands of rows" in docs/ARCHITECTURE.md, Database.
    async fn projects(&self, conn: &mut PgConnection) -> sqlx::Result<Vec<Option<Uuid>>> {
        let mut project: HashMap<Uuid, Uuid> = HashMap::new();
        let pages: Vec<Uuid> = distinct(&self.page);
        if !pages.is_empty() {
            let found: Vec<(Uuid, Uuid)> =
                sqlx::query_as("SELECT id, project_id FROM pages WHERE id = ANY($1)")
                    .persistent(false)
                    .bind(pages)
                    .fetch_all(&mut *conn)
                    .await?;
            project.extend(found);
        }
        let comments = distinct(&self.comment);
        let mut issue_of: HashMap<Uuid, Uuid> = HashMap::new();
        if !comments.is_empty() {
            let found: Vec<(Uuid, Uuid)> =
                sqlx::query_as("SELECT id, issue_id FROM comments WHERE id = ANY($1)")
                    .persistent(false)
                    .bind(comments)
                    .fetch_all(&mut *conn)
                    .await?;
            issue_of.extend(found);
        }
        let mut issues = distinct(&self.issue);
        issues.extend(issue_of.values());
        if !issues.is_empty() {
            project.extend(projects_of(conn, &issues).await?);
        }
        let texts = self.page.iter().zip(&self.issue).zip(&self.comment);
        Ok(texts
            .map(|((page, issue), comment)| {
                let of_comment = comment.and_then(|c| issue_of.get(&c).copied());
                project.get(&page.or(*issue).or(of_comment)?).copied()
            })
            .collect())
    }

    async fn insert(self, conn: &mut PgConnection) -> sqlx::Result<()> {
        let project = self.projects(conn).await?;
        for from in (0..self.page.len()).step_by(BATCH) {
            let part = from..(from + BATCH).min(self.page.len());
            sqlx::query(
                "INSERT INTO text_links (project_id, page_id, issue_id, comment_id, to_page, to_key, to_number)
                 SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[], $5::text[], $6::text[], $7::bigint[])
                 ON CONFLICT DO NOTHING",
            )
            .bind(&project[part.clone()])
            .bind(&self.page[part.clone()])
            .bind(&self.issue[part.clone()])
            .bind(&self.comment[part.clone()])
            .bind(&self.to_page[part.clone()])
            .bind(&self.to_key[part.clone()])
            .bind(&self.to_number[part])
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }
}

fn distinct(ids: &[Option<Uuid>]) -> Vec<Uuid> {
    let ids: BTreeSet<Uuid> = ids.iter().flatten().copied().collect();
    ids.into_iter().collect()
}

/// Keep the links of a text that was just saved.
pub async fn sync(conn: &mut PgConnection, source: Source, text: &str) -> sqlx::Result<()> {
    let mut rows = Rows::default();
    rows.add(source, text);
    let (page, issue, comment) = match source {
        Source::Page(id) => (Some(id), None, None),
        Source::Issue(id) => (None, Some(id), None),
        Source::Comment(id) => (None, None, Some(id)),
    };
    sqlx::query(
        "DELETE FROM text_links l
          WHERE (l.page_id = $1 OR l.issue_id = $2 OR l.comment_id = $3)
            AND NOT EXISTS (SELECT 1 FROM unnest($4::text[], $5::text[], $6::bigint[])
                                          AS x(to_page, to_key, to_number)
                             WHERE x.to_page = l.to_page
                                OR (x.to_key = l.to_key AND x.to_number = l.to_number))",
    )
    .bind(page)
    .bind(issue)
    .bind(comment)
    .bind(&rows.to_page)
    .bind(&rows.to_key)
    .bind(&rows.to_number)
    .execute(&mut *conn)
    .await?;
    rows.insert(conn).await
}

/// The links of texts that are new.
pub async fn add<'a>(
    conn: &mut PgConnection,
    texts: impl IntoIterator<Item = (Source, &'a str)>,
) -> sqlx::Result<()> {
    let mut rows = Rows::default();
    for (source, text) in texts {
        rows.add(source, text);
    }
    rows.insert(conn).await
}

// ------------------------------------------------------------------ reading

/// Something that mentions a page.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Backlink {
    /// An issue, in its description or a comment.
    Ticket {
        ticket: LinkedIssue,
        updated_at: DateTime<Utc>,
    },
    Page {
        page: PageCard,
        updated_at: DateTime<Utc>,
    },
}

impl Backlink {
    /// The page, unless it is a ticket.
    pub fn page(self) -> Option<PageCard> {
        match self {
            Self::Page { page, .. } => Some(page),
            Self::Ticket { .. } => None,
        }
    }

    pub fn cursor(&self) -> Cursor {
        match self {
            Self::Ticket { ticket, updated_at } => (*updated_at, ticket.id),
            Self::Page { page, updated_at } => (*updated_at, page.id),
        }
    }
}

/// `(updated_at, id)` of the last entry.
pub type Cursor = (DateTime<Utc>, Uuid);

/// Which kinds of text a list looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    Pages,
    PagesAndTickets,
}

/// What mentions `target`, last changed first, at most `limit + 1`: only what
/// `viewer` can see, and not the page `target` itself. A full address counts
/// if it is one of `server`, this one.
#[allow(clippy::too_many_arguments)]
pub async fn backlinks(
    conn: &mut PgConnection,
    secret: &SecretKey,
    server: Option<&Origin>,
    viewer: Viewer,
    target: &Target,
    from: From,
    after: Option<Cursor>,
    limit: u32,
) -> ApiResult<Vec<Backlink>> {
    let visible = guard::readable(conn, viewer).await?;
    let tickets = match from {
        From::Pages => Vec::new(),
        From::PagesAndTickets => visible.tickets,
    };
    let (addresses, key, number) = match target {
        Target::Page(id) => {
            let mut ways = vec![id.clone()];
            ways.extend(server.and_then(|server| page_on(server, id)));
            (ways, None, None)
        }
        Target::Issue(key, number) => {
            let way = server.and_then(|server| issue_on(server, key, *number));
            (Vec::from_iter(way), Some(key), Some(number))
        }
    };
    let (after_at, after_id) = after.unzip();
    // One arm per index on the target: an OR of both would read more.
    let found: Vec<(bool, Uuid, DateTime<Utc>)> = sqlx::query_as(
        "WITH l AS (
             SELECT project_id, page_id, issue_id, comment_id FROM text_links
              WHERE to_page = ANY($1) AND project_id = ANY($4)
              UNION ALL
             SELECT project_id, page_id, issue_id, comment_id FROM text_links
              WHERE to_key = $2 AND to_number = $3 AND project_id = ANY($4))
         SELECT * FROM (
             SELECT true AS is_page, g.id, g.updated_at
               FROM l JOIN pages g ON g.id = l.page_id
              WHERE g.project_id = ANY($5) AND g.deleted_at IS NULL
                AND g.short_id <> ALL($1)
              UNION
             SELECT false, i.id, i.updated_at
               FROM l LEFT JOIN comments c ON c.id = l.comment_id
               JOIN issues i ON i.id = COALESCE(l.issue_id, c.issue_id)
              WHERE i.project_id = ANY($6)) x
          WHERE $7::timestamptz IS NULL OR (x.updated_at, x.id) < ($7, $8)
          ORDER BY x.updated_at DESC, x.id DESC
          LIMIT $9",
    )
    .bind(addresses)
    .bind(key)
    .bind(number)
    .bind([visible.pages.as_slice(), &tickets].concat())
    .bind(&visible.pages)
    .bind(&tickets)
    .bind(after_at)
    .bind(after_id)
    .bind(i64::from(limit) + 1)
    .fetch_all(&mut *conn)
    .await?;
    let ids = |pages: bool| -> Vec<Uuid> {
        let kind = found.iter().filter(|(is_page, ..)| *is_page == pages);
        kind.map(|(_, id, _)| *id).collect()
    };
    let mut pages = cards::of(conn, secret, &ids(true)).await?;
    let mut tickets = linked_issues(conn, secret, &ids(false)).await?;
    Ok(found
        .into_iter()
        .filter_map(|(is_page, id, updated_at)| {
            if is_page {
                let page = pages.remove(&id)?;
                Some(Backlink::Page { page, updated_at })
            } else {
                let ticket = tickets.remove(&id)?;
                Some(Backlink::Ticket { ticket, updated_at })
            }
        })
        .collect())
}

/// What some references lead to, for the reader: only what they can open.
#[derive(Debug, Serialize, ToSchema)]
pub struct Resolved {
    pub issues: Vec<LinkedIssue>,
    pub pages: Vec<PageCard>,
}

/// Look up tickets by key and pages by short id. One that is hidden, in the
/// trash, or switched off is left out like one that never existed.
pub async fn resolve(
    conn: &mut PgConnection,
    secret: &SecretKey,
    viewer: Viewer,
    issues: &BTreeSet<(String, i64)>,
    pages: &BTreeSet<String>,
) -> ApiResult<Resolved> {
    let (keys, numbers): (Vec<&String>, Vec<i64>) = issues.iter().map(|(k, n)| (k, *n)).unzip();
    let issue_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id
           FROM (SELECT id, key FROM projects
                  WHERE key = ANY($2) AND ticket_role_of($1, id) IS NOT NULL) p
           JOIN unnest($2::text[], $3::bigint[]) AS x(key, number) ON x.key = p.key
           JOIN issues i ON i.project_id = p.id AND i.number = x.number
          ORDER BY p.key, i.number",
    )
    .bind(viewer.user_id)
    .bind(&keys)
    .bind(&numbers)
    .fetch_all(&mut *conn)
    .await?;
    let page_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM pages
          WHERE short_id = ANY($2) AND deleted_at IS NULL AND page_role_of($1, project_id, $3) IS NOT NULL
          ORDER BY short_id",
    )
    .bind(viewer.user_id)
    .bind(pages.iter().collect::<Vec<_>>())
    .bind(viewer.reach)
    .fetch_all(&mut *conn)
    .await?;
    let mut found = linked_issues(conn, secret, &issue_ids).await?;
    let issues = issue_ids.iter().filter_map(|id| found.remove(id)).collect();
    let mut found = cards::of(conn, secret, &page_ids).await?;
    let pages = page_ids.iter().filter_map(|id| found.remove(id)).collect();
    Ok(Resolved { issues, pages })
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn a_text_keeps_a_bounded_number_of_links_pages_first() {
        let mut text = String::from("[a](/p/k7m2qx9a) ");
        for n in 1..5_000 {
            write!(text, "OXI-{n} ").unwrap();
        }
        let mut rows = Rows::default();
        rows.add(Source::Page(Uuid::nil()), &text);
        assert_eq!(rows.page.len(), MAX_LINKS);
        assert_eq!(rows.to_page[0].as_deref(), Some("k7m2qx9a"));
        assert!(rows.to_page[1..].iter().all(Option::is_none));
    }
}
