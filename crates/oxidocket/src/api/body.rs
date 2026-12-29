// SPDX-License-Identifier: MPL-2.0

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
    body::{Body, Bytes},
    extract::{
        FromRequest, FromRequestParts, OptionalFromRequest, Request, rejection::JsonRejection,
    },
    http::{header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, IgnoredAny},
};

use crate::{bodies, error::ApiError, state::AppState};

pub struct JsonBody<T>(pub T);

pub struct QueryParams<T>(pub T);

impl<T: DeserializeOwned + Send + 'static> FromRequest<AppState> for JsonBody<T> {
    type Rejection = Response;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        // axum's own check of the content type, on an empty body.
        let mut head = Request::new(Body::empty());
        *head.headers_mut() = req.headers().clone();
        if let Err(e @ JsonRejection::MissingJsonContentType(_)) =
            <axum::Json<IgnoredAny> as FromRequest<_>>::from_request(head, state).await
        {
            return Err(e.into_response());
        }
        let body = Bytes::from_request(req, state)
            .await
            .map_err(IntoResponse::into_response)?;
        bodies::work(body.len(), move || read_json(&body))
            .await
            .map(Self)
            .map_err(IntoResponse::into_response)
    }
}

/// `Option<JsonBody<T>>`: `None` without a content type, like `Option<axum::Json<T>>`.
impl<T: DeserializeOwned + Send + 'static> OptionalFromRequest<AppState> for JsonBody<T> {
    type Rejection = Response;

    async fn from_request(req: Request, state: &AppState) -> Result<Option<Self>, Self::Rejection> {
        if !req.headers().contains_key(header::CONTENT_TYPE) {
            return Ok(None);
        }
        <Self as FromRequest<AppState>>::from_request(req, state)
            .await
            .map(Some)
    }
}

/// `body` as a `T`, without a tree of values in between.
fn read_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    let syntax = |why: &str| {
        ApiError::bad_request(format!(
            "the body is not valid JSON: {}",
            strip_position(why)
        ))
    };
    let text = bodies::json_text(body).map_err(|why| syntax(&why))?;
    serde_path_to_error::deserialize(&mut serde_json::Deserializer::from_str(text)).map_err(|e| {
        // What the check passes over, such as half of an escaped pair.
        if !e.inner().is_data() {
            return syntax(&e.inner().to_string());
        }
        // An array where an object belongs: serde reads it as a tuple and
        // blames `[0]`; say what is wrong with the body instead.
        let blamed = e.path().to_string();
        if text.trim_start().starts_with('[')
            && (blamed == "." || blamed.starts_with('['))
            && !accepts_array::<T>()
        {
            return ApiError::invalid("body", "must be an object");
        }
        field_error(&e)
    })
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

/// Whether `T` is a list type (an empty object is refused as a map).
fn accepts_array<T: DeserializeOwned>() -> bool {
    serde_json::from_value::<T>(serde_json::Value::Object(serde_json::Map::new()))
        .is_err_and(|e| e.to_string().starts_with("invalid type: map"))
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
        return ApiError::invalid("body", plain_message(&message));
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
    ApiError::invalid(path, plain_message(&message))
}

/// A serde data error in words a person can act on, without Rust type names:
/// "must be one of a, b", "must be a UUID", "must be a whole number", …
/// Messages it doesn't recognise pass through.
pub fn plain_message(message: &str) -> String {
    let message = strip_position(message);
    if message.contains("UUID parsing failed") || message.contains("UUID string") {
        return "must be a UUID".into();
    }
    // Text parsed as a number or flag (query strings, path segments).
    let lower = message.to_lowercase();
    if [
        "invalid digit found in string",
        "number too large to fit in target type",
        "number too small to fit in target type",
        "cannot parse integer from empty string",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        return "must be a whole number".into();
    }
    if lower.contains("invalid float literal") {
        return "must be a number".into();
    }
    if lower.contains("provided string was not `true` or `false`") {
        return "must be true or false".into();
    }
    // chrono's parse errors (dates and timestamps).
    if [
        "input contains invalid characters",
        "premature end of input",
        "input is out of range",
        "trailing input",
        "input is not enough for unique date and time",
        "no possible date and time matching input",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        return "must be a date (YYYY-MM-DD) or a date and time (RFC 3339, e.g. 2026-01-31T09:00:00Z)"
        .into();
    }
    if let Some(rest) = message.strip_prefix("unknown variant `")
        && let Some((_, expected)) = rest.split_once("expected ")
    {
        let options: Vec<&str> = expected
            .split(['`', ',', ' '])
            .filter(|w| !w.is_empty() && *w != "one" && *w != "of" && *w != "or")
            .collect();
        return format!("must be one of {}", options.join(", "));
    }
    if (message.starts_with("invalid type") || message.starts_with("invalid value"))
        && let Some((_, expected)) = message.rsplit_once("expected ")
    {
        let expected = expected.trim();
        // u8..u128, i8..i128, f32/f64, usize/isize
        let sized = |e: &str, prefixes: &str| {
            e.chars().next().is_some_and(|c| prefixes.contains(c))
                && (e[1..].parse::<u8>().is_ok() || &e[1..] == "size")
        };
        let kind = match expected {
            "a boolean" => "true or false",
            "a string" => "text",
            "a sequence" => "a list",
            e if sized(e, "ui") => "a whole number",
            e if e.starts_with("struct ") || e == "a map" => "an object",
            e if sized(e, "f") => "a number",
            _ => return message,
        };
        return format!("must be {kind}");
    }
    message
}

