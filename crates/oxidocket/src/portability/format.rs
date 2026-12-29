// SPDX-License-Identifier: MPL-2.0

//! Archive format v2: the records (one NDJSON file per entity type), the
//! manifest, and their canonical encoding. `docs/export-format.md` is the
//! normative description; keep the two in sync.
//!
//! Determinism: records are typed structs (fixed field order), every file is
//! in the canonical order of [`Dataset::sort`] (exports reproduce it with
//! `ORDER BY`), and JSON objects inside records come from Postgres `jsonb`
//! (canonical key order). The same data always encodes to the same bytes.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

pub use crate::agile::import::{
    BoardRankRecord, BoardRecord, ColumnRecord, SprintIssueRecord, SprintRecord,
};
use crate::{
    auth::authz::ProjectRole,
    search::filters::FilterVisibility,
    work::{issues::Priority, projects::Visibility, statuses::StatusCategory},
};

/// `format` in every manifest.
pub const FORMAT: &str = "oxidocket-archive";
/// The archive format this build writes (and upgrades older ones to).
pub const FORMAT_VERSION: u32 = 2;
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

/// Shorten text echoed back in messages (values from an archive can be
/// arbitrarily long).
pub fn clip(s: &str) -> String {
    const MAX: usize = 200;
    if s.chars().count() <= MAX {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(MAX).collect::<String>())
    }
}

// ------------------------------------------------------------------ records

/// A user. Project archives carry only what a placeholder account keeps (id,
/// names, avatar) plus, on request, `email` as a hint for matching existing
/// accounts; it is never written to a created account. Full-instance
/// archives add `auth_source`, `external_id` and `account`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserRecord {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    /// `local`, `ldap`, `saml` or `oidc` (instance archives).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_source: Option<String>,
    /// The identity provider's subject (instance archives).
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

/// Instance-wide settings (full-instance archives): the administration
/// settings document and the local-login switch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsRecord {
    pub settings: Value,
    pub local_login_enabled: bool,
}

/// A single sign-on provider (full-instance archives). Secrets are never
/// exported: they must be entered again after an import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct ProviderRecord {
    pub id: Uuid,
    /// `ldap`, `oidc` or `saml`.
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub position: i32,
    pub config: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // the project's switches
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
    /// The areas that are on: tickets, pages, or both.
    pub tickets_enabled: bool,
    pub pages_enabled: bool,
    /// What people can read without signing on, if the instance allows that.
    #[serde(default)]
    pub tickets_public: bool,
    #[serde(default)]
    pub pages_public: bool,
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

/// A personal space (`project_id` of its members, files and pages is its id).
/// Plain only in the archive that its owner asked for; in a full-instance
/// archive it is sealed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceRecord {
    pub id: Uuid,
    pub name: String,
    pub owner_id: Option<Uuid>,
    pub visibility: Visibility,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A piece of a personal space in a full-instance archive (see
/// [`sealed`](super::sealed)): at most 1 MiB, sealed, in base64.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealedSpaceRecord {
    pub space_id: Uuid,
    pub owner_id: Option<Uuid>,
    /// From 0, without gaps.
    pub seq: i32,
    /// Nothing of the space comes after this one.
    pub last: bool,
    #[serde(with = "base64_bytes")]
    pub data: Vec<u8>,
}

/// A file that a text of its project refers to. Its media type is not here: it
/// is found from the bytes again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    /// Its bytes, in `attachment_data.ndjson`. Copies of a file share them.
    pub content_id: Uuid,
    pub uploaded_by: Option<Uuid>,
    pub name: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub created_at: DateTime<Utc>,
}

/// A page, in the trash or not. Its title and body are those of its current
/// version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct PageRecord {
    pub id: Uuid,
    /// The id in links (`/p/<short id>`).
    pub short_id: String,
    pub project_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub slug: String,
    /// The slug was chosen and does not follow the title.
    pub slug_is_custom: bool,
    pub rank: String,
    /// The current version.
    pub version: i32,
    pub created_by: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deleted_by: Option<Uuid>,
    /// The page that was moved to the trash and took this one along.
    pub trash_root_id: Option<Uuid>,
}

