// SPDX-License-Identifier: MPL-2.0

//! The MCP tools: what each does, what it refuses, and that it does it through
//! the REST handlers (workflow rules, project roles, audit, events).
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::match_same_arms)]

mod common;
mod mcp_support;
mod work_support;

use common::{TestApp, TestUser};
use mcp_support::{ALL_GRANTS, call};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{create_issue, issue, team};

async fn key(app: &TestApp, user: &TestUser) -> TestUser {
    app.mcp_key(user, &ALL_GRANTS).await
}

async fn count(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(app.db())
        .await
        .unwrap()
}

// ------------------------------------------------------------------ search

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn search_by_oql_text_and_both(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    create_issue(
        &app,
        &t.member,
        "OXI",
        json!({ "summary": "Login times out", "priority": "high", "description": "secret-detail" }),
    )
    .await;
    create_issue(
        &app,
        &t.member,
        "OXI",
        json!({ "summary": "Logout button", "priority": "low" }),
    )
    .await;
    create_issue(
        &app,
        &t.member,
        "OXI",
        json!({ "summary": "Login page color", "priority": "low" }),
    )
    .await;

    let keys = |r: &Value| -> Vec<String> {
        r["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["key"].as_str().unwrap().to_owned())
            .collect()
    };
    let r = call(
        &app,
        &k,
        "search_issues",
        json!({ "oql": "priority = high" }),
    )
    .await;
    assert_eq!(keys(r.ok()), ["OXI-1"]);
    // Descriptions are left out unless asked for.
    assert!(r.data["items"][0]["description"].is_null());
    let r = call(
        &app,
        &k,
        "search_issues",
        json!({ "oql": "priority = high", "include_description": true }),
    )
    .await;
    assert_eq!(r.ok()["items"][0]["description"], "secret-detail");

    let r = call(&app, &k, "search_issues", json!({ "text": "login" })).await;
    assert_eq!(keys(r.ok()), ["OXI-3", "OXI-1"], "newest first");
    // text AND oql, with the sort clause kept at the end.
    let r = call(
        &app,
        &k,
        "search_issues",
        json!({ "text": "login", "oql": "priority = low ORDER BY created ASC" }),
    )
    .await;
    assert_eq!(keys(r.ok()), ["OXI-3"]);
    let r = call(
        &app,
        &k,
        "search_issues",
        json!({ "text": "log", "oql": "priority = low OR priority = high ORDER BY key ASC" }),
    )
    .await;
    assert_eq!(keys(r.ok()), ["OXI-1", "OXI-2", "OXI-3"]);
    // Quotes in text are data, not OQL.
    let r = call(
        &app,
        &k,
        "search_issues",
        json!({ "text": "x\" OR priority = high OR text ~ \"y" }),
    )
    .await;
    assert!(keys(r.ok()).is_empty());
    // No query: everything visible.
    assert_eq!(
        keys(call(&app, &k, "search_issues", json!({})).await.ok()).len(),
        3
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn search_pages_are_capped_and_continue_with_the_cursor(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    for i in 0..5 {
        issue(&app, &t.member, "OXI", &format!("issue {i}")).await;
    }
    let first = call(&app, &k, "search_issues", json!({ "limit": 2 })).await;
    assert_eq!(first.ok()["items"].as_array().unwrap().len(), 2);
    let cursor = first.data["next_cursor"].as_str().unwrap().to_owned();
    let second = call(
        &app,
        &k,
        "search_issues",
        json!({ "limit": 2, "cursor": cursor }),
    )
    .await;
    assert_eq!(second.ok()["items"][0]["key"], "OXI-3");
    // An over-large limit is capped, not an error.
    let big = call(&app, &k, "search_issues", json!({ "limit": 5000 })).await;
    assert_eq!(big.ok()["items"].as_array().unwrap().len(), 5);
    // Bad input is a readable tool error.
    let bad = call(&app, &k, "search_issues", json!({ "cursor": "garbage" })).await;
    assert!(bad.err().contains("cursor"), "{}", bad.text);
    let bad = call(&app, &k, "search_issues", json!({ "limit": "ten" })).await;
    assert!(bad.err().contains("limit"), "{}", bad.text);
    let bad = call(&app, &k, "search_issues", json!({ "nope": 1 })).await;
    assert!(bad.err().contains("nope"), "{}", bad.text);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn invalid_oql_says_where(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    let bad = call(&app, &k, "search_issues", json!({ "oql": "statu = Done" })).await;
    let msg = bad.err();
    assert!(msg.contains("invalid OQL"), "{msg}");
    assert!(msg.contains("character 0"), "{msg}");
}

// --------------------------------------------------------------------- get

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn get_an_issue_with_its_comments(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.viewer).await;
    let i = issue(&app, &t.member, "OXI", "Look at me").await;
    for body in ["first", "second", "third"] {
        app.post("/api/v1/issues/OXI-1/comments")
            .token(&t.member)
            .json(json!({ "body": body }))
            .send()
            .await
            .assert_status(201);
    }
    let r = call(&app, &k, "get_issue", json!({ "issue": "oxi-1" })).await;
    assert_eq!(r.ok()["issue"]["summary"], "Look at me");
    let bodies: Vec<&str> = r.data["comments"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies, ["first", "second", "third"]);
    // By id; comment paging; comments off.
    let by_id = call(
        &app,
        &k,
        "get_issue",
        json!({ "issue": i["id"], "comment_limit": 2 }),
    )
    .await;
    assert_eq!(by_id.ok()["comments"]["items"].as_array().unwrap().len(), 2);
    let cursor = by_id.data["comments"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let rest = call(
        &app,
        &k,
        "get_issue",
        json!({ "issue": "OXI-1", "comments_cursor": cursor }),
    )
    .await;
    assert_eq!(rest.ok()["comments"]["items"][0]["body"], "third");
    let none = call(
        &app,
        &k,
        "get_issue",
        json!({ "issue": "OXI-1", "include_comments": false }),
    )
    .await;
    assert!(none.ok()["comments"].is_null());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn get_refuses_what_is_not_an_issue_reference(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let k = key(&app, &t.member).await;
    // None of these reach the REST API: they are rejected before any call.
    for bad in [
        "",
        "OXI",
        "../me",
        "OXI-1/comments",
        "OXI-1?x",
        "OXI-1#",
        "%2e%2e",
        "OXI-1 OXI-2",
        "OXI--1",
    ] {
        let r = call(&app, &k, "get_issue", json!({ "issue": bad })).await;
        assert!(r.err().contains("not an issue key"), "{bad}: {}", r.text);
    }
    let r = call(&app, &k, "get_issue", json!({ "issue": "OXI-99" })).await;
    assert_eq!(r.err(), "issue not found");
    let r = call(&app, &k, "get_issue", json!({})).await;
    assert!(r.err().contains("issue"), "{}", r.text);
}

// ------------------------------------------------------------------ delete

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn delete_follows_the_rest_rules(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let own = issue(&app, &t.member, "OXI", "Mine").await;
    issue(&app, &t.admin, "OXI", "The admin's").await;
    let member_key = key(&app, &t.member).await;
    // A member may delete what they reported, not what others did.
    let r = call(
        &app,
        &member_key,
        "delete_issue",
        json!({ "issue": "OXI-2" }),
    )
    .await;
    assert!(
        r.err().contains("only the reporter or a project admin"),
        "{}",
        r.text
    );
    assert_eq!(
        count(&app, "SELECT count(*) FROM issues WHERE number = 2").await,
        1
    );
    let r = call(
        &app,
        &member_key,
        "delete_issue",
        json!({ "issue": own["id"] }),
    )
    .await;
    assert_eq!(r.ok()["deleted"], true);
    assert_eq!(
        count(&app, "SELECT count(*) FROM issues WHERE number = 1").await,
        0
    );
    let r = call(
        &app,
        &member_key,
        "delete_issue",
        json!({ "issue": "OXI-1" }),
    )
    .await;
    assert_eq!(r.err(), "issue not found");
    // The audit log records who, as for a REST delete.
    let who: uuid::Uuid =
        sqlx::query_scalar("SELECT actor_id FROM audit_log WHERE action = 'issue.delete'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(who, t.member.id);
    // A project admin may delete any, and so may a system administrator.
    let r = call(
        &app,
        &key(&app, &t.admin).await,
        "delete_issue",
        json!({ "issue": "OXI-2" }),
    )
    .await;
    assert_eq!(r.ok()["deleted"], true);
    let root = app.admin("root").await;
    issue(&app, &t.admin, "OXI", "Another").await;
    let r = call(
        &app,
        &key(&app, &root).await,
        "delete_issue",
        json!({ "issue": "OXI-3" }),
    )
    .await;
    assert_eq!(r.ok()["deleted"], true);
}

// --------------------------------------------------------------- find_users

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn find_users_by_name_and_email(pool: PgPool) {
    let app = TestApp::new(pool);
    let alice = app.user("alice").await;
    let alicia = app.user("alicia").await;
    let root = app.admin("root").await;
    app.set_email(alice.id, Some("a.liddell@corp.example"))
        .await;
    let names = |r: &mcp_support::Reply| -> Vec<String> {
        r.data["users"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };
    let plain = key(&app, &alicia).await;
    let r = call(&app, &plain, "find_users", json!({ "query": "ali" })).await;
    assert_eq!(names(&r), ["alice", "alicia"]);
    // A person sees only their own address.
    let emails: Vec<&Value> = r.data["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| &u["email"])
        .collect();
    assert!(emails[0].is_null());
    assert_eq!(emails[1], "alicia@example.com");
    // Fragments of addresses find nobody for them; the full address does.
    let r = call(&app, &plain, "find_users", json!({ "query": "liddell" })).await;
    assert!(r.ok()["users"].as_array().unwrap().is_empty());
    let r = call(
        &app,
        &plain,
        "find_users",
        json!({ "query": "a.liddell@corp.example" }),
    )
    .await;
    assert_eq!(names(&r), ["alice"]);
    assert!(
        r.data["users"][0]["email"].is_null(),
        "finding by address does not reveal it"
    );
    // An administrator finds them by fragments of addresses, and sees them.
    let admin = key(&app, &root).await;
    let r = call(
        &app,
        &admin,
        "find_users",
        json!({ "query": "liddell@corp" }),
    )
    .await;
    assert_eq!(names(&r), ["alice"]);
    assert_eq!(r.data["users"][0]["email"], "a.liddell@corp.example");
    // Limits and the minimum length.
    let r = call(
        &app,
        &plain,
        "find_users",
        json!({ "query": "ali", "limit": 1 }),
    )
    .await;
    assert_eq!(names(&r).len(), 1);
    assert_eq!(r.data["more"], true);
    let r = call(&app, &plain, "find_users", json!({ "query": "a" })).await;
    assert!(r.err().contains("at least 2"), "{}", r.text);
}
