// SPDX-License-Identifier: MPL-2.0

//! System overview (`GET /admin/system`) and the doctor
//! (`GET /admin/system/health-checks`).
//!
//! Optional tables owned by other features (`issues`, `auth_providers`) are
//! detected with `to_regclass`, so this works before those features exist.

use std::collections::BTreeSet;

use axum::{Json, extract::State, http::HeaderMap};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::jobs::{JobStats, stats};
use crate::{
    admin::{
        doctor::{self, Bootstrap, Check, ConverterState, Facts, Status},
        settings::{self, EffectiveSignup, SignupMode},
    },
    auth::{
        AdminUser,
        password::{self, By},
    },
    email,
    error::{ApiResult, Problem},
    state::AppState,
};

#[derive(Debug, Serialize, ToSchema)]
pub struct DatabaseInfo {
    pub server_version: String,
    pub size_bytes: i64,
}

#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct AppliedMigration {
    pub version: i64,
    pub description: String,
    pub installed_on: DateTime<Utc>,
    pub success: bool,
    /// False when a newer release applied it (this pod tolerates it).
    #[sqlx(default)]
    pub known: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PendingMigration {
    pub version: i64,
    pub description: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Migrations {
    pub applied: Vec<AppliedMigration>,
    /// Known to this release but not applied.
    pub pending: Vec<PendingMigration>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UserCounts {
    pub total: i64,
    pub active: i64,
    pub inactive: i64,
    pub admins: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Counts {
    pub users: UserCounts,
    pub projects: i64,
    pub archived_projects: i64,
    /// `null` when work tracking is not installed.
    pub issues: Option<i64>,
    pub active_sessions: i64,
    pub active_api_tokens: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SsoProviders {
    pub total: i64,
    pub enabled: i64,
}

/// Which optional parts are configured. Booleans only, never secrets.
#[allow(clippy::struct_excessive_bools)] // a flat report of independent flags
#[derive(Debug, Serialize, ToSchema)]
pub struct Subsystems {
    pub redis_configured: bool,
    pub metrics_enabled: bool,
    pub metrics_token_configured: bool,
    pub secret_key_configured: bool,
    /// `null` when SSO is not installed.
    pub sso_providers: Option<SsoProviders>,
    pub signup: EffectiveSignup,
    pub maintenance_mode: bool,
    pub ui_served: bool,
    pub workers_per_pod: usize,
    /// `OXIDOCKET_CONVERTER_URL` is set. Whether it works is a health check.
    pub converter_configured: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SystemOverview {
    pub version: &'static str,
    /// The pod that answered (`HOSTNAME`); uptime is per pod.
    pub pod: String,
    pub started_at: DateTime<Utc>,
    pub uptime_seconds: i64,
    pub public_url: String,
    pub database: DatabaseInfo,
    pub migrations: Migrations,
    pub counts: Counts,
    pub jobs: JobStats,
    pub subsystems: Subsystems,
}

async fn table_exists(db: &PgPool, name: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(name)
        .fetch_one(db)
        .await?)
}

async fn migrations(db: &PgPool) -> ApiResult<Migrations> {
    let mut applied: Vec<AppliedMigration> = sqlx::query_as(
        "SELECT version, description, installed_on, success FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(db)
    .await?;
    let known: BTreeSet<i64> = crate::db::MIGRATOR
        .iter()
        .filter(|m| !m.migration_type.is_down_migration())
        .map(|m| m.version)
        .collect();
    for m in &mut applied {
        m.known = known.contains(&m.version);
    }
    let done: BTreeSet<i64> = applied.iter().map(|m| m.version).collect();
    let pending = crate::db::MIGRATOR
        .iter()
        .filter(|m| !m.migration_type.is_down_migration() && !done.contains(&m.version))
        .map(|m| PendingMigration {
            version: m.version,
            description: m.description.to_string(),
        })
        .collect();
    Ok(Migrations { applied, pending })
}

async fn counts(db: &PgPool) -> ApiResult<Counts> {
    let (total, active, admins): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE is_active),
                count(*) FILTER (WHERE is_active AND is_admin) FROM users",
    )
    .fetch_one(db)
    .await?;
    let (projects, archived_projects): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE is_archived) FROM projects WHERE kind = 'team'",
    )
    .fetch_one(db)
    .await?;
    let issues = if table_exists(db, "issues").await? {
        Some(
            sqlx::query_scalar("SELECT count(*) FROM issues")
                .fetch_one(db)
                .await?,
        )
    } else {
        None
    };
    let (active_sessions, active_api_tokens): (i64, i64) = sqlx::query_as(concat!(
        "SELECT (SELECT count(*) FROM sessions WHERE expires_at > now()),
                (SELECT count(*) FROM api_tokens t WHERE ",
        crate::auth::token_policy::active!(),
        ")"
    ))
    .fetch_one(db)
    .await?;
    Ok(Counts {
        users: UserCounts {
            total,
            active,
            inactive: total - active,
            admins,
        },
        projects,
        archived_projects,
        issues,
        active_sessions,
        active_api_tokens,
    })
}

/// Server facts, inventory and queue health for the admin dashboard.
#[utoipa::path(
    get, path = "/admin/system", tag = "admin", operation_id = "getSystemOverview",
    responses(
        (status = 200, body = SystemOverview),
        (status = 401, body = Problem), (status = 403, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn overview(
    State(state): State<AppState>,
    admin: AdminUser,
) -> ApiResult<Json<SystemOverview>> {
    let db = &state.db;
    let (server_version, size_bytes): (String, i64) = sqlx::query_as(
        "SELECT current_setting('server_version'), pg_database_size(current_database())",
    )
    .fetch_one(db)
    .await?;
    let sso_providers = if table_exists(db, "auth_providers").await? {
        let (total, enabled): (i64, i64) =
            sqlx::query_as("SELECT count(*), count(*) FILTER (WHERE enabled) FROM auth_providers")
                .fetch_one(db)
                .await?;
        Some(SsoProviders { total, enabled })
    } else {
        None
    };
    let current = settings::current(&state).await?;
    let started_at = state.instance.started_at;
    let config = &state.config;
    Ok(Json(SystemOverview {
        version: env!("CARGO_PKG_VERSION"),
        pod: std::env::var("HOSTNAME").unwrap_or_else(|_| "local".into()),
        started_at,
        uptime_seconds: (Utc::now() - started_at).num_seconds(),
        public_url: config.public_url.clone(),
        database: DatabaseInfo {
            server_version,
            size_bytes,
        },
        migrations: migrations(db).await?,
        counts: counts(db).await?,
        jobs: stats(&state, &admin).await?,
        subsystems: Subsystems {
            redis_configured: config.redis_url.is_some(),
            metrics_enabled: config.metrics_listen.is_some(),
            metrics_token_configured: config.metrics_token.is_some(),
            // The key is mandatory (the server does not start without it).
            secret_key_configured: true,
            sso_providers,
            signup: current.settings.effective_signup(config.allow_signup),
            maintenance_mode: current.settings.maintenance.enabled,
            ui_served: config.ui_dir.is_some(),
            workers_per_pod: config.workers,
            converter_configured: config.converter.is_some(),
        },
    }))
}

/// Is the bootstrap password still the `admin` account's password? Checked
/// by verifying the configured value against the stored hash; nothing about
/// the password leaves the server.
async fn bootstrap_state(state: &AppState) -> ApiResult<Bootstrap> {
    let Some(pw) = state.config.bootstrap_admin_password.clone() else {
        return Ok(Bootstrap::Unset);
    };
    let hash: Option<Option<String>> = sqlx::query_scalar(
        "SELECT password_hash FROM users WHERE username_bidx = $1 AND is_active",
    )
    .bind(crate::users::name::username_index(&state.config.secret_key, "admin").as_slice())
    .fetch_optional(&state.db)
    .await?;
    let Some(hash) = hash.flatten() else {
        return Ok(Bootstrap::Changed);
    };
    // Argon2 is slow on purpose: remember the verdict for this hash.
    let still = if let Some(v) = state.instance.bootstrap_verdict(&hash) {
        v
    } else {
        let v = password::verify(By::SERVER, pw, hash.clone()).await?;
        state.instance.remember_bootstrap_verdict(hash, v);
        v
    };
    Ok(if still {
        Bootstrap::StillInUse
    } else {
        Bootstrap::Changed
    })
}

/// The doctor's verdict: the worst status plus every check.
#[derive(Debug, Serialize, ToSchema)]
pub struct HealthReport {
    pub status: Status,
    pub ok: usize,
    pub warn: usize,
    pub fail: usize,
    pub checks: Vec<Check>,
    pub checked_at: DateTime<Utc>,
}

/// Configuration and operations checks, each `ok`, `warn` or `fail` with a
/// hint on how to fix it. Worst first.
#[utoipa::path(
    get, path = "/admin/system/health-checks", tag = "admin", operation_id = "getHealthChecks",
    responses(
        (status = 200, body = HealthReport),
        (status = 401, body = Problem), (status = 403, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn health_checks(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
) -> ApiResult<Json<HealthReport>> {
    let db = &state.db;
    let active_admins: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE is_admin AND is_active")
            .fetch_one(db)
            .await?;
    let job_stats = stats(&state, &admin).await?;
    let unhandled_kinds = job_stats
        .by_kind
        .iter()
        .filter(|k| !k.handler_registered && k.by_status.get("queued").is_some_and(|n| *n > 0))
        .map(|k| k.kind.clone())
        .collect();
    let m = migrations(db).await?;
    // Read the database: the doctor must not judge a stale copy.
    let current = settings::load(db, settings::Lock::None).await?;
    let signup = current.settings.effective_signup(state.config.allow_signup);
    let recent = state
        .instance
        .last_forwarded_for()
        .is_some_and(|t| Utc::now() - t < Duration::hours(24));
    let facts = Facts {
        public_url: state.config.public_url.clone(),
        unreadable_emails: i64::try_from(
            crate::users::directory::unreadable_email_ids(db, &state.config.secret_key)
                .await?
                .len(),
        )
        .unwrap_or(i64::MAX),
        unreadable_names: i64::try_from(
            crate::users::directory::unreadable_name_ids(db, &state.config.secret_key)
                .await?
                .len(),
        )
        .unwrap_or(i64::MAX),
        trusted_proxy_hops: state.config.trusted_proxy_hops,
        forwarded_for_seen: headers.contains_key("x-forwarded-for") || recent,
        active_admins,
        bootstrap: bootstrap_state(&state).await?,
        master_key: state.config.admin_api_key_hash.is_some(),
        oldest_queued_secs: job_stats.oldest_queued_age_seconds,
        expired_leases: job_stats.expired_leases,
        failed_jobs_24h: job_stats.failed_last_24h,
        unhandled_kinds,
        pending_migrations: m.pending.iter().map(|p| p.version).collect(),
        unknown_migrations: m
            .applied
            .iter()
            .filter(|a| !a.known)
            .map(|a| a.version)
            .collect(),
        failed_migrations: m
            .applied
            .iter()
            .filter(|a| !a.success)
            .map(|a| a.version)
            .collect(),
        maintenance: current.settings.maintenance.enabled,
        signup_open_to_anyone: signup.enabled && signup.mode == SignupMode::Open,
        settings_problems: current
            .problems
            .iter()
            .map(|(k, why)| format!("{k}: {why}"))
            .collect(),
        email: email::current_state(&state).await?,
        converter: match &state.config.converter {
            None => ConverterState::NotConfigured,
            Some(_) if !current.settings.office_previews_enabled => ConverterState::SwitchedOff,
            Some(converter) if converter.is_healthy().await => ConverterState::Ready,
            Some(_) => ConverterState::Unreachable,
        },
        unsafe_previews: current.settings.unsafe_previews_enabled,
    };
    let mut checks = doctor::checks(&facts);
    // Worst first; stable within a status.
    checks.sort_by_key(|c| std::cmp::Reverse(c.status));
    let count = |s: Status| checks.iter().filter(|c| c.status == s).count();
    Ok(Json(HealthReport {
        status: checks.first().map_or(Status::Ok, |c| c.status),
        ok: count(Status::Ok),
        warn: count(Status::Warn),
        fail: count(Status::Fail),
        checks,
        checked_at: Utc::now(),
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(overview))
        .routes(routes!(health_checks))
}