/// A saved title and body of a page. The numbers can have gaps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct PageVersionRecord {
    pub id: Uuid,
    pub page_id: Uuid,
    pub version: i32,
    pub title: String,
    pub body: String,
    pub author_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// A piece of the bytes of files, at most 1 MiB, in base64.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentDataRecord {
    pub content_id: Uuid,
    /// From 0, without gaps.
    pub seq: i32,
    #[serde(with = "base64_bytes")]
    pub data: Vec<u8>,
}

mod base64_bytes {
    use std::borrow::Cow;

    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = Cow::<str>::deserialize(d)?;
        STANDARD
            .decode(text.as_bytes())
            .map_err(|_| D::Error::custom("is not valid base64"))
    }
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

/// One recorded field change. Values embed the names (and ids) as they were
/// at the time of the change; imports remap the ids they change.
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

/// A saved search filter. Project archives carry only filters shared with
/// an exported project; full-instance archives carry them all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct SavedFilterRecord {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub name: String,
    pub description: String,
    pub oql: String,
    pub visibility: FilterVisibility,
    pub project_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A user's star on a saved filter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct FilterStarRecord {
    pub user_id: Uuid,
    pub filter_id: Uuid,
    pub starred_at: DateTime<Utc>,
}

/// A user's choice of notifications (instance archives only). Notifications
/// themselves are ephemeral and never exported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // one switch per notification reason
pub struct NotificationSettingsRecord {
    pub user_id: Uuid,
    pub mentioned: bool,
    pub assigned: bool,
    pub commented: bool,
    pub updated: bool,
    pub resolved: bool,
    pub updated_at: DateTime<Utc>,
}

macro_rules! define_entities {
    ($($variant:ident, $field:ident, $ty:ident, $file:literal;)*) => {
        /// The entity files, in archive order.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Entity { $($variant),* }

        /// One decoded record.
        #[derive(Debug, Clone)]
        pub enum Record { $($variant($ty)),* }

        impl Entity {
            pub const ALL: &[Entity] = &[$(Entity::$variant),*];

            pub fn file(self) -> &'static str {
                match self { $(Entity::$variant => $file),* }
            }

            /// The `counts` key in manifests and plans.
            pub fn count_key(self) -> &'static str {
                match self { $(Entity::$variant => stringify!($field)),* }
            }

            pub fn from_file(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|e| e.file() == name)
            }

            /// Decode one line of this entity's file.
            pub fn parse(self, line: &[u8]) -> Result<Record, serde_json::Error> {
                Ok(match self { $(Entity::$variant => Record::$variant(serde_json::from_slice(line)?)),* })
            }

            /// Decode a record after an upgrade rewrote it as JSON.
            pub fn from_value(self, value: Value) -> Result<Record, serde_json::Error> {
                Ok(match self { $(Entity::$variant => Record::$variant(serde_json::from_value(value)?)),* })
            }
        }

        impl Record {
            pub fn entity(&self) -> Entity {
                match self { $(Record::$variant(_) => Entity::$variant),* }
            }

            /// See [`Weight`].
            pub fn weight(&self) -> usize {
                match self { $(Record::$variant(r) => Weight::weight(r)),* }
            }
        }

        /// Everything an archive holds, in memory (Jira conversion, tests).
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct Dataset { $(pub $field: Vec<$ty>),* }

        impl Dataset {
            /// Encode as `(file name, NDJSON bytes)` in archive order.
            pub fn to_files(&self) -> Vec<(&'static str, Vec<u8>)> {
                vec![$(($file, encode(&self.$field))),*]
            }

            pub fn push(&mut self, record: Record) {
                match record { $(Record::$variant(r) => self.$field.push(r)),* }
            }

            pub fn counts(&self) -> BTreeMap<String, u64> {
                BTreeMap::from([$((stringify!($field).to_owned(), self.$field.len() as u64)),*])
            }
        }
    };
}

