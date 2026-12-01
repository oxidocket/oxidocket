//! Instance settings: stored in Postgres, editable live, cached per pod.
//!
//! * One row in `instance_settings` holds a JSON document. Missing or
//!   unknown keys are tolerated when reading, so a document written by a
//!   newer release still loads after a rollback; each field falls back to
//!   its default on its own.
//! * Every pod caches the document. A change publishes a
//!   `settings.updated` event on the `instance` topic; each pod's cache
//!   drains its event receiver on read and reloads when it sees one (or when
//!   it lagged). A short max age bounds staleness if a notification is lost
//!   while the event listener reconnects.
//! * Optional settings (`signup`, `session_ttl_hours`) override the matching
//!   environment variable only when set; `null` means "use the environment".

use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use sqlx::PgExecutor;
use tokio::sync::broadcast::{self, error::TryRecvError};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    coord::events::{Event, Events},
    error::{ApiError, ApiResult},
    state::AppState,
    users::{self, FieldErrors},
};

/// Topic and kind of the cache-invalidation event.
pub const TOPIC: &str = "instance";
pub const UPDATED: &str = "settings.updated";
/// Upper bound on how stale a pod's cached settings can get if an
/// invalidation event is lost.
pub const MAX_AGE: Duration = Duration::from_secs(30);

pub const MAX_INSTANCE_NAME: usize = 100;
pub const MAX_BANNER: usize = 4000;
pub const MAX_MAINTENANCE_MESSAGE: usize = 1000;
pub const MAX_DOMAINS: usize = 100;
pub const MAX_SESSION_TTL_HOURS: u32 = 24 * 365;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    System,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    #[default]
    Private,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

/// A site-wide announcement shown above every page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Banner {
    /// Markdown. The UI renders it with its sanitising Markdown renderer.
    pub message: String,
    pub severity: Severity,
    /// The banner disappears by itself after this time.
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl Banner {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_none_or(|t| t > now)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SignupMode {
    /// Administrators create every account.
    Off,
    /// Anyone who can reach the instance may register.
    Open,
    /// Only addresses in `allowed_domains` may register.
    Domains,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SignupPolicy {
    pub mode: SignupMode,
    /// Lower-case domains (`example.com`), matched exactly against the part
    /// of the email address after `@`. Required for `domains` mode.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

/// Maintenance mode: API writes by non-administrators get 503 with a
/// `Retry-After` header; reads keep working.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Maintenance {
    pub enabled: bool,
    /// Shown to users (and in the 503 body).
    pub message: Option<String>,
    /// When maintenance is expected to end; drives `Retry-After`.
    pub expected_end_at: Option<DateTime<Utc>>,
}

/// The editable instance settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Settings {
    pub instance_name: String,
    /// `https://` URL or same-origin path.
    pub logo_url: Option<String>,
    /// Theme for users who have not picked one.
    pub default_theme: Theme,
    pub banner: Option<Banner>,
    /// `null`: follow `OXIDOCKET_ALLOW_SIGNUP`.
    pub signup: Option<SignupPolicy>,
    /// Visibility preselected for new projects.
    pub default_project_visibility: Visibility,
    /// `null`: follow `OXIDOCKET_SESSION_TTL_HOURS`. Applies to new sessions.
    pub session_ttl_hours: Option<u32>,
    pub maintenance: Maintenance,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            instance_name: "OxiDocket".into(),
            logo_url: None,
            default_theme: Theme::Dark,
            banner: None,
            signup: None,
            default_project_visibility: Visibility::Private,
            session_ttl_hours: None,
            maintenance: Maintenance::default(),
        }
    }
}

/// Deserialize one field, falling back to the default (with a warning) when
/// it is missing or unreadable.
/// Keys accepted inside the nested settings objects on PATCH.
const NESTED: [(&str, &[&str]); 3] = [
    ("banner", &["message", "severity", "expires_at"]),
    ("signup", &["mode", "allowed_domains"]),
    ("maintenance", &["enabled", "message", "expected_end_at"]),
];

