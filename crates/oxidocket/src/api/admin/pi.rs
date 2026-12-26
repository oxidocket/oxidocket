// SPDX-License-Identifier: MPL-2.0

//! The right to be forgotten: find and erase an email address written in free
//! text (see `crate::pi`) or invited. Administrators only.

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    api::body::JsonBody,
    attachments, audit,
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

/// The address to erase.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PiEraseRequest {
    /// One email address, in any case.
    #[schema(example = "ada@example.com")]
    pub email: String,
    /// Also erase the values that only read as this address (an address with
    /// a word glued to it: `ada@example.com.Thanks`). They may be another
    /// person's: review them with `find` (`match: alias`) first. Default false.
    #[serde(default)]
    pub include_aliases: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PiFound {
    /// The kind of value (`email`).
    pub kind: String,
    /// How many places write it (`exact` and `aliases`).
    pub count: i64,
    /// How many of them are the address itself.
    pub exact: i64,
    /// How many only read as the address (see `owners[].match`).
    pub aliases: i64,
    /// Where, at most the first 500 (never the text around it, and the value
    /// itself is not repeated).
    pub owners: Vec<Occurrence>,
    /// How many invitations were sent to the address, in any state (not part
    /// of `count`).
    pub invitations: i64,
    /// How many attachments there are. Their names and contents are sealed
    /// and not searched: check those that may hold the address yourself.
    pub attachments_not_searched: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PiErased {
    pub kind: String,
    /// How many stored values were erased (0: there were none, or an earlier
    /// call already erased them).
    pub erased: u64,
    /// Of those, the address itself.
    pub exact: u64,
    /// Of those, values that only read as the address (`include_aliases`).
    pub aliases: u64,
    /// Values that only read as the address and were left alone (find them,
    /// then erase again with `include_aliases` if they are the same person).
    pub aliases_kept: i64,
    /// How many invitations of the address were deleted, in any state (not
    /// part of `erased`). The link of a pending one stops working.
    pub invitations: u64,
    /// How many attachments there are. Their names and contents are left as
    /// they are: delete the files that hold the address.
    pub attachments_not_searched: i64,
}

/// Where an email address is written in free text (summaries, descriptions,
/// comments, history, ...), for review before erasing it, and how many
/// invitations were sent to it. The names and contents of attachments are not
/// searched.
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
    let found = pi::admin::find(&mut tx, &state.config.secret_key, &body.email).await?;
    let (kind, count) = (found.kind, found.exact + found.aliases);
    // Looking someone up is itself recorded (the count, never the address).
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "pi.find",
            "pi",
            &kind,
            json!({ "kind": kind, "found": count, "exact": found.exact, "aliases": found.aliases,
                "invitations": found.invitations }),
        ),
    )
    .await?;
    let attachments_not_searched = attachments::store::total(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(PiFound {
        kind: kind.to_owned(),
        count,
        exact: found.exact,
        aliases: found.aliases,
        owners: found.owners,
        invitations: found.invitations,
        attachments_not_searched,
    }))
}

/// Erase an email address from free text everywhere (crypto-shredding): the
/// stored values are deleted, so every text that mentioned it reads
/// `[removed]`. The invitations sent to it are deleted too. Idempotent. The
/// audit log records the counts and the kind, never the address. Attachments
/// that hold it, or have it in their name, stay: delete those files.
#[utoipa::path(
    post, path = "/admin/pi/erase", tag = "admin", operation_id = "erasePersonalInformation",
    request_body = PiEraseRequest,
    responses(
        (status = 200, body = PiErased),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn erase(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<PiEraseRequest>,
) -> ApiResult<Json<PiErased>> {
    let mut tx = state.db.begin().await?;
    let done = pi::admin::erase(
        &mut tx,
        &state.config.secret_key,
        &body.email,
        body.include_aliases,
    )
    .await?;
    let (kind, erased) = (done.kind, done.exact + done.aliases);
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "pi.erase",
            "pi",
            &kind,
            json!({
                "kind": kind,
                "erased": erased,
                "exact": done.exact,
                "aliases": done.aliases,
                "aliases_kept": done.aliases_kept,
                "invitations": done.invitations,
                "include_aliases": body.include_aliases,
            }),
        ),
    )
    .await?;
    let attachments_not_searched = attachments::store::total(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(PiErased {
        kind: kind.to_owned(),
        erased,
        exact: done.exact,
        aliases: done.aliases,
        aliases_kept: done.aliases_kept,
        invitations: done.invitations,
        attachments_not_searched,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(find))
        .routes(routes!(erase))
}
