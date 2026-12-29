// SPDX-License-Identifier: MPL-2.0

//! A page as it is shown elsewhere: in search results, lists of links and
//! notifications.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    paths,
    store::{self, Ancestor, PageProject, PageSpace},
};
use crate::{crypto::SecretKey, error::ApiResult, pi, work::access::ProjectKind};

/// What a page is called, where it is and how to get there.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PageCard {
    pub id: Uuid,
    /// `/p/<short id>` always leads to the page.
    pub short_id: String,
    pub title: String,
    /// The page's address in the web UI now.
    pub path: String,
    pub project: PageProject,
    /// `null` unless the page is in a personal project.
    pub space: Option<PageSpace>,
    /// The pages above this one, from the top level down.
    pub ancestors: Vec<Ancestor>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    short_id: String,
    title: String,
    slug: String,
    project_id: Uuid,
    project_key: Option<String>,
    project_name: String,
    project_kind: ProjectKind,
    space_name_ct: Option<Vec<u8>>,
}

/// The cards of these pages, by id. Access is the caller's to check.
pub async fn of(
    conn: &mut PgConnection,
    secret: &SecretKey,
    ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, PageCard>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.short_id, g.title, g.slug, g.project_id, p.name AS project_name,
                p.kind AS project_kind, CASE p.kind WHEN 'team' THEN p.key END AS project_key,
                n.name_ct AS space_name_ct
           FROM pages g
           JOIN projects p ON p.id = g.project_id
      LEFT JOIN space_names n ON n.project_id = p.id
          WHERE g.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut above = store::ancestors(conn, ids).await?;
    let mut batch = pi::Batch::new();
    for r in &mut rows {
        batch.text(store::owner(r.id, "title"), &mut r.title);
    }
    for a in above.values_mut().flatten() {
        batch.text(store::owner(a.id, "title"), &mut a.title);
    }
    batch.resolve(conn, secret).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let base = store::base(
                secret,
                r.project_id,
                r.project_key.as_ref(),
                r.space_name_ct.as_deref(),
            );
            let ancestors = above.remove(&r.id).unwrap_or_default();
            let slugs = ancestors.iter().map(|a| a.slug.as_str());
            let card = PageCard {
                path: paths::build(&base, slugs.chain([r.slug.as_str()]), &r.short_id),
                id: r.id,
                short_id: r.short_id,
                title: r.title,
                project: PageProject {
                    id: r.project_id,
                    key: r.project_key,
                    name: r.project_name,
                    kind: r.project_kind,
                },
                space: PageSpace::of(base),
                ancestors,
            };
            (r.id, card)
        })
        .collect())
}
