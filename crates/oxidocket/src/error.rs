// SPDX-License-Identifier: MPL-2.0

//! One error type for the whole API, rendered as RFC 9457 `application/problem+json`.
//!
//! Handlers return `ApiResult<T>`; anything unexpected becomes a 500 whose
//! details are logged server-side and never leaked to the client.

use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use std::collections::BTreeMap;
use utoipa::ToSchema;

pub type ApiResult<T> = Result<T, ApiError>;

/// The most messages about one field in an answer. A list can have thousands of
/// wrong values, and an answer about each would take more memory than the request.
pub const MAX_MESSAGES: usize = 20;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("authentication required")]
    Unauthenticated,
    #[error("{0}")]
    Forbidden(String),
    #[error("{0} not found")]
    NotFound(String),
    /// A 404 with its own problem `type` (e.g. `tickets_disabled`). It says
    /// that something exists: only for callers who may know.
    #[error("{1}")]
    NotFoundOf(&'static str, String),
    #[error("{0}")]
    Conflict(String),
    /// A 409 with its own problem `type` (e.g. `wip_check_unavailable`).
    #[error("{1}")]
    ConflictOf(&'static str, String),
    #[error("{0}")]
    BadRequest(String),
    /// Field-level validation failures: field name -> messages.
    #[error("validation failed")]
    Validation(BTreeMap<String, Vec<String>>),
    /// The session belongs to someone other than the user the client shows
    /// (`X-Oxidocket-User`): another tab switched accounts. Nothing was done.
    #[error("this browser is now signed on as a different user; reload to continue")]
    IdentityChanged,
    /// The account must change its password (an administrator handed one
    /// out) before using anything but the change step.
    #[error("you must change your password before continuing")]
    PasswordChangeRequired,
    /// A body over the limit.
    #[error("{0}")]
    TooLarge(String),
    #[error("the resource has no such bytes")]
    RangeNotSatisfiable,
    #[error("too many requests")]
    RateLimited,
    /// The server is temporarily out of capacity (e.g. DB pool exhausted).
    #[error("the server is busy; retry shortly")]
    Overloaded,
    /// The same, with what to do.
    #[error("{0}")]
    OverloadedWith(&'static str),
    /// The same to a client, but it can take as long as an import.
    #[error("the settings are being changed or restored; try again in a few minutes")]
    SettingsBusy,
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl ApiError {
    pub fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound(what.into())
    }
    pub fn forbidden(why: impl Into<String>) -> Self {
        Self::Forbidden(why.into())
    }
    pub fn conflict(why: impl Into<String>) -> Self {
        Self::Conflict(why.into())
    }
    pub fn bad_request(why: impl Into<String>) -> Self {
        Self::BadRequest(why.into())
    }
    /// Single-field validation error.
    pub fn invalid(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Validation(BTreeMap::from([(field.into(), vec![message.into()])]))
    }

    fn status(&self) -> StatusCode {
        match self {
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) | Self::PasswordChangeRequired => StatusCode::FORBIDDEN,
            Self::NotFound(_) | Self::NotFoundOf(..) => StatusCode::NOT_FOUND,
            Self::Conflict(_) | Self::ConflictOf(..) | Self::IdentityChanged => {
                StatusCode::CONFLICT
            }
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Validation(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::TooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            Self::RangeNotSatisfiable => StatusCode::RANGE_NOT_SATISFIABLE,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::Overloaded | Self::OverloadedWith(_) | Self::SettingsBusy => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn code(&self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden(_) => "forbidden",
            Self::NotFound(_) => "not_found",
            Self::Conflict(_) => "conflict",
            Self::ConflictOf(kind, _) | Self::NotFoundOf(kind, _) => kind,
            Self::IdentityChanged => "identity_changed",
            Self::PasswordChangeRequired => "password_change_required",
            Self::BadRequest(_) => "bad_request",
            Self::Validation(_) => "validation_failed",
            Self::TooLarge(_) => "payload_too_large",
            Self::RangeNotSatisfiable => "range_not_satisfiable",
            Self::RateLimited => "rate_limited",
            Self::Overloaded | Self::OverloadedWith(_) | Self::SettingsBusy => "overloaded",
            Self::Internal(_) => "internal",
        }
    }
}

/// RFC 9457 problem details body.
#[derive(Debug, Serialize, ToSchema)]
pub struct Problem {
    /// Stable machine-readable code, e.g. `not_found`, `validation_failed`.
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Present for `validation_failed`: field -> messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<BTreeMap<String, Vec<String>>>,
}

/// A [`Problem`], or one with more members, as `application/problem+json`.
pub fn problem_response(status: StatusCode, body: &impl Serialize) -> Response {
    let mut res = (status, Json(body)).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    res
}

impl Problem {
    /// The problem of a stale edit, whose response also has what is stored now.
    pub fn stale(detail: &str) -> Self {
        Self {
            kind: "conflict".to_owned(),
            title: "Conflict".to_owned(),
            status: StatusCode::CONFLICT.as_u16(),
            detail: Some(detail.to_owned()),
            errors: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        let code = self.code();
        let overloaded = matches!(
            self,
            Self::Overloaded | Self::OverloadedWith(_) | Self::SettingsBusy
        );
        if let Self::Internal(err) = &self {
            tracing::error!(error = ?err, "internal error");
        }
        let detail = match &self {
            // Tests name the cause of a 500 (never a release build).
            #[cfg(feature = "testing")]
            Self::Internal(err) => Some(format!("{err:#}")),
            #[cfg(not(feature = "testing"))]
            Self::Internal(_) => None,
            other => Some(other.to_string()),
        };
        let errors = match self {
            Self::Validation(mut map) => {
                map.values_mut().for_each(|m| m.truncate(MAX_MESSAGES));
                Some(map)
            }
            _ => None,
        };
        let body = Problem {
            kind: code.to_owned(),
            title: status.canonical_reason().unwrap_or("Error").to_owned(),
            status: status.as_u16(),
            detail,
            errors,
        };
        let mut res = problem_response(status, &body);
        if overloaded {
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
        }
        res
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        match &err {
            sqlx::Error::RowNotFound => Self::NotFound("resource".into()),
            // Pool exhaustion is load, not a bug: tell clients to back off.
            sqlx::Error::PoolTimedOut => {
                tracing::warn!("database pool exhausted");
                Self::Overloaded
            }
            // 55P03: `lock_timeout` ran out. Only waits that can be long have one.
            sqlx::Error::Database(db) if db.code().as_deref() == Some("55P03") => {
                tracing::warn!("gave up waiting for a database lock");
                Self::Overloaded
            }
            sqlx::Error::Database(db) if db.is_unique_violation() => {
                Self::Conflict("a resource with that identifier already exists".into())
            }
            sqlx::Error::Database(db) if db.is_foreign_key_violation() => {
                Self::BadRequest("a referenced resource does not exist".into())
            }
            // 22021: invalid byte sequence (e.g. NUL in text). Defence in
            // depth: features should validate input, but never 500 on it.
            sqlx::Error::Database(db) if db.code().as_deref() == Some("22021") => {
                Self::BadRequest("text contains characters that cannot be stored (e.g. NUL)".into())
            }
            _ => Self::Internal(err.into()),
        }
    }
}

/// Problem `type` for framework rejections, consistent with its status.
fn rejection_kind(status: StatusCode) -> &'static str {
    match status {
        StatusCode::METHOD_NOT_ALLOWED => "method_not_allowed",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported_media_type",
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        StatusCode::REQUEST_TIMEOUT => "timeout",
        StatusCode::UNPROCESSABLE_ENTITY => "invalid_body",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::UNAUTHORIZED => "unauthenticated",
        StatusCode::FORBIDDEN => "forbidden",
        s if s.is_server_error() => "internal",
        _ => "bad_request",
    }
}

/// Middleware: rewrite framework-generated plain-text errors on `/api` paths
/// (malformed JSON, wrong content type, bad path params, 405s) into
/// problem+json, so API clients see one consistent error format.
pub async fn problem_json_errors(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let res = next.run(req).await;
    let status = res.status();
    let is_json = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("json"));
    if !is_api || is_json || !(status.is_client_error() || status.is_server_error()) {
        return res;
    }
    let detail = axum::body::to_bytes(res.into_body(), 4096)
        .await
        .ok()
        .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
        .filter(|s| !s.is_empty());
    let kind = rejection_kind(status);
    let body = Problem {
        kind: kind.to_owned(),
        title: status.canonical_reason().unwrap_or("Error").to_owned(),
        status: status.as_u16(),
        detail: if status.is_server_error() {
            None
        } else {
            detail
        },
        errors: None,
    };
    problem_response(status, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_exhaustion_is_503_with_retry_after() {
        let res = ApiError::from(sqlx::Error::PoolTimedOut).into_response();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(res.headers().get(header::RETRY_AFTER).unwrap(), "5");
    }

    #[test]
    fn rejection_kinds_match_their_status() {
        assert_eq!(
            rejection_kind(StatusCode::UNPROCESSABLE_ENTITY),
            "invalid_body"
        );
        assert_eq!(rejection_kind(StatusCode::BAD_REQUEST), "bad_request");
        assert_eq!(
            rejection_kind(StatusCode::METHOD_NOT_ALLOWED),
            "method_not_allowed"
        );
        assert_eq!(rejection_kind(StatusCode::BAD_GATEWAY), "internal");
    }
}
