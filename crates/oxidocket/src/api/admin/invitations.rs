// SPDX-License-Identifier: MPL-2.0

//! `/admin/invitations`: invite people by email and follow up. See
//! `crate::invitations` for how it works, and `api::auth::invitations` for the
//! side of the person invited.
//!
//! An address has at most one account or one pending invitation. Inviting it
//! again is a 409 that names the existing one, instead of a second message:
//! whoever asks then decides to resend, revoke or do nothing. A new invitation
//! revokes an expired one of the same address.

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::CountedPage;
use crate::{
    api::{
        body::{JsonBody, QueryParams},
        pagination::{Page, PageParams},
    },
    audit,
    auth::AdminUser,
    crypto::SecretKey,
    email::{self, EmailState},
    error::{ApiError, ApiResult, Problem},
    invitations::{self, STATE, State as InvitationState, VALID_DAYS},
    sso,
    state::AppState,
    users::{self, UserRef},
};

/// How sending the latest email went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryStatus {
    /// About to be sent.
    Queued,
    /// An attempt failed; another follows by itself.
    Retrying,
    /// The provider accepted the message (not: it was delivered).
    Sent,
    /// Given up. Fix the cause, then resend.
    Failed,
    /// Not sent: when its turn came, the invitation was no longer pending, or
    /// its address had an account.
    Skipped,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Delivery {
    pub status: DeliveryStatus,
    /// Retrying and failed: the cause, and what to do about it.
    pub error: Option<String>,
    /// Attempts so far.
    pub attempts: i32,
    /// Retrying only.
    pub next_attempt_at: Option<DateTime<Utc>>,
    /// Sent only.
    pub sent_at: Option<DateTime<Utc>>,
}

