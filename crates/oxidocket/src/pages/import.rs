// SPDX-License-Identifier: MPL-2.0

//! Pages from an archive. New rows only, with their ids, numbers, authors and
//! times as they were. Nobody is told, and nothing is published: the project is
//! new.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{MAX_BODY, MAX_TITLE, store, tree, versions};
use crate::{
    attachments::{Owner as Files, import::refer},
    crypto::SecretKey,
    error::ApiResult,
    pi,
    search::pages::keep_words,
    text_links::{self, Source},
    work::FieldErrors,
};

/// A page. Its title and body come with its current version.
#[derive(Debug, Clone)]
pub struct ImportedPage {
    pub id: Uuid,
    pub short_id: String,
    pub parent_id: Option<Uuid>,
    pub slug: String,
    pub slug_is_custom: bool,
    pub rank: String,
    pub version: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deleted_by: Option<Uuid>,
    pub trash_root_id: Option<Uuid>,
}

/// The pages of one project, which has none yet. In one statement, as each can
/// name any other as its parent.
pub async fn insert_pages(
    conn: &mut PgConnection,
    project_id: Uuid,
    pages: &[ImportedPage],
) -> sqlx::Result<()> {
    let column = |of: fn(&ImportedPage) -> Option<Uuid>| pages.iter().map(of).collect::<Vec<_>>();
    sqlx::query(
        "INSERT INTO pages (id, short_id, project_id, parent_id, title, slug, slug_is_custom, body, rank,
                            version, created_by, updated_by, created_at, updated_at, deleted_at,
                            deleted_by, trash_root_id)
         SELECT id, short_id, $1, parent_id, '', slug, slug_is_custom, '', rank, version, created_by,
                updated_by, created_at, updated_at, deleted_at, deleted_by, trash_root_id
           FROM unnest($2::uuid[], $3::text[], $4::uuid[], $5::text[], $6::bool[], $7::text[], $8::int[],
                       $9::uuid[], $10::uuid[], $11::timestamptz[], $12::timestamptz[],
                       $13::timestamptz[], $14::uuid[], $15::uuid[])
                AS x(id, short_id, parent_id, slug, slug_is_custom, rank, version, created_by, updated_by,
                     created_at, updated_at, deleted_at, deleted_by, trash_root_id)",
    )
    .bind(project_id)
    .bind(pages.iter().map(|p| p.id).collect::<Vec<_>>())
    .bind(pages.iter().map(|p| p.short_id.as_str()).collect::<Vec<_>>())
    .bind(column(|p| p.parent_id))
    .bind(pages.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>())
    .bind(pages.iter().map(|p| p.slug_is_custom).collect::<Vec<_>>())
    .bind(pages.iter().map(|p| p.rank.as_str()).collect::<Vec<_>>())
    .bind(pages.iter().map(|p| p.version).collect::<Vec<_>>())
    .bind(column(|p| p.created_by))
    .bind(column(|p| p.updated_by))
    .bind(pages.iter().map(|p| p.created_at).collect::<Vec<_>>())
    .bind(pages.iter().map(|p| p.updated_at).collect::<Vec<_>>())
    .bind(pages.iter().map(|p| p.deleted_at).collect::<Vec<_>>())
    .bind(column(|p| p.deleted_by))
    .bind(column(|p| p.trash_root_id))
    .execute(conn)
    .await?;
    Ok(())
}

/// A saved title and body.
#[derive(Debug, Clone)]
pub struct ImportedVersion {
    pub id: Uuid,
    pub page_id: Uuid,
    pub project_id: Uuid,
    pub version: i32,
    pub title: String,
    pub body: String,
    pub author_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    /// The one its page shows.
    pub is_current: bool,
}