/// serde positions ("at line 1 column 34") mean nothing to people.
pub fn strip_position(message: &str) -> String {
    message
        .rfind(" at line ")
        .map_or(message, |i| &message[..i])
        .to_owned()
}

/// For optional PATCH fields that must not be null: absent is `None`, a value
/// is `Some`, and an explicit `null` is an error. Use with `#[serde(default)]`,
/// and `#[schema(nullable = false)]` for the API document.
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
    fn data_errors_read_plainly() {
        assert_eq!(
            plain_message("unknown variant `kerberos`, expected one of `ldap`, `oidc`, `saml`"),
            "must be one of ldap, oidc, saml"
        );
        assert_eq!(
            plain_message("UUID parsing failed: invalid character at line 1 column 5"),
            "must be a UUID"
        );
        assert_eq!(
            plain_message("invalid value: integer `-5`, expected u64"),
            "must be a whole number"
        );
        assert_eq!(
            plain_message("invalid type: string \"yes\", expected a boolean"),
            "must be true or false"
        );
        assert_eq!(
            plain_message("invalid type: integer `5`, expected a formatted UUID string"),
            "must be a UUID"
        );
        for m in [
            "invalid digit found in string",
            "number too large to fit in target type",
            "number too small to fit in target type",
            "cannot parse integer from empty string",
        ] {
            assert_eq!(plain_message(m), "must be a whole number", "{m}");
        }
        assert_eq!(plain_message("invalid float literal"), "must be a number");
        for m in [
            "input contains invalid characters",
            "premature end of input",
            "trailing input",
            "input is out of range",
        ] {
            assert!(
                plain_message(m).starts_with("must be a date (YYYY-MM-DD)"),
                "{m}"
            );
        }
        assert_eq!(
            plain_message("invalid type: string \"hello\", expected struct NewProject"),
            "must be an object"
        );
        assert_eq!(plain_message("something else"), "something else");
    }

    /// Reading straight into the type says the same as reading a tree first.
    #[test]
    fn bodies_are_read_without_a_tree() {
        let read = |json: &str| read_json::<Body>(json.as_bytes()).map(|b| b.name);
        assert_eq!(
            read(r#" {"name": "\u0041"} "#).unwrap().as_deref(),
            Some("A")
        );
        for bad in [
            r#"{"name": "x""#,
            r#"{"name": "x"} y"#,
            r#"{"name": "\ud800"}"#,
            "",
            &format!(r#"{{"name": {}"#, "[".repeat(100_000)),
        ] {
            let ApiError::BadRequest(why) = read(bad).unwrap_err() else {
                panic!("{bad:.40}");
            };
            assert!(why.starts_with("the body is not valid JSON"), "{why}");
            assert!(!why.contains(" at line "), "{why}");
        }
        for (bad, field) in [
            (r#"{"name": null}"#, "name"),
            (r#"{"inner": {"n": "x"}}"#, "inner.n"),
            (r#"["x"]"#, "body"),
            ("[]", "body"),
            ("5", "body"),
        ] {
            let ApiError::Validation(errors) = read(bad).unwrap_err() else {
                panic!("{bad}");
            };
            assert!(errors.contains_key(field), "{bad}: {errors:?}");
            assert!(!format!("{errors:?}").contains(" at line "), "{errors:?}");
        }
    }

    #[test]
    fn root_bodies_that_are_not_objects() {
        assert_eq!(errors(r#""hello""#)["body"], ["must be an object"]);
        assert!(accepts_array::<Vec<u8>>());
        assert!(!accepts_array::<Body>());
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
