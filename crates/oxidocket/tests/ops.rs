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
