// SPDX-License-Identifier: MPL-2.0

//! Issues: list/filter, create, read, update, bulk update, rank, delete and
//! the activity feed.

use std::collections::HashMap;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgExecutor;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams, Read},
    },
    attachments::listed::{WithFiles, one_with_files, with_files},
    auth::{AuthUser, authz::ProjectRole},
    connections::Slot,
    error::{ApiError, ApiResult, Problem, problem_response},
    state::AppState,
    work::{
        access::{self, ProjectAccess},
        history::{self, Activity},
        issue_types,
        issues::{self, Enforce, Issue, IssueChanges, ListFilter, NewIssue, Order, Placement},
        projects::Viewer,
        statuses::{self, StatusCategory},
    },
};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct IssueQuery {
    /// Comma-separated status ids or names.
    status: Option<String>,
    /// Comma-separated status categories: `todo`, `in_progress`, `done`.
    category: Option<String>,
    /// Comma-separated issue type ids or names.
    #[serde(rename = "type")]
    #[param(rename = "type")]
    issue_type: Option<String>,
    /// Comma-separated: `me`, `unassigned`, user ids or usernames.
    assignee: Option<String>,
    /// Comma-separated labels (issues with any of them).
    label: Option<String>,
    /// Text in summary or description, or an issue number / key.
    q: Option<String>,
    /// Children of this issue (key or id).
    parent: Option<String>,
    /// `rank` (default), `created` or `updated` (newest first).
    #[param(inline)]
    order: Option<Order>,
    /// `description` to include issue descriptions (left out of lists by default).
    include: Option<String>,
}