define_entities! {
    Users, users, UserRecord, "users.ndjson";
    Settings, settings, SettingsRecord, "instance_settings.ndjson";
    Providers, providers, ProviderRecord, "auth_providers.ndjson";
    Projects, projects, ProjectRecord, "projects.ndjson";
    Spaces, spaces, SpaceRecord, "spaces.ndjson";
    Members, members, MemberRecord, "members.ndjson";
    IssueTypes, issue_types, IssueTypeRecord, "issue_types.ndjson";
    Statuses, statuses, StatusRecord, "statuses.ndjson";
    Transitions, transitions, TransitionRecord, "transitions.ndjson";
    Attachments, attachments, AttachmentRecord, "attachments.ndjson";
    Pages, pages, PageRecord, "pages.ndjson";
    Issues, issues, IssueRecord, "issues.ndjson";
    Comments, comments, CommentRecord, "comments.ndjson";
    Links, links, LinkRecord, "links.ndjson";
    Watchers, watchers, WatcherRecord, "watchers.ndjson";
    History, history, HistoryRecord, "history.ndjson";
    Boards, boards, BoardRecord, "boards.ndjson";
    BoardColumns, board_columns, ColumnRecord, "board_columns.ndjson";
    BoardRanks, board_ranks, BoardRankRecord, "board_ranks.ndjson";
    Sprints, sprints, SprintRecord, "sprints.ndjson";
    SprintIssues, sprint_issues, SprintIssueRecord, "sprint_issues.ndjson";
    SavedFilters, saved_filters, SavedFilterRecord, "saved_filters.ndjson";
    FilterStars, filter_stars, FilterStarRecord, "saved_filter_stars.ndjson";
    NotificationSettings, notification_settings, NotificationSettingsRecord, "notification_settings.ndjson";
    PageVersions, page_versions, PageVersionRecord, "page_versions.ndjson";
    AttachmentData, attachment_data, AttachmentDataRecord, "attachment_data.ndjson";
    SealedSpaces, sealed_spaces, SealedSpaceRecord, "sealed_spaces.ndjson";
}

impl Entity {
    /// Files written only to instance archives (project archives leave them
    /// out entirely, so readers that predate them see nothing new).
    pub fn instance_only_file(self) -> bool {
        matches!(self, Self::NotificationSettings | Self::SealedSpaces)
    }

    /// What a personal space consists of.
    pub fn in_a_space(self) -> bool {
        matches!(
            self,
            Self::Spaces
                | Self::Members
                | Self::Attachments
                | Self::Pages
                | Self::PageVersions
                | Self::AttachmentData
        )
    }

    /// Mostly text or bytes that may well repeat, in few and long records:
    /// that they compress a lot does not make an archive suspicious.
    pub fn is_bulk(self) -> bool {
        matches!(
            self,
            Self::PageVersions | Self::AttachmentData | Self::SealedSpaces
        )
    }

    /// The check of an archive keeps something of each record.
    pub fn is_remembered(self) -> bool {
        !matches!(
            self,
            Self::History | Self::AttachmentData | Self::SealedSpaces
        )
    }
}

/// Roughly how much memory a record holds: its text and JSON values (the
/// rest is small). Export and import batches are bounded by it, so a few
/// huge rows (up to the 8 MiB line limit) cannot pile up.
pub trait Weight {
    fn weight(&self) -> usize {
        ROW_WEIGHT
    }
}

const ROW_WEIGHT: usize = 128;

fn value_weight(v: &Value) -> usize {
    match v {
        Value::String(s) => 24 + s.len(),
        Value::Array(items) => 24 + items.iter().map(value_weight).sum::<usize>(),
        Value::Object(map) => {
            24 + map
                .iter()
                .map(|(k, v)| 48 + k.len() + value_weight(v))
                .sum::<usize>()
        }
        _ => 16,
    }
}