/// An invitation as administrators see it. The link is never shown.
#[derive(Debug, Serialize, ToSchema)]
pub struct Invitation {
    pub id: Uuid,
    /// `null` when the stored address does not open with this instance's key.
    pub email: Option<String>,
    pub state: InvitationState,
    pub created_at: DateTime<Utc>,
    /// Until when the link works; resending extends it.
    pub expires_at: DateTime<Utc>,
    /// `null` when the master admin API key invited.
    pub invited_by: Option<UserRef>,
    pub accepted_at: Option<DateTime<Utc>>,
    /// The account created with it, e.g. for `PATCH /users/{id}`.
    pub accepted_user_id: Option<Uuid>,
    pub revoked_at: Option<DateTime<Utc>>,
    /// The latest email; `null` once its job is no longer known.
    pub delivery: Option<Delivery>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateInvitation {
    #[schema(example = "ada@example.com")]
    pub email: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InvitationFilter {
    /// Only invitations in this state.
    pub state: Option<InvitationState>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    email_ct: Vec<u8>,
    state: InvitationState,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    invited_by: Option<Uuid>,
    accepted_at: Option<DateTime<Utc>>,
    accepted_user_id: Option<Uuid>,
    revoked_at: Option<DateTime<Utc>>,
    #[sqlx(flatten)]
    send: SendJob,
}

/// The job of the latest send; all `None` once the job is gone.
#[derive(sqlx::FromRow)]
struct SendJob {
    status: Option<String>,
    sent: Option<bool>,
    attempts: Option<i32>,
    last_error: Option<String>,
    run_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

impl SendJob {
    fn delivery(self) -> Option<Delivery> {
        let status = match self.status.as_deref()? {
            "succeeded" if self.sent == Some(true) => DeliveryStatus::Sent,
            "succeeded" => DeliveryStatus::Skipped,
            "failed" | "cancelled" => DeliveryStatus::Failed,
            _ if self.last_error.is_some() => DeliveryStatus::Retrying,
            _ => DeliveryStatus::Queued,
        };
        let error = match status {
            DeliveryStatus::Retrying => self.last_error,
            DeliveryStatus::Failed => Some(
                self.last_error
                    .unwrap_or_else(|| "The job that sends it was cancelled.".to_owned()),
            ),
            _ => None,
        };
        Some(Delivery {
            status,
            error,
            attempts: self.attempts.unwrap_or_default(),
            next_attempt_at: self.run_at.filter(|_| status == DeliveryStatus::Retrying),
            sent_at: self.finished_at.filter(|_| status == DeliveryStatus::Sent),
        })
    }
}

fn row_sql(rest: &str) -> String {
    format!(
        "SELECT i.id, i.email_ct, {STATE} AS state, i.created_at, i.expires_at, i.invited_by,
                i.accepted_at, i.accepted_user_id, i.revoked_at,
                j.status, (j.result->>'sent')::boolean AS sent,
                j.attempts, j.last_error, j.run_at,
                j.finished_at
           FROM invitations i LEFT JOIN jobs j ON j.id = i.send_job_id {rest}"
    )
}

async fn views(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    rows: Vec<Row>,
) -> ApiResult<Vec<Invitation>> {
    let ids: Vec<Uuid> = rows.iter().filter_map(|r| r.invited_by).collect();
    let refs = users::refs_by_ids(db, key, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|r| Invitation {
            email: invitations::open_email(key, r.id, &r.email_ct),
            id: r.id,
            state: r.state,
            created_at: r.created_at,
            expires_at: r.expires_at,
            invited_by: r.invited_by.and_then(|id| refs.get(&id).cloned()),
            accepted_at: r.accepted_at,
            accepted_user_id: r.accepted_user_id,
            revoked_at: r.revoked_at,
            delivery: r.send.delivery(),
        })
        .collect())
}

async fn load(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Invitation> {
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(row_sql("WHERE i.id = $1")))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("invitation"))?;
    Ok(views(conn, key, vec![row]).await?.remove(0))
}

/// 409 while no invitation could work: say so now, not in a failed job or on
/// the screen of the person invited.
async fn require_ready(state: &AppState) -> ApiResult<()> {
    let missing = match email::current_state(state).await? {
        EmailState::Ready => None,
        EmailState::NotConfigured => Some("outgoing email is not set up"),
        EmailState::Disabled => Some("outgoing email is turned off"),
        EmailState::Unreadable => Some(
            "the stored email settings cannot be decrypted (was OXIDOCKET_SECRET_KEY changed?)",
        ),
    };
    if let Some(missing) = missing {
        return Err(email::not_configured(missing));
    }
    invitations::accept_page(&state.config)
        .map_err(|why| ApiError::ConflictOf("public_url_not_reachable", why))?;
    if !sso::local_login_enabled(&state.db, &state.config).await? {
        return Err(ApiError::ConflictOf(
            "password_sign_on_disabled",
            "password sign-on is turned off, so an invited person could not sign on; \
             they can use single sign-on instead"
                .into(),
        ));
    }
    Ok(())
}

/// 409 if the address has an account. Accepting checks again.
async fn require_no_account(tx: &mut PgConnection, bidx: &[u8]) -> ApiResult<()> {
    match invitations::account_with(tx, bidx).await? {
        None => Ok(()),
        Some(id) => Err(ApiError::ConflictOf(
            "email_in_use",
            format!("an account with this address exists already (user id {id})"),
        )),
    }
}

/// The 409 for an address that has an open invitation.
async fn already_invited(tx: &mut PgConnection, bidx: &[u8]) -> ApiResult<ApiError> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM invitations
          WHERE email_bidx = $1 AND accepted_at IS NULL AND revoked_at IS NULL",
    )
    .bind(bidx)
    .fetch_optional(tx)
    .await?;
    let id = id.map_or_else(String::new, |id| format!(" ({id})"));
    Ok(ApiError::ConflictOf(
        "invitation_pending",
        format!("this address has a pending invitation already{id}; resend or revoke it"),
    ))
}

