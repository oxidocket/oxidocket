// SPDX-License-Identifier: MPL-2.0

//! Prometheus metrics, exposed in the `OpenMetrics` text format.
//!
//! `/metrics` is served by its **own listener** (`OXIDOCKET_METRICS_LISTEN`),
//! never by the public router, so it is not reachable through the Ingress and
//! does not appear in the OpenAPI document. Set `OXIDOCKET_METRICS_TOKEN` to
//! also require `Authorization: Bearer <token>` on scrapes.
//!
//! * HTTP: request counts and latencies labelled by method, *matched route
//!   template* (`/api/v1/jobs/{id}`, never the raw path) and status.
//! * Database pool: open, idle and maximum connections; `oxidocket_db_up`.
//! * Job queue: jobs by status and the age of the oldest queued job. The
//!   queue is shared, so every pod reports the same numbers: aggregate with
//!   `max()`, not `sum()`.
//! * Previews: conversions of office documents by outcome, and their time.

use std::{
    sync::atomic::AtomicU64,
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::{MatchedPath, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use prometheus_client::{
    encoding::{EncodeLabelSet, text::encode},
    metrics::{
        counter::Counter,
        family::Family,
        gauge::Gauge,
        histogram::{Histogram, exponential_buckets},
        info::Info,
    },
    registry::Registry,
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use subtle::ConstantTimeEq;

use crate::coord::jobs::NO_SPACE;
use crate::state::AppState;

const CONTENT_TYPE: &str = "application/openmetrics-text; version=1.0.0; charset=utf-8";
/// Route label for requests that matched no route (keeps cardinality bounded).
const UNMATCHED: &str = "<unmatched>";

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RequestLabels {
    method: String,
    route: String,
    status: u16,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RouteLabels {
    method: String,
    route: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct StateLabel {
    state: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct StatusLabel {
    status: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct OutcomeLabel {
    outcome: &'static str,
}

type HistogramFamily = Family<RouteLabels, Histogram, fn() -> Histogram>;

/// All metrics for one process. Lives in [`AppState`].
pub struct Metrics {
    registry: Registry,
    requests: Family<RequestLabels, Counter>,
    latency: HistogramFamily,
    pool_connections: Family<StateLabel, Gauge>,
    pool_max: Gauge,
    db_up: Gauge,
    jobs: Family<StatusLabel, Gauge>,
    oldest_queued: Gauge<f64, AtomicU64>,
    conversions: Family<OutcomeLabel, Counter>,
    conversion_time: Histogram,
}

impl std::fmt::Debug for Metrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Metrics").finish_non_exhaustive()
    }
}

fn latency_histogram() -> Histogram {
    // 1ms .. ~16s
    Histogram::new(exponential_buckets(0.001, 2.0, 15))
}

impl Default for Metrics {
    fn default() -> Self {
        let mut registry = Registry::with_prefix("oxidocket");
        let requests = Family::<RequestLabels, Counter>::default();
        let latency: HistogramFamily = Family::new_with_constructor(latency_histogram);
        let pool_connections = Family::<StateLabel, Gauge>::default();
        let pool_max = Gauge::default();
        let db_up = Gauge::default();
        let jobs = Family::<StatusLabel, Gauge>::default();
        let oldest_queued = Gauge::<f64, AtomicU64>::default();
        let conversions = Family::<OutcomeLabel, Counter>::default();
        // 0.1 s .. 102 s
        let conversion_time = Histogram::new(exponential_buckets(0.1, 2.0, 11));

        registry.register(
            "build",
            "OxiDocket build information",
            Info::new(vec![("version", env!("CARGO_PKG_VERSION"))]),
        );
        registry.register(
            "http_requests",
            "HTTP requests by method, matched route and status",
            requests.clone(),
        );
        registry.register(
            "http_request_duration_seconds",
            "Time to response headers, by method and matched route",
            latency.clone(),
        );
        registry.register(
            "db_pool_connections",
            "Database pool connections by state (idle, active)",
            pool_connections.clone(),
        );
        registry.register(
            "db_pool_max_connections",
            "Configured maximum database pool size (OXIDOCKET_DB_MAX_CONNECTIONS)",
            pool_max.clone(),
        );
        registry.register(
            "db_up",
            "1 if the last scrape could query the database, else 0",
            db_up.clone(),
        );
        registry.register(
            "jobs",
            "Background jobs by status (cluster-wide; aggregate with max)",
            jobs.clone(),
        );
        registry.register(
            "jobs_oldest_queued_age_seconds",
            "Age of the oldest runnable queued job (cluster-wide), 0 if none",
            oldest_queued.clone(),
        );
        registry.register(
            "document_conversions",
            "Office documents sent to the converter by this pod, by outcome",
            conversions.clone(),
        );
        registry.register(
            "document_conversion_duration_seconds",
            "How long this pod waited for each conversion",
            conversion_time.clone(),
        );

        Self {
            registry,
            requests,
            latency,
            pool_connections,
            pool_max,
            db_up,
            jobs,
            oldest_queued,
            conversions,
            conversion_time,
        }
    }
}

impl Metrics {
    /// Count a conversion of `attachments::previews`.
    pub fn conversion(&self, outcome: &'static str, elapsed: Duration) {
        self.conversions
            .get_or_create(&OutcomeLabel { outcome })
            .inc();
        self.conversion_time.observe(elapsed.as_secs_f64());
    }

    fn observe(&self, method: &Method, route: &str, status: StatusCode, elapsed: Duration) {
        // Only standard methods become label values: bounded cardinality.
        let method = match *method {
            Method::GET
            | Method::POST
            | Method::PUT
            | Method::PATCH
            | Method::DELETE
            | Method::HEAD
            | Method::OPTIONS => method.as_str(),
            _ => "OTHER",
        };
        self.requests
            .get_or_create(&RequestLabels {
                method: method.to_owned(),
                route: route.to_owned(),
                status: status.as_u16(),
            })
            .inc();
        self.latency
            .get_or_create(&RouteLabels {
                method: method.to_owned(),
                route: route.to_owned(),
            })
            .observe(elapsed.as_secs_f64());
    }

    /// Refresh the scrape-time gauges and encode everything.
    async fn render(&self, db: &PgPool, max_connections: u32) -> String {
        let size = i64::from(db.size());
        let idle = i64::try_from(db.num_idle()).unwrap_or(i64::MAX);
        self.pool_connections
            .get_or_create(&StateLabel { state: "idle" })
            .set(idle);
        self.pool_connections
            .get_or_create(&StateLabel { state: "active" })
            .set((size - idle).max(0));
        self.pool_max.set(i64::from(max_connections));

        match tokio::time::timeout(crate::db::PROBE_TIMEOUT, queue_depth(db, true)).await {
            Ok(Ok((queued, running, oldest))) => {
                self.db_up.set(1);
                self.jobs
                    .get_or_create(&StatusLabel { status: "queued" })
                    .set(queued);
                self.jobs
                    .get_or_create(&StatusLabel { status: "running" })
                    .set(running);
                self.oldest_queued.set(oldest);
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "metrics: job queue query failed");
                self.db_up.set(0);
            }
            Err(_) => {
                tracing::warn!("metrics: job queue query timed out");
                self.db_up.set(0);
            }
        }

        let mut out = String::new();
        if let Err(e) = encode(&mut out, &self.registry) {
            tracing::error!(error = %e, "metrics: encoding failed");
        }
        out
    }
}

/// Jobs that are queued and that run, and for how many seconds the oldest waits.
/// `spaces`: with exports of personal spaces.
pub(crate) async fn queue_depth(db: &PgPool, spaces: bool) -> sqlx::Result<(i64, i64, f64)> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FILTER (WHERE status = 'queued'),
                count(*) FILTER (WHERE status = 'running'),
                COALESCE(EXTRACT(EPOCH FROM now() - min(run_at)
                         FILTER (WHERE status = 'queued' AND run_at <= now())), 0)::float8
         FROM jobs WHERE status IN ('queued', 'running') AND ($1 OR {NO_SPACE})"
    )))
    .bind(spaces)
    .fetch_one(db)
    .await
}

