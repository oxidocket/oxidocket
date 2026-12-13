// SPDX-License-Identifier: MPL-2.0

//! Timings at 100,000 issues and 300,000 comments, about a tenth of them
//! holding one to three email addresses (see `crate::pi`), for the report:
//!
//! ```sh
//! PI_BENCH_MODE=tokenised cargo test --release --test pi_bench -- --ignored --nocapture
//! PI_BENCH_MODE=plain     cargo test --release --test pi_bench -- --ignored --nocapture
//! ```
//!
//! `plain` stores the addresses in the text as before the feature (so does
//! the build before it: this file runs there with the `PI-BEGIN` blocks
//! removed); `tokenised` stores references and sealed values.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::time::Instant;

use common::TestApp;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const ISSUES: i32 = 100_000;
const COMMENTS_PER_ISSUE: i32 = 3;

async fn timed(label: &str, mut run: impl AsyncFnMut()) {
    let t = Instant::now();
    run().await;
    let cold = t.elapsed();
    let mut runs = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        run().await;
        runs.push(t.elapsed());
    }
    // The last run is the sixth on its connection: the plan is a cached
    // generic one by then (a restricted search runs a generic plan always).
    println!(
        "BENCH {label}: first {cold:?}, best of 5 {:?}, last {:?}",
        runs.iter().min().unwrap(),
        runs.last().unwrap()
    );
}

/// The address written in every item that has addresses (a tenth of them):
/// a popular address, as a shared mailbox is.
const POPULAR: &str = "popular@bench.example";