fn split(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// Resolve comma-separated ids or names against `(id, name)` pairs.
fn resolve_named(field: &str, list: &str, known: &[(Uuid, String)]) -> ApiResult<Vec<Uuid>> {
    let by_name: HashMap<String, Uuid> = known
        .iter()
        .map(|(id, name)| (name.to_lowercase(), *id))
        .collect();
    split(list)
        .map(|v| {
            Uuid::try_parse(v)
                .ok()
                .filter(|id| known.iter().any(|(k, _)| k == id))
                .or_else(|| by_name.get(&v.to_lowercase()).copied())
                .ok_or_else(|| ApiError::invalid(field, format!("unknown {field} {v:?}")))
        })
        .collect()
}

async fn build_filter(
    state: &AppState,
    user: &AuthUser,
    p: &ProjectAccess,
    q: IssueQuery,
) -> ApiResult<ListFilter> {
    let mut filter = ListFilter {
        q: q.q,
        ..ListFilter::default()
    };
    if let Some(list) = q.status.as_deref() {
        let known: Vec<_> = statuses::list(&state.db, p.id)
            .await?
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
        filter.status_ids = Some(resolve_named("status", list, &known)?);
    }
    if let Some(list) = q.issue_type.as_deref() {
        let known: Vec<_> = issue_types::list(&state.db, p.id)
            .await?
            .into_iter()
            .map(|t| (t.id, t.name))
            .collect();
        filter.type_ids = Some(resolve_named("type", list, &known)?);
    }
    if let Some(list) = q.category.as_deref() {
        filter.categories = Some(
            split(list)
                .map(|c| {
                    serde_json::from_value::<StatusCategory>(serde_json::Value::String(
                        c.to_owned(),
                    ))
                    .map_err(|_| ApiError::invalid("category", format!("unknown category {c:?}")))
                })
                .collect::<ApiResult<_>>()?,
        );
    }
    if let Some(list) = q.assignee.as_deref() {
        let mut ids = Vec::new();
        let mut others: Vec<String> = Vec::new();
        for v in split(list) {
            match v {
                "me" => ids.push(user.id),
                "unassigned" => filter.unassigned = true,
                _ => others.push(v.to_lowercase()),
            }
        }
        if !others.is_empty() {
            // User ids or usernames; unknown ones are an error, like unknown statuses.
            let secret = &state.config.secret_key;
            let bidx_of = |name: &str| crate::users::name::username_index(secret, name).to_vec();
            let wanted: Vec<Vec<u8>> = others.iter().map(|o| bidx_of(o)).collect();
            let found: Vec<(Uuid, Option<Vec<u8>>)> = sqlx::query_as(
                "SELECT id, username_bidx FROM users
              WHERE id::text = ANY($1) OR username_bidx = ANY($2)",
            )
            .bind(&others)
            .bind(&wanted)
            .fetch_all(&state.db)
            .await?;
            if let Some(unknown) = others.iter().find(|o| {
                let bidx = bidx_of(o);
                !found.iter().any(|(id, found_bidx)| {
                    id.to_string() == **o || found_bidx.as_deref() == Some(bidx.as_slice())
                })
            }) {
                return Err(ApiError::invalid(
                    "assignee",
                    format!("unknown user {unknown:?}"),
                ));
            }
            ids.extend(found.into_iter().map(|(id, _)| id));
        }
        filter.assignees = Some(ids);
    }
    if let Some(list) = q.label.as_deref() {
        filter.labels = Some(split(list).map(str::to_owned).collect());
    }
    if let Some(parent) = q.parent.as_deref() {
        // Unknown parents simply match nothing.
        filter.parent_id = Some(
            access::find_issue_id(&state.db, parent)
                .await?
                .unwrap_or(Uuid::nil()),
        );
    }
    Ok(filter)
}

/// List and filter a project's issues.
#[utoipa::path(
    get, path = "/projects/{key}/issues", tag = "issues", operation_id = "listIssues",
    params(("key" = String, Path, description = "Project key or id"), IssueQuery, PageParams),
    responses((status = 200, body = Page<Issue>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn list_issues(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(q): QueryParams<IssueQuery>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Response> {
    let p = access::ticket_project(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let order = q.order.unwrap_or_default();
    if let Some(unknown) = q
        .include
        .as_deref()
        .and_then(|i| split(i).find(|f| *f != "description"))
    {
        return Err(ApiError::invalid(
            "include",
            format!("unknown include {unknown:?} (allowed: description)"),
        ));
    }
    let with_description = q
        .include
        .as_deref()
        .is_some_and(|i| split(i).any(|f| f == "description"));
    let filter = build_filter(&state, &user, &p, q).await?;
    // Only the descriptions can be long.
    let long = if with_description {
        Some(state.answers.list(&user).await)
    } else {
        None
    };
    let rows = issues::list(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        p.id,
        &p.key,
        &filter,
        order,
        page.after()?,
        page.limit(),
        long.as_ref().map(|(_, max_texts)| *max_texts),
    )
    .await?;
    let page = Page::from_read(rows, |i| order.cursor_of(i));
    Ok(match long {
        Some((room, _)) => room.answer(&page),
        None => Json(page).into_response(),
    })
}

/// Create an issue (members). You are the reporter.
#[utoipa::path(
    post, path = "/projects/{key}/issues", tag = "issues", operation_id = "createIssue",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = NewIssue,
    responses((status = 201, body = WithFiles<Issue>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn create_issue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<NewIssue>,
) -> ApiResult<(StatusCode, Json<WithFiles<Issue>>)> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Member).await?;
    let mut tx = state.db.begin().await?;
    let issue = issues::create(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        body,
    )
    .await?;
    let issue = files(&mut *tx, &state, &user, issue).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, issue))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct BulkUpdate {
    /// Issue keys or ids in this project (at most 500).
    issues: Vec<String>,
    changes: IssueChanges,
}

const MAX_BULK: usize = 500;

/// Apply the same changes to many issues (members). All or nothing. The answer
/// has the issues without their descriptions, like lists. Calls for one project run
/// one after another, so a call waits for those before it. Someone who sends many at
/// once gets 429 for those that wait too long.
#[utoipa::path(
    post, path = "/projects/{key}/issues/bulk-update", tag = "issues", operation_id = "bulkUpdateIssues",
    params(("key" = String, Path, description = "Project key or id")),
    request_body = BulkUpdate,
    responses((status = 200, body = Vec<Issue>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem), (status = 429, body = Problem, description = "Too many at once; see Retry-After"))
)]
async fn bulk_update_issues(
    State(state): State<AppState>,
    user: AuthUser,
    slot: Slot,
    Path(key): Path<String>,
    JsonBody(body): JsonBody<BulkUpdate>,
) -> ApiResult<Json<Vec<Issue>>> {
    let p = access::active_ticket_project(&state.db, &user, &key, ProjectRole::Member).await?;
    if body.issues.is_empty() || body.issues.len() > MAX_BULK {
        return Err(ApiError::invalid(
            "issues",
            format!("give 1-{MAX_BULK} issues"),
        ));
    }
    let mut ids = Vec::with_capacity(body.issues.len());
    for ident in &body.issues {
        let id = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM issues WHERE id = $1 AND project_id = $2",
        )
        .bind(
            access::find_issue_id(&state.db, ident)
                .await?
                .unwrap_or(Uuid::nil()),
        )
        .bind(p.id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| {
            ApiError::invalid("issues", format!("no issue {ident:?} in this project"))
        })?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    // Before the transaction, so that waiting takes no connection from others.
    let turn = state.turns.acquire_project(user.id, p.id);
    let _turn = slot.after(turn).await?;
    let mut tx = state.db.begin().await?;
    let updated = issues::bulk_update(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        p.id,
        &ids,
        &body.changes,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(updated))
}

/// An issue with the files of its description. After a change, ask in its transaction:
/// once it is saved, nothing may fail for want of a connection.
async fn files(
    db: impl PgExecutor<'_>,
    state: &AppState,
    user: &AuthUser,
    issue: Issue,
) -> ApiResult<Json<WithFiles<Issue>>> {
    let key = &state.config.secret_key;
    let issue = one_with_files(db, key, user.viewer(), issue).await?;
    Ok(Json(issue))
}

/// Get an issue by key (`KEY-12`) or id.
#[utoipa::path(
    get, path = "/issues/{issue_key}", tag = "issues", operation_id = "getIssue",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    responses((status = 200, body = WithFiles<Issue>), (status = 404, body = Problem))
)]
async fn get_issue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
) -> ApiResult<Response> {
    let i = access::issue(&state.db, &user, &issue_key, ProjectRole::Viewer).await?;
    let length = issues::length(&state.db, i.id).await?;
    let room = state.answers.text(&user, length).await?;
    let issue = issues::get(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        i.id,
    )
    .await?;
    let Json(issue) = files(&state.db, &state, &user, issue).await?;
    Ok(room.answer(&issue))
}

