// SPDX-License-Identifier: MPL-2.0

//! `x-oxidocket-admin: true` marks the operations only instance administrators
//! may call (their handlers take `AdminUser`). Clients such as the web UI's
//! command palette rely on it to avoid offering what would be refused, so it
//! must match what the server enforces. This test calls every documented
//! operation as a signed-in non-administrator and compares.

mod common;

use axum::http::Method;
use common::TestApp;
use serde_json::{Value, json};
use sqlx::PgPool;

const ANY_ID: &str = "01936f7e-4c2a-7d10-9b3e-5a4f2c1d0e8b";
const ADMIN_REQUIRED: &str = "administrator privileges required";

/// Operations a probe must not call: the event stream never completes, and
/// signing out would turn every later answer into a 401.
fn skipped(path: &str) -> bool {
    path.ends_with("/events/stream") || path.ends_with("/auth/logout")
}

fn fill(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find('}')
            .map_or(rest.len(), |e| start + e + 1);
        out.push_str(ANY_ID);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_admin_marker_matches_what_the_server_enforces(pool: PgPool) {
    let app = TestApp::new(pool);
    let mia = app.user("mia").await;
    let doc = app.get("/api/v1/openapi.json").send().await.json;

    let mut checked = 0;
    let mut admin_ops = 0;
    let mut mismatches = Vec::new();
    for (path, item) in doc["paths"].as_object().expect("paths") {
        if skipped(path) {
            continue;
        }
        for (method, op) in item.as_object().expect("path item") {
            let Ok(method) = method.to_uppercase().parse::<Method>() else {
                continue;
            };
            // A fresh session per call: no probe can disturb the next.
            let cookie = app.session(&mia).await;
            let mut req = app.request(method.clone(), &fill(path)).session(&cookie);
            if method != Method::GET && method != Method::DELETE {
                req = req.json(json!({}));
            }
            let res = req.send().await;
            let enforced = res.status.as_u16() == 403
                && res.json["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains(ADMIN_REQUIRED));
            let marked = op.get("x-oxidocket-admin") == Some(&Value::Bool(true));
            if enforced != marked {
                mismatches.push(format!(
                    "{method} {path} ({}): enforced={enforced} marked={marked}",
                    op["operationId"]
                ));
            }
            checked += 1;
            admin_ops += usize::from(enforced);
        }
    }
    assert!(checked > 100, "only {checked} operations probed");
    assert!(admin_ops > 30, "only {admin_ops} admin operations found");
    assert!(
        mismatches.is_empty(),
        "admin marker drift:\n{}",
        mismatches.join("\n")
    );
}
