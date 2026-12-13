// SPDX-License-Identifier: MPL-2.0

//! The JSON-RPC 2.0 envelope MCP speaks.

use serde_json::{Value, json};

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

/// One message from the client, classified.
#[derive(Debug, PartialEq)]
pub enum Message {
    /// Has an `id`: it needs a response.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// No `id`: nothing is sent back.
    Notification { method: String },
    /// A response to something the server asked: it never asks, so these
    /// are not accepted.
    Response,
}

/// Classify a decoded body, or say why it is not a single JSON-RPC message.
pub fn parse(value: &Value) -> Result<Message, (Value, i64, &'static str)> {
    let null = Value::Null;
    let Some(obj) = value.as_object() else {
        let what = if value.is_array() {
            "batches are not supported: send one message per request"
        } else {
            "the body must be one JSON-RPC message (an object)"
        };
        return Err((null, INVALID_REQUEST, what));
    };
    let id = obj.get("id").cloned();
    if let Some(id) = &id
        && !(id.is_string() || id.is_i64() || id.is_u64())
    {
        // A float, or an integer beyond 64 bits, could not be echoed back exactly.
        return Err((null, INVALID_REQUEST, "id must be a string or an integer"));
    }
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err((
            id.unwrap_or(null),
            INVALID_REQUEST,
            "jsonrpc must be \"2.0\"",
        ));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Ok(if obj.contains_key("result") || obj.contains_key("error") {
            Message::Response
        } else {
            return Err((
                id.unwrap_or(null),
                INVALID_REQUEST,
                "the message has no method",
            ));
        });
    };
    let method = method.to_owned();
    Ok(match id {
        Some(id) => Message::Request {
            id,
            method,
            params: obj.get("params").cloned().unwrap_or(Value::Null),
        },
        None => Message::Notification { method },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_messages() {
        let req = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
        assert_eq!(
            parse(&req).unwrap(),
            Message::Request {
                id: json!(1),
                method: "ping".into(),
                params: Value::Null
            }
        );
        let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        assert_eq!(
            parse(&note).unwrap(),
            Message::Notification {
                method: "notifications/initialized".into()
            }
        );
        assert_eq!(
            parse(&json!({"jsonrpc":"2.0","id":1,"result":{}})).unwrap(),
            Message::Response
        );
        for bad in [
            json!([req]),
            json!("x"),
            json!({"id":1,"method":"ping"}),
            json!({"jsonrpc":"2.0","id":[1],"method":"ping"}),
            json!({"jsonrpc":"2.0","id":1.5,"method":"ping"}),
            json!({"jsonrpc":"2.0","id":1.0,"method":"ping"}),
            json!({"jsonrpc":"2.0","id":1}),
        ] {
            let (_, code, _) = parse(&bad).unwrap_err();
            assert_eq!(code, INVALID_REQUEST, "{bad}");
        }
    }
}