fn field<T: DeserializeOwned>(map: &Map<String, Value>, key: &str, default: T) -> T {
    match map.get(key) {
        None => default,
        Some(v) => serde_json::from_value(v.clone()).unwrap_or_else(|e| {
            tracing::warn!(setting = key, error = %e, "ignoring unreadable stored setting");
            default
        }),
    }
}

impl Settings {
    /// Read a stored document leniently (see the module docs).
    pub fn from_stored(doc: &Value) -> Self {
        let empty = Map::new();
        let map = doc.as_object().unwrap_or(&empty);
        let d = Self::default();
        Self {
            instance_name: field(map, "instance_name", d.instance_name),
            logo_url: field(map, "logo_url", d.logo_url),
            default_theme: field(map, "default_theme", d.default_theme),
            banner: field(map, "banner", d.banner),
            signup: field(map, "signup", d.signup),
            default_project_visibility: field(
                map,
                "default_project_visibility",
                d.default_project_visibility,
            ),
            session_ttl_hours: field(map, "session_ttl_hours", d.session_ttl_hours),
            maintenance: field(map, "maintenance", d.maintenance),
        }
    }

    fn to_map(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    /// Apply a PATCH document. Unknown keys and values of the wrong shape
    /// become field errors; nested objects (`banner`, `signup`,
    /// `maintenance`) are replaced whole.
    pub fn patched(&self, patch: &Map<String, Value>) -> ApiResult<Self> {
        let mut next = self.clone();
        let mut errs = FieldErrors::default();
        for (key, value) in patch {
            // Nested objects are lenient when read back but strict when
            // written: a misspelt key would otherwise be silently ignored.
            if let (Some((_, allowed)), Some(obj)) =
                (NESTED.iter().find(|(k, _)| k == key), value.as_object())
            {
                for k in obj.keys().filter(|k| !allowed.contains(&k.as_str())) {
                    errs.add(&format!("{key}.{k}"), ["is not a known setting".to_owned()]);
                }
            }
            let n = &mut next;
            let applied = match key.as_str() {
                "instance_name" => set(&mut n.instance_name, value),
                "logo_url" => set(&mut n.logo_url, value),
                "default_theme" => set(&mut n.default_theme, value),
                "banner" => set(&mut n.banner, value),
                "signup" => set(&mut n.signup, value),
                "default_project_visibility" => set(&mut n.default_project_visibility, value),
                "session_ttl_hours" => set(&mut n.session_ttl_hours, value),
                "maintenance" => set(&mut n.maintenance, value),
                _ => Err("is not a known setting".to_owned()),
            };
            if let Err(message) = applied {
                errs.add(key, [message]);
            }
        }
        errs.into_result()?;
        next.normalize();
        next.validate(patch.contains_key("banner"))?;
        Ok(next)
    }

    fn normalize(&mut self) {
        self.instance_name = self.instance_name.trim().to_owned();
        self.logo_url = self
            .logo_url
            .take()
            .map(|u| u.trim().to_owned())
            .filter(|u| !u.is_empty());
        if let Some(policy) = &mut self.signup {
            let mut domains: Vec<String> = policy
                .allowed_domains
                .iter()
                .map(|d| d.trim().trim_start_matches('@').to_ascii_lowercase())
                .filter(|d| !d.is_empty())
                .collect();
            domains.sort();
            domains.dedup();
            policy.allowed_domains = domains;
        }
        self.maintenance.message = self
            .maintenance
            .message
            .take()
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty());
    }