/// The rules of a save, except that nothing is trimmed.
pub fn check_text(title: &str, body: &str) -> ApiResult<()> {
    let mut errors = FieldErrors::default();
    errors.text("title", title, 1, MAX_TITLE);
    errors.no_nul("body", body);
    if body.chars().count() > MAX_BODY {
        errors.add("body", format!("must be at most {MAX_BODY} characters"));
    }
    errors.finish()
}

/// Versions of pages that are there, and the text of those pages with it. What
/// is derived from a text is the same as in `store::save_text`.
pub async fn insert_versions(
    conn: &mut PgConnection,
    key: &SecretKey,
    versions: &[ImportedVersion],
) -> ApiResult<()> {
    let current: Vec<&ImportedVersion> = versions.iter().filter(|v| v.is_current).collect();
    let texts = |of: &[&ImportedVersion]| -> (Vec<String>, Vec<String>) {
        of.iter().map(|v| (v.title.clone(), v.body.clone())).unzip()
    };
    let all: Vec<&ImportedVersion> = versions.iter().collect();
    let (mut titles, mut bodies) = texts(&all);
    let (mut page_titles, mut page_bodies) = texts(&current);
    let mut slots = Vec::with_capacity(2 * (all.len() + current.len()));
    for (column, stored, stored_pages) in [
        ("title", &mut titles, &mut page_titles),
        ("body", &mut bodies, &mut page_bodies),
    ] {
        slots.extend(all.iter().zip(stored).map(|(v, text)| pi::Slot {
            owner: versions::owner(v.id, column),
            scope: pi::Scope::Project(v.project_id),
            text,
        }));
        slots.extend(current.iter().zip(stored_pages).map(|(v, text)| pi::Slot {
            owner: store::owner(v.page_id, column),
            scope: pi::Scope::Project(v.project_id),
            text,
        }));
    }
    pi::tokenise_new_batch(conn, key, &mut slots).await?;
    sqlx::query(
        "INSERT INTO page_versions (id, page_id, version, title, body, author_id, created_at)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::int[], $4::text[], $5::text[], $6::uuid[], $7::timestamptz[])",
    )
    .bind(all.iter().map(|v| v.id).collect::<Vec<_>>())
    .bind(all.iter().map(|v| v.page_id).collect::<Vec<_>>())
    .bind(all.iter().map(|v| v.version).collect::<Vec<_>>())
    .bind(&titles)
    .bind(&bodies)
    .bind(all.iter().map(|v| v.author_id).collect::<Vec<_>>())
    .bind(all.iter().map(|v| v.created_at).collect::<Vec<_>>())
    .execute(&mut *conn)
    .await?;
    if !current.is_empty() {
        let texts: HashMap<Uuid, (&String, &String)> = (current.iter().map(|v| v.page_id))
            .zip(page_titles.iter().zip(&page_bodies))
            .collect();
        sqlx::query(
            "UPDATE pages SET title = $2 -> id::text ->> 0, body = $2 -> id::text ->> 1
              WHERE id = ANY($1)",
        )
        .persistent(false)
        .bind(current.iter().map(|v| v.page_id).collect::<Vec<_>>())
        .bind(Json(texts))
        .execute(&mut *conn)
        .await?;
    }
    let pages = current.iter().map(|v| Source::Page(v.page_id));
    text_links::add(conn, pages.zip(page_bodies.iter().map(String::as_str))).await?;
    for ((v, title), body) in current.iter().zip(&page_titles).zip(&page_bodies) {
        keep_words(conn, v.page_id, title, body).await?;
    }
    let texts: Vec<_> = (versions.iter())
        .flat_map(|v| {
            let page = v.is_current.then_some(Files::Page(v.page_id));
            let owners = page.into_iter().chain([Files::PageVersion(v.id)]);
            owners.map(|owner| (v.project_id, owner, v.body.as_str()))
        })
        .collect();
    Ok(refer(conn, &texts).await?)
}

/// Refuse the import if the texts of a project take too much space.
pub async fn check_space(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<()> {
    tree::check_text(conn, project_id).await
}
