// SPDX-License-Identifier: MPL-2.0

//! Calling the REST API from a tool, in-process, through the full router.
//!
//! A tool never builds a path or a method: it names a [`Route`] from the
//! fixed table in `auth::grants` and gives the values for its `{placeholders}`,
//! which are validated by the caller and percent-encoded here. The request
//! carries the key's own bearer token (so `authenticate` re-validates it,
//! exactly as for an outside client) and an [`McpGrant`] extension that makes
//! `authenticate` accept it for that one route. Nothing from the client's
//! HTTP request is copied over (no cookies, no CSRF or encoding headers).

use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::auth::grants::{Grant, McpGrant, Route};

/// One REST call may take this long (the whole MCP request has 60 seconds).
const CALL_TIMEOUT: Duration = Duration::from_secs(25);
/// The largest REST response a tool will read.
const MAX_RESPONSE: usize = 4 * 1024 * 1024;

/// A tool failure, shown to the agent as an MCP tool error (`isError`).
#[derive(Debug)]
pub struct ToolError {
    pub message: String,
    /// More structure for the agent (e.g. the current issue after a conflict).
    pub data: Option<Value>,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            data: None,
        }
    }

    /// An error from a REST error response (`application/problem+json`).
    fn from_problem(status: StatusCode, body: &Value) -> Self {
        if status.is_server_error() && status != StatusCode::SERVICE_UNAVAILABLE {
            return Self::new("the server failed to process the request; try again later");
        }
        let mut message = body["detail"]
            .as_str()
            .or_else(|| body["title"].as_str())
            .unwrap_or("the request failed")
            .to_owned();
        if let Some(fields) = body["errors"].as_object() {
            let list: Vec<String> = fields
                .iter()
                .map(|(field, msgs)| {
                    let msgs: Vec<&str> = msgs
                        .as_array()
                        .map(|m| m.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    format!("{}: {}", tool_field(field), msgs.join("; "))
                })
                .collect();
            message = format!("{message}: {}", list.join(" | "));
        }
        // An OQL problem says where in the query.
        if let Some(e) = body["oql_error"].as_object() {
            let at = e.get("position").and_then(Value::as_u64);
            let hint = e.get("hint").and_then(Value::as_str);
            message = format!(
                "invalid OQL: {}{}{}",
                e.get("message").and_then(Value::as_str).unwrap_or(&message),
                at.map_or_else(String::new, |p| format!(" (at character {p})")),
                hint.map_or_else(String::new, |h| format!(". Hint: {h}")),
            );
        }
        // A stale update: the issue as it is now helps the agent redo it.
        let data = body.get("current").map(|c| json!({ "current": c }));
        Self { message, data }
    }
}

/// The tool-argument name for a REST body field (the tools take names and
/// references where REST takes ids).
fn tool_field(rest_field: &str) -> &str {
    match rest_field {
        "assignee_id" => "assignee",
        "type_id" => "type",
        "status_id" => "status",
        other => other,
    }
}

/// Percent-encode one path segment (RFC 3986 unreserved characters pass).
fn encode_segment(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Fill the `{placeholders}` of a route template from `params`. `None` if a
/// placeholder has no value or a value has no placeholder.
fn fill(template: &str, params: &[(&str, &str)]) -> Option<String> {
    let mut path = template.to_owned();
    for (name, value) in params {
        let slot = format!("{{{name}}}");
        if !path.contains(&slot) {
            return None;
        }
        path = path.replace(&slot, &encode_segment(value));
    }
    (!path.contains('{')).then_some(path)
}

/// What the tools call REST with: the router, and the key.
pub struct Api<'a> {
    pub router: &'a Router,
    pub token_id: Uuid,
    pub bearer: &'a str,
    /// When the whole tool call must be done (see `mcp::TOOL_BUDGET`).
    pub deadline: tokio::time::Instant,
}