impl Weight for IssueRecord {
    fn weight(&self) -> usize {
        ROW_WEIGHT
            + self.summary.len()
            + self.description.len()
            + self.labels.iter().map(String::len).sum::<usize>()
    }
}

impl Weight for CommentRecord {
    fn weight(&self) -> usize {
        ROW_WEIGHT + self.body.len()
    }
}

impl Weight for PageVersionRecord {
    fn weight(&self) -> usize {
        ROW_WEIGHT + self.title.len() + self.body.len()
    }
}

impl Weight for AttachmentDataRecord {
    fn weight(&self) -> usize {
        // Its line holds it a second time, in base64.
        ROW_WEIGHT + self.data.len() * 3
    }
}

impl Weight for SealedSpaceRecord {
    fn weight(&self) -> usize {
        ROW_WEIGHT + self.data.len() * 3
    }
}

impl Weight for HistoryRecord {
    fn weight(&self) -> usize {
        ROW_WEIGHT
            + self.old_value.as_ref().map_or(0, value_weight)
            + self.new_value.as_ref().map_or(0, value_weight)
    }
}

impl Weight for SettingsRecord {
    fn weight(&self) -> usize {
        ROW_WEIGHT + value_weight(&self.settings)
    }
}

macro_rules! small_records {
    ($($ty:ty),*) => { $(impl Weight for $ty {})* };
}

small_records!(
    UserRecord,
    ProviderRecord,
    ProjectRecord,
    SpaceRecord,
    MemberRecord,
    IssueTypeRecord,
    StatusRecord,
    TransitionRecord,
    AttachmentRecord,
    PageRecord,
    LinkRecord,
    WatcherRecord,
    BoardRecord,
    ColumnRecord,
    BoardRankRecord,
    SprintRecord,
    SprintIssueRecord,
    SavedFilterRecord,
    FilterStarRecord,
    NotificationSettingsRecord
);

/// One NDJSON line (with its newline).
pub fn line<T: Serialize>(row: &T, out: &mut Vec<u8>) {
    // Serializing plain structs of owned data cannot fail.
    if serde_json::to_writer(&mut *out, row).is_ok() {
        out.push(b'\n');
    }
}

fn encode<T: Serialize>(rows: &[T]) -> Vec<u8> {
    let mut out = Vec::new();
    for row in rows {
        line(row, &mut out);
    }
    out
}

/// Decode a whole NDJSON file (tests and small files).
pub fn decode<T: DeserializeOwned>(file: &str, bytes: &[u8]) -> Result<Vec<T>, FormatError> {
    bytes
        .split_inclusive(|b| *b == b'\n')
        .enumerate()
        .map(|(i, line)| {
            serde_json::from_slice(line).map_err(|e| line_error(file, i as u64 + 1, &e))
        })
        .collect()
}

/// "users.ndjson line 3: …", without serde's position noise.
pub fn line_error(file: &str, line: u64, e: &serde_json::Error) -> FormatError {
    let msg = e.to_string();
    let msg = msg.rfind(" at line ").map_or(msg.as_str(), |i| &msg[..i]);
    FormatError::new(format!("{file} line {line}: {}", clip(msg)))
}

