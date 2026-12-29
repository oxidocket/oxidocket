// SPDX-License-Identifier: MPL-2.0

//! A field that a request body does not have is refused with 422, and nothing
//! changes. Otherwise a misspelled field is lost without a word: `isAdmin`
//! instead of `is_admin` made a user who was no administrator.

mod common;

use std::collections::BTreeSet;

use axum::http::Method;
use common::{TestApp, TestResponse, fill_path};
use serde_json::{Value, json};
use sqlx::PgPool;

const PASSWORD: &str = "correct horse battery";

/// Operations whose body takes any field on purpose.
const OPEN: [&str; 1] = [
    // The UI keeps settings of its own there; the server only knows `theme`.
    "putPreferences",
];

/// Parts whose schema does not say that they are closed, because the server checks them itself
/// and refuses unknown fields there.
const OPEN_PARTS: [&str; 7] = [
    // The settings (`Settings::patched`, `Existing::parse`).
    "Banner",
    // It depends on the kind of provider (`ProviderConfig::parse`).
    "CreateAuthProvider.config",
    "ExistingTokens",
    "Maintenance",
    "SettingsPatch",
    "SignupPolicy",
    "UpdateAuthProvider.config",
];

/// The operations of the API document that take JSON: method, path, id and schema.
fn json_operations(spec: &Value) -> Vec<(Method, &str, &str, &Value)> {
    let mut found = Vec::new();
    for (path, item) in spec["paths"].as_object().expect("paths") {
        for (method, op) in item.as_object().expect("path item") {
            let schema = &op["requestBody"]["content"]["application/json"]["schema"];
            if !schema.is_null() {
                let method = method.to_uppercase().parse().expect("method");
                let id = op["operationId"].as_str().expect("operationId");
                found.push((method, path.as_str(), id, schema));
            }
        }
    }
    assert!(found.len() > 50, "only {} operations", found.len());
    found
}

fn assert_names(res: &TestResponse, field: &str) {
    res.assert_status(422);
    assert_eq!(res.json["type"], "validation_failed", "{}", res.json);
    assert!(
        res.json["errors"][field].is_array(),
        "{field}: {}",
        res.json
    );
}

/// Every operation refuses a field that it does not know.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_operation_refuses_unknown_fields(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let mut ignored = Vec::new();
    for (method, path, id, _) in json_operations(&spec) {
        if OPEN.contains(&id) {
            continue;
        }
        // A fresh session for each call: none can disturb the next.
        let cookie = app.session(&root).await;
        let res = app
            .request(method, &fill_path(path))
            .session(&cookie)
            .json(json!({ "no_such_field": 1 }))
            .send()
            .await;
        if res.status.as_u16() != 422 || !res.json["errors"]["no_such_field"].is_array() {
            ignored.push(format!("{id}: {} {}", res.status, res.json));
        }
    }
    assert!(
        ignored.is_empty(),
        "add #[serde(deny_unknown_fields)] to the body and take it with JsonBody:\n{}",
        ignored.join("\n")
    );
}

/// The same for the objects inside of bodies, by the API document.
#[test]
fn every_part_of_a_body_is_closed() {
    fn read(
        spec: &Value,
        schema: &Value,
        at: &str,
        seen: &mut BTreeSet<String>,
        open: &mut BTreeSet<String>,
    ) {
        if let Some(name) = schema["$ref"].as_str() {
            if seen.insert(name.to_owned()) {
                let name = name.rsplit('/').next().unwrap();
                read(spec, &spec["components"]["schemas"][name], name, seen, open);
            }
            return;
        }
        let is_object = schema["type"] == "object"
            || schema["type"]
                .as_array()
                .is_some_and(|t| t.contains(&json!("object")));
        // `additionalProperties` with a schema is a map: its keys are data.
        if is_object
            && schema["additionalProperties"] != false
            && !schema["additionalProperties"].is_object()
        {
            open.insert(at.to_owned());
        }
        for (name, part) in schema["properties"].as_object().into_iter().flatten() {
            read(spec, part, &format!("{at}.{name}"), seen, open);
        }
        for list in ["oneOf", "anyOf", "allOf"] {
            for part in schema[list].as_array().into_iter().flatten() {
                read(spec, part, at, seen, open);
            }
        }
        for one in ["items", "additionalProperties"] {
            if schema[one].is_object() {
                read(spec, &schema[one], at, seen, open);
            }
        }
    }
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let (mut seen, mut open) = (BTreeSet::new(), BTreeSet::new());
    for (_, _, id, schema) in json_operations(&spec) {
        if !OPEN.contains(&id) {
            read(&spec, schema, id, &mut seen, &mut open);
        }
    }
    assert_eq!(
        open,
        OPEN_PARTS.map(str::to_owned).into(),
        "add #[serde(deny_unknown_fields)]"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_misspelled_field_changes_no_user(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/users")
        .token(&root)
        .json(json!({ "username": "grace", "password": PASSWORD, "isAdmin": true }))
        .send()
        .await;
    assert_names(&res, "isAdmin");

    let ada = app.user("ada").await;
    let row = async || -> String {
        sqlx::query_scalar("SELECT to_jsonb(users)::text FROM users WHERE id = $1")
            .bind(ada.id)
            .fetch_one(app.db())
            .await
            .unwrap()
    };
    let before = row().await;
    let path = format!("/api/v1/users/{}", ada.id);
    let res = app
        .patch(&path)
        .token(&root)
        .json(json!({ "display_name": "Countess", "isActive": false }))
        .send()
        .await;
    assert_names(&res, "isActive");
    let reset = format!("{path}/reset-password");
    let res = app
        .post(&reset)
        .token(&root)
        .json(json!({ "newPassword": PASSWORD }))
        .send()
        .await;
    assert_names(&res, "newPassword");
    assert_eq!(row().await, before);
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(users, 2, "grace was not created");

    // The body of a reset stays optional.
    let res = app.post(&reset).token(&root).send().await;
    res.assert_status(200);
    assert!(res.json["generated_password"].is_string(), "{}", res.json);
}