impl Api<'_> {
    /// Call `route` as the key's owner, on behalf of `grant`. Success is the
    /// JSON body (`{}` for an empty one); an error status is a [`ToolError`].
    pub async fn call(
        &self,
        grant: Grant,
        route: &Route,
        params: &[(&str, &str)],
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value, ToolError> {
        // Each call gets what is left of the tool's budget, at most CALL_TIMEOUT.
        let limit = self
            .deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(CALL_TIMEOUT);
        if limit.is_zero() {
            return Err(ToolError::new(
                "the time allowed for this tool call ran out before this step started",
            ));
        }
        let Some(mut uri) = fill(route.template, params) else {
            tracing::error!(template = route.template, "MCP route parameters do not fit");
            return Err(ToolError::new("internal error"));
        };
        if !query.is_empty() {
            let mut q = form_urlencoded::Serializer::new(String::new());
            for (k, v) in query {
                q.append_pair(k, v);
            }
            uri = format!("{uri}?{}", q.finish());
        }
        let mut req = Request::builder()
            .method(route.method.clone())
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.bearer))
            .extension(McpGrant::new(self.token_id, grant));
        let payload = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let req = req.body(payload).map_err(|e| {
            tracing::error!(error = %e, "MCP request could not be built");
            ToolError::new("internal error")
        })?;
        let res = tokio::time::timeout(limit, self.router.clone().oneshot(req))
            .await
            .map_err(|_| ToolError::new("the request timed out; try again"))?
            .map_err(|e| {
                tracing::error!(error = %e, "MCP dispatch failed");
                ToolError::new("internal error")
            })?;
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), MAX_RESPONSE)
            .await
            .map_err(|_| ToolError::new("the response was too large"))?;
        let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status.is_success() {
            Ok(if json.is_null() { json!({}) } else { json })
        } else {
            Err(ToolError::from_problem(status, &json))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_percent_encoded_into_the_template() {
        assert_eq!(
            fill("/api/v1/issues/{issue_key}", &[("issue_key", "OXI-12")]).unwrap(),
            "/api/v1/issues/OXI-12"
        );
        // Whatever a caller failed to validate cannot add path segments,
        // query strings or traversal.
        assert_eq!(
            fill(
                "/api/v1/issues/{issue_key}",
                &[("issue_key", "../me/tokens?x#y")]
            )
            .unwrap(),
            "/api/v1/issues/..%2Fme%2Ftokens%3Fx%23y"
        );
        assert_eq!(
            fill("/api/v1/issues/{issue_key}", &[("issue_key", "a b/é")]).unwrap(),
            "/api/v1/issues/a%20b%2F%C3%A9"
        );
        // Placeholders and values must match one to one.
        assert!(fill("/api/v1/issues/{issue_key}", &[]).is_none());
        assert!(fill("/api/v1/issues/{issue_key}", &[("other", "x")]).is_none());
    }

    #[tokio::test]
    async fn a_spent_budget_stops_the_next_call_before_it_is_made() {
        let api = Api {
            router: &Router::new(),
            token_id: Uuid::nil(),
            bearer: "odk_x",
            deadline: tokio::time::Instant::now(),
        };
        let err = api
            .call(
                Grant::IssuesRead,
                &crate::auth::grants::GET_ISSUE,
                &[("issue_key", "OXI-1")],
                &[],
                None,
            )
            .await
            .unwrap_err();
        assert!(err.message.contains("time allowed"), "{}", err.message);
    }

    #[test]
    fn problems_become_plain_messages() {
        let e = ToolError::from_problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!({"detail": "validation failed", "errors": {"assignee_id": ["unknown user"]}}),
        );
        assert_eq!(e.message, "validation failed: assignee: unknown user");
        let e =
            ToolError::from_problem(StatusCode::NOT_FOUND, &json!({"detail": "issue not found"}));
        assert_eq!(e.message, "issue not found");
        // Server errors never leak details.
        let e = ToolError::from_problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({"detail": "boom"}),
        );
        assert!(!e.message.contains("boom"));
        let e = ToolError::from_problem(
            StatusCode::CONFLICT,
            &json!({"detail": "stale", "current": {"key": "OXI-1"}}),
        );
        assert_eq!(e.data.unwrap()["current"]["key"], "OXI-1");
    }
}