impl Dataset {
    /// Put every file in canonical order. Sorts are stable, so history rows
    /// with equal keys keep their (insertion) order.
    pub fn sort(&mut self) {
        self.users.sort_by_key(|u| u.id);
        self.providers.sort_by_key(|p| p.id);
        self.projects.sort_by(|a, b| a.key.cmp(&b.key));
        self.spaces.sort_by_key(|s| s.id);
        self.sealed_spaces.sort_by_key(|b| (b.space_id, b.seq));
        self.members.sort_by_key(|m| (m.project_id, m.user_id));
        self.issue_types
            .sort_by_key(|t| (t.project_id, t.position, t.id));
        self.statuses
            .sort_by_key(|s| (s.project_id, s.position, s.id));
        self.transitions
            .sort_by_key(|t| (t.project_id, t.from_status_id, t.to_status_id));
        self.attachments.sort_by_key(|a| (a.project_id, a.id));
        self.pages.sort_by_key(|p| (p.project_id, p.id));
        self.page_versions.sort_by_key(|v| (v.page_id, v.version));
        self.attachment_data.sort_by_key(|d| (d.content_id, d.seq));
        self.issues.sort_by_key(|i| (i.project_id, i.number));
        self.comments
            .sort_by_key(|c| (c.issue_id, c.created_at, c.id));
        self.links.sort_by_key(|l| l.id);
        self.watchers.sort_by_key(|w| (w.issue_id, w.user_id));
        self.history.sort_by_key(|h| (h.issue_id, h.at));
        self.saved_filters.sort_by_key(|f| f.id);
        self.filter_stars.sort_by_key(|s| (s.filter_id, s.user_id));
        self.notification_settings.sort_by_key(|s| s.user_id);
        // Agile files keep the order of `agile::import::export_project`.
    }

    /// Decode in-memory files (tests).
    pub fn from_files(files: &BTreeMap<String, Vec<u8>>) -> Result<Self, FormatError> {
        let mut ds = Self::default();
        for entity in Entity::ALL {
            if let Some(bytes) = files.get(entity.file()) {
                for (i, l) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
                    ds.push(
                        entity
                            .parse(l)
                            .map_err(|e| line_error(entity.file(), i as u64 + 1, &e))?,
                    );
                }
            }
        }
        Ok(ds)
    }
}

/// What a record carries that only a full-instance archive may contain:
/// instance settings, SSO providers, account state and sign-in identities,
/// saved filters that are not shared with a project, and notification
/// settings.
fn instance_only(record: &Record) -> Option<&'static str> {
    match record {
        Record::Settings(_) => Some("instance settings"),
        Record::Providers(_) => Some("single sign-on providers"),
        Record::NotificationSettings(_) => Some("notification settings"),
        Record::Users(u)
            if u.account.is_some() || u.auth_source.is_some() || u.external_id.is_some() =>
        {
            Some("account state and sign-on identities of users")
        }
        Record::SavedFilters(f)
            if f.visibility != FilterVisibility::Project || f.project_id.is_none() =>
        {
            Some("private and public saved filters")
        }
        _ => None,
    }
}

/// Refuse a record that an archive of this scope cannot have, on upload and
/// again at apply: a project archive never touches instance-wide data, that of a
/// space nothing else, and spaces are never plain in a full-instance archive.
pub fn check_scope(
    scope: ScopeKind,
    file: &str,
    line: u64,
    record: &Record,
) -> Result<(), FormatError> {
    if scope == ScopeKind::Instance {
        return match record {
            Record::Spaces(_) => Err(FormatError::new(format!(
                "{file} line {line}: personal projects in a full-instance archive must be sealed"
            ))),
            _ => Ok(()),
        };
    }
    let entity = record.entity();
    let what = match instance_only(record) {
        Some(what) => what,
        None if entity == Entity::SealedSpaces => "sealed personal projects",
        None if scope == ScopeKind::Project && entity == Entity::Spaces => {
            return Err(FormatError::new(format!(
                "{file} line {line}: a project archive cannot have personal projects"
            )));
        }
        None if scope == ScopeKind::Space && !(entity.in_a_space() || entity == Entity::Users) => {
            return Err(FormatError::new(format!(
                "{file} line {line}: the archive of a personal project cannot have this"
            )));
        }
        None => return Ok(()),
    };
    Err(FormatError::new(format!(
        "{file} line {line}: {what} can only come from a full-instance archive \
         (POST /admin/import); this {} archive was refused",
        scope.as_str()
    )))
}

/// Whether a JSON line, once decoded, holds a NUL character (which Postgres
/// text cannot store) in any string, at any depth. The text `\u0000` itself
/// (escaped as `\\u0000` in JSON) is ordinary text and is not a NUL. The raw
/// bytes are only a cheap pre-filter.
pub fn has_nul(line: &[u8]) -> bool {
    if !line.windows(6).any(|w| w.eq_ignore_ascii_case(br"\u0000")) {
        return false;
    }
    serde_json::from_slice::<Value>(line).is_ok_and(|v| value_has_nul(&v))
}

