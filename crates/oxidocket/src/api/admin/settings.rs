// SPDX-License-Identifier: MPL-2.0

//! `GET/PATCH /admin/settings` and the public `GET /instance`.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    admin::settings::{
        self, Banner, EffectiveSignup, Maintenance, Settings, Source, Stored, Theme, Visibility,
    },
    audit,
    auth::AdminUser,
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    users::{self, UserRef},
};

/// Values in force after applying environment fallbacks.
#[derive(Debug, Serialize, ToSchema)]
pub struct EffectiveSettings {
    pub signup: EffectiveSignup,
    pub session_ttl_hours: u64,
    /// Where `session_ttl_hours` comes from.
    pub session_ttl_source: Source,
    /// Whether the banner is currently shown (set and not expired).
    pub banner_active: bool,
}

/// Instance settings as administrators see them.
#[derive(Debug, Serialize, ToSchema)]
pub struct AdminSettings {
    #[serde(flatten)]
    pub settings: Settings,
    pub effective: EffectiveSettings,
    /// Increments on every change; also the `ETag`.
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<UserRef>,
}

async fn admin_view(state: &AppState, stored: &Stored) -> ApiResult<AdminSettings> {
    let s = &stored.settings;
    let ttl = s.session_ttl(state.config.session_ttl);
    Ok(AdminSettings {
        effective: EffectiveSettings {
            signup: s.effective_signup(state.config.allow_signup),
            session_ttl_hours: ttl.as_secs() / 3600,
            session_ttl_source: if s.session_ttl_hours.is_some() {
                Source::Settings
            } else {
                Source::Environment
            },
            banner_active: s.active_banner().is_some(),
        },
        settings: s.clone(),
        version: stored.version,
        updated_at: stored.updated_at,
        updated_by: users::get_ref(&state.db, &state.config.secret_key, stored.updated_by).await?,
    })
}

/// `"<version>"`: the entity tag of a settings version.
fn etag(version: i64) -> HeaderValue {
    HeaderValue::from_str(&format!("\"{version}\"")).unwrap_or(HeaderValue::from_static("\"0\""))
}

pub(super) fn respond(status: StatusCode, version: i64, body: &impl Serialize) -> Response {
    let mut res = (status, Json(body)).into_response();
    res.headers_mut().insert(header::ETAG, etag(version));
    res
}

/// The version the client edited, from `If-Match: "<version>"` or the
/// body's `expected_version` (taken out of the patch). `None` means no
/// precondition: last write wins.
fn expected_version(headers: &HeaderMap, patch: &mut Map<String, Value>) -> ApiResult<Option<i64>> {
    let from_body = match patch.remove("expected_version") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_i64().ok_or_else(|| {
            ApiError::invalid(
                "expected_version",
                "must be the `version` you started editing",
            )
        })?),
    };
    Ok(if_match(headers)?.or(from_body))
}

/// The version in `If-Match: "<version>"`; `None` without the header or for `*`.
pub(super) fn if_match(headers: &HeaderMap) -> ApiResult<Option<i64>> {
    let Some(raw) = headers.get(header::IF_MATCH) else {
        return Ok(None);
    };
    let raw = raw.to_str().unwrap_or_default().trim();
    if raw == "*" {
        return Ok(None);
    }
    raw.trim_start_matches("W/")
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .and_then(|v| v.parse().ok())
        .map(Some)
        .ok_or_else(|| ApiError::bad_request("If-Match must be a settings ETag such as \"3\""))
}

/// 409 body: the problem plus the current document, so the console can show
/// what changed and let the administrator apply their edit again.
#[derive(Debug, Serialize, ToSchema)]
pub struct VersionConflict {
    #[serde(flatten)]
    pub problem: Problem,
    pub current: AdminSettings,
}

