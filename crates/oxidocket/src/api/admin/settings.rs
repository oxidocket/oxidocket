//! `GET/PATCH /admin/settings` and the public `GET /instance`.

use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::admin_entry;
use crate::{
    admin::settings::{
        self, Banner, EffectiveSignup, Maintenance, Settings, Source, Stored, Theme, Visibility,
    },
    audit,
    auth::AdminUser,
    error::{ApiResult, Problem},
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
    /// Increments on every change.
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
        updated_by: users::get_ref(&state.db, stored.updated_by).await?,
    })
}

/// Instance settings, with the effective values after environment fallbacks.
#[utoipa::path(
    get, path = "/admin/settings", tag = "admin", operation_id = "getInstanceSettings",
    responses(
        (status = 200, body = AdminSettings),
        (status = 401, body = Problem), (status = 403, body = Problem),
    )
)]
async fn get_settings(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> ApiResult<Json<AdminSettings>> {
    // Always read the database here: the console must never show stale values.
    let stored = settings::load(&state.db, false).await?;
    Ok(Json(admin_view(&state, &stored).await?))
}

/// Request body of `PATCH /admin/settings`, for documentation. Every field
/// is optional; send `null` to clear `logo_url`, `banner`, `signup` or
/// `session_ttl_hours`. `banner`, `signup` and `maintenance` are replaced whole.
#[derive(ToSchema)]
#[allow(dead_code)]
pub struct SettingsPatch {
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
#[utoipa::path(
    patch, path = "/admin/settings", tag = "admin", operation_id = "updateInstanceSettings",
    request_body = SettingsPatch,
    responses(
        (status = 200, body = AdminSettings),
        (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 422, body = Problem, description = "Unknown setting or invalid value (field errors)"),
    )
)]
async fn update_settings(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(patch): Json<Map<String, Value>>,
) -> ApiResult<Json<AdminSettings>> {
    let mut tx = state.db.begin().await?;
    let before = settings::load(&mut *tx, true).await?;
    let next = before.settings.patched(&patch)?;
    let changes = before.settings.diff(&next);
    if changes.is_empty() {
        tx.rollback().await?;
        return Ok(Json(admin_view(&state, &before).await?));
    }
    let stored = settings::save(&mut *tx, &next, &changes, admin.id).await?;
    audit::record(
        &mut *tx,
        admin_entry(
            &admin,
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
    Ok(Json(admin_view(&state, &stored).await?))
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
    /// For `domains` mode: the email domains that may register.
    pub allowed_domains: Vec<String>,
}

/// What the login page and app shell need to brand themselves.
#[derive(Debug, Serialize, ToSchema)]
pub struct InstanceInfo {
    pub name: String,
    pub logo_url: Option<String>,
    pub default_theme: Theme,
    /// The announcement banner, unless unset or expired.
    pub banner: Option<Banner>,
    pub signup: PublicSignup,
    pub maintenance: PublicMaintenance,
}

/// Public instance branding: name, logo, banner, signup availability and
/// maintenance state. No authentication needed.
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
