// SPDX-License-Identifier: MPL-2.0

//! Instance settings: stored in Postgres, editable live, cached per pod.
//!
//! * One row in `instance_settings` holds a JSON document plus a `version`
//!   that increments on every change (the API's `ETag`). Reading is lenient:
//!   unknown keys (from a newer release) are ignored, and unreadable or
//!   invalid values fall back to their defaults and are reported by the
//!   doctor. Writes merge only the changed keys, so a rolled-back pod never
//!   erases what it does not understand.
//! * Every pod caches the document. A change publishes `settings.updated`
//!   on the `instance` topic; each pod's cache drains its event receiver on
//!   read and reloads when it sees one (or lagged). A short max age bounds
//!   staleness if a notification is lost while the listener reconnects. If
//!   the database cannot be read, the last cached value is served.
//! * Optional settings (`signup`, `session_ttl_hours`) override the matching
//!   environment variable only when set; `null` means "use the environment".

mod cache;
mod model;
mod signup;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

pub use cache::Instance;
use chrono::{DateTime, Utc};
pub use model::{Banner, Errors, Maintenance, Settings, Severity, Theme, markdown_errors};
use serde_json::{Map, Value};
pub use signup::{EffectiveSignup, SignupMode, SignupPolicy, Source, is_domain};
use sqlx::PgExecutor;
use uuid::Uuid;

pub use crate::work::projects::Visibility;
use crate::{coord::events::Event, error::ApiResult, state::AppState};

/// Topic and kind of the change event (cache invalidation and SSE).
pub const TOPIC: &str = "instance";
pub const UPDATED: &str = "settings.updated";
/// Upper bound on how stale a pod's cached settings can get if an
/// invalidation event is lost.
pub const MAX_AGE: Duration = Duration::from_secs(30);

/// The stored document plus its bookkeeping.
#[derive(Debug, Clone)]
pub struct Stored {
    pub settings: Settings,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    /// Stored values that could not be used (top-level key -> reason).
    pub problems: BTreeMap<String, String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    settings: Value,
    version: i64,
    updated_at: DateTime<Utc>,
    updated_by: Option<Uuid>,
}

impl From<Row> for Stored {
    fn from(r: Row) -> Self {
        let (settings, problems) = Settings::from_stored(&r.settings);
        Self {
            settings,
            version: r.version,
            updated_at: r.updated_at,
            updated_by: r.updated_by,
            problems,
        }
    }
}

/// The row lock [`load`] takes (inside a transaction).
///
/// The settings come first in the lock order; docs/ARCHITECTURE.md (Database)
/// has the rest of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    None,
    /// The settings cannot change before the transaction ends, so what it
    /// decides by them stays right. The cached settings do not promise that.
    Share,
    /// To change them.
    Update,
}

/// [`load`] with [`Lock::Share`], for requests. An import holds the settings
/// until it ends, which can be minutes; a request that waited for it would keep
/// its database connection from everyone else. So this gives up after `wait`
/// (`Config::settings_wait`), with
/// [`ApiError::Overloaded`](crate::error::ApiError::Overloaded). Later locks of
/// the transaction wait as long as before.
pub async fn hold(tx: &mut sqlx::PgConnection, wait: Duration) -> sqlx::Result<Stored> {
    let set = "SELECT set_config('lock_timeout', $1, true)";
    let before: String = sqlx::query_scalar("SELECT current_setting('lock_timeout')")
        .fetch_one(&mut *tx)
        .await?;
    let wait = format!("{}ms", wait.as_millis());
    sqlx::query(set).bind(wait).execute(&mut *tx).await?;
    let stored = load(&mut *tx, Lock::Share).await?;
    sqlx::query(set).bind(before).execute(&mut *tx).await?;
    Ok(stored)
}