/// Invite someone by email. They get a link, valid for 7 days, to create
/// their own account. It is never an administrator's; change that afterwards
/// with `PATCH /users/{id}`.
#[utoipa::path(
    post, path = "/admin/invitations", tag = "admin", operation_id = "createInvitation",
    request_body = CreateInvitation,
    responses(
        (status = 201, body = Invitation, description = "Created; the email is sent in the background, see `delivery`"),
        (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 409, body = Problem, description = "`email_not_configured`, `public_url_not_reachable`, `password_sign_on_disabled`, `email_in_use` or `invitation_pending`"),
        (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn create_invitation(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<CreateInvitation>,
) -> ApiResult<(StatusCode, Json<Invitation>)> {
    let address = users::canonical_email(body.email.trim());
    let errors = email::address_errors(&address);
    if !errors.is_empty() {
        return Err(ApiError::Validation(BTreeMap::from([(
            "email".to_owned(),
            errors,
        )])));
    }
    let key = &state.config.secret_key;
    let bidx = users::email::blind_index(key, &address);
    let id = Uuid::now_v7();
    let by = admin.actor().user_id();
    require_ready(&state).await?;
    let mut tx = state.db.begin().await?;
    require_no_account(&mut tx, &bidx).await?;
    sqlx::query(
        "UPDATE invitations SET revoked_at = now()
          WHERE email_bidx = $1 AND accepted_at IS NULL AND revoked_at IS NULL
            AND expires_at <= now()",
    )
    .bind(bidx.as_slice())
    .execute(&mut *tx)
    .await?;
    let send = invitations::queue_send(&mut tx, key, id, 1, by).await?;
    let created = sqlx::query(
        "INSERT INTO invitations (id, email_ct, email_bidx, generation, token_hash, send_job_id,
                                  invited_by, expires_at)
         VALUES ($1, $2, $3, 1, $4, $5, $6, now() + make_interval(days => $7))
         ON CONFLICT (email_bidx) WHERE accepted_at IS NULL AND revoked_at IS NULL DO NOTHING",
    )
    .bind(id)
    .bind(invitations::seal_email(key, id, &address))
    .bind(bidx.as_slice())
    .bind(&send.token_hash)
    .bind(send.job_id)
    .bind(by)
    .bind(VALID_DAYS)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if created == 0 {
        return Err(already_invited(&mut tx, &bidx).await?);
    }
    // Again: the insert may have waited for an accept that made the account.
    require_no_account(&mut tx, &bidx).await?;
    audit::record(
        &mut *tx,
        admin
            .actor()
            .entry("invitation.create", "invitation", &id, json!({})),
    )
    .await?;
    let made = load(&mut tx, key, id).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(made)))
}

/// List invitations, newest first.
#[utoipa::path(
    get, path = "/admin/invitations", tag = "admin", operation_id = "listInvitations",
    params(InvitationFilter, PageParams),
    responses(
        (status = 200, body = CountedPage<Invitation>),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_invitations(
    State(state): State<AppState>,
    _admin: AdminUser,
    QueryParams(filter): QueryParams<InvitationFilter>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Json<CountedPage<Invitation>>> {
    let wanted = format!("($1::text IS NULL OR {STATE} = $1)");
    let after: Option<(DateTime<Utc>, Uuid)> = page.after()?;
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(row_sql(&format!(
        "WHERE {wanted} AND ($2::timestamptz IS NULL OR (i.created_at, i.id) < ($2, $3))
         ORDER BY i.created_at DESC, i.id DESC LIMIT $4"
    ))))
    .bind(filter.state)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(i64::from(page.limit()) + 1)
    .fetch_all(&state.db)
    .await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM invitations i WHERE {wanted}"
    )))
    .bind(filter.state)
    .fetch_one(&state.db)
    .await?;
    let rows = Page::from_rows(rows, page.limit(), |r| (r.created_at, r.id));
    let page = Page {
        items: views(&state.db, &state.config.secret_key, rows.items).await?,
        next_cursor: rows.next_cursor,
    };
    Ok(Json(CountedPage::new(page, total)))
}

