// SPDX-License-Identifier: MPL-2.0

//! Search errors: an [`ApiError`], or a validation failure that also carries
//! the structured OQL problem as a problem-details extension:
//!
//! ```json
//! { "type": "validation_failed", "status": 422, "errors": { "oql": ["..."] },
//!   "oql_error": { "message": "...", "position": 0, "length": 6, "hint": "..." } }
//! ```

use std::collections::BTreeMap;

use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

use super::oql::OqlError;
use crate::error::{ApiError, Problem};

#[derive(Debug)]
pub enum SearchError {
    Api(ApiError),
    Invalid {
        errors: BTreeMap<String, Vec<String>>,
        oql: Option<OqlError>,
    },
}

pub type SearchResult<T> = Result<T, SearchError>;

impl SearchError {
    /// An invalid OQL query (field `oql`).
    pub fn oql(e: OqlError) -> Self {
        Self::Invalid {
            errors: BTreeMap::from([("oql".to_owned(), vec![e.to_string()])]),
            oql: Some(e),
        }
    }

    /// Attach a structured OQL problem to a validation error.
    pub fn with_oql(e: ApiError, oql: Option<OqlError>) -> Self {
        match (e, oql) {
            (ApiError::Validation(errors), oql @ Some(_)) => Self::Invalid { errors, oql },
            (e, _) => Self::Api(e),
        }
    }
}

impl From<ApiError> for SearchError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

impl From<sqlx::Error> for SearchError {
    fn from(e: sqlx::Error) -> Self {
        Self::Api(e.into())
    }
}

/// A problem with the OQL error attached (422 from search endpoints).
#[derive(Debug, Serialize, ToSchema)]
pub struct OqlProblem {
    #[serde(flatten)]
    pub problem: Problem,
    /// Where and what the OQL problem is, with a hint for fixing it.
    pub oql_error: Option<OqlError>,
}

impl IntoResponse for SearchError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(e) => {
                let rate_limited = matches!(e, ApiError::RateLimited);
                let mut res = e.into_response();
                if rate_limited {
                    res.headers_mut()
                        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
                }
                res
            }
            Self::Invalid { errors, oql } => {
                let status = StatusCode::UNPROCESSABLE_ENTITY;
                let body = OqlProblem {
                    problem: Problem {
                        kind: "validation_failed".to_owned(),
                        title: status.canonical_reason().unwrap_or("Error").to_owned(),
                        status: status.as_u16(),
                        detail: Some("validation failed".to_owned()),
                        errors: Some(errors),
                    },
                    oql_error: oql,
                };
                let mut res = (status, Json(body)).into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                );
                res
            }
        }
    }
}
