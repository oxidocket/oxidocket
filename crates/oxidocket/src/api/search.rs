// SPDX-License-Identifier: MPL-2.0

//! Search API: OQL issue search, validation and autocomplete, the global
//! quick search, and saved filters. See `docs/oql.md`.
//!
//! Database-backed search endpoints take one of the caller's search slots
//! (`search::guard`): too many at once from one user is a 429 with
//! `Retry-After`. Invalid OQL is a 422 whose body also carries `oql_error`
//! (message, position, length, hint).

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams},
    },
    auth::{AuthUser, authz::ProjectRole},
    error::{ApiError, ApiResult, Problem},
    pages::access as page_access,
    search::{
        error::{OqlProblem, SearchError, SearchResult},
        filters::{self, FilterPatch, NewFilter, SavedFilter, Scope},
        guard::{self, Class},
        issues::{self, Request, SearchPage, StatusFacets},
        names,
        oql::{
            OqlError,
            compile::{self, Ctx},
        },
        pages::{self, PageHit},
        quick::{self, Kind, QuickResults},
        recent::{self, Recent, Viewed},
        suggest::{self, Suggestions},
    },
    state::AppState,
    work::access,
};

/// The context a query for `user` is compiled in, with the directory of
/// people loaded when the query names or sorts them (names are encrypted: see
/// `users::directory`). The directory is the per-pod cache, so this costs a
/// scan at most once a minute.
async fn ctx(state: &AppState, user: &AuthUser, oql: &str) -> ApiResult<Ctx> {
    let key = &state.config.secret_key;
    let ctx = Ctx::new(user.id, key);
    if compile::check(oql, &ctx).is_ok_and(|(plan, _)| plan.needs_people) {
        let people = state.directory.snapshot(&state.db, key).await?;
        return Ok(ctx.with_people(people));
    }
    Ok(ctx)
}

/// `include` values: only `description` exists.
fn include_description<'a>(include: impl IntoIterator<Item = &'a str>) -> ApiResult<bool> {
    let mut description = false;
    for i in include {
        match i.trim() {
            "description" => description = true,
            "" => {}
            other => {
                return Err(ApiError::invalid(
                    "include",
                    format!("unknown include {other:?}; the only one is \"description\""),
                ));
            }
        }
    }
    Ok(description)
}

