// SPDX-License-Identifier: MPL-2.0

//! Assembles the HTTP application: API, health probes, static UI, and the
//! cross-cutting middleware stack.

use std::time::Duration;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use tower::ServiceBuilder;
use tower_http::{
    compression::CompressionLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
    trace::TraceLayer,
};

use crate::{
    api, bodies, connections::Upload, coord::jobs::JobRegistry, error::ApiError, state::AppState,
};

/// Bytes of a request, on routes without a limit of their own: the longest
/// description of an issue, every character escaped as a pair of `\uXXXX`, fits.
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// Background job handlers, by kind. Features register theirs here.
pub fn job_registry() -> JobRegistry {
    #[allow(unused_mut)]
    let mut reg = JobRegistry::default();
    // JOB HANDLERS (one per line): reg.register("kind", feature::handler);
    crate::portability::register_jobs(&mut reg);
    // One email of a kind at a time, so a provider that hangs holds at most two
    // workers of a pod (of four, unless configured). Not one lane for both:
    // warnings can be many, and someone who was just invited is waiting.
    reg.register(crate::invitations::JOB, crate::invitations::run_job)
        .register(crate::token_warnings::JOB, crate::token_warnings::run_job)
        .limit(&[crate::invitations::JOB], 1)
        .limit(&[crate::token_warnings::JOB], 1);
    reg.register(
        crate::attachments::CLEANUP_JOB,
        crate::attachments::run_cleanup_job,
    );
    // The converter's own limit holds for all pods (`previews::claim`). This one
    // keeps workers free for other jobs.
    reg.register(
        crate::attachments::previews::JOB,
        crate::attachments::previews::run_job,
    )
    .limit(&[crate::attachments::previews::JOB], 2);
    reg.register(crate::notifications::JOB, crate::notifications::run_job);
    reg.register(crate::pages::trash::JOB, crate::pages::trash::run_job);
    reg
}

/// Content-Security-Policy for everything we serve. The UI is same-origin
/// only: no inline scripts, no third-party code. The browser reads a string as
/// HTML, or as the address of a script, only from one of the policies named here
/// (docs/ARCHITECTURE.md, "Trusted Types"). Keep them in step with the UI:
/// `ui/src/trustedTypes.test.js` compares them.
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob: https:; font-src 'self' data:; connect-src 'self'; \
frame-ancestors 'none'; base-uri 'self'; form-action 'self'; object-src 'none'; \
require-trusted-types-for 'script'; trusted-types svelte-trusted-html dompurify ProseMirrorClipboard \
oxidocket-markdown oxidocket-markup oxidocket-parse oxidocket-workers";

pub fn build(state: &AppState) -> Router {
    let dispatch = crate::mcp::Dispatch::default();
    dispatch.set(assemble(state, None));
    assemble(state, Some(dispatch))
}

fn assemble(state: &AppState, mcp: Option<crate::mcp::Dispatch>) -> Router {
    let (api_router, openapi) = api::router().split_for_parts();
    // Shared by all who ask for it.
    let openapi_json = Bytes::from(serde_json::to_vec(&openapi).unwrap_or_default());

    let base = mcp.map_or_else(Router::new, crate::mcp::router);
    let mut app = base
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .route(
            "/api/v1/openapi.json",
            get(
                move || async move { ([(header::CONTENT_TYPE, "application/json")], openapi_json) },
            ),
        )
        .merge(api_router)
        .route("/api", get(api_not_found))
        .route(
            "/api/{*rest}",
            get(api_not_found)
                .post(api_not_found)
                .put(api_not_found)
                .patch(api_not_found)
                .delete(api_not_found),
        )
        .with_state(state.clone());

    if let Some(dir) = &state.config.ui_dir {
        // SPA: real files are served as-is; any other path gets index.html.
        let index = dir.join("index.html");
        let ui = Router::new()
            .fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)))
            .layer(axum::middleware::from_fn(ui_cache_control));
        app = app.fallback_service(ui);
    }

    let security_headers = ServiceBuilder::new()
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ));

    app.layer(
        ServiceBuilder::new()
            .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
            .layer(TraceLayer::new_for_http().make_span_with(request_span))
            .layer(PropagateRequestIdLayer::new(REQUEST_ID))
            .layer(security_headers)
            .layer(axum::middleware::from_fn(api_cache_control))
            .layer(CompressionLayer::new())
            .layer(axum::middleware::from_fn(crate::connections::measure))
            // Inside compression, so it reads (and replaces) uncompressed bodies.
            .layer(axum::middleware::from_fn(crate::error::problem_json_errors))
            .layer(axum::middleware::from_fn(request_timeout))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(axum::middleware::from_fn_with_state(
                bodies::Places::default(),
                bodies::limit,
            ))
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                crate::admin::maintenance::guard,
            )),
    )
    // Outermost, so timeouts and other middleware responses are counted too.
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        crate::metrics::track,
    ))
}

