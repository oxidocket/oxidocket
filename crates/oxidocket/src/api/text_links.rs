// SPDX-License-Identifier: MPL-2.0

//! What mentions a page or a ticket, and what the links in a text lead to.
//! Things the caller cannot see are left out without a word: nothing in an
//! answer differs from one where they do not exist.

use std::collections::BTreeSet;

use axum::{
    Json,
    extract::{Path, State},
};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::QueryParams,
        pagination::{Page, PageParams},
    },
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult, Problem},
    pages::{access as page_access, cards::PageCard, paths},
    state::AppState,
    text_links::{self, Backlink, Resolved, Target},
    work::access::{self, parse_issue_key},
};

/// What mentions a page: other pages, and tickets that link to it in their
/// description or a comment. Last changed first; only what you can see.
#[utoipa::path(
    get, path = "/pages/{page}/backlinks", tag = "pages", operation_id = "listPageBacklinks",
    params(("page" = String, Path, description = "Page id or short id"), PageParams),
    responses((status = 200, body = Page<Backlink>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn page_backlinks(
    State(state): State<AppState>,
    user: AuthUser,
    Path(page): Path<String>,
    QueryParams(params): QueryParams<PageParams>,
) -> ApiResult<Json<Page<Backlink>>> {
    let mut conn = state.db.acquire().await?;
    let page = page_access::page(&mut conn, user.id, &page, ProjectRole::Viewer).await?;
    let short_id = sqlx::query_scalar("SELECT short_id FROM pages WHERE id = $1")
        .bind(page.id)
        .fetch_one(&mut *conn)
        .await?;
    let rows = text_links::backlinks(
        &mut conn,
        &state.config.secret_key,
        user.id,
        &Target::Page(short_id),
        text_links::From::PagesAndTickets,
        params.after()?,
        params.limit(),
    )
    .await?;
    Ok(Json(Page::from_rows(
        rows,
        params.limit(),
        Backlink::cursor,
    )))
}

/// The pages that mention a ticket by its key, last changed first; only those
/// you can see.
#[utoipa::path(
    get, path = "/issues/{issue_key}/pages", tag = "issues", operation_id = "listIssuePages",
    params(("issue_key" = String, Path, description = "Issue key or id"), PageParams),
    responses((status = 200, body = Page<PageCard>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn issue_pages(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue): Path<String>,
    QueryParams(params): QueryParams<PageParams>,
) -> ApiResult<Json<Page<PageCard>>> {
    let issue = access::issue(&state.db, &user, &issue, ProjectRole::Viewer).await?;
    let (key, number) = parse_issue_key(&issue.key).ok_or_else(|| ApiError::not_found("issue"))?;
    let rows = text_links::backlinks(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        user.id,
        &Target::Issue(key, number),
        text_links::From::Pages,
        params.after()?,
        params.limit(),
    )
    .await?;
    let found = Page::from_rows(rows, params.limit(), Backlink::cursor);
    Ok(Json(Page {
        items: found.items.into_iter().filter_map(Backlink::page).collect(),
        next_cursor: found.next_cursor,
    }))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ReferenceQuery {
    /// Comma-separated issue keys (`OXI-42`), at most 100.
    #[serde(default)]
    issues: String,
    /// Comma-separated short ids of pages, at most 100.
    #[serde(default)]
    pages: String,
    /// Comma-separated ids of attachments, at most 100.
    #[serde(default)]
    files: String,
}

/// The most references of a kind in one request.
const MAX_REFERENCES: usize = 100;

fn list<'a>(field: &str, text: &'a str) -> ApiResult<Vec<&'a str>> {
    let items: Vec<&str> = text
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(MAX_REFERENCES + 1)
        .collect();
    if items.len() > MAX_REFERENCES {
        return Err(ApiError::invalid(field, "at most 100"));
    }
    Ok(items)
}

/// Look up many issue keys, page ids and attachments at once, for the links in
/// a text: the title, and the status or the address; of attachments only which
/// of them you can read. What is missing from the answer does
/// not exist or is not for you, and the answer does not say which.
#[utoipa::path(
    get, path = "/references", tag = "search", operation_id = "resolveReferences",
    params(ReferenceQuery),
    responses((status = 200, body = Resolved), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn resolve(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<ReferenceQuery>,
) -> ApiResult<Json<Resolved>> {
    let issues: BTreeSet<_> = list("issues", &q.issues)?
        .into_iter()
        .filter_map(parse_issue_key)
        .collect();
    let pages: BTreeSet<_> = list("pages", &q.pages)?
        .into_iter()
        .filter(|id| paths::is_short_id(id))
        .map(str::to_owned)
        .collect();
    let files: BTreeSet<_> = list("files", &q.files)?
        .into_iter()
        .filter_map(|id| Uuid::try_parse(id).ok())
        .collect();
    let mut conn = state.db.acquire().await?;
    let key = &state.config.secret_key;
    let found = text_links::resolve(&mut conn, key, user.id, &issues, &pages, &files).await?;
    Ok(Json(found))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(page_backlinks))
        .routes(routes!(issue_pages))
        .routes(routes!(resolve))
}