async fn run(
    state: &AppState,
    user: &AuthUser,
    oql: String,
    page: PageParams,
    description: bool,
) -> SearchResult<Response> {
    let ctx = ctx(state, user, &oql).await?;
    let long = if description {
        Some(state.answers.list(user).await)
    } else {
        None
    };
    let descriptions = long.as_ref().map(|(_, max_texts)| *max_texts);
    let db = state.db.clone();
    let page = state
        .turns
        .run(user.id, Class::Search, async move {
            let req = Request {
                oql: &oql,
                page: &page,
                descriptions,
            };
            issues::search(&db, &ctx, &req).await
        })
        .await?;
    Ok(match long {
        Some((room, _)) => room.answer(&page),
        None => Json(page).into_response(),
    })
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct SearchRequest {
    /// The OQL query; empty matches every issue you can see.
    #[serde(default)]
    oql: String,
    /// Page size at most, 1..=200 (default 50). With long descriptions a page
    /// ends earlier: there is more until `next_cursor` is null.
    limit: Option<u32>,
    /// `next_cursor` of the previous page (same query).
    cursor: Option<String>,
    /// Extra fields: `["description"]`.
    #[serde(default)]
    include: Vec<String>,
}

/// Search issues with OQL. Results are always limited to projects you can see.
#[utoipa::path(
    post, path = "/search/issues", tag = "search", operation_id = "searchIssues",
    request_body = SearchRequest,
    responses(
        (status = 200, body = SearchPage), (status = 401, body = Problem),
        (status = 422, body = OqlProblem, description = "Invalid OQL, cursor or include; `oql_error` locates an OQL problem"),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn search_issues(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<SearchRequest>,
) -> SearchResult<Response> {
    let description = include_description(body.include.iter().map(String::as_str))?;
    let page = PageParams {
        limit: body.limit,
        cursor: body.cursor,
    };
    run(&state, &user, body.oql, page, description).await
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SearchQuery {
    /// The OQL query.
    #[serde(default)]
    oql: String,
    /// Comma-separated extra fields: `description`.
    include: Option<String>,
}

/// Search issues with OQL (the same as `POST /search/issues`, for clients
/// that can only make GET requests, such as read-only tokens).
#[utoipa::path(
    get, path = "/search/issues", tag = "search", operation_id = "searchIssuesGet",
    params(SearchQuery, PageParams),
    responses(
        (status = 200, body = SearchPage), (status = 401, body = Problem),
        (status = 422, body = OqlProblem, description = "Invalid OQL, cursor or include; `oql_error` locates an OQL problem"),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn search_issues_get(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<SearchQuery>,
    QueryParams(page): QueryParams<PageParams>,
) -> SearchResult<Response> {
    let description = include_description(q.include.as_deref().unwrap_or_default().split(','))?;
    run(&state, &user, q.oql, page, description).await
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ValidateQuery {
    #[serde(default)]
    oql: String,
}

#[derive(Debug, Serialize, ToSchema)]
struct ValidateResponse {
    valid: bool,
    /// Where and what the problem is, with a hint for fixing it.
    error: Option<OqlError>,
    /// Things that work but may not do what you meant (e.g. an ignored `*`).
    warnings: Vec<OqlError>,
}

/// Check an OQL query without running it.
#[utoipa::path(
    get, path = "/search/validate", tag = "search", operation_id = "validateOql",
    params(ValidateQuery),
    responses((status = 200, body = ValidateResponse), (status = 401, body = Problem))
)]
async fn validate(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<ValidateQuery>,
) -> Json<ValidateResponse> {
    Json(
        match compile::check(&q.oql, &Ctx::new(user.id, &state.config.secret_key)) {
            Ok((plan, _)) => {
                let mut warnings = plan.warnings;
                // Best effort: when busy, validate without the name check.
                if !plan.names.is_empty()
                    && let Ok(more) = unknown_names(&state, user.id, plan.names).await
                {
                    warnings.extend(more);
                }
                ValidateResponse {
                    valid: true,
                    error: None,
                    warnings,
                }
            }
            Err(e) => ValidateResponse {
                valid: false,
                error: Some(e),
                warnings: Vec::new(),
            },
        },
    )
}

/// Warnings for the names in `refs` that none of the user's projects has (see `search::names`).
async fn unknown_names(
    state: &AppState,
    user: Uuid,
    refs: Vec<compile::NameRef>,
) -> SearchResult<Vec<OqlError>> {
    let db = state.db.clone();
    state
        .turns
        .run(user, Class::Interactive, async move {
            let mut tx = guard::timed(&db).await?;
            let scope = guard::scope(&mut tx, user).await?;
            let found = names::unknown(&mut tx, &scope, &refs).await?;
            tx.commit().await?;
            Ok(found)
        })
        .await
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct SuggestQuery {
    #[serde(default)]
    oql: String,
    /// Cursor position in characters (default: the end).
    cursor_pos: Option<usize>,
}

/// Autocomplete: what may be typed at the cursor (fields, operators, values).
#[utoipa::path(
    get, path = "/search/suggest", tag = "search", operation_id = "suggestOql",
    params(SuggestQuery),
    responses(
        (status = 200, body = Suggestions), (status = 401, body = Problem),
        (status = 422, body = Problem, description = "Malformed `cursor_pos`, or NUL in `oql`"),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn suggest_oql(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<SuggestQuery>,
) -> SearchResult<Json<Suggestions>> {
    if q.oql.contains('\0') {
        return Err(ApiError::invalid("oql", "must not contain NUL characters").into());
    }
    let cursor = q.cursor_pos.unwrap_or(usize::MAX);
    let (shared, user_id) = (state.clone(), user.id);
    let found = state
        .turns
        .run(user.id, Class::Interactive, async move {
            Ok(suggest::suggest(&shared.db, shared.people(), user_id, &q.oql, cursor).await?)
        })
        .await?;
    Ok(Json(found))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct QuickQuery {
    /// What to look for: an issue key, a number, words, or a project.
    #[serde(default)]
    q: String,
    /// Results per group, 1..=50 (default 10).
    limit: Option<u32>,
    /// Comma-separated groups to look for: `issues`, `projects`, `pages`
    /// (default: `issues,projects`).
    kinds: Option<String>,
}

fn kinds(list: Option<&str>) -> ApiResult<Vec<Kind>> {
    let Some(list) = list else {
        return Ok(Kind::DEFAULT.to_vec());
    };
    list.split(',')
        .map(|k| match k.trim() {
            "issues" => Ok(Kind::Issues),
            "projects" => Ok(Kind::Projects),
            "pages" => Ok(Kind::Pages),
            _ => Err(ApiError::invalid(
                "kinds",
                "each must be issues, projects or pages",
            )),
        })
        .collect()
}

/// Quick search for the command palette: issues, projects and, if asked for in
/// `kinds`, pages, best first. An email address is found by typing all of it.
/// The text of a page is searched for words that begin like yours.
#[utoipa::path(
    get, path = "/search", tag = "search", operation_id = "quickSearch",
    params(QuickQuery),
    responses(
        (status = 200, body = QuickResults), (status = 401, body = Problem),
        (status = 422, body = Problem, description = "The search took too long, or `q` contains NUL"),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn quick_search(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<QuickQuery>,
) -> SearchResult<Json<QuickResults>> {
    if q.q.contains('\0') {
        return Err(ApiError::invalid("q", "must not contain NUL characters").into());
    }
    let limit = q.limit.unwrap_or(10).clamp(1, 50);
    let kinds = kinds(q.kinds.as_deref())?;
    let (db, viewer, key) = (
        state.db.clone(),
        user.viewer(),
        state.config.secret_key.clone(),
    );
    let found = state
        .turns
        .run(user.id, Class::Interactive, async move {
            Ok(quick::search(&db, &key, viewer, &q.q, &kinds, limit).await?)
        })
        .await?;
    Ok(Json(found))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct PageQuery {
    /// Words, 3 to 200 characters in all, or the short id of a page.
    #[serde(default)]
    q: String,
    /// Only in this project (key or id) or personal space (id, `~<name>`, or
    /// `~me` for your own).
    project: Option<String>,
    /// Results, 1..=50 (default 10).
    limit: Option<u32>,
}

/// The pages a search found.
#[derive(Debug, Serialize, ToSchema)]
struct PageResults {
    /// Best first.
    items: Vec<PageHit>,
    /// Looking through the texts took too long: `items` has only the pages
    /// found by their title or id.
    incomplete: bool,
}

/// Search pages, and nothing else. Finds pages whose title or text has words
/// that begin like each of yours.
#[utoipa::path(
    get, path = "/search/pages", tag = "search", operation_id = "searchPages",
    params(PageQuery),
    responses(
        (status = 200, body = PageResults), (status = 401, body = Problem), (status = 404, body = Problem),
        (status = 422, body = Problem),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn search_pages(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(query): QueryParams<PageQuery>,
) -> SearchResult<Json<PageResults>> {
    let q = pages::check_query(&query.q)?;
    let limit = query.limit.unwrap_or(10).clamp(1, 50);
    let shared = state.clone();
    let found = state
        .turns
        .run(user.id, Class::Search, async move {
            let secret = &shared.config.secret_key;
            let mut tx = guard::timed(&shared.db).await?;
            let only = match &query.project {
                Some(ident) => {
                    let min = ProjectRole::Viewer;
                    Some(
                        page_access::project(&mut tx, secret, &user, ident, min)
                            .await?
                            .id,
                    )
                }
                None => None,
            };
            let scope = guard::page_scope(&mut tx, user.viewer(), only).await?;
            let found = pages::search(&mut tx, secret, user.id, scope, &q, limit).await?;
            tx.commit().await?;
            Ok(found)
        })
        .await?;
    Ok(Json(PageResults {
        items: found.hits,
        incomplete: found.incomplete,
    }))
}

// ------------------------------------------------------------------ filters

fn filter_id(id: &str) -> ApiResult<Uuid> {
    Uuid::try_parse(id).map_err(|_| ApiError::not_found("filter"))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct FilterQuery {
    /// `all` (default), `mine`, `starred` or `shared`.
    #[param(inline)]
    scope: Option<Scope>,
    /// Text in the name or description.
    q: Option<String>,
}

/// Saved filters you can see, by name.
#[utoipa::path(
    get, path = "/filters", tag = "filters", operation_id = "listFilters",
    params(FilterQuery, PageParams),
    responses((status = 200, body = Page<SavedFilter>), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn list_filters(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<FilterQuery>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Json<Page<SavedFilter>>> {
    let mut rows = filters::list(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        user.id,
        q.scope.unwrap_or_default(),
        q.q.as_deref(),
        page.after()?,
        page.limit(),
    )
    .await?;
    filters::add_name_warnings(&state.db, user.id, &mut rows).await?;
    Ok(Json(Page::from_rows(
        rows,
        page.limit(),
        filters::cursor_of,
    )))
}

/// Save a filter. It must be valid OQL; you are its owner.
#[utoipa::path(
    post, path = "/filters", tag = "filters", operation_id = "createFilter",
    request_body = NewFilter,
    responses(
        (status = 201, body = SavedFilter), (status = 401, body = Problem),
        (status = 422, body = OqlProblem, description = "Invalid fields; `oql_error` locates an OQL problem")
    )
)]
async fn create_filter(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<NewFilter>,
) -> SearchResult<(StatusCode, Json<SavedFilter>)> {
    Ok((
        StatusCode::CREATED,
        Json(
            annotated(
                &state,
                user.id,
                filters::create(&state.db, &state.config.secret_key, &user, body).await?,
            )
            .await?,
        ),
    ))
}

/// A filter with warnings for names none of `user`'s projects has.
async fn annotated(state: &AppState, user: Uuid, mut f: SavedFilter) -> ApiResult<SavedFilter> {
    filters::add_name_warnings(&state.db, user, std::slice::from_mut(&mut f)).await?;
    Ok(f)
}

/// Get a saved filter.
#[utoipa::path(
    get, path = "/filters/{id}", tag = "filters", operation_id = "getFilter",
    params(("id" = Uuid, Path, description = "Filter id")),
    responses((status = 200, body = SavedFilter), (status = 404, body = Problem))
)]
async fn get_filter(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<SavedFilter>> {
    let f = filters::get(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        user.id,
        filter_id(&id)?,
    )
    .await?;
    Ok(Json(annotated(&state, user.id, f).await?))
}

/// Change a saved filter (owner only).
#[utoipa::path(
    patch, path = "/filters/{id}", tag = "filters", operation_id = "updateFilter",
    params(("id" = Uuid, Path, description = "Filter id")),
    request_body = FilterPatch,
    responses(
        (status = 200, body = SavedFilter), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 422, body = OqlProblem, description = "Invalid fields; `oql_error` locates an OQL problem")
    )
)]
async fn update_filter(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody<FilterPatch>,
) -> SearchResult<Json<SavedFilter>> {
    let f = filters::update(
        &state.db,
        &state.config.secret_key,
        &user,
        filter_id(&id)?,
        body,
    )
    .await?;
    Ok(Json(annotated(&state, user.id, f).await?))
}

/// Delete a saved filter: its owner, a system administrator, or an admin of
/// the project it is shared with.
#[utoipa::path(
    delete, path = "/filters/{id}", tag = "filters", operation_id = "deleteFilter",
    params(("id" = Uuid, Path, description = "Filter id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn delete_filter(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    filters::delete(&state.db, &state.config.secret_key, &user, filter_id(&id)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Star a filter (add it to your favourites).
#[utoipa::path(
    put, path = "/filters/{id}/star", tag = "filters", operation_id = "starFilter",
    params(("id" = Uuid, Path, description = "Filter id")),
    responses((status = 200, body = SavedFilter), (status = 404, body = Problem))
)]
async fn star_filter(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<SavedFilter>> {
    let f = filters::set_star(
        &state.db,
        &state.config.secret_key,
        &user,
        filter_id(&id)?,
        true,
    )
    .await?;
    Ok(Json(annotated(&state, user.id, f).await?))
}

/// Remove your star from a filter.
#[utoipa::path(
    delete, path = "/filters/{id}/star", tag = "filters", operation_id = "unstarFilter",
    params(("id" = Uuid, Path, description = "Filter id")),
    responses((status = 204), (status = 404, body = Problem))
)]
async fn unstar_filter(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    filters::set_star(
        &state.db,
        &state.config.secret_key,
        &user,
        filter_id(&id)?,
        false,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct FilterIssuesQuery {
    /// Comma-separated extra fields: `description`.
    include: Option<String>,
}

/// Run a saved filter as you: your access, and `me()` is you. Each run
/// (a first page) counts in the filter's `run_count`.
#[utoipa::path(
    get, path = "/filters/{id}/issues", tag = "filters", operation_id = "listFilterIssues",
    params(("id" = Uuid, Path, description = "Filter id"), FilterIssuesQuery, PageParams),
    responses(
        (status = 200, body = SearchPage), (status = 404, body = Problem),
        (status = 422, body = OqlProblem, description = "The filter's OQL is no longer valid; `oql_error` locates the problem"),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn filter_issues(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    QueryParams(q): QueryParams<FilterIssuesQuery>,
    QueryParams(page): QueryParams<PageParams>,
) -> SearchResult<Response> {
    let filter = filters::get(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        user.id,
        filter_id(&id)?,
    )
    .await?;
    if let Some(e) = filter.validation.error {
        return Err(SearchError::oql(e));
    }
    let description = include_description(q.include.as_deref().unwrap_or_default().split(','))?;
    let first = page.cursor.is_none();
    let found = run(&state, &user, filter.oql, page, description).await?;
    // Best effort: a failed count never fails the search.
    if first && let Err(e) = filters::record_run(&state.db, filter.id).await {
        tracing::warn!(error = %e, filter = %filter.id, "could not count a filter run");
    }
    Ok(found)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RecentView {
    /// The issue viewed: key (`OXI-12`) or id.
    issue: Option<String>,
    /// Or the page viewed: id or short id.
    page: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct RecentQuery {
    /// How many of each, 1..=20 (default 10).
    limit: Option<u32>,
}

/// Issues and pages you viewed recently (kept per user, on the server).
#[utoipa::path(
    get, path = "/search/recent", tag = "search", operation_id = "recentIssues",
    params(RecentQuery),
    responses((status = 200, body = Recent), (status = 401, body = Problem))
)]
async fn recent_issues(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<RecentQuery>,
) -> ApiResult<Json<Recent>> {
    let limit = q.limit.unwrap_or(10).clamp(1, 20);
    let key = &state.config.secret_key;
    Ok(Json(
        recent::list(&state.db, key, user.viewer(), i64::from(limit)).await?,
    ))
}

/// Record that you viewed an issue or a page (the screens do this as you open
/// one). Give either `issue` or `page`.
#[utoipa::path(
    post, path = "/search/recent", tag = "search", operation_id = "recordRecentIssue",
    request_body = RecentView,
    responses((status = 204), (status = 401, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn record_recent_issue(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<RecentView>,
) -> ApiResult<StatusCode> {
    let viewed = match (&body.issue, &body.page) {
        (Some(issue), None) => {
            let issue = access::issue(&state.db, &user, issue, ProjectRole::Viewer).await?;
            Viewed::Issue(issue.id)
        }
        (None, Some(page)) => {
            let mut conn = state.db.acquire().await?;
            let page = page_access::page(&mut conn, &user, page, ProjectRole::Viewer).await?;
            Viewed::Page(page.id)
        }
        _ => return Err(ApiError::invalid("issue", "give either issue or page")),
    };
    recent::record(&state.db, user.id, viewed).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct FacetQuery {
    /// The OQL query (empty: every issue you can see).
    #[serde(default)]
    oql: String,
    /// What to count by: `status` (the only facet so far).
    by: String,
}

/// Count a query's matches per status (e.g. Home's "My work"), only issues you can see.
#[utoipa::path(
    get, path = "/search/facets", tag = "search", operation_id = "searchFacets",
    params(FacetQuery),
    responses(
        (status = 200, body = StatusFacets), (status = 401, body = Problem),
        (status = 422, body = OqlProblem, description = "Invalid OQL, or an unknown `by`"),
        (status = 429, body = Problem, description = "Too many of your searches at once; see Retry-After")
    )
)]
async fn search_facets(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(q): QueryParams<FacetQuery>,
) -> SearchResult<Json<StatusFacets>> {
    if q.by != "status" {
        return Err(ApiError::invalid("by", "the only facet is \"status\"").into());
    }
    let ctx = ctx(&state, &user, &q.oql).await?;
    let db = state.db.clone();
    let facets = state
        .turns
        .run(user.id, Class::Search, async move {
            issues::status_facets(&db, &ctx, &q.oql).await
        })
        .await?;
    Ok(Json(facets))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(search_facets))
        .routes(routes!(recent_issues, record_recent_issue))
        .routes(routes!(search_issues, search_issues_get))
        .routes(routes!(validate))
        .routes(routes!(suggest_oql))
        .routes(routes!(quick_search))
        .routes(routes!(search_pages))
        .routes(routes!(list_filters, create_filter))
        .routes(routes!(get_filter, update_filter, delete_filter))
        .routes(routes!(star_filter, unstar_filter))
        .routes(routes!(filter_issues))
}
