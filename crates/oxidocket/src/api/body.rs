//! `JsonBody<T>`: like `axum::Json`, but malformed bodies become problem+json
//! (`ApiError`) with the offending field named, so clients and the UI can show
//! inline field errors for bad enum values or missing fields too.

use axum::{
    extract::{FromRequest, Request, rejection::JsonRejection},
    http::StatusCode,
};
use serde::de::DeserializeOwned;

use crate::{error::ApiError, state::AppState};

pub struct JsonBody<T>(pub T);

const PREFIX: &str = "Failed to deserialize the JSON body into the target type: ";

impl<T: DeserializeOwned> FromRequest<AppState> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        match axum::Json::<T>::from_request(req, state).await {
            Ok(axum::Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(rejection_to_error(&rejection)),
        }
    }
}

fn rejection_to_error(rejection: &JsonRejection) -> ApiError {
    let text = rejection.body_text();
    if rejection.status() != StatusCode::UNPROCESSABLE_ENTITY {
        return ApiError::bad_request(text);
    }
    let detail = text.strip_prefix(PREFIX).unwrap_or(&text);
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
