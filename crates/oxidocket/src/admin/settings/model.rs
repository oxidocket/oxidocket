// SPDX-License-Identifier: MPL-2.0

//! The settings document: types, lenient reading, strict patching,
//! validation and diffs.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use utoipa::ToSchema;

use super::signup::{SignupPolicy, normalize_entry, rule_errors};
use crate::{
    auth::token_policy,
    error::{ApiError, ApiResult},
    users,
    work::projects::Visibility,
};

pub const MAX_INSTANCE_NAME: usize = 100;
pub const MAX_BANNER: usize = 4000;
pub const MAX_MAINTENANCE_MESSAGE: usize = 1000;
pub const MAX_DOMAINS: usize = 100;
pub const MAX_SESSION_TTL_HOURS: u32 = 24 * 365;
pub const MAX_ATTACHMENT_MIB: u32 = 1024;
pub const MAX_PROJECT_ATTACHMENTS_MIB: u32 = 1024 * 1024;

/// Field path -> messages, as in `ApiError::Validation`.
pub type Errors = BTreeMap<String, Vec<String>>;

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
#[allow(clippy::struct_excessive_bools)] // independent switches
pub struct Settings {
    pub instance_name: String,
    /// `https://` URL or same-origin path.
    pub logo_url: Option<String>,
    /// Theme for users who have not picked one.
    pub default_theme: Theme,
    pub banner: Option<Banner>,
    /// `null`: follow `OXIDOCKET_ALLOW_SIGNUP`.
    pub signup: Option<SignupPolicy>,
    /// Visibility of new projects when the creator does not choose one.
    pub default_project_visibility: Visibility,
    /// `null`: follow `OXIDOCKET_SESSION_TTL_HOURS`. Applies to new sessions.
    pub session_ttl_hours: Option<u32>,
    /// The longest an API token may live, in days: 30, 90 or 365. `null`: no
    /// maximum. Existing tokens keep their expiry unless `existing_tokens`
    /// says otherwise.
    pub max_token_lifetime_days: Option<u32>,
    /// Everyone may have a personal space. Off: nothing is deleted, and only
    /// the owner of a space can still open it, to read. (The SQL function
    /// `personal_spaces_on` reads this too.)
    pub personal_spaces_enabled: bool,
    /// Project admins may let people read issues or pages without signing on.
    /// Off by default; off again, nothing is public any more. (The SQL function
    /// `public_access_on` reads this too.)
    pub public_access_enabled: bool,
    /// The largest file people can attach, in MiB (1 to 1024).
    pub max_attachment_mib: u32,
    /// The space the attachments of one project may take, in MiB (1 to
    /// 1048576, which is 1 TiB). A lower limit deletes nothing.
    pub max_project_attachments_mib: u32,
    /// Show documents and presentations as PDF. Needs a converter
    /// (`OXIDOCKET_CONVERTER_URL`); without one it has no effect.
    pub office_previews_enabled: bool,
    /// Show spreadsheets and old formats (`.xls`, `.doc`, `.ppt`, `.rtf`) too.
    /// Off by default: a known hole in `LibreOffice` lets a crafted spreadsheet
    /// run code in the converter, there is no fix, and these formats cannot be
    /// cleaned first, as the others are (see "Office previews" in
    /// `docs/operations.md`).
    pub unsafe_previews_enabled: bool,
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
            max_token_lifetime_days: None,
            personal_spaces_enabled: true,
            public_access_enabled: false,
            max_attachment_mib: 25,
            max_project_attachments_mib: 5 * 1024,
            office_previews_enabled: true,
            unsafe_previews_enabled: false,
            maintenance: Maintenance::default(),
        }
    }
}

/// Keys accepted inside the nested settings objects on PATCH.
const NESTED: [(&str, &[&str]); 3] = [
    ("banner", &["message", "severity", "expires_at"]),
    ("signup", &["mode", "allowed_domains"]),
    ("maintenance", &["enabled", "message", "expected_end_at"]),
];

/// Replace `slot` with `value` parsed as its type. On failure, returns the
/// field path (e.g. `banner.severity`) and a message without Rust type names.
fn set<T: DeserializeOwned>(
    key: &str,
    slot: &mut T,
    value: &Value,
) -> Result<(), (String, String)> {
    match serde_path_to_error::deserialize::<_, T>(value.clone()) {
        Ok(parsed) => {
            *slot = parsed;
            Ok(())
        }
        Err(e) => {
            let inner = e.path().to_string();
            let mut path = if inner == "." || inner.is_empty() {
                key.to_owned()
            } else {
                format!("{key}.{inner}")
            };
            let raw = e.into_inner().to_string();
            let raw = raw.split(" at line ").next().unwrap_or(&raw).to_owned();
            if let Some(field) = raw
                .strip_prefix("missing field `")
                .and_then(|f| f.strip_suffix('`'))
            {
                path = format!("{path}.{field}");
                return Err((path, "is required".into()));
            }
            let message = humanize(&raw, &path);
            Err((path, message))
        }
    }
}

