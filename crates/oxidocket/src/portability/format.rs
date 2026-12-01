//! Archive format v1: the records (one NDJSON file per entity type), the
//! manifest, and their canonical encoding. `docs/export-format.md` is the
//! normative description; keep the two in sync.
//!
//! Determinism: records are typed structs (fixed field order), every file is
//! sorted by [`Dataset::sort`], and JSON objects inside records come from
//! Postgres `jsonb` (canonical key order). The same data always encodes to the
//! same bytes.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    auth::authz::ProjectRole,
    work::{issues::Priority, projects::Visibility, statuses::StatusCategory},
};

/// `format` in every manifest.
pub const FORMAT: &str = "oxidocket-archive";
/// The archive format this build writes (and upgrades older ones to).
pub const FORMAT_VERSION: u32 = 1;
pub const MANIFEST: &str = "manifest.json";

/// An archive or format violation, reported to the importer as a 422.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct FormatError(pub String);

impl FormatError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl From<FormatError> for crate::error::ApiError {
    fn from(e: FormatError) -> Self {
        Self::invalid("archive", e.0)
    }
}

// ------------------------------------------------------------------ records

/// A user. Project archives carry only what a placeholder account can
/// reproduce; `account` (and `password_hash` inside it, on explicit opt-in)
/// appears only in full-instance archives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserRecord {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    /// Present when the exporter was an instance administrator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub auth_source: String,
    /// Present when the exporter was an instance administrator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRecord>,
}