/// How long a request may take: 60 seconds; archive and attachment uploads,
/// which stream large bodies, get `OXIDOCKET_UPLOAD_TIMEOUT_SECS` (default 15
/// minutes), and an archive that says it is large (`size`) gets more.
fn time_limit(method: &axum::http::Method, path: &str, size: u64) -> Duration {
    match Upload::of(method, path) {
        Some(Upload::Archive) => crate::portability::archive_timeout(size),
        Some(Upload::File) => crate::portability::upload_timeout(),
        None => Duration::from_secs(60),
    }
}

/// Cut off a request after its [`time_limit`].
async fn request_timeout(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let size = req.headers().get(header::CONTENT_LENGTH);
    let size = size.and_then(|v| v.to_str().ok()?.parse().ok());
    let limit = time_limit(req.method(), req.uri().path(), size.unwrap_or(0));
    tokio::time::timeout(limit, next.run(req))
        .await
        .unwrap_or_else(|_| {
            (
                StatusCode::REQUEST_TIMEOUT,
                format!("the request took longer than {} seconds", limit.as_secs()),
            )
                .into_response()
        })
}

/// Cache policy for the static UI. Vite content-hashes everything under
/// `assets/`, so those files can be cached forever; documents and unhashed
/// files (index.html, theme-boot.js, icons) revalidate so deploys apply at
/// once. An `assets/` miss falls back to index.html and must not be pinned.
async fn ui_cache_control(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let hashed = req.uri().path().starts_with("/assets/");
    let mut res = next.run(req).await;
    let is_html = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"));
    let ok = res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED;
    if ok && !res.headers().contains_key(header::CACHE_CONTROL) {
        let policy = if hashed && !is_html {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    }
    res
}

/// Cache policy for the API. Responses depend on the caller's cookie or
/// token, so by default nothing is stored (`no-store`). A response with an
/// `ETag` may be kept privately and revalidated (`private, no-cache`), so
/// conditional requests keep working. Handlers that set `Cache-Control`
/// themselves (archive downloads, SSO pages) keep theirs. Every API response
/// varies by credentials.
async fn api_cache_control(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if !req.uri().path().starts_with("/api/") {
        return next.run(req).await;
    }
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    if !headers.contains_key(header::CACHE_CONTROL) {
        let policy = if headers.contains_key(header::ETAG) {
            "private, no-cache"
        } else {
            "no-store"
        };
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    }
    headers.append(
        header::VARY,
        HeaderValue::from_static("Cookie, Authorization"),
    );
    res
}

async fn api_not_found() -> ApiError {
    ApiError::not_found("endpoint")
}

/// Readiness: can we reach the database? Kubernetes stops routing to us if not.
async fn readyz(State(state): State<AppState>) -> impl IntoResponse {
    let ping = sqlx::query("SELECT 1").execute(&state.db);
    match tokio::time::timeout(crate::db::PROBE_TIMEOUT, ping).await {
        Ok(Ok(_)) => (StatusCode::OK, "ready"),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "readiness check failed");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable")
        }
        Err(_) => {
            tracing::warn!("readiness check timed out");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable")
        }
    }
}

/// The path as it may be logged: a username in `/users/{id or username}` is
/// personal data, so anything there that is not an id becomes `:username`,
/// and in `/projects/{key, id or ~name}` what is not a key or an id `:name`.
/// The address of a page (served to a browser that opens it) holds the titles
/// of private pages, and that of a personal space also a username.
fn loggable_path(path: &str) -> std::borrow::Cow<'_, str> {
    if path.starts_with("/u/") {
        return "/u/:path".into();
    }
    if let Some((project, page)) = path
        .strip_prefix("/projects/")
        .and_then(|rest| rest.split_once("/pages/"))
        && !page.is_empty()
    {
        let project = if is_key(project) { project } else { ":name" };
        return format!("/projects/{project}/pages/:path").into();
    }
    let named = [
        ("/api/v1/users/", ":username"),
        ("/api/v1/spaces/", ":name"),
        ("/api/v1/projects/", ":name"),
        ("/projects/", ":name"),
    ];
    let Some((prefix, mask, rest)) = named
        .iter()
        .find_map(|(prefix, mask)| Some((prefix, mask, path.strip_prefix(prefix)?)))
    else {
        return path.into();
    };
    let (first, tail) = rest.split_once('/').map_or((rest, ""), |(a, b)| (a, b));
    let known =
        first.parse::<uuid::Uuid>().is_ok() || (prefix.ends_with("/projects/") && is_key(first));
    if first.is_empty() || known {
        return path.into();
    }
    if tail.is_empty() {
        format!("{prefix}{mask}").into()
    } else {
        format!("{prefix}{mask}/{tail}").into()
    }
}

