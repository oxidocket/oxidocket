// SPDX-License-Identifier: MPL-2.0

//! Foundation behaviour: probes, errors, auth extractor, CSRF, jobs, events, OpenAPI.

mod common;

use common::TestApp;
use oxidocket::coord::{events::Event, jobs};
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn health_and_readiness(pool: PgPool) {
    let app = TestApp::new(pool);
    app.get("/healthz").send().await.assert_status(200);
    app.get("/readyz").send().await.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn meta_is_public_and_security_headers_are_set(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app.get("/api/v1/meta").send().await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "OxiDocket");
    let csp = res.header("content-security-policy").unwrap();
    assert!(csp.contains("default-src 'self'"));
    // Only named policies make HTML of a string (ui/src/trustedTypes.test.js
    // compares their names with those in the UI).
    assert!(csp.contains("require-trusted-types-for 'script'; trusted-types "));
    assert!(!csp.contains("default ") && !csp.contains("allow-duplicates") && !csp.contains('*'));
    assert_eq!(res.header("x-content-type-options"), Some("nosniff"));
    assert!(res.header("x-request-id").is_some());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unknown_api_paths_are_problem_json_404(pool: PgPool) {
    let app = TestApp::new(pool);
    let res = app.get("/api/v1/nope").send().await;
    res.assert_status(404);
    assert_eq!(res.header("content-type"), Some("application/problem+json"));
    assert_eq!(res.json["type"], "not_found");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn bearer_tokens_authenticate_and_bad_tokens_are_rejected(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let job_id = jobs::enqueue(app.db(), "noop", json!({}), Some(alice.id))
        .await
        .unwrap();

    app.get(&format!("/api/v1/jobs/{job_id}"))
        .token(&alice)
        .send()
        .await
        .assert_status(200);
    app.get(&format!("/api/v1/jobs/{job_id}"))
        .send()
        .await
        .assert_status(401);
    app.get(&format!("/api/v1/jobs/{job_id}"))
        .header("authorization", "Bearer odk_bogus")
        .send()
        .await
        .assert_status(401);

    // Other users cannot see Alice's job; admins can.
    let bob = app.user("bob").await;
    app.get(&format!("/api/v1/jobs/{job_id}"))
        .token(&bob)
        .send()
        .await
        .assert_status(404);
    let root = app.admin("root").await;
    app.get(&format!("/api/v1/jobs/{job_id}"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sessions_authenticate_and_unsafe_methods_require_csrf_header(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let cookie = app.session(&alice).await;
    let job_id = jobs::enqueue(app.db(), "noop", json!({}), Some(alice.id))
        .await
        .unwrap();

    app.get(&format!("/api/v1/jobs/{job_id}"))
        .session_without_csrf(&cookie)
        .send()
        .await
        .assert_status(200);
    let cancel = format!("/api/v1/jobs/{job_id}/cancel");
    let res = app.post(&cancel).session_without_csrf(&cookie).send().await;
    res.assert_status(403);
    assert!(res.text().contains("CSRF"));
    let res = app.post(&cancel).session(&cookie).send().await;
    res.assert_status(200);
    assert_eq!(res.json["status"], "cancelled");
    app.post(&cancel)
        .session(&cookie)
        .send()
        .await
        .assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn session_writes_from_a_page_showing_another_user_are_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    // The browser's cookie now belongs to Bob, but a stale tab still shows Alice.
    let cookie = app.session(&bob).await;
    let job = |owner| {
        let db = app.db().clone();
        async move {
            jobs::enqueue(&db, "noop", json!({}), Some(owner))
                .await
                .unwrap()
        }
    };
    let header = oxidocket::auth::DISPLAYED_USER_HEADER;

    let stale = job(bob.id).await;
    let res = app
        .post(&format!("/api/v1/jobs/{stale}/cancel"))
        .session(&cookie)
        .header(header, &alice.id.to_string())
        .send()
        .await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "identity_changed");
    assert!(
        res.header("content-type")
            .is_some_and(|t| t.starts_with("application/problem+json"))
    );
    // Nothing happened: the job is still pending and can be cancelled properly.
    let res = app
        .post(&format!("/api/v1/jobs/{stale}/cancel"))
        .session(&cookie)
        .header(header, &bob.id.to_string())
        .send()
        .await;
    res.assert_status(200);

    // Without the header (other clients), writes go through as before.
    let plain = job(bob.id).await;
    app.post(&format!("/api/v1/jobs/{plain}/cancel"))
        .session(&cookie)
        .send()
        .await
        .assert_status(200);

    // Reads are never refused, whatever the page shows.
    app.get(&format!("/api/v1/jobs/{plain}"))
        .session(&cookie)
        .header(header, &alice.id.to_string())
        .send()
        .await
        .assert_status(200);

    // API tokens name their user themselves: the header doesn't apply.
    let by_token = job(bob.id).await;
    app.post(&format!("/api/v1/jobs/{by_token}/cancel"))
        .token(&bob)
        .header(header, &alice.id.to_string())
        .send()
        .await
        .assert_status(200);

    // A value that isn't a user id is a mismatch too.
    let garbage = job(bob.id).await;
    app.post(&format!("/api/v1/jobs/{garbage}/cancel"))
        .session(&cookie)
        .header(header, "not-a-uuid")
        .send()
        .await
        .assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn read_only_tokens_cannot_mutate(pool: PgPool) {
    let app = TestApp::new(pool);
    let reader = app.user_with_scopes("reader", &["read"]).await;
    let job_id = jobs::enqueue(app.db(), "noop", json!({}), Some(reader.id))
        .await
        .unwrap();
    app.get(&format!("/api/v1/jobs/{job_id}"))
        .token(&reader)
        .send()
        .await
        .assert_status(200);
    app.post(&format!("/api/v1/jobs/{job_id}/cancel"))
        .token(&reader)
        .send()
        .await
        .assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn jobs_run_retry_and_fail(pool: PgPool) {
    let app = TestApp::new(pool);
    // No handler registered for "noop": attempts until max_attempts then fails.
    let id = jobs::enqueue(app.db(), "noop", json!({"x": 1}), None)
        .await
        .unwrap();
    assert!(jobs::run_once(&app.state, "t").await.unwrap());
    let job = jobs::get(app.db(), id).await.unwrap().unwrap();
    assert_eq!(job.status, "queued");
    assert_eq!(job.attempts, 1);
    assert!(job.last_error.unwrap().contains("no handler"));
    // Not yet due (backoff), so nothing to claim.
    assert!(!jobs::run_once(&app.state, "t").await.unwrap());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn events_reach_local_subscribers(pool: PgPool) {
    let app = TestApp::new(pool);
    let mut rx = app.state.events.subscribe();
    app.state
        .events
        .deliver_local(Event::new("project:1", "issue.created", json!({"id": 7})));
    let ev = rx.recv().await.unwrap();
    assert_eq!(ev.kind, "issue.created");
    // publish() round-trips through Postgres without error.
    app.state.events.publish(app.db(), &ev).await.unwrap();
}

/// Every operation must be documented well enough to drive a client: an
/// operation id, a tag, a summary, and at least one response. Operation ids
/// must be unique. This keeps "everything is in the API" honest.
#[test]
fn openapi_operations_are_complete_and_unique() {
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let mut ids = std::collections::BTreeSet::new();
    let paths = spec["paths"].as_object().expect("paths");
    assert!(!paths.is_empty());
    for (path, item) in paths {
        assert!(path.starts_with("/api/v1/"), "{path} is outside /api/v1");
        for (method, op) in item.as_object().unwrap() {
            if !matches!(method.as_str(), "get" | "post" | "put" | "patch" | "delete") {
                continue;
            }
            let where_ = format!("{} {path}", method.to_uppercase());
            let id = op["operationId"]
                .as_str()
                .unwrap_or_else(|| panic!("{where_}: no operationId"));
            assert!(
                ids.insert(id.to_owned()),
                "{where_}: duplicate operationId {id}"
            );
            assert!(
                op["tags"].as_array().is_some_and(|t| !t.is_empty()),
                "{where_}: no tag"
            );
            assert!(
                op["summary"].as_str().is_some_and(|s| !s.is_empty()),
                "{where_}: no doc comment/summary"
            );
            assert!(
                op["responses"].as_object().is_some_and(|r| !r.is_empty()),
                "{where_}: no responses"
            );
        }
    }
}

/// Each schema name belongs to one type. If two types have the same name, the
/// document silently describes only one of them.
#[test]
fn schema_names_belong_to_one_type() {
    let mut claims = std::collections::BTreeMap::<_, Vec<String>>::new();
    for (file, source) in common::sources() {
        for (name, line) in schema_types(&file, &source) {
            claims
                .entry(name)
                .or_default()
                .push(format!("{file}:{line}"));
        }
    }
    assert!(claims.len() > 250, "only {} types found", claims.len());
    claims.retain(|_, places| places.len() > 1);
    assert!(
        claims.is_empty(),
        "give all but one of these types a name of their own with `#[schema(as = ...)]`: {claims:#?}"
    );
}

/// The schema name and the line of each type that derives `ToSchema`. A generic
/// type is `Page<>` here: its schemas are named `Page_Issue` and so on, so that
/// it does not clash with a plain `Page`.
fn schema_types(file: &str, source: &str) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    for (at, _) in source.match_indices("#[derive(") {
        let line = source[..at].matches('\n').count() + 1;
        let (traits, rest) = source[at..].split_once(")]").expect("an end");
        if !traits.contains("ToSchema") {
            continue;
        }
        let mut renamed = None;
        let item = rest
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//"))
            .find_map(|l| {
                if let Some((_, name)) =
                    l.split_once("as = ").filter(|_| l.starts_with("#[schema("))
                {
                    renamed = name.split([',', ')']).next();
                }
                let l = l.strip_prefix("pub").map_or(l, |l| {
                    let l = l.trim_start();
                    l.strip_prefix('(')
                        .and_then(|l| l.split_once(')'))
                        .map_or(l, |(_, l)| l.trim_start())
                });
                l.strip_prefix("struct ")
                    .or_else(|| l.strip_prefix("enum "))
            })
            .unwrap_or_else(|| panic!("{file}:{line}: no type after the derive"));
        let end = item
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(item.len());
        let generic = if item[end..].starts_with('<') {
            "<>"
        } else {
            ""
        };
        found.push((
            format!("{}{generic}", renamed.unwrap_or(&item[..end])),
            line,
        ));
    }
    found
}

/// Types that have the same name in Rust are described each as what it is.
#[test]
fn types_with_one_rust_name_have_their_own_schemas() {
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    // The schema of a property, behind its reference, list or `null`.
    let property = |of: &str, name: &str| {
        let mut schema = &spec["components"]["schemas"][of]["properties"][name];
        loop {
            schema = if let Some(to) = schema["$ref"].as_str() {
                spec.pointer(&to[1..]).unwrap()
            } else if let Some(items) = schema.get("items") {
                items
            } else if let Some(one) = schema.get("oneOf") {
                &one[0]
            } else {
                return schema;
            };
        }
    };
    let fields = |schema: &serde_json::Value| -> Vec<String> {
        schema["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("no fields: {schema}"))
            .keys()
            .cloned()
            .collect()
    };
    for of in ["Check", "HealthReport"] {
        assert_eq!(
            property(of, "status")["enum"],
            json!(["ok", "warn", "fail"])
        );
    }
    let code = property("EmailTestResult", "code");
    assert!(
        code["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("bad_credentials"))
    );
    assert_eq!(
        fields(property("Workflow", "statuses")),
        [
            "category",
            "color",
            "created_at",
            "id",
            "name",
            "position",
            "project_id"
        ]
    );
    assert_eq!(
        fields(property("Plan", "last_failure")),
        [
            "at",
            "file",
            "fingerprint",
            "job_id",
            "line",
            "message",
            "permanent",
            "record"
        ]
    );
}

/// What `api::body` and `api::serde_util` have for fields that may be left out.
const NULL_HELPERS: [&str; 4] = [
    "non_null",
    "double_option",
    "null_clears",
    "null_as_default",
];

/// The body fields in `src` that one of these helpers reads: struct, field,
/// helper.
fn fields_with_null_helpers() -> Vec<(String, String, String)> {
    fn read(dir: &std::path::Path, found: &mut Vec<(String, String, String)>) {
        for entry in std::fs::read_dir(dir).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                read(&path, found);
                continue;
            }
            // MCP tools have schemas of their own; the other two define the
            // helpers and use them only in their unit tests.
            if ["mcp/tools.rs", "api/body.rs", "api/serde_util.rs"]
                .iter()
                .any(|file| path.ends_with(file))
            {
                continue;
            }
            let (mut name, mut helper) = (String::new(), None);
            for line in std::fs::read_to_string(&path)
                .expect("a source file")
                .lines()
            {
                let line = line.trim();
                let code = line.strip_prefix("pub ").unwrap_or(line);
                if let Some(rest) = code.strip_prefix("struct ") {
                    name = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
                } else if let Some((_, rest)) = line.split_once("deserialize_with = \"") {
                    let path = rest.split_once('"').map_or(rest, |(path, _)| path);
                    let function = path.rsplit_once("::").map_or(path, |(_, name)| name);
                    helper = NULL_HELPERS
                        .contains(&function)
                        .then(|| function.to_owned());
                } else if !line.starts_with("#[")
                    && !line.starts_with("//")
                    && let Some((field, _)) = code.split_once(':')
                    && let Some(helper) = helper.take()
                {
                    found.push((name.clone(), field.to_owned(), helper));
                }
            }
        }
    }
    let mut found = Vec::new();
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    read(std::path::Path::new(src), &mut found);
    found
}

/// The document says which fields of a body take `null`, as the server does:
/// all of these may be left out, and only `non_null` refuses `null`.
#[test]
fn openapi_says_which_fields_take_null() {
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let fields = fields_with_null_helpers();
    for helper in NULL_HELPERS {
        let count = fields.iter().filter(|(.., h)| h == helper).count();
        assert!(count >= 5, "only {count} fields with {helper} found");
    }
    let is_null = |schema: &serde_json::Value| {
        schema["type"] == "null"
            || schema["type"]
                .as_array()
                .is_some_and(|types| types.contains(&json!("null")))
    };
    let mut wrong = Vec::new();
    for (name, field, helper) in fields {
        let schema = &spec["components"]["schemas"][&name];
        let property = &schema["properties"][&field];
        if property.is_null() {
            wrong.push(format!("{name}.{field}: not in the document"));
            continue;
        }
        let takes_null = is_null(property)
            || ["oneOf", "anyOf"]
                .iter()
                .filter_map(|key| property[*key].as_array())
                .flatten()
                .any(is_null);
        if takes_null != (helper != "non_null") {
            wrong.push(format!("{name}.{field} ({helper}): null is {takes_null}"));
        }
        if schema["required"]
            .as_array()
            .is_some_and(|required| required.contains(&json!(field)))
        {
            wrong.push(format!("{name}.{field} ({helper}): required"));
        }
    }
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
}

/// Code generators fail on a reference to a schema that the document lacks.
/// utoipa registers no schemas for query parameters: use `#[param(inline)]`.
#[test]
fn openapi_references_resolve() {
    fn read(value: &serde_json::Value, at: &str, found: &mut Vec<(String, String)>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    match value.as_str().filter(|_| key == "$ref") {
                        Some(target) => found.push((at.to_owned(), target.to_owned())),
                        None => read(value, &format!("{at}/{key}"), found),
                    }
                }
            }
            serde_json::Value::Array(all) => {
                for (i, value) in all.iter().enumerate() {
                    read(value, &format!("{at}/{i}"), found);
                }
            }
            _ => {}
        }
    }
    let spec = serde_json::to_value(oxidocket::api::openapi()).unwrap();
    let mut found = Vec::new();
    read(&spec, "", &mut found);
    assert!(!found.is_empty(), "no references found");
    found.retain(|(_, target)| {
        target
            .strip_prefix('#')
            .is_none_or(|pointer| spec.pointer(pointer).is_none())
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// People read "issues" everywhere. "Ticket" is only in names, and it is the
/// one-time ticket of a single sign-on.
#[test]
fn the_api_document_speaks_of_issues() {
    fn read(value: &serde_json::Value, at: &str, found: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let text = value
                        .as_str()
                        .filter(|_| matches!(key.as_str(), "summary" | "description" | "title"));
                    if text.is_some_and(|t| t.to_lowercase().contains("ticket")) {
                        found.push(format!("{at}/{key}: {value}"));
                    }
                    read(value, &format!("{at}/{key}"), found);
                }
            }
            serde_json::Value::Array(all) => all.iter().for_each(|v| read(v, at, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    read(
        &serde_json::to_value(oxidocket::api::openapi()).unwrap(),
        "",
        &mut found,
    );
    found.retain(|f| !f.starts_with("/paths//api/v1/auth/s"));
    assert!(found.is_empty(), "{found:#?}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn framework_rejections_are_problem_json(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    // Malformed path parameter (not a UUID).
    let res = app
        .get("/api/v1/jobs/not-a-uuid")
        .token(&alice)
        .send()
        .await;
    res.assert_status(400);
    assert_eq!(res.header("content-type"), Some("application/problem+json"));
    assert_eq!(res.json["type"], "bad_request");
    // Wrong method on an existing route.
    let res = app.delete("/api/v1/meta").send().await;
    res.assert_status(405);
    assert_eq!(res.json["type"], "method_not_allowed");
}

/// Regression: the rewrite must see uncompressed bodies even when the
/// client accepts gzip (browsers and curl always do).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn problem_json_rewrite_works_with_gzip_clients(pool: PgPool) {
    use std::io::Read;
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    // A non-UUID path id yields axum's plain-text rejection, long enough to compress.
    let res = app
        .get("/api/v1/jobs/definitely-not-a-uuid-but-long-enough-to-be-compressed")
        .token(&alice)
        .header("accept-encoding", "gzip")
        .send()
        .await;
    res.assert_status(400);
    let bytes = if res.header("content-encoding") == Some("gzip") {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&res.bytes[..])
            .read_to_end(&mut out)
            .unwrap();
        out
    } else {
        res.bytes.clone()
    };
    let body: serde_json::Value = serde_json::from_slice(&bytes).expect("problem json");
    assert_eq!(body["status"], res.status.as_u16());
    let detail = body["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("UUID") || detail.contains("parse"),
        "garbled detail: {detail:?}"
    );
}

/// Unstorable text (NUL) from any feature maps to 400, never a 500.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nul_bytes_in_text_are_a_client_error(pool: PgPool) {
    let err = sqlx::query("SELECT $1::text")
        .bind("a\0b")
        .execute(&pool)
        .await
        .unwrap_err();
    let api: oxidocket::error::ApiError = err.into();
    assert!(
        matches!(api, oxidocket::error::ApiError::BadRequest(_)),
        "got {api:?}"
    );
}
