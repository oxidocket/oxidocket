// SPDX-License-Identifier: MPL-2.0

//! The JSON-RPC 2.0 envelope MCP speaks.
//!
//! A message is never read into a tree of values: its members stay the text they
//! arrived as ([`Raw`], a part of the body and not a copy) until it is known what
//! they should be.

use axum::body::Bytes;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::{Value, json, value::RawValue};

use crate::bodies;

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

/// A successful response.
pub fn result(id: &Value, result: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// An error response. `id` is `null` when the request's id is unknown.
pub fn error(id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

/// The most characters of an id, or of the name of a method or a tool.
const MAX_NAME: usize = 1_000;

/// A JSON value that was not read yet: a part of a body that is valid JSON.
#[derive(Debug, Clone)]
pub struct Raw(Bytes);

impl Raw {
    fn of(body: &Bytes, value: &RawValue) -> Self {
        Self(body.slice_ref(value.get().as_bytes()))
    }

    #[cfg(test)]
    pub fn from_text(text: &'static str) -> Self {
        Self(Bytes::from_static(text.as_bytes()))
    }

    pub fn size(&self) -> usize {
        self.0.len()
    }

    /// The JSON. (A part of a text is one too; the default is for the types.)
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    /// Its value as an object with these members, or `None` if it is none.
    /// Members that `T` does not have are passed over.
    fn members<'a, T: Deserialize<'a>>(&'a self) -> Option<T> {
        object(self.text())
    }
}

fn object<'a, T: Deserialize<'a>>(text: &'a str) -> Option<T> {
    text.trim_start()
        .starts_with('{')
        .then(|| serde_json::from_str(text).ok())
        .flatten()
}

/// A member that was sent, `null` included.
fn sent<'de, D: Deserializer<'de>>(de: D) -> Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(de).map(Some)
}

/// A short value (a name, a number), read. `None` if it is something else.
fn short<T: DeserializeOwned>(value: &RawValue) -> Option<T> {
    // Every character can be escaped as `\uXXXX`, or as two of them.
    (value.get().len() <= 12 * MAX_NAME)
        .then(|| serde_json::from_str(value.get()).ok())
        .flatten()
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow, default, deserialize_with = "sent")]
    jsonrpc: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "sent")]
    id: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "sent")]
    method: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "sent")]
    params: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "sent")]
    result: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "sent")]
    error: Option<&'a RawValue>,
}

/// One message from the client, classified.
#[derive(Debug)]
pub enum Message {
    /// Has an `id`: it needs a response.
    Request {
        id: Value,
        method: String,
        params: Option<Raw>,
    },
    /// No `id`: nothing is sent back.
    Notification,
    /// A response to something the server asked: it never asks, so these
    /// are not accepted.
    Response,
}

/// Why a body is not a message: the id if it is known, a code and a text.
pub type Refusal = (Value, i64, String);

/// Classify a body, or say why it is not a single JSON-RPC message.
pub fn parse(body: &Bytes) -> Result<Message, Refusal> {
    let text =
        bodies::json_text(body).map_err(|why| (Value::Null, PARSE_ERROR, unreadable(&why)))?;
    let refuse = |id: Option<Value>, why: &str| {
        Err((id.unwrap_or(Value::Null), INVALID_REQUEST, why.to_owned()))
    };
    let start = text.trim_start();
    if start.starts_with('[') {
        return refuse(
            None,
            "batches are not supported: send one message per request",
        );
    }
    if !start.starts_with('{') {
        return refuse(None, "the body must be one JSON-RPC message (an object)");
    }
    let Some(message) = object::<Envelope>(text) else {
        return refuse(None, "a member of the message was given twice");
    };
    let id = match message.id.map(id) {
        None => None,
        Some(Some(id)) => Some(id),
        Some(None) => {
            return refuse(
                None,
                "id must be a string (of at most 1,000 characters) or an integer",
            );
        }
    };
    if message.jsonrpc.and_then(short::<String>).as_deref() != Some("2.0") {
        return refuse(id, "jsonrpc must be \"2.0\"");
    }
    let Some(method) = message.method.and_then(short::<String>) else {
        if message.result.is_some() || message.error.is_some() {
            return Ok(Message::Response);
        }
        return refuse(id, "the message has no method");
    };
    Ok(match id {
        Some(id) => Message::Request {
            id,
            method,
            params: message.params.map(|p| Raw::of(body, p)),
        },
        None => Message::Notification,
    })
}