    /// `banner_changed`: only a newly set banner must expire in the future;
    /// an old one that has since expired does not block other edits.
    fn validate(&self, banner_changed: bool) -> ApiResult<()> {
        let mut errs = FieldErrors::default();
        errs.add(
            "instance_name",
            users::text_errors(&self.instance_name, 1, MAX_INSTANCE_NAME),
        );
        if let Some(url) = &self.logo_url {
            errs.add("logo_url", users::avatar_url_errors(url));
        }
        if let Some(b) = &self.banner {
            errs.add("banner.message", markdown_errors(&b.message, MAX_BANNER));
            if banner_changed && b.expires_at.is_some_and(|t| t <= Utc::now()) {
                errs.add("banner.expires_at", ["must be in the future".to_owned()]);
            }
        }
        if let Some(policy) = &self.signup {
            if policy.mode == SignupMode::Domains && policy.allowed_domains.is_empty() {
                errs.add(
                    "signup.allowed_domains",
                    ["must list at least one domain in `domains` mode".to_owned()],
                );
            }
            if policy.allowed_domains.len() > MAX_DOMAINS {
                errs.add(
                    "signup.allowed_domains",
                    [format!("must list at most {MAX_DOMAINS} domains")],
                );
            }
            for d in &policy.allowed_domains {
                if !is_domain(d) {
                    errs.add(
                        "signup.allowed_domains",
                        [format!("{d:?} is not a valid domain name")],
                    );
                }
            }
        }
        if let Some(h) = self.session_ttl_hours
            && !(1..=MAX_SESSION_TTL_HOURS).contains(&h)
        {
            errs.add(
                "session_ttl_hours",
                [format!("must be between 1 and {MAX_SESSION_TTL_HOURS}")],
            );
        }
        if let Some(m) = &self.maintenance.message {
            errs.add(
                "maintenance.message",
                markdown_errors(m, MAX_MAINTENANCE_MESSAGE),
            );
        }
        errs.into_result()
    }

    /// The signup policy in force: the stored one, else the environment's.
    pub fn effective_signup(&self, env_allows: bool) -> EffectiveSignup {
        match &self.signup {
            Some(p) => EffectiveSignup {
                enabled: p.mode != SignupMode::Off,
                mode: p.mode,
                allowed_domains: p.allowed_domains.clone(),
                source: Source::Settings,
            },
            None => EffectiveSignup {
                enabled: env_allows,
                mode: if env_allows {
                    SignupMode::Open
                } else {
                    SignupMode::Off
                },
                allowed_domains: Vec::new(),
                source: Source::Environment,
            },
        }
    }

    /// Lifetime for new sessions: the stored override, else the environment's.
    pub fn session_ttl(&self, env: Duration) -> Duration {
        self.session_ttl_hours
            .map_or(env, |h| Duration::from_secs(u64::from(h) * 3600))
    }

    /// The banner, unless it has expired.
    pub fn active_banner(&self) -> Option<&Banner> {
        self.banner.as_ref().filter(|b| b.is_active(Utc::now()))
    }

    /// Per-field `{before, after}` for every top-level setting that changed.
    pub fn diff(&self, after: &Self) -> Map<String, Value> {
        let (a, b) = (self.to_map(), after.to_map());
        a.into_iter()
            .filter_map(|(k, before)| {
                let after = b.get(&k).cloned().unwrap_or(Value::Null);
                (before != after)
                    .then(|| (k, serde_json::json!({ "before": before, "after": after })))
            })
            .collect()
    }
}

/// Replace `slot` with `value` parsed as its type, or explain the mismatch
/// (serde's message, e.g. "unknown variant `neon`, expected one of ...").
fn set<T: DeserializeOwned>(slot: &mut T, value: &Value) -> Result<(), String> {
    *slot = serde_json::from_value(value.clone()).map_err(|e| {
        let msg = e.to_string();
        msg.split(" at line ").next().unwrap_or(&msg).to_owned()
    })?;
    Ok(())
}

/// Markdown text: bounded length, no control characters other than
/// newlines and tabs.
pub fn markdown_errors(s: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let len = s.trim().chars().count();
    if len == 0 || len > max {
        out.push(format!("must be 1 to {max} characters"));
    }
    if s.chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        out.push("must not contain control characters".into());
    }
    out
}