/// 409 body of a stale update: the problem plus the issue as it is now, so a
/// client can show both versions (like the admin settings `VersionConflict`).
#[derive(Debug, Serialize, ToSchema)]
pub struct IssueConflict {
    #[serde(flatten)]
    pub problem: Problem,
    pub current: WithFiles<Issue>,
}

/// Update an issue (members). Every change is recorded in its history.
/// With `expected_updated_at`, a stale edit is refused with 409 whose body
/// also carries `current`: the issue as it is now.
#[utoipa::path(
    patch, path = "/issues/{issue_key}", tag = "issues", operation_id = "updateIssue",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    request_body = IssueChanges,
    responses((status = 200, body = WithFiles<Issue>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = IssueConflict, description = "Changed since `expected_updated_at`"), (status = 422, body = Problem))
)]
async fn update_issue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
    JsonBody(body): JsonBody<IssueChanges>,
) -> ApiResult<Response> {
    let i = access::active_issue(&state.db, &user, &issue_key, ProjectRole::Member).await?;
    let mut tx = state.db.begin().await?;
    let result = issues::update(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        i.id,
        body,
        Enforce::default(),
    )
    .await;
    match result {
        Ok(issue) => {
            let issue = files(&mut *tx, &state, &user, issue).await?;
            tx.commit().await?;
            Ok(issue.into_response())
        }
        Err(ApiError::Conflict(detail)) if detail == issues::STALE_ISSUE => {
            drop(tx);
            let current = issues::get(
                &mut *state.db.acquire().await?,
                &state.config.secret_key,
                i.id,
            )
            .await?;
            let body = IssueConflict {
                problem: Problem::stale(&detail),
                current: files(&state.db, &state, &user, current).await?.0,
            };
            Ok(problem_response(StatusCode::CONFLICT, &body))
        }
        Err(e) => Err(e),
    }
}

/// Delete an issue: its reporter (members) or a project admin.
#[utoipa::path(
    delete, path = "/issues/{issue_key}", tag = "issues", operation_id = "deleteIssue",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
