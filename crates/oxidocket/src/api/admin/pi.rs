//! The right to be forgotten: find and erase an email address written in free
//! text (see `crate::pi`). Administrators only.

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::admin_entry;
use crate::{
    api::body::JsonBody,
    audit,
    auth::AdminUser,
    error::{ApiResult, Problem},
    pi::{self, admin::Occurrence},
    state::AppState,
};

/// The address to look for or erase.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PiRequest {
    /// One email address, in any case.
    #[schema(example = "ada@example.com")]
    pub email: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PiFound {
    /// The kind of value (`email`).
    pub kind: String,
    /// How many places write it.
    pub count: i64,
    /// Where, at most the first 500 (never the text around it, and the value
    /// itself is not repeated).
    pub owners: Vec<Occurrence>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PiErased {
    pub kind: String,
    /// How many stored values were erased (0: there were none, or an earlier
    /// call already erased them).
    pub erased: u64,
}

/// Where an email address is written in free text (summaries, descriptions,
/// comments, history, ...), for review before erasing it.
#[utoipa::path(
    post, path = "/admin/pi/find", tag = "admin", operation_id = "findPersonalInformation",
    request_body = PiRequest,
    responses(
        (status = 200, body = PiFound),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn find(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<PiRequest>,
) -> ApiResult<Json<PiFound>> {
    let mut tx = state.db.begin().await?;
    let (kind, count, owners) =
        pi::admin::find(&mut tx, &state.config.secret_key, &body.email).await?;
    // Looking someone up is itself recorded (the count, never the address).
    audit::record(
        &mut *tx,
        admin_entry(
            &admin,
            "pi.find",
            "pi",
            &kind,
            json!({ "kind": kind, "found": count }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(PiFound {
        kind: kind.to_owned(),
        count,
        owners,
    }))
}

/// Erase an email address from free text everywhere (crypto-shredding): the
/// stored values are deleted, so every text that mentioned it reads
/// `[removed]`. Idempotent. The audit log records the count and the kind,
/// never the address.
#[utoipa::path(
    post, path = "/admin/pi/erase", tag = "admin", operation_id = "erasePersonalInformation",
    request_body = PiRequest,
    responses(
        (status = 200, body = PiErased),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn erase(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<PiRequest>,
) -> ApiResult<Json<PiErased>> {
    let mut tx = state.db.begin().await?;
    let (kind, erased) = pi::admin::erase(&mut tx, &state.config.secret_key, &body.email).await?;
    audit::record(
        &mut *tx,
        admin_entry(
            &admin,
            "pi.erase",
            "pi",
            &kind,
            json!({ "kind": kind, "erased": erased }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(PiErased {
        kind: kind.to_owned(),
        erased,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(find))
        .routes(routes!(erase))
}
