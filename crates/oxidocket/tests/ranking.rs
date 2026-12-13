// SPDX-License-Identifier: MPL-2.0

//! Ranks stay fixed-width and bounded however issues are moved, and string
//! order is list order.

mod common;
mod work_support;

use common::TestApp;
use oxidocket::work::rank;
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{issue, keys, listen, team};

fn ranks(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| i["rank"].as_str().expect("rank").to_owned())
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn alternating_moves_into_one_gap_stay_bounded(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "RNK").await;
    for s in ["a", "x", "y", "b"] {
        issue(&app, &t.member, "RNK", s).await;
    }
    // The validator's repro: thousands of alternating moves made numeric ranks
    // grow by a digit each time. Now every rank stays 12 characters.
    for n in 0..400 {
        let mover = if n % 2 == 0 { "RNK-2" } else { "RNK-3" };
        let res = app
            .post(&format!("/api/v1/issues/{mover}/rank"))
            .token(&t.member)
            .json(json!({ "after": "RNK-1" }))
            .send()
            .await;
        res.assert_status(200);
        assert_eq!(res.json["rank"].as_str().unwrap().len(), rank::WIDTH);
    }
    let list = app
        .get("/api/v1/projects/RNK/issues")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(keys(&list.json), ["RNK-1", "RNK-3", "RNK-2", "RNK-4"]);
    let r = ranks(&list.json);
    let mut sorted = r.clone();
    sorted.sort();
    assert_eq!(r, sorted, "plain string order is list order");
    assert!(r.iter().all(|x| rank::is_valid(x)));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn full_gaps_respace_only_the_neighbours(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "REB").await;
    for s in ["a", "b", "c"] {
        issue(&app, &t.member, "REB", s).await;
    }
    // Squeeze REB-1 and REB-2 next to each other: no rank fits between them.
    for (n, r) in [(1, 5u64), (2, 6), (3, 7)] {
        sqlx::query("UPDATE issues SET rank = $1 WHERE number = $2")
            .bind(rank::encode(r))
            .bind(n)
            .execute(app.db())
            .await
            .unwrap();
    }
    let mut rx = app.state.events.subscribe();
    let res = app
        .post("/api/v1/issues/REB-3/rank")
        .token(&t.member)
        .json(json!({ "after": "REB-1" }))
        .send()
        .await;
    res.assert_status(200);
    let list = app
        .get("/api/v1/projects/REB/issues")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(keys(&list.json), ["REB-1", "REB-3", "REB-2"]);

    let mut kinds = Vec::new();
    while let Ok(Ok(ev)) =
        tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await
    {
        if ev.topic == format!("project:{}", t.id()) {
            if ev.kind == "issues.reranked" {
                // Only the respaced neighbours are listed, with their new ranks.
                let ranks = ev.data["ranks"].as_array().unwrap();
                assert_eq!(ranks.len(), 2, "{}", ev.data);
                assert!(
                    ranks
                        .iter()
                        .all(|r| rank::is_valid(r["rank"].as_str().unwrap()))
                );
            }
            kinds.push(ev.kind);
        }
    }
    assert_eq!(kinds, ["issues.reranked", "issue.ranked"]);

    // Creating after a squeezed maximum rebalances too.
    sqlx::query("UPDATE issues SET rank = $1 WHERE number = 2")
        .bind(rank::encode(rank::SPACE - 1))
        .execute(app.db())
        .await
        .unwrap();
    let d = issue(&app, &t.member, "REB", "d").await;
    let list = app
        .get("/api/v1/projects/REB/issues")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(keys(&list.json).last().unwrap(), d["key"].as_str().unwrap());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_patch_can_change_status_and_position_in_one_event(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let t = team(&app, "DRG").await;
    for s in ["a", "b", "c"] {
        issue(&app, &t.member, "DRG", s).await;
    }
    let done = work_support::status_id(&app, &t.admin, "DRG", "Done").await;
    let mut rx = app.state.events.subscribe();
    let res = app
        .patch("/api/v1/issues/DRG-3")
        .token(&t.member)
        .json(json!({ "status_id": done, "rank": { "before": "DRG-1" } }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["status"]["name"], "Done");
    let list = app
        .get("/api/v1/projects/DRG/issues")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(keys(&list.json), ["DRG-3", "DRG-1", "DRG-2"]);

    let mut events = Vec::new();
    while let Ok(Ok(ev)) =
        tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await
    {
        if ev.topic == format!("project:{}", t.id()) {
            events.push(ev);
        }
    }
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "issue.updated");
    assert_eq!(events[0].data["fields"], json!(["status", "rank"]));

    // Rank placement is validated like any field, and atomically.
    let res = app
        .patch("/api/v1/issues/DRG-2")
        .token(&t.member)
        .json(json!({ "summary": "changed", "rank": { "after": "DRG-99" } }))
        .send()
        .await;
    work_support::assert_invalid(&res, "rank.after");
    let two = app
        .get("/api/v1/issues/DRG-2")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(two.json["summary"], "b");
    let res = app
        .post("/api/v1/projects/DRG/issues/bulk-update")
        .token(&t.member)
        .json(json!({ "issues": ["DRG-1"], "changes": { "rank": { "before": "DRG-2" } } }))
        .send()
        .await;
    work_support::assert_invalid(&res, "changes.rank");
}
