// SPDX-License-Identifier: MPL-2.0

//! Session administration: every active browser session across users, and
//! signing a user out (one session or everywhere).

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use axum_extra::extract::CookieJar;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{CountedPage, admin_entry};
use crate::{
    api::{
        me::{SESSION_COLUMNS, SessionInfo, SessionRow, current_session_hash},
        pagination::{Page, PageParams},
    },
    audit,
    auth::{AdminUser, session},
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    users::{self, UserRef},
};

/// A session plus whose it is.
#[derive(Debug, Serialize, ToSchema)]
pub struct AdminSession {
    #[serde(flatten)]
    pub session: SessionInfo,
    pub user: UserRef,
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    session: SessionRow,
    user_id: Uuid,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SessionFilter {
    /// Only this user's sessions.
    pub user_id: Option<Uuid>,
}

/// Active browser sessions across all users, newest first. `current` marks
/// the session making this request.
#[utoipa::path(
    get, path = "/admin/sessions", tag = "admin", operation_id = "listAllSessions",
    params(SessionFilter, PageParams),
    responses(
        (status = 200, body = CountedPage<AdminSession>),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_sessions(
    State(state): State<AppState>,
    admin: AdminUser,
    jar: CookieJar,
    Query(filter): Query<SessionFilter>,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<CountedPage<AdminSession>>> {
    let after: Option<(DateTime<Utc>, Uuid)> = page.after()?;
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SESSION_COLUMNS}, user_id,
                COALESCE(token_hash = $2, false) AS current
           FROM sessions
          WHERE expires_at > now() AND ($1::uuid IS NULL OR user_id = $1)
            AND ($3::timestamptz IS NULL OR (created_at, id) < ($3, $4))
          ORDER BY created_at DESC, id DESC LIMIT $5",
    )))
    .bind(filter.user_id)
    .bind(current_session_hash(&admin, &jar))
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(i64::from(page.limit()) + 1)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions WHERE expires_at > now() AND ($1::uuid IS NULL OR user_id = $1)",
    )
    .bind(filter.user_id)
    .fetch_one(&state.db)
    .await?;
    let key = &state.config.secret_key;
    let page = Page::from_rows(
        rows.into_iter()
            .map(|r| (r.user_id, r.session.open(key)))
            .collect(),
        page.limit(),
        |(_, s): &(Uuid, SessionInfo)| (s.created_at, s.id),
    );
    let ids: Vec<Uuid> = page.items.iter().map(|(user_id, _)| *user_id).collect();
    let refs = users::refs_by_ids(&state.db, key, &ids).await?;
    let items = page
        .items
        .into_iter()
        .filter_map(|(user_id, session)| {
            Some(AdminSession {
                user: refs.get(&user_id)?.clone(),
                session,
            })
        })
        .collect();
    Ok(Json(CountedPage::new(
        Page {
            items,
            next_cursor: page.next_cursor,
        },
        total,
    )))
}

/// Revoke one session of any user.
#[utoipa::path(
    delete, path = "/admin/sessions/{id}", tag = "admin", operation_id = "revokeAnySession",
    params(("id" = Uuid, Path, description = "Session id")),
    responses(
        (status = 204),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn revoke_session(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let user_id: Uuid = sqlx::query_scalar("DELETE FROM sessions WHERE id = $1 RETURNING user_id")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::not_found("session"))?;
    audit::record(
        &mut *tx,
        admin_entry(
            &admin,
            "session.revoke",
            "session",
            &id,
            json!({ "user_id": user_id }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SignOutParams {
    /// Also revoke all of the user's API tokens (default false).
    #[serde(default)]
    pub revoke_tokens: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SignOutResult {
    pub sessions_revoked: u64,
    pub tokens_revoked: u64,
}

/// Sign a user out everywhere: revoke all of their browser sessions and,
/// with `?revoke_tokens=true`, their API tokens. Returns the counts.
#[utoipa::path(
    delete, path = "/admin/users/{id}/sessions", tag = "admin", operation_id = "revokeUserSessions",
    params(("id" = Uuid, Path, description = "User id"), SignOutParams),
    responses(
        (status = 200, body = SignOutResult),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn sign_out_everywhere(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    Query(params): Query<SignOutParams>,
) -> ApiResult<Json<SignOutResult>> {
    let mut tx = state.db.begin().await?;
    users::require(&mut *tx, id).await?;
    let sessions_revoked = session::destroy_all_for_user(&mut *tx, id).await?;
    let tokens_revoked = if params.revoke_tokens {
        users::revoke_all_tokens(&mut *tx, id).await?
    } else {
        0
    };
    audit::record(
        &mut *tx,
        admin_entry(
            &admin,
            "user.sessions_revoke",
            "user",
            &id,
            json!({ "sessions_revoked": sessions_revoked, "tokens_revoked": tokens_revoked }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(SignOutResult {
        sessions_revoked,
        tokens_revoked,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_sessions))
        .routes(routes!(revoke_session))
        .routes(routes!(sign_out_everywhere))
}