/// Account state, full-instance archives only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRecord {
    pub is_admin: bool,
    pub is_active: bool,
    pub preferences: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_login_at: Option<DateTime<Utc>>,
    /// Argon2 PHC string; only with `include_password_hashes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct ProjectRecord {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub lead_id: Option<Uuid>,
    pub visibility: Visibility,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub is_archived: bool,
    pub transitions_restricted: bool,
    /// The last allocated issue number (may exceed the highest number left).
    pub issue_seq: i64,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct MemberRecord {
    pub project_id: Uuid,
    pub user_id: Uuid,
    pub role: ProjectRole,
    pub added_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct IssueTypeRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub level: i16,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct StatusRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct TransitionRecord {
    pub project_id: Uuid,
    pub from_status_id: Uuid,
    pub to_status_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct IssueRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub number: i64,
    pub type_id: Uuid,
    pub status_id: Uuid,
    pub summary: String,
    pub description: String,
    pub priority: Priority,
    pub assignee_id: Option<Uuid>,
    pub reporter_id: Option<Uuid>,
    pub labels: Vec<String>,
    pub due_date: Option<NaiveDate>,
    pub estimate: Option<f64>,
    pub parent_id: Option<Uuid>,
    pub rank: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct CommentRecord {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub author_id: Option<Uuid>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Stored link kinds: `relates` is symmetric and stored once per pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum LinkKind {
    Blocks,
    Relates,
    Duplicates,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct LinkRecord {
    pub id: Uuid,
    pub source_id: Uuid,
    pub target_id: Uuid,
    pub kind: LinkKind,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct WatcherRecord {
    pub issue_id: Uuid,
    pub user_id: Uuid,
    pub added_at: DateTime<Utc>,
}

/// One recorded field change. Values are copied verbatim: they embed the
/// names (and ids) as they were at the time of the change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct HistoryRecord {
    pub issue_id: Uuid,
    pub actor_id: Option<Uuid>,
    pub at: DateTime<Utc>,
    pub field: String,
    pub old_value: Option<Value>,
    pub new_value: Option<Value>,
}

/// Everything an archive holds, in memory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dataset {
    pub users: Vec<UserRecord>,
    pub projects: Vec<ProjectRecord>,
    pub members: Vec<MemberRecord>,
    pub issue_types: Vec<IssueTypeRecord>,
    pub statuses: Vec<StatusRecord>,
    pub transitions: Vec<TransitionRecord>,
    pub issues: Vec<IssueRecord>,
    pub comments: Vec<CommentRecord>,
    pub links: Vec<LinkRecord>,
    pub watchers: Vec<WatcherRecord>,
    pub history: Vec<HistoryRecord>,
}

/// Calls `$m!(field, "file name")` for every entity file, in archive order.
macro_rules! for_each_entity {
    ($m:ident) => {
        $m!(users, "users.ndjson");
        $m!(projects, "projects.ndjson");
        $m!(members, "members.ndjson");
        $m!(issue_types, "issue_types.ndjson");
        $m!(statuses, "statuses.ndjson");
        $m!(transitions, "transitions.ndjson");
        $m!(issues, "issues.ndjson");
        $m!(comments, "comments.ndjson");
        $m!(links, "links.ndjson");
        $m!(watchers, "watchers.ndjson");
        $m!(history, "history.ndjson");
    };
}

/// The entity files of format v1, in archive order.
pub const ENTITY_FILES: [&str; 11] = [
    "users.ndjson",
    "projects.ndjson",
    "members.ndjson",
    "issue_types.ndjson",
    "statuses.ndjson",
    "transitions.ndjson",
    "issues.ndjson",
    "comments.ndjson",
    "links.ndjson",
    "watchers.ndjson",
    "history.ndjson",
];

fn encode<T: Serialize>(rows: &[T]) -> Vec<u8> {
    let mut out = Vec::new();
    for row in rows {
        // Serializing plain structs of owned data cannot fail.
        if serde_json::to_writer(&mut out, row).is_ok() {
            out.push(b'\n');
        }
    }
    out
}

fn decode<T: DeserializeOwned>(file: &str, bytes: &[u8]) -> Result<Vec<T>, FormatError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| FormatError::new(format!("{file} is not valid UTF-8")))?;
    text.split_terminator('\n')
        .enumerate()
        .map(|(i, line)| {
            serde_json::from_str(line).map_err(|e| {
                FormatError::new(format!(
                    "{file} line {}: {}",
                    i + 1,
                    strip_position(&e.to_string())
                ))
            })
        })
        .collect()
}

fn strip_position(message: &str) -> &str {
    message
        .rfind(" at line ")
        .map_or(message, |i| &message[..i])
}

impl Dataset {
    /// Put every file in canonical order. Sorts are stable, so history rows
    /// with equal keys keep their (insertion) order.
    pub fn sort(&mut self) {
        self.users.sort_by_key(|u| u.id);
        self.projects.sort_by(|a, b| a.key.cmp(&b.key));
        self.members.sort_by_key(|m| (m.project_id, m.user_id));
        self.issue_types
            .sort_by_key(|t| (t.project_id, t.position, t.id));
        self.statuses
            .sort_by_key(|s| (s.project_id, s.position, s.id));
        self.transitions
            .sort_by_key(|t| (t.project_id, t.from_status_id, t.to_status_id));
        self.issues.sort_by_key(|i| (i.project_id, i.number));
        self.comments
            .sort_by_key(|c| (c.issue_id, c.created_at, c.id));
        self.links.sort_by_key(|l| l.id);
        self.watchers.sort_by_key(|w| (w.issue_id, w.user_id));
        self.history.sort_by_key(|h| (h.issue_id, h.at));
    }

    /// Encode as `(file name, NDJSON bytes)` in archive order.
    pub fn to_files(&self) -> Vec<(&'static str, Vec<u8>)> {
        let mut out = Vec::new();
        macro_rules! push {
            ($field:ident, $file:literal) => {
                out.push(($file, encode(&self.$field)));
            };
        }
        for_each_entity!(push);
        out
    }

    /// Decode the known entity files. Missing files are empty; other names
    /// are returned so the caller can warn about them.
    pub fn from_files(
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<(Self, Vec<String>), FormatError> {
        let mut ds = Self::default();
        macro_rules! pull {
            ($field:ident, $file:literal) => {
                if let Some(bytes) = files.get($file) {
                    ds.$field = decode($file, bytes)?;
                }
            };
        }
        for_each_entity!(pull);
        let known: BTreeSet<&str> = ENTITY_FILES.into_iter().collect();
        let unknown = files
            .keys()
            .filter(|f| !known.contains(f.as_str()))
            .cloned()
            .collect();
        Ok((ds, unknown))
    }

    pub fn counts(&self) -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        macro_rules! count {
            ($field:ident, $file:literal) => {
                out.insert(
                    stringify!($field).to_owned(),
                    u64::try_from(self.$field.len()).unwrap_or(u64::MAX),
                );
            };
        }
        for_each_entity!(count);
        out
    }
}

// ----------------------------------------------------------------- manifest

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Project,
    Instance,
}