/// A DNS name with at least two labels: letters, digits and inner hyphens.
pub fn is_domain(d: &str) -> bool {
    d.len() <= 253
        && d.contains('.')
        && d.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Settings,
    Environment,
}

/// Whether and how people can register themselves right now.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EffectiveSignup {
    pub enabled: bool,
    pub mode: SignupMode,
    pub allowed_domains: Vec<String>,
    /// Where the policy comes from: instance settings or `OXIDOCKET_ALLOW_SIGNUP`.
    pub source: Source,
}

impl EffectiveSignup {
    /// Check a signup request against the policy: 403 when signup is off,
    /// 422 on `email` when the address is missing or outside the allowed domains.
    pub fn check(&self, email: Option<&str>) -> ApiResult<()> {
        if !self.enabled {
            return Err(ApiError::forbidden("self-registration is disabled"));
        }
        if self.mode != SignupMode::Domains {
            return Ok(());
        }
        let list = self.allowed_domains.join(", ");
        let Some(email) = email else {
            return Err(ApiError::invalid(
                "email",
                format!("is required; use an address at {list}"),
            ));
        };
        let domain = email
            .rsplit_once('@')
            .map(|(_, d)| d.to_ascii_lowercase())
            .unwrap_or_default();
        if self.allowed_domains.contains(&domain) {
            Ok(())
        } else {
            Err(ApiError::invalid(
                "email",
                format!("must be an address at {list}"),
            ))
        }
    }
}

/// The stored document plus its bookkeeping.
#[derive(Debug, Clone)]
pub struct Stored {
    pub settings: Settings,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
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
        Self {
            settings: Settings::from_stored(&r.settings),
            version: r.version,
            updated_at: r.updated_at,
            updated_by: r.updated_by,
        }
    }
}

/// Read the settings row; `lock` takes `FOR UPDATE` (inside a transaction).
pub async fn load<'e>(db: impl PgExecutor<'e>, lock: bool) -> sqlx::Result<Stored> {
    let sql = if lock {
        "SELECT settings, version, updated_at, updated_by FROM instance_settings WHERE id FOR UPDATE"
    } else {
        "SELECT settings, version, updated_at, updated_by FROM instance_settings WHERE id"
    };
    let row: Option<Row> = sqlx::query_as(sql).fetch_optional(db).await?;
    Ok(row.map_or_else(
        || Stored {
            settings: Settings::default(),
            version: 0,
            updated_at: DateTime::<Utc>::UNIX_EPOCH,
            updated_by: None,
        },
        Stored::from,
    ))
}

/// Write the `changed` settings (the keys of [`Settings::diff`]) into the
/// row. The document is merged, not replaced, so keys this release does not
/// understand (written by a newer one) survive an edit made after a
/// rollback. The caller audits and publishes in the same transaction.
pub async fn save<'e>(
    db: impl PgExecutor<'e>,
    settings: &Settings,
    changed: &Map<String, Value>,
    by: Uuid,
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

/// The cache-invalidation event for a new version.
pub fn updated_event(version: i64) -> Event {
    Event::new(TOPIC, UPDATED, serde_json::json!({ "version": version }))
}

/// Per-pod runtime state for administration: the settings cache, the pod's
/// start time, and what the doctor has observed about incoming requests.
pub struct Instance {
    cached: RwLock<Option<(Instant, Arc<Stored>)>>,
    events: Mutex<broadcast::Receiver<Event>>,
    pub started_at: DateTime<Utc>,
    /// Unix seconds of the last request that carried `X-Forwarded-For` (0: never).
    last_forwarded_for: AtomicI64,
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("started_at", &self.started_at)
            .finish_non_exhaustive()
    }
}

impl Instance {
    /// Subscribes to `events` immediately, so no invalidation is missed.
    pub fn new(events: &Events) -> Self {
        Self {
            cached: RwLock::new(None),
            events: Mutex::new(events.subscribe()),
            started_at: Utc::now(),
            last_forwarded_for: AtomicI64::new(0),
        }
    }

