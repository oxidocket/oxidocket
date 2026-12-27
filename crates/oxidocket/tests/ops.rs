// SPDX-License-Identifier: MPL-2.0

//! Operational endpoints: Prometheus metrics (served on a separate listener)
//! and the container healthcheck probe.

mod common;

use common::TestApp;
use oxidocket::{app, config::Config, coord::jobs, healthcheck, metrics, state::AppState};
use serde_json::json;
use sqlx::PgPool;

/// The metrics listener's router, driven through the shared test harness.
fn metrics_app(state: &AppState) -> TestApp {
    TestApp {
        state: state.clone(),
        router: metrics::router(state),
    }
}

async fn scrape(app: &TestApp) -> String {
    let res = metrics_app(&app.state).get("/metrics").send().await;
    res.assert_status(200);
    assert!(
        res.header("content-type")
            .expect("content-type")
            .starts_with("application/openmetrics-text"),
    );
    res.text()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn requests_are_counted_by_matched_route(pool: PgPool) {
    let app = TestApp::new(pool);
    app.get("/healthz").send().await.assert_status(200);
    app.get("/healthz").send().await.assert_status(200);
    app.get("/api/v1/jobs/0190d1b2-0000-7000-8000-000000000000")
        .send()
        .await;
    app.get("/api/v1/definitely/not/here").send().await;

    let body = scrape(&app).await;
    assert!(
        body.contains(
            r#"oxidocket_http_requests_total{method="GET",route="/healthz",status="200"} 2"#
        ),
        "{body}"
    );
    // Path parameters are reported by their template, never their value.
    assert!(body.contains(r#"route="/api/v1/jobs/{id}""#), "{body}");
    assert!(!body.contains("0190d1b2"), "{body}");
    assert!(!body.contains("definitely"), "{body}");
    assert!(
        body.contains(
            r#"oxidocket_http_request_duration_seconds_count{method="GET",route="/healthz"} 2"#
        ),
        "{body}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unmatched_paths_share_one_label(pool: PgPool) {
    let app = TestApp::new(pool);
    app.get("/no-such-page-1").send().await;
    app.get("/no-such-page-2").send().await;
    let body = scrape(&app).await;
    assert!(
        body.contains(
            r#"oxidocket_http_requests_total{method="GET",route="<unmatched>",status="404"} 2"#
        ),
        "{body}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn reports_pool_and_job_queue_depth(pool: PgPool) {
    let app = TestApp::new(pool);
    jobs::enqueue(app.db(), "noop", json!({}), None)
        .await
        .unwrap();
    jobs::enqueue(app.db(), "noop", json!({}), None)
        .await
        .unwrap();

    let body = scrape(&app).await;
    assert!(
        body.contains(r#"oxidocket_jobs{status="queued"} 2"#),
        "{body}"
    );
    assert!(
        body.contains(r#"oxidocket_jobs{status="running"} 0"#),
        "{body}"
    );
    assert!(
        body.contains("oxidocket_jobs_oldest_queued_age_seconds "),
        "{body}"
    );
    assert!(
        body.contains("oxidocket_db_pool_max_connections 5"),
        "{body}"
    );
    assert!(
        body.contains(r#"oxidocket_db_pool_connections{state="idle"}"#),
        "{body}"
    );
    assert!(body.contains("oxidocket_db_up 1"), "{body}");
    assert!(body.contains("oxidocket_build_info{version="), "{body}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn metrics_are_not_on_the_public_router(pool: PgPool) {
    let app = TestApp::new(pool);
    app.get("/metrics").send().await.assert_status(404);
    app.get("/api/v1/metrics").send().await.assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn metrics_token_is_enforced_when_configured(pool: PgPool) {
    let config = Config {
        metrics_token: Some("s3cret-scrape-token".into()),
        ..Config::for_tests("postgres://unused")
    };
    let ops = metrics_app(&AppState::new(pool, config));

    ops.get("/metrics").send().await.assert_status(401);
    ops.get("/metrics")
        .header("authorization", "Bearer wrong")
        .send()
        .await
        .assert_status(401);
    let ok = ops
        .get("/metrics")
        .header("authorization", "Bearer s3cret-scrape-token")
        .send()
        .await;
    ok.assert_status(200);
    assert!(ok.text().contains("oxidocket_db_up"));
    // The auth scheme is case-insensitive (RFC 9110); other schemes are refused.
    ops.get("/metrics")
        .header("authorization", "bearer s3cret-scrape-token")
        .send()
        .await
        .assert_status(200);
    ops.get("/metrics")
        .header("authorization", "Basic s3cret-scrape-token")
        .send()
        .await
        .assert_status(401);
}

/// State over a one-connection pool whose only connection is held, so every
/// query waits; keep the returned connection alive for the test's duration.
async fn stuck_state(pool: &PgPool) -> (AppState, sqlx::pool::PoolConnection<sqlx::Postgres>) {
    let stuck = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("pool");
    let held = stuck.acquire().await.expect("connection");
    (
        AppState::new(stuck, Config::for_tests("postgres://unused")),
        held,
    )
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn probes_report_db_down_quickly_when_the_pool_is_stuck(pool: PgPool) {
    let (state, _held) = stuck_state(&pool).await;
    let started = std::time::Instant::now();

    let res = metrics_app(&state).get("/metrics").send().await;
    res.assert_status(200);
    assert!(res.text().contains("oxidocket_db_up 0"), "{}", res.text());

    let app = TestApp {
        router: app::build(&state),
        state,
    };
    app.get("/readyz").send().await.assert_status(503);
    assert!(started.elapsed() < std::time::Duration::from_secs(8));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn startup_migrations_tolerate_a_newer_schema(pool: PgPool) {
    // A newer release applied a migration this binary does not know (rollback).
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (99999999, 'from a newer release', true, '\\x00', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        oxidocket::db::MIGRATOR.run(&pool).await.is_err(),
        "the strict migrator refuses unknown versions"
    );
    oxidocket::db::migrate(&pool)
        .await
        .expect("serve/migrate ignore versions from a newer release");
}

/// Generous bound for steps that are fast normally but slow under load;
/// these tests synchronize on events, never on sleeps.
///
/// Flake history: this test failed intermittently for two reasons.
/// 1. A real race, now fixed in `jobs::run_once`. A worker that had already
///    passed its shutdown check could still claim a job enqueued after
///    shutdown began. See `a_claim_racing_shutdown_releases_the_job`.
/// 2. An environmental cause. sqlx names each per-test database after the
///    test path, so two checkouts running this suite at once against the same
///    Postgres collide on `CREATE DATABASE _sqlx_test_…`; this one panics
///    inside sqlx's harness before the test runs. Use a private server:
///    `ruby scripts/test_db.rb up`.
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn workers_finish_in_flight_jobs_and_claim_nothing_after_shutdown(pool: PgPool) {
    use std::sync::Arc;
    use tokio::sync::Notify;

    // The handler reports that it started, then holds the job until released,
    // so "in flight during shutdown" is guaranteed rather than timed.
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let mut state = AppState::new(pool.clone(), Config::for_tests("postgres://unused"));
    let mut registry = jobs::JobRegistry::default();
    let (s, r) = (started.clone(), release.clone());
    registry.register("held", move |_state, _job| {
        let (s, r) = (s.clone(), r.clone());
        async move {
            s.notify_one();
            r.notified().await;
            Ok(json!({"done": true}))
        }
    });
    state.jobs = Arc::new(registry);

    let in_flight = jobs::enqueue(&pool, "held", json!({}), None).await.unwrap();
    let workers = jobs::spawn_workers(&state, 2);
    tokio::time::timeout(DEADLINE, started.notified())
        .await
        .expect("a worker picks up the job");

    state.shutdown.begin();
    let later = jobs::enqueue(&pool, "held", json!({}), None).await.unwrap();
    release.notify_one();
    tokio::time::timeout(DEADLINE, jobs::drain(workers))
        .await
        .expect("workers stop after shutdown");

    // drain() returns only after each worker recorded its job's outcome.
    let in_flight = jobs::get(&pool, in_flight).await.unwrap().unwrap();
    assert_eq!(in_flight.status, "succeeded", "in-flight job finishes");
    let later = jobs::get(&pool, later).await.unwrap().unwrap();
    assert_eq!(later.status, "queued", "no job starts after shutdown");
    assert_eq!(later.attempts, 0, "an unstarted job keeps its attempts");
}

/// Jobs that never end take half of the workers at most, if one person caused
/// them all. Everyone else's still run.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn one_person_does_not_get_all_workers(pool: PgPool) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    };
    use tokio::sync::Semaphore;

    let mut state = AppState::new(pool.clone(), Config::for_tests("postgres://unused"));
    let mut config = Config::for_tests("postgres://unused");
    config.workers = 4;
    state.config = Arc::new(config);
    let (stuck, release) = (Arc::new(AtomicUsize::new(0)), Arc::new(Semaphore::new(0)));
    let mut registry = jobs::JobRegistry::default();
    let (n, r) = (stuck.clone(), release.clone());
    registry.register("held", move |_state, job| {
        let (n, r) = (n.clone(), r.clone());
        async move {
            if job.payload["hold"] == true {
                n.fetch_add(1, SeqCst);
                r.acquire().await?.forget();
            }
            Ok(json!({}))
        }
    });
    state.jobs = Arc::new(registry);
    let one = uuid::Uuid::now_v7();
    for _ in 0..8 {
        jobs::enqueue_unnamed(&pool, "held", json!({ "hold": true }), one)
            .await
            .unwrap();
    }
    let workers = jobs::spawn_workers(&state, 4);
    let done = async |n: i64| {
        let count = || {
            sqlx::query_scalar("SELECT count(*) FROM jobs WHERE status = 'succeeded'")
                .fetch_one(&pool)
        };
        tokio::time::timeout(DEADLINE, async {
            while count().await.unwrap_or(0) < n {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("they run");
    };
    // Both places are taken before anyone else has a job.
    tokio::time::timeout(DEADLINE, async {
        while stuck.load(SeqCst) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("two run");
    for _ in 0..5 {
        let other = uuid::Uuid::now_v7();
        jobs::enqueue_unnamed(&pool, "held", json!({}), other)
            .await
            .unwrap();
    }
    done(5).await;
    assert_eq!(stuck.load(SeqCst), 2);
    // The places are free again after each of them.
    release.add_permits(8);
    done(13).await;
    state.shutdown.begin();
    jobs::drain(workers).await;
}

/// Regression: a worker that passed its shutdown check just before SIGTERM
/// could still claim (and run) a job afterwards. A claim that lands after
/// shutdown began must hand the job back untouched.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_claim_racing_shutdown_releases_the_job(pool: PgPool) {
    let state = AppState::new(pool.clone(), Config::for_tests("postgres://unused"));
    state.shutdown.begin();
    let id = jobs::enqueue(&pool, "anything", json!({}), None)
        .await
        .unwrap();

    assert!(!jobs::run_once(&state, "w#0").await.unwrap(), "nothing ran");
    let job = jobs::get(&pool, id).await.unwrap().unwrap();
    assert_eq!(job.status, "queued");
    assert_eq!(job.attempts, 0);
}

#[test]
fn metrics_listener_is_configurable_and_can_be_disabled() {
    assert_eq!(Config::metrics_listen_from(None).unwrap(), None);
    assert_eq!(
        Config::metrics_listen_from(Some("127.0.0.1:9100")).unwrap(),
        Some("127.0.0.1:9100".parse().unwrap())
    );
    assert_eq!(Config::metrics_listen_from(Some("off")).unwrap(), None);
    assert!(Config::metrics_listen_from(Some("nonsense")).is_err());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn healthcheck_probes_a_running_server(pool: PgPool) {
    let state = AppState::new(pool, Config::for_tests("postgres://unused"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app::build(&state)).await });

    healthcheck::probe(addr).await.expect("healthy");
    // An unspecified bind address is probed over loopback.
    let wildcard = std::net::SocketAddr::from(([0, 0, 0, 0], addr.port()));
    healthcheck::probe(wildcard).await.expect("healthy");
}

#[tokio::test]
async fn healthcheck_fails_when_nothing_listens() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    assert!(healthcheck::probe(addr).await.is_err());
}
