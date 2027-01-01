// SPDX-License-Identifier: MPL-2.0

//! `GET/PATCH /admin/settings` and the public `GET /instance`.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgExecutor;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    admin::settings::{
        self, Banner, EffectiveSignup, Errors, Lock, Maintenance, Settings, Source, Stored, Theme,
        Visibility,
    },
    api::body::{JsonBody, QueryParams},
    audit,
    auth::{
        AdminUser,
        token_policy::{self, Existing},
    },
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
    /// Only in the answer to a change with `existing_tokens`: how many API
    /// tokens got an earlier expiry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_changed: Option<i64>,
}

async fn admin_view(
    db: impl PgExecutor<'_>,
    state: &AppState,
    stored: &Stored,
) -> ApiResult<AdminSettings> {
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
        updated_by: users::get_ref(db, &state.config.secret_key, stored.updated_by).await?,
        tokens_changed: None,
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
    let stored = settings::load(&state.db, Lock::None).await?;
    Ok(respond(
        StatusCode::OK,
        stored.version,
        &admin_view(&state.db, &state, &stored).await?,
    ))
}

/// Request body of `PATCH /admin/settings`, for documentation. Every field
/// is optional; send `null` to clear `logo_url`, `banner`, `signup`,
/// `session_ttl_hours` or `max_token_lifetime_days`. `banner`, `signup` and `maintenance` are replaced whole.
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
    /// 30, 90 or 365.
    max_token_lifetime_days: Option<u32>,
    /// 1 to 1024, and not more than `max_project_attachments_mib`.
    max_attachment_mib: Option<u32>,
    /// 1 to 1048576.
    max_project_attachments_mib: Option<u32>,
    /// Needs a converter (`OXIDOCKET_CONVERTER_URL`).
    office_previews_enabled: Option<bool>,
    /// Read "Office previews" in `docs/operations.md` first.
    unsafe_previews_enabled: Option<bool>,
    /// What happens to the API tokens over the maximum lifetime. Required when
    /// the maximum gets shorter (or is set for the first time). Without a new
    /// maximum it applies the one in force, e.g. after an earlier `keep`. Not
    /// a setting: it is not stored.
    existing_tokens: Option<Existing>,
    personal_spaces_enabled: Option<bool>,
    public_access_enabled: Option<bool>,
    maintenance: Option<Maintenance>,
}

/// Take `existing_tokens` out of the patch: what to do to the tokens over the
/// maximum lifetime.
fn existing_tokens(patch: &mut Map<String, Value>) -> Result<Option<Existing>, Errors> {
    patch
        .remove("existing_tokens")
        .filter(|v| !v.is_null())
        .map(|v| Existing::parse(&v))
        .transpose()
}