    /// Drain pending events; true if any of them invalidates the cache.
    fn invalidated(&self) -> bool {
        let Ok(mut rx) = self.events.lock() else {
            return true;
        };
        let mut stale = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => stale |= ev.topic == TOPIC && ev.kind == UPDATED,
                Err(TryRecvError::Lagged(_)) => stale = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => return stale,
            }
        }
    }

    fn fresh(&self) -> Option<Arc<Stored>> {
        let guard = self.cached.read().ok()?;
        let (at, stored) = guard.as_ref()?;
        (at.elapsed() < MAX_AGE).then(|| Arc::clone(stored))
    }

    /// Cache `stored` unless a newer version is already cached.
    pub fn store(&self, stored: Stored) -> Arc<Stored> {
        let stored = Arc::new(stored);
        if let Ok(mut guard) = self.cached.write() {
            let keep_newer = guard
                .as_ref()
                .is_some_and(|(at, s)| s.version > stored.version && at.elapsed() < MAX_AGE);
            if !keep_newer {
                *guard = Some((Instant::now(), Arc::clone(&stored)));
            }
        }
        stored
    }

    fn clear(&self) {
        if let Ok(mut guard) = self.cached.write() {
            *guard = None;
        }
    }

    pub fn note_forwarded_for(&self) {
        self.last_forwarded_for
            .store(Utc::now().timestamp(), Ordering::Relaxed);
    }

    /// When a request last arrived with `X-Forwarded-For` on this pod.
    pub fn last_forwarded_for(&self) -> Option<DateTime<Utc>> {
        match self.last_forwarded_for.load(Ordering::Relaxed) {
            0 => None,
            t => DateTime::from_timestamp(t, 0),
        }
    }
}

/// The current settings, from this pod's cache when it is fresh.
pub async fn current(state: &AppState) -> ApiResult<Arc<Stored>> {
    let inst = &state.instance;
    if inst.invalidated() {
        inst.clear();
    }
    if let Some(s) = inst.fresh() {
        return Ok(s);
    }
    let stored = load(&state.db, false).await?;
    Ok(inst.store(stored))
}

