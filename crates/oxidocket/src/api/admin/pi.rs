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
    attachments,
    audit::{self, IN_SPACES},
    auth::AdminUser,
    error::{ApiResult, Problem},
    pi::{
        self,
        admin::{Count, Occurrence},
    },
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
    /// False for a token that does not include personal projects: this answer then
    /// has nothing of what is in them, and is not all there is to erase. `erase`
    /// covers them for every token.
    pub personal_spaces_included: bool,
    /// How many attachments there are. Their names and contents are sealed
    /// and not searched: check those that may hold the address yourself.
    pub attachments_not_searched: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PiErased {
    pub kind: String,
    /// How many stored values were erased (0: there were none, or an earlier
    /// call already erased them).
    pub erased: i64,
    /// Of those, the address itself.
    pub exact: i64,
    /// Of those, values that only read as the address (`include_aliases`).
    pub aliases: i64,
    /// Values that only read as the address and were left alone (find them,
    /// then erase again with `include_aliases` if they are the same person).
    pub aliases_kept: i64,
    /// How many invitations of the address were deleted, in any state (not
    /// part of `erased`). The link of a pending one stops working.
    pub invitations: u64,
    /// Always true: the address was erased in personal projects too, whatever the
    /// token, if it was in any.
    pub personal_spaces_erased: bool,
    /// False for a token that does not include personal projects: the numbers
    /// here leave out what is in them, if there is anything.
    pub personal_spaces_counted: bool,
    /// How many attachments there are. Their names and contents are left as
    /// they are: delete the files that hold the address.
    pub attachments_not_searched: i64,
}

/// Where an email address is written in free text (summaries, descriptions,
/// comments, history, ...), for review before erasing it, and how many
/// invitations were sent to it. The names and contents of attachments are not
/// searched. A token that does not include personal projects is not shown whether the
/// address is in one, nor how many attachments they have (`personal_spaces_included`).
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
    let spaces = admin.knows_spaces();
    let found = pi::admin::find(&mut tx, &state.config.secret_key, &body.email, spaces).await?;
    let kind = found.kind;
    let counts = |of: fn(Count) -> i64| {
        let (exact, aliases) = (of(found.exact), of(found.aliases));
        json!({ "found": exact + aliases, "exact": exact, "aliases": aliases })
    };
    let mut data = counts(Count::outside);
    data["kind"] = json!(kind);
    data["invitations"] = json!(found.invitations);
    data["personal_spaces_included"] = json!(spaces);
    if spaces {
        data[IN_SPACES] = counts(|n| n.in_spaces);
    }
    // Looking someone up is itself recorded (the count, never the address).
    audit::record(&mut *tx, admin.actor().entry("pi.find", "pi", &kind, data)).await?;
    let attachments_not_searched = attachments::store::total(&mut *tx, spaces).await?;
    tx.commit().await?;
    let (exact, aliases) = (found.exact.told(spaces), found.aliases.told(spaces));
    Ok(Json(PiFound {
        kind: kind.to_owned(),
        count: exact + aliases,
        exact,
        aliases,
        owners: found.owners,
        invitations: found.invitations,
        personal_spaces_included: spaces,
        attachments_not_searched,
    }))
}

/// Erase an email address from free text everywhere (crypto-shredding): the
/// stored values are deleted, so every text that mentioned it reads
/// `[removed]`, also in personal projects, whatever the token. For a token that does
/// not include those, the numbers leave them out (`personal_spaces_counted`), also
/// that of the attachments. The invitations sent to the address are deleted too.
/// Idempotent. The audit log records the counts and the kind, never the address.
/// Attachments that hold it, or have it in their name, stay: delete those files.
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
    let (kind, spaces) = (done.kind, admin.knows_spaces());
    // All of them, whoever asked: the log shows the part about spaces only to
    // those who may know of it.
    let counts = |of: fn(Count) -> i64| {
        let (exact, aliases) = (of(done.exact), of(done.aliases));
        json!({ "erased": exact + aliases, "exact": exact, "aliases": aliases,
            "aliases_kept": of(done.aliases_kept) })
    };
    let mut data = counts(Count::outside);
    data["kind"] = json!(kind);
    data["invitations"] = json!(done.invitations);
    data["include_aliases"] = json!(body.include_aliases);
    data[IN_SPACES] = counts(|n| n.in_spaces);
    audit::record(&mut *tx, admin.actor().entry("pi.erase", "pi", &kind, data)).await?;
    let attachments_not_searched = attachments::store::total(&mut *tx, spaces).await?;
    tx.commit().await?;
    let (exact, aliases) = (done.exact.told(spaces), done.aliases.told(spaces));
    Ok(Json(PiErased {
        kind: kind.to_owned(),
        erased: exact + aliases,
        exact,
        aliases,
        aliases_kept: done.aliases_kept.told(spaces),
        invitations: done.invitations,
        personal_spaces_erased: true,
        personal_spaces_counted: spaces,
        attachments_not_searched,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(find))
        .routes(routes!(erase))
}