/// Instance settings, with the effective values after environment fallbacks.
#[utoipa::path(
    get, path = "/admin/settings", tag = "admin", operation_id = "getInstanceSettings",
    responses(
        (status = 200, body = AdminSettings,
         headers(("ETag" = String, description = "`\"<version>\"`; send it back as `If-Match` when saving"))),
        (status = 401, body = Problem), (status = 403, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_settings(State(state): State<AppState>, _admin: AdminUser) -> ApiResult<Response> {
    // Always read the database here: the console must never show stale values.
    let stored = settings::load(&state.db, false).await?;
    Ok(respond(
        StatusCode::OK,
        stored.version,
        &admin_view(&state, &stored).await?,
    ))
}

/// Request body of `PATCH /admin/settings`, for documentation. Every field
/// is optional; send `null` to clear `logo_url`, `banner`, `signup` or
/// `session_ttl_hours`. `banner`, `signup` and `maintenance` are replaced whole.
#[derive(ToSchema)]
#[allow(dead_code)]
pub struct SettingsPatch {
    /// Optional precondition: the `version` you started from (or `If-Match`).
    expected_version: Option<i64>,
    instance_name: Option<String>,
    logo_url: Option<String>,
    default_theme: Option<Theme>,
    banner: Option<Banner>,
    signup: Option<settings::SignupPolicy>,
    default_project_visibility: Option<Visibility>,
    session_ttl_hours: Option<u32>,
    maintenance: Option<Maintenance>,
}

/// Change instance settings. Takes effect on every pod within seconds,
/// without a restart. Every change is audited with a before/after diff.
///
/// To avoid overwriting someone else's edit, send the `ETag` from `GET` as
/// `If-Match` (or the `version` as `expected_version`): a 409 carrying the
/// current document means the settings changed in the meantime.
#[utoipa::path(
    patch, path = "/admin/settings", tag = "admin", operation_id = "updateInstanceSettings",
    request_body = SettingsPatch,
    params(("If-Match" = Option<String>, Header, description = "`\"<version>\"` from the ETag")),
    responses(
        (status = 200, body = AdminSettings, headers(("ETag" = String, description = "The new version"))),
        (status = 400, body = Problem, description = "Malformed If-Match"),
        (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 409, body = VersionConflict, description = "Changed since the expected version"),
        (status = 422, body = Problem, description = "Unknown setting or invalid value (field errors)"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn update_settings(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    Json(mut patch): Json<Map<String, Value>>,
) -> ApiResult<Response> {
    let expected = expected_version(&headers, &mut patch)?;
    let mut tx = state.db.begin().await?;
    // The row lock serialises edits, so the version check cannot race.
    let before = settings::load(&mut *tx, true).await?;
    if let Some(v) = expected
        && v != before.version
    {
        tx.rollback().await?;
        let conflict = VersionConflict {
            problem: Problem {
                kind: "version_conflict".into(),
                title: "Conflict".into(),
                status: StatusCode::CONFLICT.as_u16(),
                detail: Some(format!(
                    "the settings changed since version {v} (now {}); review `current` and apply your edit again",
                    before.version
                )),
                errors: None,
            },
            current: admin_view(&state, &before).await?,
        };
        let mut res = respond(StatusCode::CONFLICT, before.version, &conflict);
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        return Ok(res);
    }
    let next = before.settings.patched(&patch)?;
    let mut changes = before.settings.diff(&next);
    // Re-saving a key whose stored value was unusable repairs it, even when
    // the new value equals the default it was falling back to.
    let repaired = next.to_map();
    for key in before.problems.keys().filter(|k| patch.contains_key(*k)) {
        changes.entry(key.clone()).or_insert_with(|| {
            json!({ "before": "(unreadable)", "after": repaired.get(key).cloned().unwrap_or(Value::Null) })
        });
    }
    if changes.is_empty() {
        tx.rollback().await?;
        return Ok(respond(
            StatusCode::OK,
            before.version,
            &admin_view(&state, &before).await?,
        ));
    }
    let stored = settings::save(&mut *tx, &next, &changes, admin.actor().user_id()).await?;
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "instance.settings_update",
            "instance",
            &"settings",
            json!({ "changes": changes, "version": stored.version }),
        ),
    )
    .await?;
    state
        .events
        .publish(&mut *tx, &settings::updated_event(stored.version))
        .await?;
    tx.commit().await?;
    // This pod sees its own change immediately; others on the event.
    let stored = state.instance.store(stored);
    Ok(respond(
        StatusCode::OK,
        stored.version,
        &admin_view(&state, &stored).await?,
    ))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PublicMaintenance {
    pub enabled: bool,
    pub message: Option<String>,
    pub expected_end_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PublicSignup {
    pub enabled: bool,
    pub mode: settings::SignupMode,
    /// For `domains` mode: `acme.com` or `*.acme.com` entries.
    pub allowed_domains: Vec<String>,
}

/// What the login page and app shell need to brand themselves.
#[derive(Debug, Serialize, ToSchema)]
pub struct InstanceInfo {
    pub name: String,
    pub logo_url: Option<String>,
    pub default_theme: Theme,
    /// Preselect this when creating a project.
    pub default_project_visibility: Visibility,
    /// The announcement banner, unless unset or expired.
    pub banner: Option<Banner>,
    pub signup: PublicSignup,
    pub maintenance: PublicMaintenance,
}

/// Public instance branding: name, logo, banner, signup availability and
/// maintenance state. No authentication needed. Signed-on clients can
/// follow `settings.updated` on the `instance` SSE topic and refetch.
#[utoipa::path(
    get, path = "/instance", tag = "admin", operation_id = "getInstance",
    security(()),
    responses((status = 200, body = InstanceInfo))
)]
async fn get_instance(State(state): State<AppState>) -> ApiResult<Json<InstanceInfo>> {
    let stored = settings::current(&state).await?;
    let s = &stored.settings;
    let signup = s.effective_signup(state.config.allow_signup);
    Ok(Json(InstanceInfo {
        name: s.instance_name.clone(),
        logo_url: s.logo_url.clone(),
        default_theme: s.default_theme,
        default_project_visibility: s.default_project_visibility,
        banner: s.active_banner().cloned(),
        signup: PublicSignup {
            enabled: signup.enabled,
            mode: signup.mode,
            allowed_domains: signup.allowed_domains,
        },
        maintenance: PublicMaintenance {
            enabled: s.maintenance.enabled,
            message: s.maintenance.message.clone(),
            expected_end_at: s.maintenance.expected_end_at,
        },
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_settings, update_settings))
        .routes(routes!(get_instance))
}
