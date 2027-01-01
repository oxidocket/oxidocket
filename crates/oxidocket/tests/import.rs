// SPDX-License-Identifier: MPL-2.0

//! Domain-level import primitives recreate issues, comments and history losslessly.

mod common;
mod work_support;

use chrono::{TimeZone, Utc};
use common::TestApp;
use oxidocket::{
    auth::authz::ProjectRole,
    work::{
        import::{
            self, ImportedChange, ImportedComment, ImportedIssue, ImportedIssueType,
            ImportedProject, ImportedStatus,
        },
        issues::Priority,
        projects::Visibility,
        rank,
        statuses::{StatusCategory, Transition},
    },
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
        &app.state.config.secret_key,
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
        &app.state.config.secret_key,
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
        &app.state.config.secret_key,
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
        &app.state.config.secret_key,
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

fn imported(id: Uuid, number: i64, type_id: Uuid, status_id: Uuid) -> ImportedIssue {
    let at = Utc.with_ymd_and_hms(2021, 5, 6, 7, 8, 9).unwrap();
    ImportedIssue {
        id,
        number,
        type_id,
        status_id,
        summary: format!("issue {number}"),
        description: String::new(),
        priority: Priority::Medium,
        assignee_id: None,
        reporter_id: None,
        labels: vec![],
        due_date: None,
        estimate: None,
        parent_id: None,
        rank: None,
        created_at: at,
        updated_at: at,
        resolved_at: None,
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn whole_projects_import_with_their_ids_and_rules(pool: PgPool) {
    let app = TestApp::new(pool);
    let owner = app.user("owner").await;
    let at = Utc.with_ymd_and_hms(2019, 1, 1, 0, 0, 0).unwrap();
    let (project, epic, story, todo, done) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let mut tx = app.db().begin().await.unwrap();
    import::insert_project(
        &mut tx,
        &app.state.config.secret_key,
        ImportedProject {
            id: project,
            key: "OLD".into(),
            name: "Old project".into(),
            description: String::new(),
            lead_id: Some(owner.id),
            visibility: Visibility::Private,
            color: None,
            icon: None,
            is_archived: false,
            transitions_restricted: true,
            tickets_enabled: true,
            pages_enabled: true,
            tickets_public: false,
            pages_public: false,
            created_by: Some(owner.id),
            created_at: at,
            updated_at: at,
        },
    )
    .await
    .unwrap();
    import::insert_member(&mut tx, project, owner.id, ProjectRole::Admin, at)
        .await
        .unwrap();
    for (id, name, level) in [(epic, "Epic", 1), (story, "Story", 0)] {
        let t = ImportedIssueType {
            id,
            name: name.into(),
            description: String::new(),
            icon: "bolt".into(),
            color: "#a855f7".into(),
            level,
            position: 0,
            created_at: at,
        };
        import::insert_issue_type(&mut tx, project, t)
            .await
            .unwrap();
    }
    for (id, name, category) in [
        (todo, "Open", StatusCategory::Todo),
        (done, "Closed", StatusCategory::Done),
    ] {
        let st = ImportedStatus {
            id,
            name: name.into(),
            category,
            color: "#64748b".into(),
            position: 0,
            created_at: at,
        };
        import::insert_status(&mut tx, project, st).await.unwrap();
    }
    import::set_transitions(
        &mut tx,
        project,
        &[Transition {
            from_status_id: todo,
            to_status_id: done,
        }],
    )
    .await
    .unwrap();

    let (e, s1, s2) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    import::insert_issue(
        &mut tx,
        &app.state.config.secret_key,
        &app.state.events,
        project,
        ImportedIssue {
            rank: Some(rank::encode(10)),
            ..imported(e, 1, epic, todo)
        },
    )
    .await
    .unwrap();
    import::insert_issue(
        &mut tx,
        &app.state.config.secret_key,
        &app.state.events,
        project,
        imported(s1, 2, story, todo),
    )
    .await
    .unwrap();
    import::insert_issue(
        &mut tx,
        &app.state.config.secret_key,
        &app.state.events,
        project,
        imported(s2, 3, story, done),
    )
    .await
    .unwrap();
    import::set_parent(&mut tx, s1, Some(e)).await.unwrap();
    tx.commit().await.unwrap();

    // Hierarchy rules hold for imports too: a story cannot parent a story or an epic.
    let mut tx = app.db().begin().await.unwrap();
    assert!(import::set_parent(&mut tx, s2, Some(s1)).await.is_err());
    assert!(import::set_parent(&mut tx, e, Some(s1)).await.is_err());
    // A rank already used is an error, not a silent append.
    let dup = ImportedIssue {
        rank: Some(rank::encode(10)),
        ..imported(Uuid::now_v7(), 4, story, todo)
    };
    assert!(
        import::insert_issue(
            &mut tx,
            &app.state.config.secret_key,
            &app.state.events,
            project,
            dup
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();
    let mut tx = app.db().begin().await.unwrap();
    let bad = ImportedIssue {
        labels: vec!["has space".into()],
        ..imported(Uuid::now_v7(), 5, story, todo)
    };
    assert!(
        import::insert_issue(
            &mut tx,
            &app.state.config.secret_key,
            &app.state.events,
            project,
            bad
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();

    // Exactly what was imported: no seeded types or statuses, original ids.
    let types = app
        .get("/api/v1/projects/OLD/issue-types")
        .token(&owner)
        .send()
        .await;
    assert_eq!(types.json.as_array().unwrap().len(), 2);
    assert_eq!(types.json[0]["id"], epic.to_string());
    let wf = app
        .get("/api/v1/projects/OLD/workflow")
        .token(&owner)
        .send()
        .await;
    assert_eq!(wf.json["statuses"].as_array().unwrap().len(), 2);
    assert_eq!(wf.json["restricted"], true);
    let story_issue = app.get("/api/v1/issues/OLD-2").token(&owner).send().await;
    assert_eq!(story_issue.json["parent"]["key"], "OLD-1");
    assert_eq!(
        app.get("/api/v1/projects/OLD")
            .token(&owner)
            .send()
            .await
            .json["my_role"],
        "admin"
    );
    assert_eq!(issue(&app, &owner, "OLD", "next").await["key"], "OLD-4");
}