/// Read the settings row.
pub async fn load<'e>(db: impl PgExecutor<'e>, lock: Lock) -> sqlx::Result<Stored> {
    let sql = match lock {
        Lock::None => {
            "SELECT settings, version, updated_at, updated_by FROM instance_settings WHERE id"
        }
        Lock::Share => {
            "SELECT settings, version, updated_at, updated_by FROM instance_settings WHERE id FOR SHARE"
        }
        Lock::Update => {
            "SELECT settings, version, updated_at, updated_by FROM instance_settings WHERE id FOR UPDATE"
        }
    };
    let row: Option<Row> = sqlx::query_as(sql).fetch_optional(db).await?;
    Ok(row.map_or_else(
        || Stored {
            settings: Settings::default(),
            version: 0,
            updated_at: DateTime::<Utc>::UNIX_EPOCH,
            updated_by: None,
            problems: BTreeMap::new(),
        },
        Stored::from,
    ))
}

/// Write the `changed` settings (the keys of [`Settings::diff`]) into the
/// row, merging rather than replacing. The caller holds the row lock from
/// [`load`] and audits and publishes in the same transaction. `by` is `None`
/// when no user made the change.
pub async fn save<'e>(
    db: impl PgExecutor<'e>,
    settings: &Settings,
    changed: &Map<String, Value>,
    by: Option<Uuid>,
) -> sqlx::Result<Stored> {
    let doc: Map<String, Value> = settings
        .to_map()
        .into_iter()
        .filter(|(k, _)| changed.contains_key(k))
        .collect();
    let row: Row = sqlx::query_as(
        "INSERT INTO instance_settings (id, settings, version, updated_at, updated_by)
         VALUES (true, $1, 1, now(), $2)
         ON CONFLICT (id) DO UPDATE SET settings = instance_settings.settings || $1,
                version = instance_settings.version + 1, updated_at = now(), updated_by = $2
         RETURNING settings, version, updated_at, updated_by",
    )
    .bind(Value::Object(doc))
    .bind(by)
    .fetch_one(db)
    .await?;
    Ok(row.into())
}

impl Settings {
    /// The signup policy in force given the environment's default.
    pub fn effective_signup(&self, env_allows: bool) -> EffectiveSignup {
        EffectiveSignup::resolve(self.signup.as_ref(), env_allows)
    }
}

/// The change event for a new version.
pub fn updated_event(version: i64) -> Event {
    Event::new(TOPIC, UPDATED, serde_json::json!({ "version": version }))
}

/// The current settings: this pod's cache when fresh, else the database,
/// else (if the database fails) the last value this pod saw.
pub async fn current(state: &AppState) -> ApiResult<Arc<Stored>> {
    let inst = &state.instance;
    if let Some(s) = inst.fresh() {
        return Ok(s);
    }
    match load(&state.db, Lock::None).await {
        Ok(stored) => Ok(inst.store(stored)),
        Err(e) => match inst.last_known() {
            Some(last) => {
                tracing::warn!(error = %e, "settings unavailable; serving the last known values");
                Ok(last)
            }
            None => Err(e.into()),
        },
    }
}

/// The signup policy in force (settings, else `OXIDOCKET_ALLOW_SIGNUP`).
pub async fn signup_policy(state: &AppState) -> ApiResult<EffectiveSignup> {
    let s = current(state).await?;
    Ok(EffectiveSignup::resolve(
        s.settings.signup.as_ref(),
        state.config.allow_signup,
    ))
}

/// Lifetime for new browser sessions.
pub async fn session_ttl(state: &AppState) -> ApiResult<Duration> {
    Ok(current(state)
        .await?
        .settings
        .session_ttl(state.config.session_ttl))
}

/// Theme for users who have not chosen one.
pub async fn default_theme(state: &AppState) -> ApiResult<Theme> {
    Ok(current(state).await?.settings.default_theme)
}

/// Visibility of a new project whose creator did not choose one.
pub async fn default_project_visibility(state: &AppState) -> ApiResult<Visibility> {
    Ok(current(state).await?.settings.default_project_visibility)
}
