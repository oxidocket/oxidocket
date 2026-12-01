//! Request extractors whose failures are problem+json (`ApiError`) with the
//! offending field named, so clients and the UI can show inline field errors
//! for bad enum values or missing fields too:
//! * `JsonBody<T>`: like `axum::Json` (422, or 400 for unparsable JSON).
//! * `QueryParams<T>`: like `axum::extract::Query` (422).

use axum::{
    extract::{FromRequest, FromRequestParts, Query, Request},
    http::{StatusCode, request::Parts},
};
use serde::de::DeserializeOwned;

use crate::{error::ApiError, state::AppState};

pub struct JsonBody<T>(pub T);

pub struct QueryParams<T>(pub T);

const JSON_PREFIX: &str = "Failed to deserialize the JSON body into the target type: ";
const QUERY_PREFIX: &str = "Failed to deserialize query string: ";

impl<T: DeserializeOwned> FromRequest<AppState> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        match axum::Json::<T>::from_request(req, state).await {
            Ok(axum::Json(value)) => Ok(Self(value)),
            Err(r) if r.status() == StatusCode::UNPROCESSABLE_ENTITY => {
                Err(field_error(&r.body_text(), JSON_PREFIX))
            }
            Err(r) => Err(ApiError::bad_request(r.body_text())),
        }
    }
}

impl<T: DeserializeOwned> FromRequestParts<AppState> for QueryParams<T> {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match Query::<T>::from_request_parts(parts, state).await {
            Ok(Query(value)) => Ok(Self(value)),
            Err(r) => Err(field_error(&r.body_text(), QUERY_PREFIX)),
        }
    }
}

fn field_error(text: &str, prefix: &str) -> ApiError {
    let detail = text.strip_prefix(prefix).unwrap_or(text);
    // serde positions ("at line 1 column 34") mean nothing to people.
    let detail = detail.rfind(" at line ").map_or(detail, |i| &detail[..i]);
    let (field, message) = split_field(detail);
    ApiError::invalid(field, message)
}

/// `"priority: unknown variant ..."` -> (`priority`, `unknown variant ...`);
/// `"missing field `summary` at ..."` -> (`summary`, ...); otherwise `body`.
fn split_field(detail: &str) -> (String, String) {
    if let Some((path, rest)) = detail.split_once(": ")
        && !path.contains(' ')
    {
        return (path.to_owned(), rest.to_owned());
    }
    if let Some(rest) = detail.strip_prefix("missing field `")
        && let Some((name, _)) = rest.split_once('`')
    {
        return (name.to_owned(), "is required".to_owned());
    }
    ("body".to_owned(), detail.to_owned())
}

#[cfg(test)]
mod tests {
    use super::split_field;

    #[test]
    fn names_the_field() {
        assert_eq!(
            split_field("priority: unknown variant `x`"),
            ("priority".into(), "unknown variant `x`".into())
        );
        assert_eq!(
            split_field("missing field `summary`"),
            ("summary".into(), "is required".into())
        );
        assert_eq!(
            split_field("invalid type: map"),
            ("body".into(), "invalid type: map".into())
        );
    }
}