/// Turn a serde message into one an administrator can act on.
pub fn humanize(raw: &str, path: &str) -> String {
    if path.ends_with("_at") {
        return "must be an RFC 3339 date-time, e.g. 2030-01-31T18:00:00Z".into();
    }
    if let Some((_, expected)) = raw
        .strip_prefix("unknown variant ")
        .and_then(|r| r.split_once("expected one of "))
    {
        return format!("must be one of {}", expected.replace('`', ""));
    }
    let expected = raw.rsplit_once("expected ").map_or("", |(_, e)| e);
    let what = if ["u32", "u64", "i32", "i64", "integer"]
        .iter()
        .any(|t| expected.contains(t))
    {
        "must be a whole number of at least 0"
    } else if expected.contains("string") {
        "must be text"
    } else if expected.contains("boolean") {
        "must be true or false"
    } else if expected.contains("struct") || expected.contains("map") {
        "must be an object"
    } else if expected.contains("sequence") {
        "must be a list"
    } else {
        "is invalid"
    };
    what.into()
}

/// Bidirectional-text controls, which can disguise how a name reads.
fn has_bidi_controls(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    })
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

fn add(errs: &mut Errors, path: &str, messages: impl IntoIterator<Item = String>) {
    let messages: Vec<String> = messages.into_iter().collect();
    if !messages.is_empty() {
        errs.entry(path.to_owned()).or_default().extend(messages);
    }
}

fn top(path: &str) -> &str {
    path.split('.').next().unwrap_or(path)
}

fn field<T: DeserializeOwned>(
    map: &Map<String, Value>,
    key: &str,
    slot: &mut T,
    problems: &mut BTreeMap<String, String>,
) {
    if let Some(v) = map.get(key)
        && let Err((path, message)) = set(key, slot, v)
    {
        problems.insert(key.to_owned(), format!("{path} {message}"));
    }
}

impl Settings {
    /// Read a stored document leniently: unknown keys are ignored (a newer
    /// release may have written them) and every unreadable or invalid value
    /// falls back to its default. Those are returned as `problems`
    /// (top-level key -> reason) so the doctor can report them.
    pub fn from_stored(doc: &Value) -> (Self, BTreeMap<String, String>) {
        let empty = Map::new();
        let map = doc.as_object().unwrap_or(&empty);
        let mut s = Self::default();
        let mut problems = BTreeMap::new();
        field(map, "instance_name", &mut s.instance_name, &mut problems);
        field(map, "logo_url", &mut s.logo_url, &mut problems);
        field(map, "default_theme", &mut s.default_theme, &mut problems);
        field(map, "banner", &mut s.banner, &mut problems);
        field(map, "signup", &mut s.signup, &mut problems);
        field(
            map,
            "default_project_visibility",
            &mut s.default_project_visibility,
            &mut problems,
        );
        field(
            map,
            "session_ttl_hours",
            &mut s.session_ttl_hours,
            &mut problems,
        );
        field(
            map,
            "max_token_lifetime_days",
            &mut s.max_token_lifetime_days,
            &mut problems,
        );
        field(
            map,
            "personal_spaces_enabled",
            &mut s.personal_spaces_enabled,
            &mut problems,
        );
        field(
            map,
            "public_access_enabled",
            &mut s.public_access_enabled,
            &mut problems,
        );
        field(
            map,
            "max_attachment_mib",
            &mut s.max_attachment_mib,
            &mut problems,
        );
        field(
            map,
            "max_project_attachments_mib",
            &mut s.max_project_attachments_mib,
            &mut problems,
        );
        field(
            map,
            "office_previews_enabled",
            &mut s.office_previews_enabled,
            &mut problems,
        );
        field(
            map,
            "unsafe_previews_enabled",
            &mut s.unsafe_previews_enabled,
            &mut problems,
        );
        field(map, "maintenance", &mut s.maintenance, &mut problems);
        // Values that parse but break the rules (e.g. edited by hand) are
        // not trusted either.
        let defaults = Self::default();
        for (path, messages) in s.problems(&|_| false) {
            let key = top(&path).to_owned();
            s.reset(&key, &defaults);
            problems
                .entry(key)
                .or_insert_with(|| format!("{path} {}", messages.join("; ")));
        }
        (s, problems)
    }

