// SPDX-License-Identifier: MPL-2.0

//! Comments, issue links and watchers.

mod common;
mod work_support;

use common::TestApp;
use serde_json::json;
use sqlx::PgPool;
use work_support::{add_member, assert_invalid, issue, team};

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn comments_are_edited_by_their_author_or_an_admin(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "COM").await;
    let carol = app.user("carol").await;
    add_member(&app, "COM", &t.admin, &carol, "member").await;
    issue(&app, &t.admin, "COM", "talk").await;
    let path = "/api/v1/issues/COM-1/comments";

    app.post(path)
        .token(&t.viewer)
        .json(json!({ "body": "hi" }))
        .send()
        .await
        .assert_status(403);
    app.post(path)
        .token(&t.outsider)
        .json(json!({ "body": "hi" }))
        .send()
        .await
        .assert_status(404);
    assert_invalid(
        &app.post(path)
            .token(&t.member)
            .json(json!({ "body": "  " }))
            .send()
            .await,
        "body",
    );

    let res = app
        .post(path)
        .token(&t.member)
        .json(json!({ "body": "**First**" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["author"]["username"], "com_member");
    assert_eq!(res.json["body"], "**First**");
    assert_eq!(res.json["edited"], false);
    let id = res.json["id"].as_str().unwrap().to_owned();
    let one = format!("{path}/{id}");

    // Commenting makes you a watcher.
    let w = app
        .get("/api/v1/issues/COM-1/watchers")
        .token(&t.member)
        .send()
        .await;
    assert!(
        w.json
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["username"] == "com_member")
    );

    // Other members cannot edit or delete; the author and admins can.
    app.patch(&one)
        .token(&carol)
        .json(json!({ "body": "hijack" }))
        .send()
        .await
        .assert_status(403);
    app.delete(&one)
        .token(&carol)
        .send()
        .await
        .assert_status(403);
    let res = app
        .patch(&one)
        .token(&t.member)
        .json(json!({ "body": "First (edited)" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["edited"], true);
    app.patch(&one)
        .token(&t.admin)
        .json(json!({ "body": "moderated" }))
        .send()
        .await
        .assert_status(200);

    let list = app.get(path).token(&t.viewer).send().await;
    list.assert_status(200);
    assert_eq!(list.json["items"][0]["body"], "moderated");

    // A comment id from another issue is 404 here.
    issue(&app, &t.admin, "COM", "other").await;
    app.patch(&format!("/api/v1/issues/COM-2/comments/{id}"))
        .token(&t.admin)
        .json(json!({ "body": "x" }))
        .send()
        .await
        .assert_status(404);

    app.delete(&one)
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    app.delete(&one)
        .token(&t.admin)
        .send()
        .await
        .assert_status(404);
    let list = app.get(path).token(&t.viewer).send().await;
    assert_eq!(list.json["items"], json!([]));

    // The admin's edit and delete of someone else's comment are audited.
    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE target_type = 'comment' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    assert_eq!(
        audited,
        ["comment.moderate_update", "comment.moderate_delete"]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn links_are_shown_from_both_sides(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "LNK").await;
    for s in ["api", "ui", "dup"] {
        issue(&app, &t.member, "LNK", s).await;
    }
    let path = "/api/v1/issues/LNK-1/links";

    let res = app
        .post(path)
        .token(&t.member)
        .json(json!({ "kind": "blocks", "issue": "LNK-2" }))
        .send()
        .await;
    res.assert_status(201);
    assert_eq!(res.json["kind"], "blocks");
    assert_eq!(res.json["issue"]["key"], "LNK-2");
    assert_eq!(res.json["issue"]["status"]["name"], "To Do");
    let blocks_id = res.json["id"].as_str().unwrap().to_owned();
    app.post("/api/v1/issues/LNK-3/links")
        .token(&t.member)
        .json(json!({ "kind": "duplicates", "issue": "LNK-1" }))
        .send()
        .await
        .assert_status(201);
    app.post(path)
        .token(&t.member)
        .json(json!({ "kind": "relates_to", "issue": "LNK-3" }))
        .send()
        .await
        .assert_status(201);

    // Duplicates and symmetric "relates" pairs are rejected.
    app.post(path)
        .token(&t.member)
        .json(json!({ "kind": "blocks", "issue": "LNK-2" }))
        .send()
        .await
        .assert_status(409);
    app.post("/api/v1/issues/LNK-3/links")
        .token(&t.member)
        .json(json!({ "kind": "relates_to", "issue": "LNK-1" }))
        .send()
        .await
        .assert_status(409);
    assert_invalid(
        &app.post(path)
            .token(&t.member)
            .json(json!({ "kind": "blocks", "issue": "LNK-1" }))
            .send()
            .await,
        "issue",
    );
    assert_invalid(
        &app.post(path)
            .token(&t.member)
            .json(json!({ "kind": "causes", "issue": "LNK-2" }))
            .send()
            .await,
        "kind",
    );
    app.post(path)
        .token(&t.viewer)
        .json(json!({ "kind": "blocks", "issue": "LNK-3" }))
        .send()
        .await
        .assert_status(403);

    let mine = app.get(path).token(&t.viewer).send().await;
    let kinds: Vec<(String, String)> = mine
        .json
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["kind"].as_str().unwrap().to_owned(),
                l["issue"]["key"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("blocks", "LNK-2"),
            ("is_duplicated_by", "LNK-3"),
            ("relates_to", "LNK-3")
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    let theirs = app
        .get("/api/v1/issues/LNK-2/links")
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(theirs.json[0]["kind"], "is_blocked_by");
    assert_eq!(theirs.json[0]["issue"]["key"], "LNK-1");

    // Links are in both issues' history.
    let activity = app
        .get("/api/v1/issues/LNK-2/activity")
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(activity.json["items"][1]["field"], "links");
    assert_eq!(
        activity.json["items"][1]["new"],
        json!({ "kind": "is_blocked_by", "issue": "LNK-1", "issue_id": theirs.json[0]["issue"]["id"] })
    );

    // Delete from either side.
    app.delete(&format!("/api/v1/issues/LNK-2/links/{blocks_id}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    assert_eq!(
        app.get("/api/v1/issues/LNK-2/links")
            .token(&t.viewer)
            .send()
            .await
            .json,
        json!([])
    );
    app.delete(&format!("/api/v1/issues/LNK-2/links/{blocks_id}"))
        .token(&t.member)
        .send()
        .await
        .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn cross_project_links_respect_visibility(pool: PgPool) {
    let app = TestApp::new(pool);
    let a = team(&app, "AAA").await;
    let b = team(&app, "BBB").await;
    issue(&app, &a.admin, "AAA", "here").await;
    issue(&app, &b.admin, "BBB", "there").await;

    // Linking to an issue you cannot see looks like linking to nothing.
    let res = app
        .post("/api/v1/issues/AAA-1/links")
        .token(&a.admin)
        .json(json!({ "kind": "relates_to", "issue": "BBB-1" }))
        .send()
        .await;
    assert_invalid(&res, "issue");

    // Someone in both projects links them.
    add_member(&app, "BBB", &b.admin, &a.member, "viewer").await;
    app.post("/api/v1/issues/AAA-1/links")
        .token(&a.member)
        .json(json!({ "kind": "blocks", "issue": "BBB-1" }))
        .send()
        .await
        .assert_status(201);

    // People who cannot see BBB do not see the link at all.
    let res = app
        .get("/api/v1/issues/AAA-1/links")
        .token(&a.admin)
        .send()
        .await;
    assert_eq!(res.json, json!([]));
    let res = app
        .get("/api/v1/issues/AAA-1/links")
        .token(&a.member)
        .send()
        .await;
    assert_eq!(res.json[0]["issue"]["key"], "BBB-1");

    // Nor in the activity feed, nor in AAA's events.
    let fields = |v: &serde_json::Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["field"].as_str().unwrap_or("").to_owned())
            .collect()
    };
    let hidden = app
        .get("/api/v1/issues/AAA-1/activity")
        .token(&a.admin)
        .send()
        .await;
    assert!(
        !fields(&hidden.json).contains(&"links".to_owned()),
        "{}",
        hidden.text()
    );
    assert!(!hidden.text().contains("BBB"));
    let shown = app
        .get("/api/v1/issues/AAA-1/activity")
        .token(&a.member)
        .send()
        .await;
    assert!(shown.text().contains("BBB-1"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn watchers(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "WAT").await;
    issue(&app, &t.admin, "WAT", "watch me").await;
    let path = "/api/v1/issues/WAT-1/watchers";
    let names = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    };

    assert_eq!(
        names(&app.get(path).token(&t.viewer).send().await.json),
        ["wat_admin"]
    );
    // Viewers may watch (themselves).
    let res = app.post(path).token(&t.viewer).json(json!({})).send().await;
    res.assert_status(200);
    assert_eq!(
        names(&res.json),
        ["WAT_ADMIN", "WAT_VIEWER"].map(str::to_lowercase)
    );
    // Idempotent.
    app.post(path)
        .token(&t.viewer)
        .json(json!({}))
        .send()
        .await
        .assert_status(200);
    // Adding others requires Member, and they must be able to see the project.
    app.post(path)
        .token(&t.viewer)
        .json(json!({ "user_id": t.member.id }))
        .send()
        .await
        .assert_status(403);
    assert_invalid(
        &app.post(path)
            .token(&t.member)
            .json(json!({ "user_id": t.outsider.id }))
            .send()
            .await,
        "user_id",
    );
    app.post(path)
        .token(&t.member)
        .json(json!({ "user_id": t.member.id }))
        .send()
        .await
        .assert_status(200);
    app.post(path)
        .token(&t.outsider)
        .json(json!({}))
        .send()
        .await
        .assert_status(404);

    app.delete(&format!("{path}/{}", t.member.id))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(403);
    app.delete(&format!("{path}/{}", t.viewer.id))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(204);
    app.delete(&format!("{path}/{}", t.admin.id))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
    assert_eq!(
        names(&app.get(path).token(&t.viewer).send().await.json),
        ["wat_member"]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn mutual_blocks_and_watching_archived_projects_are_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "MUT").await;
    issue(&app, &t.member, "MUT", "a").await;
    issue(&app, &t.member, "MUT", "b").await;
    let link = |from: &str, kind: &str, to: &str| {
        app.post(&format!("/api/v1/issues/{from}/links"))
            .token(&t.member)
            .json(json!({ "kind": kind, "issue": to }))
            .send()
    };
    link("MUT-1", "blocks", "MUT-2").await.assert_status(201);
    link("MUT-2", "blocks", "MUT-1").await.assert_status(409);
    link("MUT-1", "is_blocked_by", "MUT-2")
        .await
        .assert_status(409);

    app.delete("/api/v1/projects/MUT")
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    let path = "/api/v1/issues/MUT-1/watchers";
    app.post(path)
        .token(&t.viewer)
        .json(json!({}))
        .send()
        .await
        .assert_status(409);
    // Unwatching is still possible.
    app.delete(&format!("{path}/{}", t.member.id))
        .token(&t.member)
        .send()
        .await
        .assert_status(204);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_opposite_blocks_links_cannot_both_win(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RAC").await;
    for n in 0..20 {
        issue(&app, &t.member, "RAC", &format!("i{n}")).await;
    }
    for pair in 0..10 {
        let (a, b) = (
            format!("RAC-{}", pair * 2 + 1),
            format!("RAC-{}", pair * 2 + 2),
        );
        let one = app
            .post(&format!("/api/v1/issues/{a}/links"))
            .token(&t.member)
            .json(json!({ "kind": "blocks", "issue": b }))
            .send();
        let two = app
            .post(&format!("/api/v1/issues/{b}/links"))
            .token(&t.member)
            .json(json!({ "kind": "blocks", "issue": a }))
            .send();
        let (one, two) = tokio::join!(one, two);
        let mut codes = [one.status.as_u16(), two.status.as_u16()];
        codes.sort_unstable();
        assert_eq!(codes, [201, 409], "pair {pair}");
    }
}
