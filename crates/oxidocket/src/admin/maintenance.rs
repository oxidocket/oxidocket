// SPDX-License-Identifier: MPL-2.0

//! Maintenance mode: while it is on, API writes from anyone but an
//! administrator (whoever `AdminUser` accepts) get `503` with a
//! problem body and `Retry-After`. Reads keep working.
//!
//! Writes that stay open for everyone (see [`is_exempt`]):
//! * everything under `/api/v1/auth/` that creates no account (see
//!   [`CREATES_ACCOUNT`]): signing in and out, so an administrator can always
//!   get in to switch it off;
//! * `PUT /api/v1/me/preferences`: personal UI preferences such as the theme;
//! * reads that use `POST` (long queries), declared by their owners in
//!   [`crate::search::READ_ONLY_POSTS`].
//!
//! The middleware also notes requests that carry `X-Forwarded-For`, which the
//! doctor uses to spot a missing `OXIDOCKET_TRUSTED_PROXY_HOPS`.

use axum::{
    Json,
    extract::{FromRequestParts, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::Utc;

use super::settings::{self, Maintenance};
use crate::{
    auth::{AdminUser, is_safe},
    error::Problem,
    state::AppState,
};

/// `Retry-After` when no end time is set.
pub const DEFAULT_RETRY_AFTER_SECS: i64 = 300;
const DEFAULT_MESSAGE: &str =
    "OxiDocket is undergoing maintenance. Changes are paused; you can keep reading";

/// The anonymous operations that create an account. They wait like any other
/// change; an invitation stays usable meanwhile.
const CREATES_ACCOUNT: [&str; 2] = ["/api/v1/auth/signup", "/api/v1/auth/invitations/accept"];

/// Writes that maintenance mode never blocks (see the module docs).
pub fn is_exempt(method: &Method, path: &str) -> bool {
    (path.starts_with("/api/v1/auth/") && !CREATES_ACCOUNT.contains(&path))
        || (method == Method::PUT && path == "/api/v1/me/preferences")
        || (method == Method::POST && crate::search::READ_ONLY_POSTS.contains(&path))
}

/// Seconds until the expected end, clamped to 30 s .. 1 day.
pub fn retry_after(m: &Maintenance) -> i64 {
    m.expected_end_at.map_or(DEFAULT_RETRY_AFTER_SECS, |end| {
        (end - Utc::now()).num_seconds().clamp(30, 86_400)
    })
}

/// The administrator's message (or a default) and when to try again, joined
/// as sentences: "Upgrading the database. Try again in about 5 minutes."
pub fn detail(m: &Maintenance) -> String {
    let message = m.message.as_deref().unwrap_or(DEFAULT_MESSAGE).trim();
    let minutes = (retry_after(m) + 59) / 60;
    let retry = if minutes == 1 {
        "Try again in about a minute.".to_owned()
    } else {
        format!("Try again in about {minutes} minutes.")
    };
    let sep = if message.ends_with(['.', '!', '?']) {
        " "
    } else {
        ". "
    };
    format!("{message}{sep}{retry}")
}

fn unavailable(m: &Maintenance) -> Response {
    let body = Problem {
        kind: "maintenance".into(),
        title: "Service Unavailable".into(),
        status: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
        detail: Some(detail(m)),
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
    if is_safe(req.method()) || !path.starts_with("/api/") || is_exempt(req.method(), path) {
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
    if AdminUser::from_request_parts(&mut parts, &state)
        .await
        .is_ok()
    {
        return next.run(Request::from_parts(parts, body)).await;
    }
    unavailable(&maintenance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exemptions_and_retry_after() {
        assert!(is_exempt(&Method::POST, "/api/v1/auth/login"));
        assert!(is_exempt(&Method::POST, "/api/v1/auth/ldap/x/login"));
        assert!(!is_exempt(&Method::POST, "/api/v1/auth/signup"));
        assert!(!is_exempt(&Method::POST, "/api/v1/auth/invitations/accept"));
        assert!(is_exempt(&Method::POST, "/api/v1/auth/invitations/lookup"));
        assert!(!is_exempt(&Method::POST, "/api/v1/users"));
        assert!(is_exempt(&Method::PUT, "/api/v1/me/preferences"));
        assert!(!is_exempt(&Method::PATCH, "/api/v1/me"));
        assert!(is_exempt(&Method::POST, "/api/v1/search/issues"));
        assert!(!is_exempt(&Method::POST, "/api/v1/filters"));

        let mut m = Maintenance::default();
        assert_eq!(retry_after(&m), DEFAULT_RETRY_AFTER_SECS);
        m.expected_end_at = Some(Utc::now() + chrono::Duration::minutes(10));
        assert!((590..=600).contains(&retry_after(&m)));
        m.expected_end_at = Some(Utc::now() - chrono::Duration::minutes(10));
        assert_eq!(retry_after(&m), 30);
    }

    #[test]
    fn details_join_message_and_retry_as_sentences() {
        let mut m = Maintenance {
            message: Some("Upgrading the database".into()),
            ..Maintenance::default()
        };
        assert_eq!(
            detail(&m),
            "Upgrading the database. Try again in about 5 minutes."
        );
        m.message = Some("Back soon!  ".into());
        assert_eq!(detail(&m), "Back soon! Try again in about 5 minutes.");
        m.message = Some("Done at 6.".into());
        m.expected_end_at = Some(Utc::now() + chrono::Duration::seconds(20));
        assert_eq!(detail(&m), "Done at 6. Try again in about a minute.");
        m.message = None;
        assert!(detail(&m).starts_with("OxiDocket is undergoing maintenance."));
        assert!(!detail(&m).contains(".."));
    }
}
