//! Maintenance mode: while it is on, API writes from anyone but an
//! administrator (with the `admin` scope, for API tokens) get `503` with a problem body and `Retry-After`. Reads keep
//! working, and the sign-in flows under `/auth/` (except signup) stay open
//! so an administrator can always get in to switch it off.
//!
//! The middleware also notes requests that carry `X-Forwarded-For`, which the
//! doctor uses to spot a missing `OXIDOCKET_TRUSTED_PROXY_HOPS`.

use axum::{
    Json,
    extract::{OptionalFromRequestParts, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::Utc;

use super::settings::{self, Maintenance};
use crate::{
    auth::{AuthUser, is_safe},
    error::Problem,
    state::AppState,
};

/// `Retry-After` when no end time is set.
pub const DEFAULT_RETRY_AFTER_SECS: i64 = 300;
const DEFAULT_MESSAGE: &str =
    "OxiDocket is undergoing maintenance. Changes are paused; you can keep reading.";

/// Sign-in and sign-out stay open; creating accounts does not.
pub fn is_exempt(path: &str) -> bool {
    path.starts_with("/api/v1/auth/") && path != "/api/v1/auth/signup"
}

/// Seconds until the expected end, clamped to 30 s .. 1 day.
pub fn retry_after(m: &Maintenance) -> i64 {
    m.expected_end_at.map_or(DEFAULT_RETRY_AFTER_SECS, |end| {
        (end - Utc::now()).num_seconds().clamp(30, 86_400)
    })
}

fn unavailable(m: &Maintenance) -> Response {
    let body = Problem {
        kind: "maintenance".into(),
        title: "Service Unavailable".into(),
        status: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
        detail: Some(m.message.clone().unwrap_or_else(|| DEFAULT_MESSAGE.into())),
        errors: None,
    };
    let mut res = (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    headers.insert(header::RETRY_AFTER, HeaderValue::from(retry_after(m)));
    res
}

pub async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if req.headers().contains_key("x-forwarded-for") {
        state.instance.note_forwarded_for();
    }
    let path = req.uri().path();
    if is_safe(req.method()) || !path.starts_with("/api/") || is_exempt(path) {
        return next.run(req).await;
    }
    let maintenance = match settings::current(&state).await {
        Ok(s) if s.settings.maintenance.enabled => s.settings.maintenance.clone(),
        Ok(_) => return next.run(req).await,
        Err(e) => {
            // Fail open: a settings hiccup must not take the API down.
            tracing::warn!(error = %e, "maintenance check could not read settings");
            return next.run(req).await;
        }
    };
    let (mut parts, body) = req.into_parts();
    // Caches the user in the request extensions, so handlers do not
    // authenticate a second time.
    let caller =
        <AuthUser as OptionalFromRequestParts<AppState>>::from_request_parts(&mut parts, &state)
            .await;
    // The same test as `AdminUser`: an administrator, and for API tokens the
    // `admin` scope.
    if matches!(caller, Ok(Some(ref u)) if u.is_admin && u.has_scope("admin")) {
        return next.run(Request::from_parts(parts, body)).await;
    }
    unavailable(&maintenance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exemptions_and_retry_after() {
        assert!(is_exempt("/api/v1/auth/login"));
        assert!(is_exempt("/api/v1/auth/ldap/x/login"));
        assert!(!is_exempt("/api/v1/auth/signup"));
        assert!(!is_exempt("/api/v1/users"));

        let mut m = Maintenance::default();
        assert_eq!(retry_after(&m), DEFAULT_RETRY_AFTER_SECS);
        m.expected_end_at = Some(Utc::now() + chrono::Duration::minutes(10));
        assert!((590..=600).contains(&retry_after(&m)));
        m.expected_end_at = Some(Utc::now() - chrono::Duration::minutes(10));
        assert_eq!(retry_after(&m), 30);
    }
}
