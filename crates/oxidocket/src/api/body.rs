//! Request extractors that report data errors as 422 problem+json naming the
//! offending field (`serde_path_to_error` paths, e.g. `changes.priority`), so
//! clients and the UI can show inline field errors:
//! * `JsonBody<T>`: like `axum::Json`. Other rejections (415 wrong content
//!   type, 413 too large) pass through unchanged for the problem+json
//!   middleware; unparsable JSON is a 400 without serde's line/column noise.
//! * `QueryParams<T>`: like `axum::extract::Query`.
//!
//! Also `non_null`, for PATCH fields that may be omitted but not set to null,
//! and `null_as_default` / `null_clears` for optional text (descriptions,
//! goals), where clients may send `null` for "none".

use axum::{
    extract::{FromRequest, FromRequestParts, Request, rejection::JsonRejection},
    http::request::Parts,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

use crate::{error::ApiError, state::AppState};

pub struct JsonBody<T>(pub T);

pub struct QueryParams<T>(pub T);

impl<T: DeserializeOwned> FromRequest<AppState> for JsonBody<T> {
    type Rejection = Response;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        let value = match axum::Json::<serde_json::Value>::from_request(req, state).await {
            Ok(axum::Json(value)) => value,
            Err(JsonRejection::JsonSyntaxError(e)) => {
                return Err(ApiError::bad_request(format!(
                    "the body is not valid JSON: {}",
                    strip_position(
                        &std::error::Error::source(&e)
                            .map_or_else(|| e.body_text(), ToString::to_string)
                    )
                ))
                .into_response());
            }
            Err(other) => return Err(other.into_response()),
        };
        serde_path_to_error::deserialize(value)
            .map(Self)
            .map_err(|e| field_error(&e).into_response())
    }
}

impl<T: DeserializeOwned> FromRequestParts<AppState> for QueryParams<T> {
    type Rejection = ApiError;

    #[allow(clippy::unused_async_trait_impl)] // parsing is synchronous
    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> Result<Self, Self::Rejection> {
        let query = parts.uri.query().unwrap_or_default();
        let de = serde_urlencoded::Deserializer::new(form_urlencoded::parse(query.as_bytes()));
        serde_path_to_error::deserialize(de)
            .map(Self)
            .map_err(|e| field_error(&e))
    }
}

/// 422 naming the field at the error's path (`body` at the root).
fn field_error<E: std::fmt::Display>(e: &serde_path_to_error::Error<E>) -> ApiError {
    let path = e.path().to_string();
    let message = strip_position(&e.inner().to_string());
    if path == "." {
        // Root-level errors: name the missing field when serde tells us.
        if let Some(rest) = message.strip_prefix("missing field `")
            && let Some((name, _)) = rest.split_once('`')
        {
            return ApiError::invalid(name, "is required");
        }
        return ApiError::invalid("body", message);
    }
    if let Some(rest) = message.strip_prefix("missing field `")
        && let Some((name, _)) = rest.split_once('`')
    {
        return ApiError::invalid(format!("{path}.{name}"), "is required");
    }
    // `null` where a value is required (optional fields take null, see
    // `null_as_default`): say so plainly, not "invalid type: null, expected …".
    if message.starts_with("invalid type: null") {
        return ApiError::invalid(path, "is required");
    }
    ApiError::invalid(path, message)
}

/// serde positions ("at line 1 column 34") mean nothing to people.
fn strip_position(message: &str) -> String {
    message
        .rfind(" at line ")
        .map_or(message, |i| &message[..i])
        .to_owned()
}

/// For optional PATCH fields that must not be null: absent is `None`, a value
/// is `Some`, and an explicit `null` is an error. Use with `#[serde(default)]`.
pub fn non_null<'de, T, D>(de: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(de)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("must not be null"))
}

/// For optional fields on create: absent or `null` is the default (e.g. an
/// empty description). Use with `#[serde(default)]`.
pub fn null_as_default<'de, T, D>(de: D) -> Result<T, D::Error>
where
    T: Deserialize<'de> + Default,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(de)?.unwrap_or_default())
}

/// For optional fields on PATCH: absent is `None` (unchanged), a value is
/// `Some`, and `null` clears it (`Some` of the default, e.g. empty text).
/// Use with `#[serde(default)]`.
pub fn null_clears<'de, T, D>(de: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de> + Default,
    D: Deserializer<'de>,
{
    Ok(Some(Option::<T>::deserialize(de)?.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Inner {
        #[allow(dead_code)]
        n: u8,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Body {
        #[serde(default, deserialize_with = "non_null")]
        name: Option<String>,
        #[allow(dead_code)]
        inner: Option<Inner>,
    }

    fn errors(json: &str) -> std::collections::BTreeMap<String, Vec<String>> {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        match field_error(&serde_path_to_error::deserialize::<_, Body>(value).unwrap_err()) {
            ApiError::Validation(map) => map,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn names_the_field() {
        assert!(errors(r#"{"name": null}"#).contains_key("name"));
        assert!(errors(r#"{"inner": {"n": "x"}}"#).contains_key("inner.n"));
        assert_eq!(errors(r#"{"inner": {}}"#)["inner.n"], ["is required"]);
        let unknown = errors(r#"{"bogus": 1}"#);
        assert!(
            unknown
                .values()
                .flatten()
                .any(|m| m.contains("unknown field")),
            "{unknown:?}"
        );
        let ok: Body = serde_json::from_str(r#"{"name": "x"}"#).unwrap();
        assert_eq!(ok.name.as_deref(), Some("x"));
        let absent: Body = serde_json::from_str("{}").unwrap();
        assert!(absent.name.is_none());
    }

    #[derive(Debug, Deserialize)]
    struct Text {
        #[serde(default, deserialize_with = "null_as_default")]
        created: String,
        #[serde(default, deserialize_with = "null_clears")]
        patched: Option<String>,
    }

    #[test]
    fn null_means_empty_for_optional_text() {
        let t: Text = serde_json::from_str(r#"{"created": null, "patched": null}"#).unwrap();
        assert_eq!(t.created, "");
        assert_eq!(t.patched.as_deref(), Some(""), "null clears");
        let t: Text = serde_json::from_str("{}").unwrap();
        assert_eq!(t.created, "");
        assert!(t.patched.is_none(), "absent leaves it unchanged");
        let t: Text = serde_json::from_str(r#"{"created": "a", "patched": "b"}"#).unwrap();
        assert_eq!((t.created.as_str(), t.patched.as_deref()), ("a", Some("b")));
    }

    #[test]
    fn strips_positions() {
        assert_eq!(strip_position("oops at line 1 column 3"), "oops");
        assert_eq!(strip_position("oops"), "oops");
    }
}
