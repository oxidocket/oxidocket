// SPDX-License-Identifier: MPL-2.0

//! Your notifications inbox, its settings, and who can be `@mentioned` in a
//! project. Live updates arrive on your `user:<id>` SSE topic
//! (`notification.created`, `notifications.read`). They say that something
//! changed; ask for the unread count to know the number.

use axum::{
    Json,
    extract::{Path, State},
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
    notifications::{self, Cursor, Notification, Settings},
    state::AppState,
    users::UserRef,
    work::access,
};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct InboxFilter {
    /// Only unread notifications.
    #[serde(default)]
    unread: bool,
}

/// Your notifications, newest first. Only issues you can still see.
#[utoipa::path(
    get, path = "/notifications", tag = "notifications", operation_id = "listNotifications",
    params(PageParams, InboxFilter),
    responses((status = 200, body = Page<Notification>), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn list_notifications(
    State(state): State<AppState>,
    user: AuthUser,
    QueryParams(page): QueryParams<PageParams>,
    QueryParams(filter): QueryParams<InboxFilter>,
) -> ApiResult<Json<Page<Notification>>> {
    let after: Option<Cursor> = page.after()?;
    let rows = notifications::list(
        &mut *state.db.acquire().await?,
        &state.config.secret_key,
        user.viewer(),
        filter.unread,
        after,
        page.limit(),
    )
    .await?;
    Ok(Json(Page::from_rows(rows, page.limit(), |n| {
        (n.updated_at, n.id)
    })))
}

#[derive(Debug, Serialize, ToSchema)]
struct UnreadNotificationCount {
    /// At most 1000.
    unread: i64,
}

/// How many unread notifications you have (for the bell badge).
#[utoipa::path(
    get, path = "/notifications/unread-count", tag = "notifications", operation_id = "countUnreadNotifications",
    responses((status = 200, body = UnreadNotificationCount), (status = 401, body = Problem))
)]
async fn unread_count(
    State(state): State<AppState>,
    user: AuthUser,
) -> ApiResult<Json<UnreadNotificationCount>> {
    Ok(Json(UnreadNotificationCount {
        unread: notifications::unread_count(&mut *state.db.acquire().await?, user.viewer()).await?,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct MarkNotificationsRead {
    /// These notifications (at most 500)...
    ids: Option<Vec<Uuid>>,
    /// ...or `true` for all of them.
    #[serde(default)]
    all: bool,
}

#[derive(Debug, Serialize, ToSchema)]
struct MarkedRead {
    /// How many changed from unread to read.
    marked: u64,
    /// How many are unread now, at most 1000. `null` if counting them took too
    /// long; they are marked in any case.
    unread: Option<i64>,
}

/// Mark notifications read: `{"ids": [...]}` or `{"all": true}`.
#[utoipa::path(
    post, path = "/notifications/read", tag = "notifications", operation_id = "markNotificationsRead",
    request_body = MarkNotificationsRead,
    responses((status = 200, body = MarkedRead), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn mark_read(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<MarkNotificationsRead>,
) -> ApiResult<Json<MarkedRead>> {
    let ids = match (body.ids, body.all) {
        (Some(ids), false) if !ids.is_empty() && ids.len() <= 500 => Some(ids),
        (None, true) => None,
        (Some(_), false) => return Err(ApiError::invalid("ids", "give 1-500 ids")),
        _ => return Err(ApiError::invalid("ids", "give either ids or all: true")),
    };
    let marked = if let Some(ids) = ids {
        let mut tx = state.db.begin().await?;
        let marked = notifications::mark_read(&mut tx, &state.events, user.viewer(), &ids).await?;
        tx.commit().await?;
        marked
    } else {
        notifications::mark_all_read(&state.db, &state.events, user.viewer()).await?
    };
    // They are marked already, whether or not this works.
    let count = async {
        let mut conn = state.db.acquire().await?;
        notifications::unread_count(&mut conn, user.viewer()).await
    };
    let unread = match count.await {
        Ok(unread) => Some(unread),
        Err(ApiError::Overloaded) => None,
        Err(e) => return Err(e),
    };
    Ok(Json(MarkedRead { marked, unread }))
}

/// Which notifications you get.
#[utoipa::path(
    get, path = "/notifications/settings", tag = "notifications", operation_id = "getNotificationSettings",
    responses((status = 200, body = Settings), (status = 401, body = Problem))
)]
async fn get_settings(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Settings>> {
    Ok(Json(notifications::settings(&state.db, user.id).await?))
}

/// Choose which notifications you get (every flag is required). Your open
/// tabs get `notification_settings.updated` on `user:<id>`.
#[utoipa::path(
    put, path = "/notifications/settings", tag = "notifications", operation_id = "putNotificationSettings",
    request_body = Settings,
    responses((status = 200, body = Settings), (status = 401, body = Problem), (status = 422, body = Problem))
)]
async fn put_settings(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<Settings>,
) -> ApiResult<Json<Settings>> {
    let mut tx = state.db.begin().await?;
    notifications::save_settings(&mut *tx, user.id, body).await?;
    // Your other tabs follow along (`notification_settings.updated` on `user:<id>`).
    let event = crate::coord::events::Event::new(
        format!("user:{}", user.id),
        "notification_settings.updated",
        serde_json::to_value(body).map_err(anyhow::Error::from)?,
    );
    state.events.publish(&mut *tx, &event).await?;
    tx.commit().await?;
    Ok(Json(body))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct MentionQuery {
    /// Part of a username or display name.
    q: Option<String>,
    /// Comma-separated usernames to resolve exactly (at most 100).
    usernames: Option<String>,
    /// At most this many (1-50, default 10).
    limit: Option<u32>,
}

/// People who can be `@mentioned` in a project or a personal space: those who
/// can see it. In a private space of someone else, only its owner and you.
#[utoipa::path(
    get, path = "/projects/{key}/mentionable", tag = "notifications", operation_id = "listMentionable",
    params(("key" = String, Path, description = access::PROJECT_OR_SPACE), MentionQuery),
    responses((status = 200, body = Vec<UserRef>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn mentionable(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(q): QueryParams<MentionQuery>,
) -> ApiResult<Json<Vec<UserRef>>> {
    let p = access::project_or_space(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let usernames: Option<Vec<String>> = q.usernames.as_deref().map(|u| {
        u.split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect()
    });
    let limit = q.limit.unwrap_or(10).clamp(1, 50);
    let limit = usernames
        .as_ref()
        .map_or(limit, |u| u32::try_from(u.len()).unwrap_or(limit).max(1));
    Ok(Json(
        notifications::mentionable(
            &state,
            user.id,
            p.id,
            q.q.as_deref(),
            usernames.as_deref(),
            limit,
        )
        .await?,
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_notifications))
        .routes(routes!(unread_count))
        .routes(routes!(mark_read))
        .routes(routes!(get_settings, put_settings))
        .routes(routes!(mentionable))
}
