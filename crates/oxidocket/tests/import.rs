//! Domain-level import primitives recreate issues, comments and history losslessly.

mod common;
mod work_support;

use chrono::{TimeZone, Utc};
use common::TestApp;
use oxidocket::work::{
    import::{self, ImportedChange, ImportedComment, ImportedIssue},
    issues::Priority,
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{issue, status_id, team, type_id};

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn imported_issues_keep_numbers_authors_and_timestamps(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "IMP").await;
    let project = Uuid::parse_str(t.id()).unwrap();
    let bug = Uuid::parse_str(&type_id(&app, &t.admin, "IMP", "Bug").await).unwrap();
    let done = Uuid::parse_str(&status_id(&app, &t.admin, "IMP", "Done").await).unwrap();
    let created = Utc.with_ymd_and_hms(2020, 1, 2, 3, 4, 5).unwrap();
    let resolved = Utc.with_ymd_and_hms(2020, 2, 1, 0, 0, 0).unwrap();
    let id = Uuid::now_v7();

    let mut tx = app.db().begin().await.unwrap();
    import::insert_issue(
        &mut tx,
        &app.state.events,
        project,
        ImportedIssue {
            id,
            number: 42,
            type_id: bug,
            status_id: done,
            summary: "Old bug".into(),
            description: "From the archive".into(),
            priority: Priority::High,
            assignee_id: None,
            reporter_id: Some(t.member.id),
            labels: vec!["legacy".into()],
            due_date: None,
            estimate: Some(2.0),
            parent_id: None,
            rank: None,
            created_at: created,
            updated_at: created,
            resolved_at: Some(resolved),
        },
    )
    .await
    .unwrap();
    let comment_id = Uuid::now_v7();
    import::insert_comment(
        &mut tx,
        ImportedComment {
            id: comment_id,
            issue_id: id,
            author_id: Some(t.admin.id),
            body: "Seen in 2020".into(),
            created_at: created,
            updated_at: created,
        },
    )
    .await
    .unwrap();
    import::insert_change(
        &mut tx,
        ImportedChange {
            issue_id: id,
            actor_id: Some(t.admin.id),
            at: resolved,
            field: "status".into(),
            old: json!({ "name": "To Do" }),
            new: json!({ "name": "Done" }),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let got = app
        .get("/api/v1/issues/IMP-42")
        .token(&t.viewer)
        .send()
        .await;
    got.assert_status(200);
    assert_eq!(got.json["id"], id.to_string());
    assert_eq!(got.json["reporter"]["username"], "imp_member");
    assert_eq!(got.json["created_at"], "2020-01-02T03:04:05Z");
    assert_eq!(got.json["resolved_at"], "2020-02-01T00:00:00Z");
    assert_eq!(got.json["priority"], "high");

    let activity = app
        .get("/api/v1/issues/IMP-42/activity")
        .token(&t.viewer)
        .send()
        .await;
    let kinds: Vec<_> = activity.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["kind"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, ["created", "comment", "change"]);

    // New issues continue after the highest imported number.
    assert_eq!(issue(&app, &t.member, "IMP", "new").await["key"], "IMP-43");

    // Re-importing the same number is a conflict, not a duplicate.
    let mut tx = app.db().begin().await.unwrap();
    let again = import::insert_issue(
        &mut tx,
        &app.state.events,
        project,
        ImportedIssue {
            id: Uuid::now_v7(),
            number: 42,
            type_id: bug,
            status_id: done,
            summary: "dup".into(),
            description: String::new(),
            priority: Priority::Low,
            assignee_id: None,
            reporter_id: None,
            labels: vec![],
            due_date: None,
            estimate: None,
            parent_id: None,
            rank: None,
            created_at: created,
            updated_at: created,
            resolved_at: None,
        },
    )
    .await;
    assert!(again.is_err());
}