async fn delete_issue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
) -> ApiResult<StatusCode> {
    let i = access::active_issue(&state.db, &user, &issue_key, ProjectRole::Member).await?;
    if i.project.role < ProjectRole::Admin {
        let reporter: Option<Uuid> =
            sqlx::query_scalar("SELECT reporter_id FROM issues WHERE id = $1")
                .bind(i.id)
                .fetch_one(&state.db)
                .await?;
        if reporter != Some(user.id) {
            return Err(ApiError::forbidden(
                "only the reporter or a project admin can delete an issue",
            ));
        }
    }
    let mut tx = state.db.begin().await?;
    issues::delete(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        user.id,
        i.id,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RankRequest {
    /// Place immediately before this issue (key or id).
    before: Option<String>,
    /// Place immediately after this issue (key or id).
    after: Option<String>,
}

/// Move an issue before or after another issue of the same project (members).
#[utoipa::path(
    post, path = "/issues/{issue_key}/rank", tag = "issues", operation_id = "rankIssue",
    params(("issue_key" = String, Path, description = "Issue key or id")),
    request_body = RankRequest,
    responses((status = 200, body = WithFiles<Issue>), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn rank_issue(
    State(state): State<AppState>,
    user: AuthUser,
    slot: Slot,
    Path(issue_key): Path<String>,
    JsonBody(body): JsonBody<RankRequest>,
) -> ApiResult<Json<WithFiles<Issue>>> {
    let i = access::active_issue(&state.db, &user, &issue_key, ProjectRole::Member).await?;
    let (field, ident, make): (&str, String, fn(Uuid) -> Placement) =
        match (body.before, body.after) {
            (Some(b), None) => ("before", b, Placement::Before),
            (None, Some(a)) => ("after", a, Placement::After),
            _ => {
                return Err(ApiError::invalid(
                    "before",
                    "give exactly one of before or after",
                ));
            }
        };
    let anchor = access::find_issue_id(&state.db, &ident)
        .await?
        .ok_or_else(|| ApiError::invalid(field, "no such issue in this project"))?;
    let turn = state.turns.acquire_project(user.id, i.project.id);
    let _turn = slot.after(turn).await?;
    let mut tx = state.db.begin().await?;
    let issue = issues::rank(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        i.id,
        make(anchor),
    )
    .await?;
    let issue = files(&mut *tx, &state, &user, issue).await?;
    tx.commit().await?;
    Ok(issue)
}

/// The issue's activity: field changes and comments, oldest first.
#[utoipa::path(
    get, path = "/issues/{issue_key}/activity", tag = "issues", operation_id = "listIssueActivity",
    params(("issue_key" = String, Path, description = "Issue key or id"), PageParams),
    responses((status = 200, body = Page<WithFiles<Activity>>), (status = 404, body = Problem))
)]
async fn list_activity(
    State(state): State<AppState>,
    user: AuthUser,
    Path(issue_key): Path<String>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Response> {
    let i = access::issue(&state.db, &user, &issue_key, ProjectRole::Viewer).await?;
    let after: Option<(DateTime<Utc>, String)> = page.after()?;
    let (room, max_texts) = state.answers.list(&user).await;
    let key = &state.config.secret_key;
    let Read { rows, more } = history::activity(
        &state.db,
        key,
        Viewer::from(&user),
        i.id,
        after,
        page.limit(),
        max_texts,
    )
    .await?;
    let rows = with_files(&state.db, key, user.viewer(), rows).await?;
    let page = Page::from_read(Read { rows, more }, |a| (a.item.at, a.item.id.clone()));
    Ok(room.answer(&page))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_issues, create_issue))
        .routes(routes!(bulk_update_issues))
        .routes(routes!(get_issue, update_issue, delete_issue))
        .routes(routes!(rank_issue))
        .routes(routes!(list_activity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_names_and_ids() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let known = vec![(a, "To Do".to_owned()), (b, "Done".to_owned())];
        assert_eq!(
            resolve_named("status", "to do, done", &known).unwrap(),
            vec![a, b]
        );
        assert_eq!(
            resolve_named("status", &b.to_string(), &known).unwrap(),
            vec![b]
        );
        assert!(resolve_named("status", "nope", &known).is_err());
        assert!(resolve_named("status", &Uuid::now_v7().to_string(), &known).is_err());
    }
}
