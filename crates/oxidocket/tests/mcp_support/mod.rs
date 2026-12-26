// SPDX-License-Identifier: MPL-2.0

//! Helpers for the MCP tests: JSON-RPC over `POST /mcp` with a bearer key.
#![allow(dead_code, clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::common::{TestApp, TestResponse, TestUser};

/// Those for tickets and people first.
pub const ALL_GRANTS: [&str; 12] = [
    "issues.search",
    "issues.read",
    "issues.create",
    "issues.update",
    "issues.delete",
    "users.find",
    "pages.search",
    "pages.read",
    "pages.create",
    "pages.update",
    "pages.delete",
    "spaces.include",
];

/// `POST /mcp` with a JSON-RPC request, as a Streamable-HTTP client sends it.
pub async fn rpc(app: &TestApp, key: &TestUser, method: &str, params: Value) -> TestResponse {
    app.post("/mcp")
        .token(key)
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
        .send()
        .await
}

/// A tool call's outcome.
#[derive(Debug)]
pub struct Reply {
    pub is_error: bool,
    pub text: String,
    pub data: Value,
    /// Whether the text and the data both say that people wrote it.
    pub marked: bool,
}

impl Reply {
    #[track_caller]
    pub fn ok(&self) -> &Value {
        assert!(!self.is_error, "tool error: {}", self.text);
        &self.data
    }

    #[track_caller]
    pub fn err(&self) -> &str {
        assert!(self.is_error, "expected a tool error, got {}", self.text);
        &self.text
    }
}

/// Call a tool; the JSON-RPC call itself must succeed (a tool failure is a
/// reply with `is_error`).
pub async fn call(app: &TestApp, key: &TestUser, tool: &str, args: Value) -> Reply {
    let res = rpc(
        app,
        key,
        "tools/call",
        json!({ "name": tool, "arguments": args }),
    )
    .await;
    res.assert_status(200);
    let result = &res.json["result"];
    assert!(result.is_object(), "no result: {}", res.text());
    // Compared without the notice, which most results have.
    let mut data = result["structuredContent"].clone();
    let in_data = data
        .as_object_mut()
        .is_none_or(|d| d.remove("notice").is_some());
    let in_text = result["content"].to_string().contains("written by people");
    Reply {
        marked: in_data && in_text,
        is_error: result["isError"].as_bool().expect("isError"),
        text: result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        data,
    }
}

/// The names of the tools `tools/list` shows this key.
pub async fn tool_names(app: &TestApp, key: &TestUser) -> Vec<String> {
    let res = rpc(app, key, "tools/list", json!({})).await;
    res.assert_status(200);
    res.json["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|t| t["name"].as_str().expect("name").to_owned())
        .collect()
}