impl ScopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Instance => "instance",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub kind: ScopeKind,
    /// The exported project's key (project scope only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_key: Option<String>,
}

/// What optional, sensitive data the archive carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Includes {
    /// User emails and external (SSO) ids.
    pub emails: bool,
    /// Password hashes (full-instance archives, explicit admin opt-in).
    pub password_hashes: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub bytes: u64,
    pub records: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub oxidocket_version: String,
    pub scope: Scope,
    pub created_at: DateTime<Utc>,
    pub includes: Includes,
    /// Records per entity type.
    pub counts: BTreeMap<String, u64>,
    /// Every other member of the archive, with its size and SHA-256 (hex).
    pub files: BTreeMap<String, FileEntry>,
}

// --------------------------------------------------------------- upgrading

/// Upgrades an archive one format version: `UPGRADES[i]` turns version
/// `i + 1` into `i + 2`, rewriting the manifest (as JSON) and member files in
/// place. Format v2 adds its step here; readers then only ever see the
/// current version. Hashes are verified before any upgrade runs.
pub type Upgrade = fn(&mut Value, &mut BTreeMap<String, Vec<u8>>) -> Result<(), FormatError>;

pub const UPGRADES: &[Upgrade] = &[];

/// Bring an archive written in `manifest["format_version"]` up to
/// [`FORMAT_VERSION`] using `steps` (normally [`UPGRADES`]).
pub fn upgrade(
    manifest: &mut Value,
    files: &mut BTreeMap<String, Vec<u8>>,
    steps: &[Upgrade],
) -> Result<(), FormatError> {
    if manifest["format"] != FORMAT {
        return Err(FormatError::new(
            "not an OxiDocket archive (manifest.format is wrong)",
        ));
    }
    let mut version = manifest["format_version"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v >= 1)
        .ok_or_else(|| FormatError::new("manifest.format_version must be a positive integer"))?;
    let latest = u32::try_from(steps.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    if version > latest {
        return Err(FormatError::new(format!(
            "archive format {version} is newer than this server supports ({latest}); upgrade OxiDocket first"
        )));
    }
    while version < latest {
        let step = steps[usize::try_from(version - 1).unwrap_or(usize::MAX)];
        step(manifest, files)?;
        version += 1;
        manifest["format_version"] = Value::from(version);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_run_in_order_and_newer_archives_are_refused() {
        #[allow(clippy::unnecessary_wraps)] // must match `Upgrade`
        fn v1_to_v2(
            m: &mut Value,
            files: &mut BTreeMap<String, Vec<u8>>,
        ) -> Result<(), FormatError> {
            m["upgraded"] = Value::from("v2");
            files.insert("boards.ndjson".into(), Vec::new());
            Ok(())
        }
        let steps: &[Upgrade] = &[v1_to_v2];
        let mut m = serde_json::json!({ "format": FORMAT, "format_version": 1 });
        let mut files = BTreeMap::new();
        upgrade(&mut m, &mut files, steps).unwrap();
        assert_eq!(m["format_version"], 2);
        assert_eq!(m["upgraded"], "v2");
        assert!(files.contains_key("boards.ndjson"));

        let mut newer = serde_json::json!({ "format": FORMAT, "format_version": 3 });
        let err = upgrade(&mut newer, &mut files, steps).unwrap_err();
        assert!(err.0.contains("newer"), "{err}");
        let mut alien = serde_json::json!({ "format": "zip", "format_version": 1 });
        assert!(upgrade(&mut alien, &mut files, steps).is_err());
        let mut zero = serde_json::json!({ "format": FORMAT, "format_version": 0 });
        assert!(upgrade(&mut zero, &mut files, steps).is_err());
    }

    #[test]
    fn malformed_lines_name_the_file_and_line() {
        let err = decode::<WatcherRecord>("watchers.ndjson", b"{\"issue_id\":1}\n").unwrap_err();
        assert!(err.0.starts_with("watchers.ndjson line 1:"), "{err}");
        let err = decode::<WatcherRecord>("watchers.ndjson", b"\xff\n").unwrap_err();
        assert!(err.0.contains("UTF-8"), "{err}");
        assert_eq!(decode::<WatcherRecord>("w", b"").unwrap(), []);
    }
}