fn value_has_nul(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains('\0'),
        Value::Array(items) => items.iter().any(value_has_nul),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| k.contains('\0') || value_has_nul(v)),
        _ => false,
    }
}

/// Replace NUL characters in every string of `v` with U+FFFD (for storing
/// reports in `jsonb`; the data itself is refused, not altered).
pub fn without_nul(v: &mut Value) {
    match v {
        Value::String(s) if s.contains('\0') => *s = s.replace('\0', "\u{fffd}"),
        Value::Array(items) => items.iter_mut().for_each(without_nul),
        Value::Object(map) if map.keys().any(|k| k.contains('\0')) => {
            *map = std::mem::take(map)
                .into_iter()
                .map(|(k, mut v)| {
                    without_nul(&mut v);
                    (k.replace('\0', "\u{fffd}"), v)
                })
                .collect();
        }
        Value::Object(map) => map.values_mut().for_each(without_nul),
        _ => {}
    }
}

// ----------------------------------------------------------------- manifest

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Project,
    /// A personal space, for its owner.
    Space,
    Instance,
}

impl ScopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Space => "space",
            Self::Instance => "instance",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "instance" => Self::Instance,
            "space" => Self::Space,
            _ => Self::Project,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub kind: ScopeKind,
    /// Project scope: the keys of the exported projects at export time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_keys: Vec<String>,
}

/// What optional, sensitive data the archive carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Includes {
    /// User emails (in project archives a matching hint only).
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
    /// Full-instance archives: names the key that personal spaces are sealed
    /// with. Only an instance with the same secret key can open them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spaces_key: Option<String>,
    /// Records per entity type.
    pub counts: BTreeMap<String, u64>,
    /// Every other member of the archive, with its size and SHA-256 (hex).
    pub files: BTreeMap<String, FileEntry>,
}

// --------------------------------------------------------------- upgrading

/// One format upgrade: `UPGRADES[i]` turns version `i + 1` into `i + 2`.
/// Archives are read as a stream, so an upgrade rewrites the manifest and
/// then each record (as JSON) of each file as it is read. A new version
/// adds its step here; readers only ever see the current one. Hashes are verified
/// on the original bytes.
pub struct Upgrade {
    pub manifest: fn(&mut Value) -> Result<(), FormatError>,
    pub record: fn(&str, &mut Value) -> Result<(), FormatError>,
}

pub const UPGRADES: &[Upgrade] = &[Upgrade {
    manifest: |_| Ok(()),
    record: projects_have_areas,
}];

/// Version 2: the areas of a project can be switched off. (Pages and
/// attachments came along, in files that a version 1 archive does not have.)
#[allow(clippy::unnecessary_wraps)] // must match `Upgrade`
fn projects_have_areas(file: &str, record: &mut Value) -> Result<(), FormatError> {
    if file == Entity::Projects.file()
        && let Some(project) = record.as_object_mut()
    {
        for area in ["tickets_enabled", "pages_enabled"] {
            project.insert(area.to_owned(), Value::Bool(true));
        }
    }
    Ok(())
}