/// The popular address and one to three others for item `n`.
fn addresses(n: usize) -> String {
    std::iter::once(POPULAR.to_owned())
        .chain((0..=(n / 10) % 3).map(|k| format!("bench{n}x{k}@bench.example")))
        .collect::<Vec<_>>()
        .join(" and ")
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
#[ignore = "benchmark"]
async fn bench_free_text_at_scale(pool: PgPool) {
    let tokenised = std::env::var("PI_BENCH_MODE").is_ok_and(|m| m == "tokenised");
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    app.post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "BNCH", "name": "Bench", "visibility": "internal" }))
        .send()
        .await
        .assert_status(201);
    // A project the member below cannot see: searches of a caller who cannot see
    // every project run without bitmap scans and with generic plans.
    app.post("/api/v1/projects")
        .token(&root)
        .json(json!({ "key": "OTHR", "name": "Hidden", "visibility": "private" }))
        .send()
        .await
        .assert_status(201);
    let member = app.user("benchmember").await;
    app.post("/api/v1/projects/BNCH/members")
        .token(&root)
        .json(json!({ "user_id": member.id, "role": "member" }))
        .send()
        .await
        .assert_status(201);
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
    // Three comments per issue in all.
    sqlx::query("DELETE FROM comments")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
         SELECT gen_random_uuid(), i.id, i.reporter_id,
                'Comment ' || g.n || ' on the ' || i.summary || ': seen again on staging.',
                now() - make_interval(secs => g.n * 60 + (i.number % 3000)), now()
           FROM issues i CROSS JOIN generate_series(1, $1::int) AS g(n)",
    )
    .bind(COMMENTS_PER_ISSUE)
    .execute(&pool)
    .await
    .unwrap();
    // One issue with fifty comments, ten of them with addresses.
    let detail: (Uuid, String) =
        sqlx::query_as("SELECT id, 'BNCH-' || number FROM issues ORDER BY number LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
         SELECT gen_random_uuid(), $1, (SELECT id FROM users LIMIT 1), 'Detail comment ' || g.n,
                now() + make_interval(secs => g.n), now()
           FROM generate_series(1, 50) AS g(n)",
    )
    .bind(detail.0)
    .execute(&pool)
    .await
    .unwrap();

    // About a tenth of the issues and comments get one to three addresses.
    let issue_rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, summary, description FROM (
             SELECT id, summary, description, row_number() OVER (ORDER BY id) AS n FROM issues) x
          WHERE n % 10 = 0 OR id = $1",
    )
    .bind(detail.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    let comment_rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT id, issue_id, body FROM (
             SELECT id, issue_id, body, row_number() OVER (ORDER BY id) AS n FROM comments) x
          WHERE n % 10 = 0 OR issue_id = $1",
    )
    .bind(detail.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    let started = Instant::now();
    let key = &app.state.config.secret_key;
    let mut conn = pool.acquire().await.unwrap();
    for (c, chunk) in issue_rows.chunks(5_000).enumerate() {
        let ids: Vec<Uuid> = chunk.iter().map(|r| r.0).collect();
        let mut summaries: Vec<String> = chunk.iter().map(|r| r.1.clone()).collect();
        let mut descriptions: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{} Contact {}.", r.2, addresses(c * 5_000 + i)))
            .collect();
        // PI-BEGIN
        if tokenised {
            let mut slots: Vec<oxidocket::pi::Slot<'_>> = Vec::new();
            for (column, texts) in [
                ("summary", &mut summaries),
                ("description", &mut descriptions),
            ] {
                for (id, text) in ids.iter().zip(texts.iter_mut()) {
                    slots.push(oxidocket::pi::Slot {
                        owner: oxidocket::pi::Owner::new("issues", id, column),
                        scope: oxidocket::pi::Scope::Issue(*id),
                        text,
                    });
                }
            }
            oxidocket::pi::tokenise_new_batch(&mut conn, key, &mut slots)
                .await
                .unwrap();
        }
        // PI-END
        sqlx::query(
            "UPDATE issues i SET summary = u.s, description = u.d
               FROM unnest($1::uuid[], $2::text[], $3::text[]) AS u(id, s, d) WHERE i.id = u.id",
        )
        .bind(&ids)
        .bind(&summaries)
        .bind(&descriptions)
        .execute(&pool)
        .await
        .unwrap();
    }
    for (c, chunk) in comment_rows.chunks(5_000).enumerate() {
        let ids: Vec<Uuid> = chunk.iter().map(|r| r.0).collect();
        let mut bodies: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{} Write to {}.", r.2, addresses(c * 5_000 + i)))
            .collect();
        // PI-BEGIN
        if tokenised {
            let mut slots: Vec<oxidocket::pi::Slot<'_>> = ids
                .iter()
                .zip(chunk.iter().map(|r| r.1))
                .zip(bodies.iter_mut())
                .map(|((id, issue), text)| oxidocket::pi::Slot {
                    owner: oxidocket::pi::Owner::new("comments", id, "body"),
                    scope: oxidocket::pi::Scope::Issue(issue),
                    text,
                })
                .collect();
            oxidocket::pi::tokenise_new_batch(&mut conn, key, &mut slots)
                .await
                .unwrap();
        }
        // PI-END
        sqlx::query(
            "UPDATE comments c SET body = u.b
               FROM unnest($1::uuid[], $2::text[]) AS u(id, b) WHERE c.id = u.id",
        )
        .bind(&ids)
        .bind(&bodies)
        .execute(&pool)
        .await
        .unwrap();
    }
    drop(conn);
    sqlx::raw_sql("VACUUM ANALYZE issues; VACUUM ANALYZE comments;")
        .execute(&pool)
        .await
        .ok();
    println!(
        "BENCH mode {}: seeded {ISSUES} issues, {} comments, {} issues and {} comments with addresses in {:?}",
        if tokenised { "tokenised" } else { "plain" },
        ISSUES * COMMENTS_PER_ISSUE + 50,
        issue_rows.len(),
        comment_rows.len(),
        started.elapsed()
    );

    let (id, key_text) = (detail.0, detail.1);
    // Quick search looks at the most recently updated issues for descriptions:
    // make the issue holding this address one of them.
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_rows[0].0)
        .execute(&pool)
        .await
        .unwrap();
    let find_issue = "bench0x0@bench.example".to_owned();
    if tokenised {
        // Forty thousand more values of the popular address, in the project the
        // member cannot see: they must not slow the member's searches.
        let bidx = oxidocket::pi::detect::blind_index(key, "email", POPULAR).unwrap();
        sqlx::query(
        "INSERT INTO pi_values (id, kind, owner_table, owner_id, owner_column, value_ct, value_bidx, project_id)
         SELECT gen_random_uuid(), 'email', 'issues', gen_random_uuid()::text, 'description',
                '\\x00'::bytea, $1, (SELECT id FROM projects WHERE key = 'OTHR')
           FROM generate_series(1, 40000)",
    )
    .bind(bidx.to_vec())
    .execute(&pool)
    .await
    .unwrap();
        sqlx::raw_sql("ANALYZE pi_values; ANALYZE pi_value_aliases;")
            .execute(&pool)
            .await
            .unwrap();
    }
    timed("issue list page (50, with descriptions)", async || {
        app.get("/api/v1/projects/BNCH/issues?limit=50&include=description")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("issue list page (50, without descriptions)", async || {
        app.get("/api/v1/projects/BNCH/issues?limit=50")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("issue detail", async || {
        app.get(&format!("/api/v1/issues/{id}"))
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("comments of an issue (50)", async || {
        app.get(&format!("/api/v1/issues/{key_text}/comments?limit=50"))
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("issue activity (50 comments)", async || {
        app.get(&format!("/api/v1/issues/{key_text}/activity?limit=50"))
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    timed("quick search, a word", async || {
        app.get("/api/v1/search?q=sidebar")
            .token(&root)
            .send()
            .await
            .assert_status(200);
    })
    .await;
    // Every address search, as an administrator (sees every project) and as a
    // member (restricted), for an address a tenth of the issues mention, one
    // that one issue mentions, and one nothing mentions.
    for (who, user) in [("admin", &root), ("member", &member)] {
        for (what, address, present) in [
            ("popular address", POPULAR, true),
            ("rare address", "bench0x0@bench.example", true),
            ("absent address", "nobody@bench.example", false),
        ] {
            let expect = |res: &common::TestResponse, items: &str| {
                // (The rare address is written in one issue, which the member may
                // not see: nothing is asserted for it.)
                if tokenised && (who == "admin" || what != "rare address") {
                    let found = res.json[items].as_array().is_some_and(|a| !a.is_empty());
                    assert_eq!(found, present, "{who} {what}: {}", res.text());
                }
            };
            timed(&format!("{who}: quick search, {what}"), async || {
                let res = app
                    .get(&format!("/api/v1/search?q={address}"))
                    .token(user)
                    .send()
                    .await;
                res.assert_status(200);
                expect(&res, "issues");
            })
            .await;
            timed(&format!("{who}: OQL text ~, {what}"), async || {
                let res = app
                    .get(&format!(
                        "/api/v1/search/issues?oql=text%20~%20%22{address}%22&limit=50"
                    ))
                    .token(user)
                    .send()
                    .await;
                res.assert_status(200);
                expect(&res, "items");
                if tokenised && present && address == POPULAR {
                    assert!(!res.json["total"].is_null(), "{who}: the total timed out");
                }
            })
            .await;
            timed(&format!("{who}: project list q, {what}"), async || {
                let res = app
                    .get(&format!(
                        "/api/v1/projects/BNCH/issues?q={address}&limit=50"
                    ))
                    .token(user)
                    .send()
                    .await;
                res.assert_status(200);
                // (The list is of one project; the issue with the rare address is not
                // necessarily in it.)
                if address != "bench0x0@bench.example" {
                    expect(&res, "items");
                }
            })
            .await;
        }
    }
    timed("OQL comment ~ an address", async || {
        let res = app
            .get(&format!(
                "/api/v1/search/issues?oql=comment%20~%20%22{find_issue}%22&limit=50"
            ))
            .token(&root)
            .send()
            .await;
        res.assert_status(200);
        // Plain mode keeps addresses in the text, which address searches no
        // longer look at: only the tokenised data answers them.
        assert!(
            !tokenised || !res.json["items"].as_array().unwrap().is_empty(),
            "{}",
            res.text()
        );
    })
    .await;

    // An export of the whole project.
    let t = Instant::now();
    let res = app
        .post("/api/v1/projects/BNCH/export")
        .token(&root)
        .send()
        .await;
    res.assert_status(202);
    while oxidocket::coord::jobs::run_once(&app.state, "bench")
        .await
        .unwrap()
    {}
    println!(
        "BENCH export of the project (100,000 issues, 300,000 comments): {:?}",
        t.elapsed()
    );
}