    fn reset(&mut self, key: &str, d: &Self) {
        match key {
            "instance_name" => self.instance_name.clone_from(&d.instance_name),
            "logo_url" => self.logo_url.clone_from(&d.logo_url),
            "banner" => self.banner.clone_from(&d.banner),
            "signup" => self.signup.clone_from(&d.signup),
            "session_ttl_hours" => self.session_ttl_hours = d.session_ttl_hours,
            "max_token_lifetime_days" => {
                self.max_token_lifetime_days = d.max_token_lifetime_days;
            }
            "max_attachment_mib" => self.max_attachment_mib = d.max_attachment_mib,
            "max_project_attachments_mib" => {
                self.max_project_attachments_mib = d.max_project_attachments_mib;
            }
            "maintenance" => self.maintenance.clone_from(&d.maintenance),
            _ => {}
        }
    }

    pub fn to_map(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    /// Apply a PATCH document. Unknown keys (also inside `banner`, `signup`
    /// and `maintenance`), values of the wrong shape and values that break
    /// the rules are all reported together as field errors. Nested objects
    /// are replaced whole.
    pub fn patched(&self, patch: &Map<String, Value>) -> ApiResult<Self> {
        let mut next = self.clone();
        let mut errs = Errors::new();
        let mut unparsed = BTreeSet::new();
        for (key, value) in patch {
            if let (Some((_, allowed)), Some(obj)) =
                (NESTED.iter().find(|(k, _)| k == key), value.as_object())
            {
                for k in obj.keys().filter(|k| !allowed.contains(&k.as_str())) {
                    add(
                        &mut errs,
                        &format!("{key}.{k}"),
                        ["is not a known setting".to_owned()],
                    );
                }
            }
            let n = &mut next;
            let applied = match key.as_str() {
                "instance_name" => set(key, &mut n.instance_name, value),
                "logo_url" => set(key, &mut n.logo_url, value),
                "default_theme" => set(key, &mut n.default_theme, value),
                "banner" => set(key, &mut n.banner, value),
                "signup" => set(key, &mut n.signup, value),
                "default_project_visibility" => set(key, &mut n.default_project_visibility, value),
                "session_ttl_hours" => set(key, &mut n.session_ttl_hours, value),
                "max_token_lifetime_days" => set(key, &mut n.max_token_lifetime_days, value),
                "personal_spaces_enabled" => set(key, &mut n.personal_spaces_enabled, value),
                "public_access_enabled" => set(key, &mut n.public_access_enabled, value),
                "max_attachment_mib" => set(key, &mut n.max_attachment_mib, value),
                "max_project_attachments_mib" => {
                    set(key, &mut n.max_project_attachments_mib, value)
                }
                "office_previews_enabled" => set(key, &mut n.office_previews_enabled, value),
                "unsafe_previews_enabled" => set(key, &mut n.unsafe_previews_enabled, value),
                "maintenance" => set(key, &mut n.maintenance, value),
                _ => Err((key.clone(), "is not a known setting".to_owned())),
            };
            if let Err((path, message)) = applied {
                unparsed.insert(key.clone());
                add(&mut errs, &path, [message]);
            }
        }
        next.normalize();
        let changed = |k: &str| patch.contains_key(k);
        for (path, messages) in next.problems(&changed) {
            if !unparsed.contains(top(&path)) {
                add(&mut errs, &path, messages);
            }
        }
        if errs.is_empty() {
            Ok(next)
        } else {
            Err(ApiError::Validation(errs))
        }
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
                .map(|d| normalize_entry(d))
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

    /// Rule violations. `changed(key)` says whether a top-level setting is
    /// being set now: only new values must lie in the future.
    fn problems(&self, changed: &dyn Fn(&str) -> bool) -> Errors {
        let mut errs = Errors::new();
        let now = Utc::now();
        add(
            &mut errs,
            "instance_name",
            users::text_errors(&self.instance_name, 1, MAX_INSTANCE_NAME),
        );
        if has_bidi_controls(&self.instance_name) {
            add(
                &mut errs,
                "instance_name",
                ["must not contain bidirectional text controls".to_owned()],
            );
        }
        if let Some(url) = &self.logo_url {
            add(&mut errs, "logo_url", users::avatar_url_errors(url));
        }
        if let Some(b) = &self.banner {
            add(
                &mut errs,
                "banner.message",
                markdown_errors(&b.message, MAX_BANNER),
            );
            if changed("banner") && b.expires_at.is_some_and(|t| t <= now) {
                add(
                    &mut errs,
                    "banner.expires_at",
                    ["must be in the future".to_owned()],
                );
            }
        }
        if let Some(policy) = &self.signup {
            add(
                &mut errs,
                "signup.allowed_domains",
                rule_errors(policy, MAX_DOMAINS),
            );
        }
        if let Some(h) = self.session_ttl_hours
            && !(1..=MAX_SESSION_TTL_HOURS).contains(&h)
        {
            add(
                &mut errs,
                "session_ttl_hours",
                [format!("must be between 1 and {MAX_SESSION_TTL_HOURS}")],
            );
        }
        if let Some(days) = self.max_token_lifetime_days {
            add(
                &mut errs,
                "max_token_lifetime_days",
                token_policy::days_error(days),
            );
        }
        self.attachment_problems(changed, &mut errs);
        let m = &self.maintenance;
        if let Some(msg) = &m.message {
            add(
                &mut errs,
                "maintenance.message",
                markdown_errors(msg, MAX_MAINTENANCE_MESSAGE),
            );
        }
        if changed("maintenance") && m.enabled && m.expected_end_at.is_some_and(|t| t <= now) {
            add(
                &mut errs,
                "maintenance.expected_end_at",
                ["must be in the future".to_owned()],
            );
        }
        errs
    }

    /// Lifetime for new sessions: the stored override, else the environment's.
    pub fn session_ttl(&self, env: std::time::Duration) -> std::time::Duration {
        self.session_ttl_hours
            .map_or(env, |h| std::time::Duration::from_hours(u64::from(h)))
    }

    fn attachment_problems(&self, changed: &dyn Fn(&str) -> bool, errs: &mut Errors) {
        for (key, value, max) in [
            (
                "max_attachment_mib",
                self.max_attachment_mib,
                MAX_ATTACHMENT_MIB,
            ),
            (
                "max_project_attachments_mib",
                self.max_project_attachments_mib,
                MAX_PROJECT_ATTACHMENTS_MIB,
            ),
        ] {
            if !(1..=max).contains(&value) {
                add(errs, key, [format!("must be between 1 and {max}")]);
            }
        }
        let (file, project) = (self.max_attachment_mib, self.max_project_attachments_mib);
        if (1..=MAX_ATTACHMENT_MIB).contains(&file) && project >= 1 && file > project {
            let (key, message) = if changed("max_attachment_mib") {
                (
                    "max_attachment_mib",
                    format!("must not be more than the space per project ({project})"),
                )
            } else {
                (
                    "max_project_attachments_mib",
                    format!("must be at least the size of the largest file ({file})"),
                )
            };
            add(errs, key, [message]);
        }
    }

    /// Unsafe formats have previews: only if office documents have them at all.
    pub fn unsafe_previews(&self) -> bool {
        self.office_previews_enabled && self.unsafe_previews_enabled
    }

    /// The largest file people can attach, in bytes.
    pub fn max_attachment_bytes(&self) -> u64 {
        u64::from(self.max_attachment_mib) << 20
    }

    /// The space the attachments of one project may take, in bytes.
    pub fn max_project_attachments_bytes(&self) -> u64 {
        u64::from(self.max_project_attachments_mib) << 20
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    fn patch(v: &Value) -> ApiResult<Settings> {
        Settings::default().patched(v.as_object().expect("object"))
    }

    fn errors(r: ApiResult<Settings>) -> Errors {
        match r {
            Err(ApiError::Validation(m)) => m,
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    fn fields(r: ApiResult<Settings>) -> Vec<String> {
        errors(r).into_keys().collect()
    }

    #[test]
    fn stored_documents_are_read_leniently_and_problems_reported() {
        let (s, problems) = Settings::from_stored(&json!({
            "instance_name": "Acme",
            "default_theme": "neon",
            "future_setting": true,
            "session_ttl_hours": 0,
            "max_token_lifetime_days": 31,
            "max_attachment_mib": 0,
            "max_project_attachments_mib": 70,
            "signup": { "mode": "domains", "allowed_domains": [] },
        }));
        assert_eq!(s.instance_name, "Acme");
        assert_eq!(s.default_theme, Theme::Dark);
        assert_eq!(s.session_ttl_hours, None, "invalid values are not trusted");
        assert_eq!(s.max_token_lifetime_days, None);
        assert_eq!(s.max_attachment_bytes(), 25 << 20);
        assert_eq!(s.max_project_attachments_bytes(), 70 << 20);
        assert!(s.signup.is_none());
        let keys: Vec<&String> = problems.keys().collect();
        assert_eq!(
            keys,
            [
                "default_theme",
                "max_attachment_mib",
                "max_token_lifetime_days",
                "session_ttl_hours",
                "signup"
            ]
        );
        assert!(problems["default_theme"].contains("must be one of dark, light, system"));
        let (d, none) = Settings::from_stored(&Value::Null);
        assert_eq!(d, Settings::default());
        assert!(none.is_empty());
    }

    #[test]
    fn patch_errors_are_human_and_reported_together() {
        let e = errors(patch(&json!({
            "default_theme": "neon",
            "session_ttl_hours": "12",
            "instance_name": " ",
            "maintenance": { "enable": true },
            "banner": { "severity": "loud" },
            "wat": 1,
        })));
        assert_eq!(e["default_theme"], ["must be one of dark, light, system"]);
        assert_eq!(
            e["session_ttl_hours"],
            ["must be a whole number of at least 0"]
        );
        assert_eq!(
            e["instance_name"],
            ["must be 1 to 100 characters"],
            "value errors too"
        );
        assert_eq!(e["maintenance.enable"], ["is not a known setting"]);
        assert!(e.contains_key("banner.severity") || e.contains_key("banner.message"));
        assert_eq!(e["wat"], ["is not a known setting"]);
        for msgs in e.values().flatten() {
            assert!(!msgs.contains("u32") && !msgs.contains('`'), "{msgs}");
        }
        assert_eq!(
            errors(patch(&json!({"banner": {"severity": "info"}})))["banner.message"],
            ["is required"]
        );
        assert_eq!(
            errors(patch(
                &json!({"maintenance": {"enabled": true, "expected_end_at": "soon"}})
            ))["maintenance.expected_end_at"],
            ["must be an RFC 3339 date-time, e.g. 2030-01-31T18:00:00Z"]
        );
    }

    #[test]
    fn value_rules() {
        for (body, field) in [
            (json!({"logo_url": "javascript:alert(1)"}), "logo_url"),
            (
                json!({"instance_name": "Acme\u{202E}gnp.exe"}),
                "instance_name",
            ),
            (
                json!({"signup": {"mode": "domains"}}),
                "signup.allowed_domains",
            ),
            (json!({"session_ttl_hours": 0}), "session_ttl_hours"),
            (json!({"max_attachment_mib": 0}), "max_attachment_mib"),
            (json!({"max_attachment_mib": 1025}), "max_attachment_mib"),
            (json!({"max_attachment_mib": null}), "max_attachment_mib"),
            (
                json!({"max_project_attachments_mib": 0}),
                "max_project_attachments_mib",
            ),
            (
                json!({"max_project_attachments_mib": 1_048_577}),
                "max_project_attachments_mib",
            ),
            (
                json!({"max_project_attachments_mib": 24}),
                "max_project_attachments_mib",
            ),
            (
                json!({"max_attachment_mib": 21, "max_project_attachments_mib": 20}),
                "max_attachment_mib",
            ),
            (
                json!({"banner": {"message": "x", "severity": "info", "expires_at": "2000-01-01T00:00:00Z"}}),
                "banner.expires_at",
            ),
            (
                json!({"banner": {"message": "a\u{0}b", "severity": "info"}}),
                "banner.message",
            ),
            (
                json!({"maintenance": {"enabled": true, "expected_end_at": "2000-01-01T00:00:00Z"}}),
                "maintenance.expected_end_at",
            ),
        ] {
            assert_eq!(fields(patch(&body)), [field], "{body}");
        }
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
        let keys: Vec<&String> = diff.keys().collect();
        assert_eq!(keys, ["banner", "instance_name", "signup"]);
        assert_eq!(diff["instance_name"]["before"], "OxiDocket");
        assert_eq!(diff["instance_name"]["after"], "Acme");
        let cleared = s
            .patched(json!({"banner": null}).as_object().unwrap())
            .unwrap();
        assert!(cleared.banner.is_none());
    }

    #[test]
    fn session_ttl_override() {
        let env = Duration::from_hours(2);
        assert_eq!(Settings::default().session_ttl(env), env);
        let s = patch(&json!({"session_ttl_hours": 3})).unwrap();
        assert_eq!(s.session_ttl(env), Duration::from_hours(3));
    }
}