/// Whether `existing` fits a change of the maximum lifetime: a tighter one
/// needs a decision, and a decision needs a maximum.
fn check_existing(
    before: Option<u32>,
    after: Option<u32>,
    existing: Option<Existing>,
) -> ApiResult<()> {
    let tighter = after.is_some_and(|a| before.is_none_or(|b| a < b));
    let problem = match existing {
        None if tighter => token_policy::CHOOSE,
        Some(_) if after.is_none() => {
            "needs a maximum: set max_token_lifetime_days as well, or leave this out"
        }
        _ => return Ok(()),
    };
    Err(ApiError::invalid("existing_tokens", problem))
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
        (status = 503, body = Problem,
         description = "The settings are being changed or restored (`overloaded`): try again",
         headers(("Retry-After" = i64, description = "Seconds to wait"))),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn update_settings(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    JsonBody(mut patch): JsonBody<Map<String, Value>>,
) -> ApiResult<Response> {
    let expected = expected_version(&headers, &mut patch)?;
    let existing = existing_tokens(&mut patch);
    let mut tx = state.db.begin().await?;
    // The row lock serialises edits, so the version check cannot race.
    let before = settings::hold(&mut tx, Lock::Update, state.config.settings_wait).await?;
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
            current: admin_view(&state.db, &state, &before).await?,
        };
        let mut res = respond(StatusCode::CONFLICT, before.version, &conflict);
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        return Ok(res);
    }
    let (next, existing) = match (before.settings.patched(&patch), existing) {
        (Ok(next), Ok(existing)) => {
            check_existing(
                before.settings.max_token_lifetime_days,
                next.max_token_lifetime_days,
                existing,
            )?;
            (next, existing)
        }
        // Every mistake is reported together.
        (Err(ApiError::Validation(mut errors)), Err(more)) => {
            errors.extend(more);
            return Err(ApiError::Validation(errors));
        }
        (Err(e), _) => return Err(e),
        (_, Err(errors)) => return Err(ApiError::Validation(errors)),
    };
    let mut changes = before.settings.diff(&next);
    // Re-saving a key whose stored value was unusable repairs it, even when
    // the new value equals the default it was falling back to.
    let repaired = next.to_map();
    for key in before.problems.keys().filter(|k| patch.contains_key(*k)) {
        changes.entry(key.clone()).or_insert_with(|| {
            json!({ "before": "(unreadable)", "after": repaired.get(key).cloned().unwrap_or(Value::Null) })
        });
    }
    if changes.is_empty() && existing.is_none() {
        tx.rollback().await?;
        return Ok(respond(
            StatusCode::OK,
            before.version,
            &admin_view(&state.db, &state, &before).await?,
        ));
    }
    let actor = admin.actor();
    let mut tokens_changed = None;
    let mut of_tokens = None;
    // Before the settings are saved: that marks what notifications people may
    // see again, and those locks come after the people and their tokens.
    if let (Some(action), Some(max)) = (existing, next.max_token_lifetime_days) {
        let count = token_policy::apply(&mut tx, &state.events, max, action).await?;
        of_tokens = Some(action.audit_data(count));
        tokens_changed = Some(count);
    }
    let stored = if changes.is_empty() {
        before
    } else {
        settings::save(&mut *tx, &next, &changes, actor.user_id()).await?
    };
    let mut data = json!({ "changes": changes, "version": stored.version });
    if let Some(tokens) = of_tokens {
        data["existing_tokens"] = tokens;
    }
    audit::record(
        &mut *tx,
        actor.entry("instance.settings_update", "instance", &"settings", data),
    )
    .await?;
    if !changes.is_empty() {
        state
            .events
            .publish(&mut *tx, &settings::updated_event(stored.version))
            .await?;
    }
    let view = AdminSettings {
        tokens_changed,
        ..admin_view(&mut *tx, &state, &stored).await?
    };
    tx.commit().await?;
    // This pod sees its own change immediately; others on the event.
    let stored = state.instance.store(stored);
    Ok(respond(StatusCode::OK, stored.version, &view))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct PreviewParams {
    /// The maximum to try: 30, 90 or 365.
    max_lifetime_days: u32,
}

/// What a maximum API token lifetime would affect.
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenPolicyPreview {
    pub max_lifetime_days: u32,
    /// Working tokens that never expire, or expire later than this maximum
    /// after their creation.
    pub tokens: i64,
    /// How many people they belong to.
    pub owners: i64,
}

/// How many API tokens are over a maximum lifetime, before setting it. With
/// the maximum in force: how many an earlier `keep` or grace period left.
#[utoipa::path(
    get, path = "/admin/token-policy/preview", tag = "admin", operation_id = "previewTokenPolicy",
    params(PreviewParams),
    responses(
        (status = 200, body = TokenPolicyPreview),
        (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn preview_token_policy(
    State(state): State<AppState>,
    _admin: AdminUser,
    QueryParams(params): QueryParams<PreviewParams>,
) -> ApiResult<Json<TokenPolicyPreview>> {
    let max = params.max_lifetime_days;
    if let Some(problem) = token_policy::days_error(max) {
        return Err(ApiError::invalid("max_lifetime_days", problem));
    }
    let over = token_policy::over_limit(&state.db, max).await?;
    Ok(Json(TokenPolicyPreview {
        max_lifetime_days: max,
        tokens: over.tokens,
        owners: over.owners,
    }))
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
    /// Whether people can have a personal project.
    pub personal_spaces_enabled: bool,
    /// Whether project admins can let people read issues or pages without signing on.
    pub public_access_enabled: bool,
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
        personal_spaces_enabled: s.personal_spaces_enabled,
        public_access_enabled: s.public_access_enabled,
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
        .routes(routes!(preview_token_policy))
        .routes(routes!(get_instance))
}
