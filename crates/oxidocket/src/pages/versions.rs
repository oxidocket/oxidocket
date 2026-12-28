// SPDX-License-Identifier: MPL-2.0

//! The versions of a page: one for every saved title and body, the current
//! one included. Kept are the newest [`super::MAX_VERSIONS`], and all from the
//! last [`super::VERSION_DAYS`] days.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    Writer,
    store::{self, Edited, PagePatch, TextFrom},
};
use crate::{
    attachments::listed::HasText,
    auth::Viewer,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    user_ref_columns,
    users::{self, UserRef},
};

/// A version in the list, without its body.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PageVersionInfo {
    pub version: i32,
    pub title: String,
    pub author: Option<UserRef>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PageVersion {
    #[serde(flatten)]
    pub info: PageVersionInfo,
    /// Markdown, stored raw: clients must render it sanitized.
    pub body: String,
}

impl HasText for PageVersion {
    fn text(&self) -> &str {
        &self.body
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    version: i32,
    title: String,
    /// Empty in a list.
    body: String,
    created_at: DateTime<Utc>,
    author_id: Option<Uuid>,
    author_username_ct: Option<Vec<u8>>,
    author_display_name_ct: Option<Vec<u8>>,
    author_avatar_url_ct: Option<Vec<u8>>,
}

pub(super) fn owner(version_id: Uuid, column: &'static str) -> Owner {
    Owner::new("page_versions", version_id, column)
}

macro_rules! select {
    ($body:literal, $rest:literal) => {
        concat!(
            "SELECT v.id, v.version, v.title, ",
            $body,
            " AS body, v.created_at, ",
            user_ref_columns!("a", "author"),
            " FROM page_versions v LEFT JOIN users a ON a.id = v.author_id
              WHERE v.page_id = $1 ",
            $rest
        )
    };
}

async fn open(
    conn: &mut PgConnection,
    secret: &SecretKey,
    mut rows: Vec<Row>,
) -> ApiResult<Vec<PageVersion>> {
    let mut batch = pi::Batch::new();
    for r in &mut rows {
        batch.text(owner(r.id, "title"), &mut r.title);
        batch.text(owner(r.id, "body"), &mut r.body);
    }
    batch.resolve(conn, secret).await?;
    Ok(rows
        .into_iter()
        .map(|r| PageVersion {
            info: PageVersionInfo {
                version: r.version,
                title: r.title,
                author: users::user_ref(
                    secret,
                    r.author_id,
                    r.author_username_ct,
                    r.author_display_name_ct,
                    r.author_avatar_url_ct,
                ),
                created_at: r.created_at,
            },
            body: r.body,
        })
        .collect())
}

/// Versions of a page, newest first, below `before`, at most `limit + 1`.
pub async fn list(
    conn: &mut PgConnection,
    secret: &SecretKey,
    page_id: Uuid,
    before: Option<i32>,
    limit: u32,
) -> ApiResult<Vec<PageVersionInfo>> {
    let rows = sqlx::query_as(select!(
        "''",
        "AND ($2::int IS NULL OR v.version < $2) ORDER BY v.version DESC LIMIT $3"
    ))
    .bind(page_id)
    .bind(before)
    .bind(i64::from(limit) + 1)
    .fetch_all(&mut *conn)
    .await?;
    let versions = open(conn, secret, rows).await?;
    Ok(versions.into_iter().map(|v| v.info).collect())
}

/// Bytes of the text of a version.
pub async fn length(db: &PgPool, page_id: Uuid, version: i32) -> sqlx::Result<i32> {
    let length = sqlx::query_scalar(
        "SELECT octet_length(body) FROM page_versions WHERE page_id = $1 AND version = $2",
    )
    .bind(page_id)
    .bind(version)
    .fetch_optional(db)
    .await?;
    Ok(length.unwrap_or_default())
}

pub async fn get(
    conn: &mut PgConnection,
    secret: &SecretKey,
    page_id: Uuid,
    version: i32,
) -> ApiResult<PageVersion> {
    let rows = sqlx::query_as(select!("v.body", "AND v.version = $2"))
        .bind(page_id)
        .bind(version)
        .fetch_all(&mut *conn)
        .await?;
    open(conn, secret, rows)
        .await?
        .pop()
        .ok_or_else(|| ApiError::not_found("version"))
}

/// Save the title and body of an old version again, as a new version: nothing
/// is lost, whatever was written since. The writer holds the project's lock.
pub async fn restore(
    w: &mut Writer<'_>,
    viewer: Viewer,
    page_id: Uuid,
    version: i32,
) -> ApiResult<store::Page> {
    let old = get(w.conn, w.secret, page_id, version).await?;
    let patch = PagePatch {
        version: sqlx::query_scalar("SELECT version FROM pages WHERE id = $1")
            .bind(page_id)
            .fetch_one(&mut *w.conn)
            .await?,
        title: Some(old.info.title),
        body: Some(old.body),
        slug: None,
    };
    match store::update(w, viewer, page_id, patch, TextFrom::Version).await? {
        Edited::Saved(page) | Edited::Stale(page) => Ok(page),
    }
}