/// Check `manifest["format"]` and bring the manifest to [`FORMAT_VERSION`]
/// with `steps`. Returns the version the archive was written in.
pub fn upgrade_manifest(manifest: &mut Value, steps: &[Upgrade]) -> Result<u32, FormatError> {
    if manifest["format"] != FORMAT {
        return Err(FormatError::new(
            "not an OxiDocket archive (manifest.format is wrong)",
        ));
    }
    let written = manifest["format_version"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v >= 1)
        .ok_or_else(|| FormatError::new("manifest.format_version must be a positive integer"))?;
    let latest = u32::try_from(steps.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    if written > latest {
        return Err(FormatError::new(format!(
            "archive format {written} is newer than this server supports ({latest}); upgrade OxiDocket first"
        )));
    }
    for step in &steps[usize::try_from(written - 1).unwrap_or(0)..] {
        (step.manifest)(manifest)?;
    }
    manifest["format_version"] = Value::from(latest);
    Ok(written)
}

/// Upgrade one record written in format `written`.
pub fn upgrade_record(
    file: &str,
    record: &mut Value,
    written: u32,
    steps: &[Upgrade],
) -> Result<(), FormatError> {
    for step in &steps[usize::try_from(written - 1).unwrap_or(0)..] {
        (step.record)(file, record)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::unnecessary_wraps)] // must match `Upgrade`
    fn manifest_v2(m: &mut Value) -> Result<(), FormatError> {
        m["upgraded"] = Value::from("v2");
        Ok(())
    }

    #[allow(clippy::unnecessary_wraps)] // must match `Upgrade`
    fn record_v2(file: &str, r: &mut Value) -> Result<(), FormatError> {
        r["file"] = Value::from(file);
        Ok(())
    }

    #[test]
    fn upgrades_run_in_order_and_newer_archives_are_refused() {
        let steps = &[Upgrade {
            manifest: manifest_v2,
            record: record_v2,
        }];
        let mut m = serde_json::json!({ "format": FORMAT, "format_version": 1 });
        assert_eq!(upgrade_manifest(&mut m, steps).unwrap(), 1);
        assert_eq!(m["format_version"], 2);
        assert_eq!(m["upgraded"], "v2");
        let mut r = serde_json::json!({});
        upgrade_record("users.ndjson", &mut r, 1, steps).unwrap();
        assert_eq!(r["file"], "users.ndjson");
        let mut current = serde_json::json!({});
        upgrade_record("users.ndjson", &mut current, 2, steps).unwrap();
        assert_eq!(current, serde_json::json!({}));

        let mut newer = serde_json::json!({ "format": FORMAT, "format_version": 3 });
        let err = upgrade_manifest(&mut newer, steps).unwrap_err();
        assert!(err.0.contains("newer"), "{err}");
        let mut alien = serde_json::json!({ "format": "zip", "format_version": 1 });
        assert!(upgrade_manifest(&mut alien, steps).is_err());
        let mut zero = serde_json::json!({ "format": FORMAT, "format_version": 0 });
        assert!(upgrade_manifest(&mut zero, steps).is_err());
    }

    #[test]
    fn only_decoded_nul_characters_count() {
        assert!(has_nul(br#"{"a":"x\u0000y"}"#));
        assert!(has_nul(br#"{"a":{"b":["\u0000"]}}"#));
        // The text `\u0000` (a backslash, then u0000) is not a NUL.
        assert!(!has_nul(br#"{"a":"const nul = \"\\u0000\";"}"#));
        assert!(!has_nul(br#"{"a":"plain"}"#));
        let mut v =
            serde_json::json!({ "a": "x\u{0}", "b": ["\\u0000"], "k\u{0}": { "\u{0}": 1 } });
        without_nul(&mut v);
        assert_eq!(
            v,
            serde_json::json!({ "a": "x\u{fffd}", "b": ["\\u0000"], "k\u{fffd}": { "\u{fffd}": 1 } })
        );
    }

    #[test]
    fn malformed_lines_name_the_file_and_line_and_clip_values() {
        let err = decode::<WatcherRecord>("watchers.ndjson", b"{\"issue_id\":1}\n").unwrap_err();
        assert!(err.0.starts_with("watchers.ndjson line 1:"), "{err}");
        let long = format!("{{\"issue_id\":\"{}\"}}\n", "x".repeat(5000));
        let err = decode::<WatcherRecord>("watchers.ndjson", long.as_bytes()).unwrap_err();
        assert!(err.0.len() < 400, "{}", err.0.len());
        assert_eq!(decode::<WatcherRecord>("w", b"").unwrap(), []);
    }
}