/// Middleware on the public router: count and time every request by its
/// matched route template.
pub async fn track(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| UNMATCHED.to_owned(), |p| p.as_str().to_owned());
    let res = next.run(req).await;
    state
        .metrics
        .observe(&method, &route, res.status(), start.elapsed());
    res
}

/// The metrics listener's router: `GET /metrics` only.
pub fn router(state: &AppState) -> Router {
    Router::new()
        .route("/metrics", get(scrape))
        .with_state(state.clone())
}

async fn scrape(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(expected) = &state.config.metrics_token
        && !bearer_matches(&headers, expected)
    {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "metrics token required",
        )
            .into_response();
    }
    let body = state
        .metrics
        .render(&state.db, state.config.db_max_connections)
        .await;
    ([(header::CONTENT_TYPE, CONTENT_TYPE)], body).into_response()
}

/// `Authorization: Bearer <token>` (scheme case-insensitive), compared in
/// constant time over fixed-length digests.
fn bearer_matches(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .is_some_and(|(_, given)| {
            let given = Sha256::digest(given.trim().as_bytes());
            let expected = Sha256::digest(expected.as_bytes());
            bool::from(given.as_slice().ct_eq(expected.as_slice()))
        })
}

/// Bind the metrics listener (if configured) and serve it in the background.
/// Binding happens up front so a bad address fails startup loudly.
pub async fn spawn_server(state: &AppState) -> anyhow::Result<()> {
    let Some(addr) = state.config.metrics_listen else {
        return Ok(());
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "metrics listening");
    let app = router(state);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(error = %e, "metrics listener stopped");
        }
    });
    Ok(())
}