fn unreadable(why: &str) -> String {
    format!(
        "the body is not valid JSON: {}",
        crate::api::body::strip_position(why)
    )
}

/// The id of a request: a text, or an integer. A float, or an integer beyond 64
/// bits, could not be echoed back exactly.
fn id(value: &RawValue) -> Option<Value> {
    if value.get().starts_with('"') {
        return short::<String>(value)
            .filter(|id| id.chars().count() <= MAX_NAME)
            .map(Value::from);
    }
    short::<i64>(value)
        .map(Value::from)
        .or_else(|| short::<u64>(value).map(Value::from))
}

/// The version of the protocol that a client asks for in `initialize`.
pub fn wanted_version(params: Option<&Raw>) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Params<'a> {
        #[serde(borrow, default, deserialize_with = "sent")]
        protocol_version: Option<&'a RawValue>,
    }
    params?
        .members::<Params>()?
        .protocol_version
        .and_then(short)
}

/// The tool that `tools/call` names, and its arguments.
pub fn tool_call(params: Option<&Raw>) -> Option<(String, Option<Raw>)> {
    #[derive(Deserialize)]
    struct Params<'a> {
        #[serde(borrow, default, deserialize_with = "sent")]
        name: Option<&'a RawValue>,
        #[serde(borrow, default, deserialize_with = "sent")]
        arguments: Option<&'a RawValue>,
    }
    let params = params?;
    let call = params.members::<Params>()?;
    let arguments = call.arguments.map(|a| Raw::of(&params.0, a));
    Some((short(call.name?)?, arguments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Message, Refusal> {
        super::parse(&Bytes::copy_from_slice(text.as_bytes()))
    }

    #[test]
    fn classifies_messages() {
        let Ok(Message::Request { id, method, params }) =
            parse(r#" {"jsonrpc":"2.0","id":1,"method":"pi\u006eg"}"#)
        else {
            panic!("not a request");
        };
        assert_eq!((id, method.as_str()), (json!(1), "ping"));
        assert!(params.is_none());
        assert!(matches!(
            parse(r#"{"jsonrpc":"2.0","method":"notifications/initialized","x":[1]}"#),
            Ok(Message::Notification)
        ));
        for response in ["{}", "null"] {
            let text = format!(r#"{{"jsonrpc":"2.0","id":1,"result":{response}}}"#);
            assert!(matches!(parse(&text), Ok(Message::Response)));
        }
        for id in ["-9223372036854775808", "18446744073709551615", r#""a\"b""#] {
            let text = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
            let Ok(Message::Request { id: echoed, .. }) = parse(&text) else {
                panic!("{id}");
            };
            assert_eq!(echoed.to_string(), id);
        }
        let long = format!(
            r#"{{"jsonrpc":"2.0","id":"{}","method":"ping"}}"#,
            "x".repeat(1_001)
        );
        for bad in [
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
            r#""x""#,
            r#"{"id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":[1],"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1.0,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":18446744073709551616,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1}"#,
            &long,
        ] {
            let (_, code, _) = parse(bad).unwrap_err();
            assert_eq!(code, INVALID_REQUEST, "{bad}");
        }
        for bad in ["", "{", "{} {}", &"[".repeat(1_000)] {
            assert_eq!(parse(bad).unwrap_err().1, PARSE_ERROR, "{bad}");
        }
    }

    #[test]
    fn params_are_parts_of_the_body() {
        let body = Bytes::from_static(
            br#"{"jsonrpc":"2.0","id":1,"method":"tools/call",
                 "params":{"_meta":{},"arguments":{"a":[1]},"name":"get_page"}}"#,
        );
        let Ok(Message::Request { params, .. }) = super::parse(&body) else {
            panic!("not a request");
        };
        let (name, arguments) = tool_call(params.as_ref()).unwrap();
        assert_eq!(name, "get_page");
        let arguments = arguments.unwrap();
        assert_eq!(arguments.text(), r#"{"a":[1]}"#);
        assert!(
            body.as_ptr_range().contains(&arguments.0.as_ptr()),
            "copied"
        );
        for none in ["null", "[]", r#""get_page""#, "{}", r#"{"name":1}"#] {
            assert!(tool_call(Some(&Raw::from_text(none))).is_none(), "{none}");
        }
        let asked = Raw::from_text(r#"{"protocolVersion":"2025-06-18","capabilities":{}}"#);
        assert_eq!(wanted_version(Some(&asked)).as_deref(), Some("2025-06-18"));
        assert!(wanted_version(None).is_none());
    }
}
