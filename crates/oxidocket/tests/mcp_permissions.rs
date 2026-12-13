// SPDX-License-Identifier: MPL-2.0

//! Who may do what through MCP: the permission matrix (every tool, every role,
//! with and without the grant), grants as a ceiling on the owner's rights, and
//! that changes made through MCP are audited, announced and notified like REST.
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::match_same_arms)]

mod common;
mod mcp_support;
mod work_support;

use common::{TestApp, TestUser};
use mcp_support::{ALL_GRANTS, call};
use serde_json::json;
use sqlx::PgPool;
use work_support::{issue, team};

async fn key(app: &TestApp, user: &TestUser) -> TestUser {
    app.mcp_key(user, &ALL_GRANTS).await
}

async fn count(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(app.db())
        .await
        .unwrap()
}

// ---------------------------------------------------- permission matrix

/// Every tool, for every role the key's owner can have, with and without the
/// grant. The REST rules decide (member, viewer, outsider), the grant is a
/// ceiling on top.
async fn permission_matrix(pool: PgPool, only_role: usize) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let root = app.admin("root").await;
    // (role, owner, may create/update, may read, may delete someone else's issue)
    let roles: [(&str, &TestUser, bool, bool, bool); 5] = [
        ("system administrator", &root, true, true, true),
        ("project admin", &t.admin, true, true, true),
        ("member", &t.member, true, true, false),
        ("viewer", &t.viewer, false, true, false),
        ("outsider", &t.outsider, false, false, false),
    ];
    let shared = issue(&app, &t.admin, "OXI", "target").await;
    let tools: [(&str, &str); 6] = [
        ("search_issues", "issues.search"),
        ("get_issue", "issues.read"),
        ("create_issue", "issues.create"),
        ("update_issue", "issues.update"),
        ("delete_issue", "issues.delete"),
        ("find_users", "users.find"),
    ];
    for (role, owner, writes, reads, deletes) in [roles[only_role]] {
        for (tool, grant) in tools {
            for granted in [false, true] {
                let grants: Vec<&str> = if granted {
                    vec![grant]
                } else {
                    ALL_GRANTS.iter().copied().filter(|g| *g != grant).collect()
                };
                let k = app.mcp_key(owner, &grants).await;
                // Only a delete needs an issue of its own (it is gone afterwards).
                let target = if granted && tool == "delete_issue" {
                    issue(&app, &t.admin, "OXI", "doomed").await
                } else {
                    shared.clone()
                };
                let key_of = target["key"].as_str().unwrap().to_owned();
                let args = match tool {
                    "search_issues" => json!({ "text": "target" }),
                    "get_issue" => json!({ "issue": key_of }),
                    "create_issue" => json!({ "project": "OXI", "summary": "from a key" }),
                    "update_issue" => json!({ "issue": key_of, "summary": "edited" }),
                    "delete_issue" => json!({ "issue": key_of }),
                    _ => json!({ "query": "oxi_" }),
                };
                let r = call(&app, &k, tool, args).await;
                let ctx = format!("{role} / {tool} / granted={granted}: {}", r.text);
                if !granted {
                    assert!(r.is_error && r.text.contains("not granted"), "{ctx}");
                    continue;
                }
                let (ok, why) = match tool {
                    "find_users" => (true, ""),
                    "search_issues" => (true, ""),
                    "get_issue" => (reads, "issue not found"),
                    "create_issue" => (writes, if reads { "Member" } else { "project not found" }),
                    "update_issue" => (writes, if reads { "Member" } else { "issue not found" }),
                    _ => (
                        deletes,
                        if !reads {
                            "issue not found"
                        } else if !writes {
                            "Member"
                        } else {
                            "only the reporter or a project admin"
                        },
                    ),
                };
                if ok {
                    assert!(!r.is_error, "{ctx}");
                } else {
                    assert!(
                        r.is_error && r.text.contains(why),
                        "{ctx} (expected {why:?})"
                    );
                }
                if tool == "search_issues" {
                    let seen = r.data["items"].as_array().unwrap().len();
                    assert_eq!(
                        seen > 0,
                        reads,
                        "{ctx}: an outsider sees nothing of a private project"
                    );
                }
                if tool == "delete_issue" && !ok {
                    assert_eq!(
                        count(
                            &app,
                            &format!(
                                "SELECT count(*) FROM issues WHERE number = {}",
                                target["number"]
                            )
                        )
                        .await,
                        1,
                        "{ctx}"
                    );
                }
            }
        }
    }
}

macro_rules! matrix_for {
    ($($name:ident = $role:expr),* $(,)?) => {$(
        #[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
        async fn $name(pool: PgPool) {
            permission_matrix(pool, $role).await;
        }
    )*};
}

