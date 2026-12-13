// SPDX-License-Identifier: MPL-2.0

//! Timings at 50,000 users and 100,000 issues, for the report and the docs:
//! `cargo test --release --test pii_bench -- --ignored --nocapture`
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::time::{Duration, Instant};

use common::TestApp;
use oxidocket::users::name;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const USERS: usize = 50_000;
const ISSUES: i32 = 100_000;
const MEMBERS: usize = 2_000;

/// Resident memory of this process in MB (macOS and Linux `ps`).
fn rss_mb() -> f64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .unwrap_or(0.0)
        / 1024.0
}

async fn timed(label: &str, mut run: impl AsyncFnMut()) {
    let t = Instant::now();
    run().await;
    let cold = t.elapsed();
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let t = Instant::now();
        run().await;
        best = best.min(t.elapsed());
    }
    println!("BENCH {label}: first {cold:?}, best of 5 {best:?}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
#[ignore = "benchmark"]
async fn bench_names_at_scale(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let key = &app.state.config.secret_key;
    let root = app.admin("root").await;
    let hash = oxidocket::auth::password::hash("password123!".into())
        .await
        .unwrap();
    let (mut ids, mut ucts, mut ubidx, mut dcts) = (vec![], vec![], vec![], vec![]);
    for i in 0..USERS {
        let id = Uuid::now_v7();
        let (username, display) = (format!("user{i}"), format!("Person {i} Surname{}", i % 97));
        let sealed = name::seal(key, id, &username, &display, None);
        ids.push(id);
        ucts.push(sealed.username.ct);
        ubidx.push(sealed.username.bidx);
        dcts.push(sealed.display_name);
    }
    sqlx::query(
        "INSERT INTO users (id, username_ct, username_bidx, display_name_ct, password_hash)
         SELECT i, c, b, d, $5 FROM unnest($1::uuid[], $2::bytea[], $3::bytea[], $4::bytea[]) AS t(i, c, b, d)",
    )
    .bind(&ids)
    .bind(&ucts)
    .bind(&ubidx)
    .bind(&dcts)
    .bind(&hash)
    .execute(&pool)
    .await
    .unwrap();
    app.post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "BNCH", "name": "Bench", "visibility": "internal" }))
        .send()
        .await
        .assert_status(201);
    sqlx::query(
        "INSERT INTO project_members (project_id, user_id, role)
         SELECT (SELECT id FROM projects WHERE key = 'BNCH'), u, 'member' FROM unnest($1::uuid[]) AS t(u)
         ON CONFLICT DO NOTHING",
    )
    .bind(&ids[..MEMBERS])
    .execute(&pool)
    .await
    .unwrap();
    for statement in include_str!("fixtures/search_seed.sql").split("-- split") {
        let statement = statement.trim();
        if statement.starts_with("VACUUM") {
            sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
                .execute(&pool)
                .await
                .unwrap();
        } else {
            sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
                .bind(ISSUES)
                .execute(&pool)
                .await
                .unwrap();
        }
    }
    println!("BENCH seeded {USERS} users, {ISSUES} issues");

    let before = rss_mb();
    app.get("/api/v1/users?q=zz&limit=5")
        .token(&root)
        .send()
        .await
        .assert_status(200);
    println!(
        "BENCH RSS: {before:.0} MB before the directory, {:.0} MB with it loaded (50,000 users)",
        rss_mb()
    );
    // What a busy instance does: admins rename people, others mention them.
    let who = app
        .get("/api/v1/users?q=user1&limit=1")
        .token(&root)
        .send()
        .await;
    let edited = who.json["items"][0]["id"].as_str().unwrap().to_owned();
    for round in 1..=200 {
        if round % 50 == 0 {
            println!(
                "BENCH RSS after {round} edits and mentions: {:.0} MB",
                rss_mb()
            );
        }
        app.patch(&format!("/api/v1/users/{edited}"))
            .token(&root)
            .json(json!({ "display_name": format!("Edited {round}") }))
            .send()
            .await
            .assert_status(200);
        app.get("/api/v1/projects/BNCH/mentionable?q=user4&limit=10")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    }
    // The worst case: the whole directory read again, over and over.
    for round in 1..=80 {
        if round % 40 == 0 {
            println!("BENCH RSS after {round} full rescans: {:.0} MB", rss_mb());
        }
        app.state.directory.invalidate();
        app.get("/api/v1/users?q=zz&limit=5")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    }
    timed("GET /users?q=surname5 (admin)", async || {
        app.get("/api/v1/users?q=surname5&limit=50")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed(
        "GET /users?q=al (short fragment, ~half the users)",
        async || {
            app.get("/api/v1/users?q=al&limit=50")
                .token(&root)
                .send()
                .await
                .assert_status(200);
        },
    )
    .await;
    timed("GET /users?is_active=true&limit=50", async || {
        app.get("/api/v1/users?is_active=true&limit=50")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("GET /users?limit=50 (no q)", async || {
        app.get("/api/v1/users?limit=50")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("autocomplete @user4", async || {
        app.get("/api/v1/projects/BNCH/mentionable?q=user4&limit=10")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("OQL ORDER BY assignee, 50 per page", async || {
        app.post("/api/v1/search/issues")
            .token(&root)
            .json(json!({ "oql": "ORDER BY assignee", "limit": 50 }))
            .send()
            .await
            .assert_status(200);
    })
    .await;
    // A small project next to the big one: its search must not pay for every user.
    app.post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "SMAL", "name": "Small", "visibility": "internal" }))
        .send()
        .await
        .assert_status(201);
    for n in 0..10 {
        app.post("/api/v1/projects/SMAL/issues")
            .token(&root)
            .json(json!({ "summary": format!("small {n}"), "assignee_id": root.id }))
            .send()
            .await
            .assert_status(201);
    }
    timed("OQL ORDER BY assignee, a 10-issue project", async || {
        app.post("/api/v1/search/issues")
            .token(&root)
            .json(json!({ "oql": "project = SMAL ORDER BY assignee", "limit": 50 }))
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("OQL a 10-issue project, ORDER BY priority", async || {
        app.post("/api/v1/search/issues")
            .token(&root)
            .json(json!({ "oql": "project = SMAL ORDER BY priority", "limit": 50 }))
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("OQL ORDER BY assignee, a few results", async || {
        app.post("/api/v1/search/issues")
            .token(&root)
            .json(json!({ "oql": "assignee = USER4242 ORDER BY assignee", "limit": 50 }))
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("OQL assignee filter only (no sort by person)", async || {
        app.post("/api/v1/search/issues")
            .token(&root)
            .json(json!({ "oql": "assignee = USER4242 ORDER BY priority", "limit": 50 }))
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("login (argon2 included)", async || {
        app.post("/api/v1/auth/login")
            .header("x-requested-with", "oxidocket")
            .json(json!({ "username": "USER4242", "password": "password123!" }))
            .send()
            .await
            .assert_status(200);
    })
    .await;
}