/// Written like a project key, in any case. `~ada` and `%7Eada` are not.
fn is_key(ident: &str) -> bool {
    ident
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Request span with the path only: query strings can carry OAuth codes,
/// SSO tickets and other secrets that must never reach the logs.
fn request_span(req: &axum::http::Request<axum::body::Body>) -> tracing::Span {
    let request_id = req
        .headers()
        .get(&REQUEST_ID)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    tracing::info_span!(
        "request",
        method = %req.method(),
        path = %loggable_path(req.uri().path()),
        request_id = %request_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_get_more_time_than_other_requests() {
        use axum::http::Method;
        let upload = crate::portability::upload_timeout();
        assert!(upload > Duration::from_secs(60));
        for (method, path, limit) in [
            (Method::POST, "/api/v1/projects/OXI/attachments", upload),
            (Method::POST, "/api/v1/projects/import", upload),
            (
                Method::GET,
                "/api/v1/projects/OXI/attachments/usage",
                Duration::from_secs(60),
            ),
        ] {
            assert_eq!(time_limit(&method, path, 0), limit, "{path}");
        }
        // As much as an archive can be, at 2 MiB in a second, and not more.
        let large = time_limit(&Method::POST, "/api/v1/projects/import", u64::MAX);
        assert_eq!(large, upload + Duration::from_secs(8192));
        let file = time_limit(&Method::POST, "/api/v1/projects/OXI/attachments", u64::MAX);
        assert_eq!(file, upload);
    }

    #[test]
    fn usernames_do_not_reach_the_logs() {
        assert_eq!(
            loggable_path("/api/v1/users/alice"),
            "/api/v1/users/:username"
        );
        assert_eq!(
            loggable_path("/api/v1/users/alice/tokens"),
            "/api/v1/users/:username/tokens"
        );
        let id = uuid::Uuid::now_v7();
        let path = format!("/api/v1/users/{id}/tokens");
        assert_eq!(loggable_path(&path), path);
        assert_eq!(loggable_path("/api/v1/users"), "/api/v1/users");
        assert_eq!(
            loggable_path("/api/v1/spaces/alice"),
            "/api/v1/spaces/:name"
        );
        assert_eq!(
            loggable_path("/api/v1/projects/OXI"),
            "/api/v1/projects/OXI"
        );
        for (path, logged) in [
            (
                "/api/v1/projects/~ada/pages",
                "/api/v1/projects/:name/pages",
            ),
            (
                "/api/v1/projects/%7Eada/pages/top",
                "/api/v1/projects/:name/pages/top",
            ),
            ("/projects/~ada/pages/plan", "/projects/:name/pages/:path"),
            ("/projects/~ada", "/projects/:name"),
        ] {
            assert_eq!(loggable_path(path), logged);
        }
        let path = format!("/api/v1/projects/{id}/pages");
        assert_eq!(loggable_path(&path), path);
    }

    #[test]
    fn titles_of_pages_do_not_reach_the_logs() {
        for (path, logged) in [
            (
                "/projects/OXI/pages/layoffs/plan-k7m2qx9a",
                "/projects/OXI/pages/:path",
            ),
            ("/u/ada/diary-k7m2qx9a", "/u/:path"),
            ("/u/ada", "/u/:path"),
            ("/p/k7m2qx9a", "/p/k7m2qx9a"),
            ("/projects/OXI/pages", "/projects/OXI/pages"),
            (
                "/api/v1/projects/OXI/pages/trash",
                "/api/v1/projects/OXI/pages/trash",
            ),
        ] {
            assert_eq!(loggable_path(path), logged);
        }
    }

    #[test]
    fn request_spans_never_record_query_strings() {
        // A subscriber is needed for span metadata to be recorded.
        let _guard = tracing::subscriber::set_default(tracing_subscriber::registry());
        let req = axum::http::Request::builder()
            .uri("/api/v1/auth/oidc/x/callback?code=SECRET&state=S")
            .body(axum::body::Body::empty())
            .unwrap();
        let span = request_span(&req);
        let fields: Vec<String> = span
            .metadata()
            .map(|m| m.fields().iter().map(|f| f.name().to_owned()).collect())
            .unwrap_or_default();
        assert!(fields.contains(&"path".to_owned()));
        assert!(!fields.iter().any(|f| f == "uri" || f == "query"));
    }
}