/// The signup policy in force (settings, else `OXIDOCKET_ALLOW_SIGNUP`).
pub async fn signup_policy(state: &AppState) -> ApiResult<EffectiveSignup> {
    Ok(current(state)
        .await?
        .settings
        .effective_signup(state.config.allow_signup))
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

/// Visibility to preselect when creating a project.
pub async fn default_project_visibility(state: &AppState) -> ApiResult<Visibility> {
    Ok(current(state).await?.settings.default_project_visibility)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn patch(v: &Value) -> ApiResult<Settings> {
        Settings::default().patched(v.as_object().expect("object"))
    }

    fn field_errors(r: ApiResult<Settings>) -> Vec<String> {
        match r {
            Err(ApiError::Validation(m)) => m.into_keys().collect(),
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn stored_documents_are_read_leniently() {
        let s = Settings::from_stored(&json!({
            "instance_name": "Acme",
            "default_theme": "neon",          // from a newer release
            "future_setting": true,
        }));
        assert_eq!(s.instance_name, "Acme");
        assert_eq!(s.default_theme, Theme::Dark);
        assert_eq!(Settings::from_stored(&Value::Null), Settings::default());
    }

    #[test]
    fn patches_are_strict_and_validated() {
        assert_eq!(field_errors(patch(&json!({"nope": 1}))), ["nope"]);
        assert_eq!(
            field_errors(patch(&json!({"maintenance": {"enable": true}}))),
            ["maintenance.enable"]
        );
        assert_eq!(
            field_errors(patch(&json!({"banner": {
                "message": "x", "severity": "info", "expires": "2999-01-01T00:00:00Z"
            }}))),
            ["banner.expires"]
        );
        assert_eq!(
            field_errors(patch(&json!({"default_theme": "neon"}))),
            ["default_theme"]
        );
        assert_eq!(
            field_errors(patch(&json!({"instance_name": "  "}))),
            ["instance_name"]
        );
        assert_eq!(
            field_errors(patch(&json!({"logo_url": "javascript:alert(1)"}))),
            ["logo_url"]
        );
        assert_eq!(
            field_errors(patch(&json!({"signup": {"mode": "domains"}}))),
            ["signup.allowed_domains"]
        );
        assert_eq!(
            field_errors(patch(
                &json!({"signup": {"mode": "domains", "allowed_domains": ["not a domain"]}})
            )),
            ["signup.allowed_domains"]
        );
        assert_eq!(
            field_errors(patch(&json!({"session_ttl_hours": 0}))),
            ["session_ttl_hours"]
        );
        assert_eq!(
            field_errors(patch(
                &json!({"banner": {"message": "x", "severity": "info", "expires_at": "2000-01-01T00:00:00Z"}})
            )),
            ["banner.expires_at"]
        );
        assert_eq!(
            field_errors(patch(
                &json!({"banner": {"message": "a\u{0}b", "severity": "info"}})
            )),
            ["banner.message"]
        );
    }

    #[test]
    fn patches_normalize_and_diff() {
        let s = patch(&json!({
            "instance_name": "  Acme  ",
            "signup": {"mode": "domains", "allowed_domains": ["@Acme.COM", "acme.com", "b.io"]},
            "banner": {"message": "**Hello**\nworld", "severity": "warning"},
        }))
        .unwrap();
        assert_eq!(s.instance_name, "Acme");
        assert_eq!(
            s.signup.as_ref().unwrap().allowed_domains,
            ["acme.com", "b.io"]
        );
        let diff = Settings::default().diff(&s);
        let mut keys: Vec<&String> = diff.keys().collect();
        keys.sort();
        assert_eq!(keys, ["banner", "instance_name", "signup"]);
        assert_eq!(diff["instance_name"]["before"], "OxiDocket");
        assert_eq!(diff["instance_name"]["after"], "Acme");
        // Clearing a nullable setting.
        let cleared = s
            .patched(json!({"banner": null}).as_object().unwrap())
            .unwrap();
        assert!(cleared.banner.is_none());
    }

    #[test]
    fn signup_policies() {
        let env_on = Settings::default().effective_signup(true);
        assert!(env_on.enabled && env_on.source == Source::Environment);
        assert!(env_on.check(None).is_ok());
        let off = Settings::default().effective_signup(false);
        assert!(matches!(off.check(None), Err(ApiError::Forbidden(_))));

        let domains =
            patch(&json!({"signup": {"mode": "domains", "allowed_domains": ["acme.com"]}}))
                .unwrap()
                .effective_signup(false);
        assert!(domains.enabled && domains.source == Source::Settings);
        assert!(domains.check(Some("a@ACME.com")).is_ok());
        assert!(domains.check(Some("a@evil-acme.com")).is_err());
        assert!(domains.check(Some("a@acme.com.evil.io")).is_err());
        assert!(domains.check(None).is_err());

        let closed = patch(&json!({"signup": {"mode": "off"}}))
            .unwrap()
            .effective_signup(true);
        assert!(!closed.enabled);
    }

    #[test]
    fn session_ttl_override() {
        let env = Duration::from_secs(7200);
        assert_eq!(Settings::default().session_ttl(env), env);
        let s = patch(&json!({"session_ttl_hours": 3})).unwrap();
        assert_eq!(s.session_ttl(env), Duration::from_hours(3));
    }

    #[test]
    fn domains() {
        assert!(is_domain("acme.com") && is_domain("a-b.co.uk"));
        for bad in ["acme", "-a.com", "a..com", "a b.com", "ACME.com", "a.com."] {
            assert!(!is_domain(bad), "{bad}");
        }
    }
}