matrix_for! {
    matrix_system_administrator = 0,
    matrix_project_admin = 1,
    matrix_member = 2,
    matrix_viewer = 3,
    matrix_outsider = 4,
}

/// A grant is a ceiling: a key granted everything still cannot do what its
/// owner cannot, and the moment the owner loses a right the key loses it too.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn grants_never_exceed_the_owners_current_rights(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    issue(&app, &t.admin, "OXI", "not the member's").await;
    let k = app
        .mcp_key(
            &t.member,
            &["issues.delete", "issues.update", "issues.read"],
        )
        .await;
    let r = call(&app, &k, "delete_issue", json!({ "issue": "OXI-1" })).await;
    assert!(r.is_error);
    assert_eq!(count(&app, "SELECT count(*) FROM issues").await, 1);
    call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "summary": "ok" }),
    )
    .await
    .ok();
    // Removed from the project: the same key now sees nothing.
    app.delete(&format!("/api/v1/projects/OXI/members/{}", t.member.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let r = call(&app, &k, "get_issue", json!({ "issue": "OXI-1" })).await;
    assert_eq!(r.err(), "issue not found");
    let r = call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "summary": "again" }),
    )
    .await;
    assert_eq!(r.err(), "issue not found");
    // And a demoted administrator's key loses what only administrators may.
    let root = app.admin("root").await;
    let rk = app.mcp_key(&root, &["issues.delete"]).await;
    sqlx::query("UPDATE users SET is_admin = false WHERE id = $1")
        .bind(root.id)
        .execute(app.db())
        .await
        .unwrap();
    let r = call(&app, &rk, "delete_issue", json!({ "issue": "OXI-1" })).await;
    assert_eq!(r.err(), "issue not found");
}

// ---------------------------------------------- audit, events, notifications

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn changes_made_through_mcp_are_audited_announced_and_notified(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    work_support::listen(&app).await;
    let (status, mut stream, _) =
        work_support::open(&app, Some(&t.viewer), &format!("project:{}", t.id())).await;
    assert_eq!(status, 200);
    assert_eq!(stream.next().await.0, "ready");
    let k = key(&app, &t.member).await;

    let fanout = "SELECT count(*) FROM jobs WHERE kind = 'notifications.fanout'";
    let before = count(&app, fanout).await;
    let created = call(
        &app,
        &k,
        "create_issue",
        json!({ "project": "OXI", "summary": "Watched", "assignee": "oxi_admin" }),
    )
    .await;
    created.ok();
    let (kind, data) = stream.next().await;
    assert_eq!(kind, "issue.created");
    assert_eq!(data["data"]["actor_id"], json!(t.member.id));
    assert!(
        count(&app, fanout).await > before,
        "the assignee is to be notified"
    );

    call(
        &app,
        &k,
        "update_issue",
        json!({ "issue": "OXI-1", "summary": "Renamed", "comment": "hello" }),
    )
    .await
    .ok();
    let mut kinds = Vec::new();
    for _ in 0..2 {
        let (kind, data) = stream.next().await;
        assert_eq!(data["data"]["actor_id"], json!(t.member.id), "{kind}");
        kinds.push(kind);
    }
    assert_eq!(kinds, ["issue.updated", "comment.created"]);

    call(&app, &k, "delete_issue", json!({ "issue": "OXI-1" }))
        .await
        .ok();
    assert_eq!(stream.next().await.0, "issue.deleted");
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM audit_log WHERE action = 'issue.delete'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn maintenance_mode_blocks_writes_but_not_reads(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "OXI").await;
    let root = app.admin("root").await;
    issue(&app, &t.member, "OXI", "Existing").await;
    let k = key(&app, &t.member).await;
    let admin_key = key(&app, &root).await;
    app.patch("/api/v1/admin/settings")
        .token(&root)
        .json(json!({ "maintenance": { "enabled": true, "message": "Upgrading the database" } }))
        .send()
        .await
        .assert_status(200);
    // Reads work, with or without the owner being an administrator.
    call(&app, &k, "search_issues", json!({})).await.ok();
    call(&app, &k, "get_issue", json!({ "issue": "OXI-1" }))
        .await
        .ok();
    call(&app, &k, "find_users", json!({ "query": "oxi_" }))
        .await
        .ok();
    for who in [&k, &admin_key] {
        for (tool, args) in [
            ("create_issue", json!({ "project": "OXI", "summary": "x" })),
            ("update_issue", json!({ "issue": "OXI-1", "summary": "x" })),
            ("delete_issue", json!({ "issue": "OXI-1" })),
        ] {
            let r = call(&app, who, tool, args).await;
            assert!(
                r.err().contains("Upgrading the database"),
                "{tool}: {}",
                r.text
            );
        }
    }
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM issues WHERE summary = 'Existing'"
        )
        .await,
        1
    );
}