/// One invitation.
#[utoipa::path(
    get, path = "/admin/invitations/{id}", tag = "admin", operation_id = "getInvitation",
    params(("id" = Uuid, Path, description = "Invitation id")),
    responses(
        (status = 200, body = Invitation),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_invitation(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Invitation>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(load(&mut conn, &state.config.secret_key, id).await?))
}

/// Lock an invitation that is still open (pending or expired), and return its
/// generation; 409 once it was accepted or revoked.
async fn lock_open(tx: &mut PgConnection, id: Uuid) -> ApiResult<i32> {
    let row: Option<(i32, InvitationState)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT i.generation, {STATE} FROM invitations i WHERE i.id = $1 FOR UPDATE"
    )))
    .bind(id)
    .fetch_optional(tx)
    .await?;
    match row {
        None => Err(ApiError::not_found("invitation")),
        Some((_, InvitationState::Accepted)) => Err(ApiError::ConflictOf(
            "invitation_accepted",
            "the invitation was already accepted".into(),
        )),
        Some((_, InvitationState::Revoked)) => Err(ApiError::ConflictOf(
            "invitation_revoked",
            "the invitation was revoked; create a new one".into(),
        )),
        Some((generation, _)) => Ok(generation),
    }
}

/// Send an invitation again, with a new link that is valid for 7 days. The
/// earlier link stops working. Also revives an expired invitation.
#[utoipa::path(
    post, path = "/admin/invitations/{id}/resend", tag = "admin", operation_id = "resendInvitation",
    params(("id" = Uuid, Path, description = "Invitation id")),
    responses(
        (status = 200, body = Invitation),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem, description = "`invitation_accepted`, `invitation_revoked`, `email_not_configured`, `public_url_not_reachable`, `password_sign_on_disabled` or `email_in_use`"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn resend_invitation(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Invitation>> {
    require_ready(&state).await?;
    let key = &state.config.secret_key;
    let mut tx = state.db.begin().await?;
    let bidx: Vec<u8> = sqlx::query_scalar("SELECT email_bidx FROM invitations WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::not_found("invitation"))?;
    let generation = lock_open(&mut tx, id).await? + 1;
    require_no_account(&mut tx, &bidx).await?;
    let by = admin.actor().user_id();
    let send = invitations::queue_send(&mut tx, key, id, generation, by).await?;
    sqlx::query(
        "UPDATE invitations SET generation = $2, token_hash = $3, send_job_id = $4,
                expires_at = now() + make_interval(days => $5) WHERE id = $1",
    )
    .bind(id)
    .bind(generation)
    .bind(&send.token_hash)
    .bind(send.job_id)
    .bind(VALID_DAYS)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        admin
            .actor()
            .entry("invitation.resend", "invitation", &id, json!({})),
    )
    .await?;
    let changed = load(&mut tx, &state.config.secret_key, id).await?;
    tx.commit().await?;
    Ok(Json(changed))
}

/// Revoke an invitation: its link stops working at once.
#[utoipa::path(
    post, path = "/admin/invitations/{id}/revoke", tag = "admin", operation_id = "revokeInvitation",
    params(("id" = Uuid, Path, description = "Invitation id")),
    responses(
        (status = 200, body = Invitation),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem, description = "`invitation_accepted` or `invitation_revoked`"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn revoke_invitation(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Invitation>> {
    let mut tx = state.db.begin().await?;
    lock_open(&mut tx, id).await?;
    sqlx::query("UPDATE invitations SET revoked_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        admin
            .actor()
            .entry("invitation.revoke", "invitation", &id, json!({})),
    )
    .await?;
    let changed = load(&mut tx, &state.config.secret_key, id).await?;
    tx.commit().await?;
    Ok(Json(changed))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(create_invitation, list_invitations))
        .routes(routes!(get_invitation))
        .routes(routes!(resend_invitation))
        .routes(routes!(revoke_invitation))
}
