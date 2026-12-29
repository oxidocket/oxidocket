// SPDX-License-Identifier: MPL-2.0

//! Reading an uploaded archive once: everything that can be checked without
//! the database. Every record goes through the same field validators the
//! import uses (`work::import`), references are resolved inside the archive,
//! and the hierarchy is checked, so problems show up in the dry run with the
//! file, line, record and field instead of failing the apply.
//!
//! The result ([`Analysis`]) is stored with the upload. Dry runs combine it
//! with the instance's current state without reading the archive again.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    analysis_pages::{Files, Pages},
    analysis_spaces::{Sealed, SpaceSummary},
    codec::{At, Visitor},
    format::{
        Entity, FormatError, Manifest, ProjectRecord, ProviderRecord, Record, ScopeKind,
        UserRecord, clip,
    },
};
use crate::{
    crypto::SecretKey,
    error::ApiError,
    work::{
        import::{
            ImportedChange, ImportedComment, ImportedIssue, ImportedIssueType, ImportedProject,
            ImportedStatus,
        },
        rank,
    },
};

/// One problem or note, precise enough for a person to find and fix it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Finding {
    /// Stable machine code, e.g. `invalid_field`, `missing_reference`, `key_taken`.
    pub code: String,
    /// A complete sentence for people, including where.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    /// The record: an issue key, project key, username or id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// How many items this covers (for summarized findings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

impl Finding {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            file: None,
            line: None,
            record: None,
            field: None,
            count: None,
        }
    }

    /// A finding about one record of a file.
    pub fn at(code: &str, at: At, record: &str, field: Option<&str>, problem: &str) -> Self {
        let field_part = field.map_or_else(String::new, |f| format!("{f} "));
        Self {
            code: code.to_owned(),
            message: format!(
                "{} line {} ({}): {field_part}{}",
                at.file(),
                at.line,
                clip(record),
                clip(problem)
            ),
            file: Some(at.file().to_owned()),
            line: Some(at.line),
            record: Some(clip(record)),
            field: field.map(str::to_owned),
            count: None,
        }
    }

    #[must_use]
    pub fn count(mut self, n: u64) -> Self {
        self.count = Some(n);
        self
    }
}

/// A user as the dry run needs it (password hashes never leave the archive).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSummary {
    pub record: UserRecord,
    pub has_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub record: ProjectRecord,
    pub issues: u64,
    /// In the trash or not.
    #[serde(default)]
    pub pages: u64,
    /// What its files take.
    #[serde(default)]
    pub attachment_bytes: i64,
    pub type_ids: Vec<Uuid>,
    pub status_ids: Vec<Uuid>,
}

/// What an archive holds, from one read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Analysis {
    pub manifest: Manifest,
    pub users: Vec<UserSummary>,
    pub projects: Vec<ProjectSummary>,
    #[serde(default)]
    pub spaces: Vec<SpaceSummary>,
    pub providers: Vec<ProviderRecord>,
    /// Instance settings are included (instance archives).
    pub settings: Option<super::format::SettingsRecord>,
    pub counts: BTreeMap<String, u64>,
    pub errors: Vec<Finding>,
    pub warnings: Vec<Finding>,
    /// Saved filters and boards whose OQL names projects that are not in
    /// the archive (the plan checks what those names mean here).
    #[serde(default)]
    pub outside_refs: Vec<OutsideRefs>,
}

impl Analysis {
    /// What it is an archive of. (Not where it was sent, which is what the row of the
    /// upload says: one of a personal space comes with projects.) The import's job and
    /// all its audit entries carry this, or they would tell of a space.
    pub fn scope(&self) -> ScopeKind {
        self.manifest.scope.kind
    }
}

/// Projects named in one query that the archive does not carry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutsideRefs {
    /// `saved filter` or `board`.
    pub what: String,
    pub name: String,
    pub file: String,
    pub line: u64,
    /// Project keys or names, as written in the query.
    pub projects: Vec<String>,
}

/// Errors listed before the rest are summarized: one bad reference tends to
/// repeat thousands of times.
const MAX_ERRORS: usize = 100;

#[derive(Clone, Copy)]
struct IssueIdx {
    project: Uuid,
    number: i64,
    type_id: Uuid,
    parent: Option<Uuid>,
    line: u64,
}

/// The [`Visitor`] that builds an [`Analysis`].
pub struct Analyzer {
    pub(super) expected: ScopeKind,
    pub(super) key: SecretKey,
    pub(super) manifest: Option<Manifest>,
    users: Vec<UserSummary>,
    pub(super) user_ids: HashSet<Uuid>,
    pub(super) projects: Vec<ProjectSummary>,
    pub(super) spaces: Vec<SpaceSummary>,
    pub(super) sealed: Sealed,
    pub(super) project_keys: HashMap<Uuid, String>,
    providers: Vec<ProviderRecord>,
    settings: Option<super::format::SettingsRecord>,
    types: HashMap<Uuid, (Uuid, i16)>,
    statuses: HashMap<Uuid, Uuid>,
    names: HashSet<(Entity, Uuid, String)>,
    issues: HashMap<Uuid, IssueIdx>,
    numbers: HashSet<(Uuid, i64)>,
    ranks: HashSet<(Uuid, u64)>,
    pub(super) ids: HashSet<Uuid>,
    links: HashSet<(Uuid, Uuid, super::format::LinkKind)>,
    watchers: HashSet<(Uuid, Uuid)>,
    counts: BTreeMap<String, u64>,
    pub(super) errors: Vec<Finding>,
    suppressed: u64,
    warnings: Vec<Finding>,
    boards: HashMap<Uuid, Uuid>,
    sprints: HashMap<Uuid, Uuid>,
    filters: HashSet<Uuid>,
    outside_refs: Vec<OutsideRefs>,
    pub(super) pages: Pages,
    pub(super) files: Files,
}

impl Analyzer {
    pub fn new(expected: ScopeKind, key: &SecretKey) -> Self {
        Self {
            expected,
            key: key.clone(),
            manifest: None,
            users: Vec::new(),
            user_ids: HashSet::new(),
            projects: Vec::new(),
            spaces: Vec::new(),
            sealed: Sealed::default(),
            project_keys: HashMap::new(),
            providers: Vec::new(),
            settings: None,
            types: HashMap::new(),
            statuses: HashMap::new(),
            names: HashSet::new(),
            issues: HashMap::new(),
            numbers: HashSet::new(),
            ranks: HashSet::new(),
            ids: HashSet::new(),
            links: HashSet::new(),
            watchers: HashSet::new(),
            counts: BTreeMap::new(),
            errors: Vec::new(),
            suppressed: 0,
            warnings: Vec::new(),
            boards: HashMap::new(),
            sprints: HashMap::new(),
            filters: HashSet::new(),
            outside_refs: Vec::new(),
            pages: Pages::default(),
            files: Files::default(),
        }
    }

    /// Note the projects `oql` names that this archive does not carry
    /// (matched by key or name, ignoring case).
    fn outside_projects(&mut self, at: At, what: &str, name: &str, oql: &str) {
        let carried = |r: &str| {
            self.projects.iter().any(|p| {
                p.record.key.eq_ignore_ascii_case(r)
                    || p.record.name.to_lowercase() == r.to_lowercase()
            })
        };
        let projects: Vec<String> = super::oql::project_refs(oql)
            .into_iter()
            .filter(|r| !carried(r))
            .collect();
        if !projects.is_empty() {
            self.outside_refs.push(OutsideRefs {
                what: what.to_owned(),
                name: super::format::clip(name),
                file: at.file().to_owned(),
                line: at.line,
                projects,
            });
        }
    }

    pub fn warn(&mut self, f: Finding) {
        self.warnings.push(f);
    }

    pub(super) fn error(&mut self, f: Finding) {
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(f);
        } else {
            self.suppressed += 1;
        }
    }

    /// Field validation errors from `work::import`, one finding per field.
    pub(super) fn invalid(&mut self, at: At, record: &str, result: Result<(), ApiError>) {
        match result {
            Ok(()) => {}
            Err(ApiError::Validation(fields)) => {
                for (field, messages) in fields {
                    for m in messages {
                        self.error(Finding::at("invalid_field", at, record, Some(&field), &m));
                    }
                }
            }
            Err(other) => self.error(Finding::at(
                "invalid_record",
                at,
                record,
                None,
                &other.to_string(),
            )),
        }
    }

    pub(super) fn unique_id(&mut self, at: At, record: &str, id: Uuid) {
        if !self.ids.insert(id) {
            self.error(Finding::at(
                "duplicate_id",
                at,
                record,
                Some("id"),
                "this id appears more than once in the archive",
            ));
        }
    }

    pub(super) fn user_ref(&mut self, at: At, record: &str, field: &str, id: Option<Uuid>) {
        if let Some(id) = id
            && !self.user_ids.contains(&id)
        {
            self.error(Finding::at(
                "missing_reference",
                at,
                record,
                Some(field),
                &format!("refers to user {id}, which is not in users.ndjson"),
            ));
        }
    }

    pub(super) fn project_ref(&mut self, at: At, record: &str, project: Uuid) -> bool {
        if self.project_keys.contains_key(&project) {
            true
        } else {
            self.error(Finding::at(
                "missing_reference",
                at,
                record,
                Some("project_id"),
                &format!("refers to project {project}, which is not in projects.ndjson"),
            ));
            false
        }
    }

    fn issue_key(&self, issue: Uuid) -> String {
        self.issues.get(&issue).map_or_else(
            || issue.to_string(),
            |i| {
                format!(
                    "{}-{}",
                    self.project_keys
                        .get(&i.project)
                        .map_or("?", String::as_str),
                    i.number
                )
            },
        )
    }

    fn issue_ref(&mut self, at: At, record: &str, field: &str, issue: Uuid) {
        if !self.issues.contains_key(&issue) {
            self.error(Finding::at(
                "missing_reference",
                at,
                record,
                Some(field),
                &format!("refers to issue {issue}, which is not in issues.ndjson"),
            ));
        }
    }

    fn unique_name(&mut self, at: At, entity: Entity, project: Uuid, name: &str) {
        if !self
            .names
            .insert((entity, project, name.trim().to_lowercase()))
        {
            self.error(Finding::at(
                "duplicate_name",
                at,
                name,
                Some("name"),
                "another record of this project has the same name (names are compared without case)",
            ));
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per entity type
    pub(super) fn check(&mut self, at: At, record: Record) {
        *self
            .counts
            .entry(at.entity.count_key().to_owned())
            .or_default() += 1;
        match record {
            Record::Users(u) => {
                let name = u.username.clone();
                self.unique_id(at, &name, u.id);
                self.user_ids.insert(u.id);
                if self.expected == ScopeKind::Instance {
                    self.sealed.note(&u);
                }
                let has_password = u
                    .account
                    .as_ref()
                    .is_some_and(|a| a.password_hash.is_some());
                let mut record = u;
                if let Some(a) = record.account.as_mut() {
                    a.password_hash = None;
                }
                self.users.push(UserSummary {
                    record,
                    has_password,
                });
            }
            Record::Settings(s) => {
                if self.settings.is_some() {
                    self.error(Finding::at(
                        "duplicate_record",
                        at,
                        "settings",
                        None,
                        "only one settings record is allowed",
                    ));
                }
                self.settings = Some(s);
            }
            Record::Providers(p) => {
                let name = p.name.clone();
                self.unique_id(at, &name, p.id);
                if !matches!(p.kind.as_str(), "ldap" | "oidc" | "saml") {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &name,
                        Some("kind"),
                        "must be ldap, oidc or saml",
                    ));
                }
                if !(1..=100).contains(&p.name.chars().count()) {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &name,
                        Some("name"),
                        "must be 1 to 100 characters",
                    ));
                }
                if !p.config.is_object() {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &name,
                        Some("config"),
                        "must be an object",
                    ));
                }
                self.unique_name(at, Entity::Providers, Uuid::nil(), &p.name);
                self.providers.push(p);
            }
            Record::Projects(p) => {
                let key = p.key.clone();
                self.unique_id(at, &key, p.id);
                if self.project_keys.values().any(|k| k == &p.key) {
                    self.error(Finding::at(
                        "duplicate_key",
                        at,
                        &key,
                        Some("key"),
                        "another project has the same key",
                    ));
                }
                self.invalid(at, &key, project_import(&p).validate());
                self.user_ref(at, &key, "lead_id", p.lead_id);
                self.user_ref(at, &key, "created_by", p.created_by);
                self.project_keys.insert(p.id, p.key.clone());
                self.projects.push(ProjectSummary {
                    record: p,
                    issues: 0,
                    pages: 0,
                    attachment_bytes: 0,
                    type_ids: Vec::new(),
                    status_ids: Vec::new(),
                });
            }
            Record::Spaces(s) => self.space(at, s),
            Record::SealedSpaces(b) => self.sealed_space(&b),
            Record::Members(m) => {
                let rec = format!(
                    "member {} of {}",
                    m.user_id,
                    self.project_keys
                        .get(&m.project_id)
                        .map_or("?", String::as_str)
                );
                self.project_ref(at, &rec, m.project_id);
                self.user_ref(at, &rec, "user_id", Some(m.user_id));
                self.space_member(at, &rec, &m);
            }
            Record::IssueTypes(t) => {
                let rec = t.name.clone();
                self.unique_id(at, &rec, t.id);
                if self.project_ref(at, &rec, t.project_id) {
                    self.unique_name(at, Entity::IssueTypes, t.project_id, &t.name);
                    if let Some(p) = self
                        .projects
                        .iter_mut()
                        .find(|p| p.record.id == t.project_id)
                    {
                        p.type_ids.push(t.id);
                    }
                }
                self.types.insert(t.id, (t.project_id, t.level));
                self.invalid(
                    at,
                    &rec,
                    ImportedIssueType {
                        id: t.id,
                        name: t.name,
                        description: t.description,
                        icon: t.icon,
                        color: t.color,
                        level: t.level,
                        position: t.position,
                        created_at: t.created_at,
                    }
                    .validate(),
                );
            }
            Record::Statuses(s) => {
                let rec = s.name.clone();
                self.unique_id(at, &rec, s.id);
                if self.project_ref(at, &rec, s.project_id) {
                    self.unique_name(at, Entity::Statuses, s.project_id, &s.name);
                    if let Some(p) = self
                        .projects
                        .iter_mut()
                        .find(|p| p.record.id == s.project_id)
                    {
                        p.status_ids.push(s.id);
                    }
                }
                self.statuses.insert(s.id, s.project_id);
                self.invalid(
                    at,
                    &rec,
                    ImportedStatus {
                        id: s.id,
                        name: s.name,
                        category: s.category,
                        color: s.color,
                        position: s.position,
                        created_at: s.created_at,
                    }
                    .validate(),
                );
            }
            Record::Transitions(t) => {
                if t.from_status_id == t.to_status_id {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        "transition",
                        Some("to_status_id"),
                        "a status cannot transition to itself",
                    ));
                }
                let ok = |s: &Uuid| self.statuses.get(s) == Some(&t.project_id);
                if !ok(&t.from_status_id) || !ok(&t.to_status_id) {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        "transition",
                        Some("from_status_id"),
                        "refers to a status that is not in this project",
                    ));
                }
            }
            Record::Attachments(a) => self.attachment(at, &a),
            Record::Pages(p) => self.page(at, p),
            Record::PageVersions(v) => self.page_version(at, &v),
            Record::AttachmentData(d) => self.attachment_data(at, &d),
            Record::Issues(i) => {
                self.files.used_by(i.project_id, &i.description);
                let key = format!(
                    "{}-{}",
                    self.project_keys
                        .get(&i.project_id)
                        .map_or("?", String::as_str),
                    i.number
                );
                self.unique_id(at, &key, i.id);
                self.project_ref(at, &key, i.project_id);
                if self.types.get(&i.type_id).map(|t| t.0) != Some(i.project_id) {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        &key,
                        Some("type_id"),
                        "refers to an issue type that is not in this project",
                    ));
                }
                if self.statuses.get(&i.status_id) != Some(&i.project_id) {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        &key,
                        Some("status_id"),
                        "refers to a status that is not in this project",
                    ));
                }
                if !self.numbers.insert((i.project_id, i.number)) {
                    self.error(Finding::at(
                        "duplicate_number",
                        at,
                        &key,
                        Some("number"),
                        "another issue of this project has the same number",
                    ));
                }
                if let Some(r) = rank::decode(&i.rank)
                    && !self.ranks.insert((i.project_id, r))
                {
                    self.error(Finding::at(
                        "duplicate_rank",
                        at,
                        &key,
                        Some("rank"),
                        "another issue of this project has the same rank",
                    ));
                }
                self.user_ref(at, &key, "assignee_id", i.assignee_id);
                self.user_ref(at, &key, "reporter_id", i.reporter_id);
                if let Some(p) = self
                    .projects
                    .iter_mut()
                    .find(|p| p.record.id == i.project_id)
                {
                    p.issues += 1;
                }
                self.issues.insert(
                    i.id,
                    IssueIdx {
                        project: i.project_id,
                        number: i.number,
                        type_id: i.type_id,
                        parent: i.parent_id,
                        line: at.line,
                    },
                );
                self.invalid(at, &key, issue_import(&i).checked().map(|_| ()));
            }
            Record::Comments(c) => {
                let rec = format!("comment {} on {}", c.id, self.issue_key(c.issue_id));
                self.unique_id(at, &rec, c.id);
                if let Some(issue) = self.issues.get(&c.issue_id) {
                    self.files.used_by(issue.project, &c.body);
                }
                self.issue_ref(at, &rec, "issue_id", c.issue_id);
                self.user_ref(at, &rec, "author_id", c.author_id);
                self.invalid(
                    at,
                    &rec,
                    ImportedComment {
                        id: c.id,
                        issue_id: c.issue_id,
                        author_id: c.author_id,
                        body: c.body,
                        created_at: c.created_at,
                        updated_at: c.updated_at,
                    }
                    .checked()
                    .map(|_| ()),
                );
            }
            Record::Links(l) => {
                let rec = format!(
                    "link {} -> {}",
                    self.issue_key(l.source_id),
                    self.issue_key(l.target_id)
                );
                self.unique_id(at, &rec, l.id);
                self.issue_ref(at, &rec, "source_id", l.source_id);
                self.issue_ref(at, &rec, "target_id", l.target_id);
                self.user_ref(at, &rec, "created_by", l.created_by);
                let pair =
                    if l.kind == super::format::LinkKind::Relates && l.target_id < l.source_id {
                        (l.target_id, l.source_id, l.kind)
                    } else {
                        (l.source_id, l.target_id, l.kind)
                    };
                if l.source_id == l.target_id {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("target_id"),
                        "an issue cannot link to itself",
                    ));
                } else if !self.links.insert(pair) {
                    self.error(Finding::at(
                        "duplicate_record",
                        at,
                        &rec,
                        None,
                        "the same link appears more than once",
                    ));
                }
            }
            Record::Watchers(w) => {
                let rec = format!("watcher {} of {}", w.user_id, self.issue_key(w.issue_id));
                self.issue_ref(at, &rec, "issue_id", w.issue_id);
                self.user_ref(at, &rec, "user_id", Some(w.user_id));
                if !self.watchers.insert((w.issue_id, w.user_id)) {
                    self.error(Finding::at(
                        "duplicate_record",
                        at,
                        &rec,
                        None,
                        "the same watcher appears more than once",
                    ));
                }
            }
            Record::History(h) => {
                let rec = format!("{} change of {}", h.field, self.issue_key(h.issue_id));
                self.issue_ref(at, &rec, "issue_id", h.issue_id);
                self.user_ref(at, &rec, "actor_id", h.actor_id);
                self.invalid(
                    at,
                    &rec,
                    ImportedChange {
                        issue_id: h.issue_id,
                        actor_id: h.actor_id,
                        at: h.at,
                        field: h.field,
                        old: serde_json::Value::Null,
                        new: serde_json::Value::Null,
                    }
                    .validate(),
                );
            }
            Record::Boards(b) => {
                let rec = b.name.clone();
                self.unique_id(at, &rec, b.id);
                self.project_ref(at, &rec, b.project_id);
                self.user_ref(at, &rec, "created_by", b.created_by);
                if b.name.trim().is_empty() || b.name.chars().count() > 80 {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("name"),
                        "must be 1 to 80 characters",
                    ));
                }
                if let Some(oql) = &b.filter_oql {
                    self.outside_projects(at, "board", &b.name, oql);
                }
                self.boards.insert(b.id, b.project_id);
            }
            Record::BoardColumns(c) => {
                let rec = c.name.clone();
                self.unique_id(at, &rec, c.id);
                match self.boards.get(&c.board_id).copied() {
                    None => self.error(Finding::at(
                        "missing_reference",
                        at,
                        &rec,
                        Some("board_id"),
                        "refers to a board that is not in boards.ndjson",
                    )),
                    Some(project) => {
                        if c.status_ids
                            .iter()
                            .any(|s| self.statuses.get(s) != Some(&project))
                        {
                            self.error(Finding::at(
                                "missing_reference",
                                at,
                                &rec,
                                Some("status_ids"),
                                "refers to a status that is not in the board's project",
                            ));
                        }
                    }
                }
            }
            Record::BoardRanks(r) => {
                let rec = format!(
                    "rank of {} on board {}",
                    self.issue_key(r.issue_id),
                    r.board_id
                );
                let board = self.boards.get(&r.board_id).copied();
                let issue = self.issues.get(&r.issue_id).map(|i| i.project);
                if board.is_none() || board != issue {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        &rec,
                        Some("issue_id"),
                        "the board or issue is missing, or they belong to different projects",
                    ));
                }
                if !rank::is_valid(&r.rank) {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("rank"),
                        "is not a valid rank",
                    ));
                }
            }
            Record::Sprints(sp) => {
                let rec = sp.name.clone();
                self.unique_id(at, &rec, sp.id);
                if self.boards.get(&sp.board_id) != Some(&sp.project_id) {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        &rec,
                        Some("board_id"),
                        "refers to a board that is not in this project",
                    ));
                }
                self.user_ref(at, &rec, "created_by", sp.created_by);
                if sp.name.trim().is_empty() || sp.name.chars().count() > 80 {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("name"),
                        "must be 1 to 80 characters",
                    ));
                }
                self.sprints.insert(sp.id, sp.project_id);
            }
            Record::SprintIssues(si) => {
                let rec = format!("{} in sprint {}", self.issue_key(si.issue_id), si.sprint_id);
                let sprint = self.sprints.get(&si.sprint_id).copied();
                let issue = self.issues.get(&si.issue_id).map(|i| i.project);
                if sprint.is_none() || sprint != issue || sprint != Some(si.project_id) {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        &rec,
                        Some("sprint_id"),
                        "the sprint or issue is missing, or they belong to different projects",
                    ));
                }
            }
            Record::SavedFilters(f) => {
                let rec = f.name.clone();
                self.unique_id(at, &rec, f.id);
                self.user_ref(at, &rec, "owner_id", Some(f.owner_id));
                if let Some(p) = f.project_id {
                    self.project_ref(at, &rec, p);
                }
                if f.name.trim().is_empty() || f.name.chars().count() > 100 {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("name"),
                        "must be 1 to 100 characters",
                    ));
                }
                if f.description.chars().count() > 1000 {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("description"),
                        "must be at most 1000 characters",
                    ));
                }
                if let Err(e) = crate::search::filters::validate(&f.oql) {
                    self.error(Finding::at(
                        "invalid_field",
                        at,
                        &rec,
                        Some("oql"),
                        &e.to_string(),
                    ));
                }
                self.unique_name(at, Entity::SavedFilters, f.owner_id, &f.name);
                self.outside_projects(at, "saved filter", &f.name, &f.oql);
                self.filters.insert(f.id);
            }
            Record::NotificationSettings(n) => {
                let rec = format!("notification settings of {}", n.user_id);
                self.user_ref(at, &rec, "user_id", Some(n.user_id));
            }
            Record::FilterStars(st) => {
                let rec = format!("star of {} on {}", st.user_id, st.filter_id);
                self.user_ref(at, &rec, "user_id", Some(st.user_id));
                if !self.filters.contains(&st.filter_id) {
                    self.error(Finding::at(
                        "missing_reference",
                        at,
                        &rec,
                        Some("filter_id"),
                        "refers to a filter that is not in saved_filters.ndjson",
                    ));
                }
            }
        }
    }

    /// Parents: inside the same project, higher in the hierarchy, no cycles
    /// (strictly decreasing levels make cycles impossible).
    fn check_parents(&mut self) {
        let mut problems = Vec::new();
        for (id, i) in &self.issues {
            let Some(parent) = i.parent else { continue };
            let key = self.issue_key(*id);
            let at = At {
                entity: Entity::Issues,
                line: i.line,
            };
            if parent == *id {
                problems.push(Finding::at(
                    "invalid_hierarchy",
                    at,
                    &key,
                    Some("parent_id"),
                    "an issue cannot be its own parent",
                ));
                continue;
            }
            match self.issues.get(&parent) {
                Some(p) if p.project == i.project => {
                    let level = |t: Uuid| self.types.get(&t).map_or(0, |t| t.1);
                    if level(p.type_id) <= level(i.type_id) {
                        problems.push(Finding::at(
                            "invalid_hierarchy",
                            at,
                            &key,
                            Some("parent_id"),
                            &format!(
                                "the parent {} must have an issue type higher in the hierarchy",
                                self.issue_key(parent)
                            ),
                        ));
                    }
                }
                _ => problems.push(Finding::at(
                    "missing_reference",
                    at,
                    &key,
                    Some("parent_id"),
                    "the parent is not an issue of the same project in issues.ndjson",
                )),
            }
        }
        problems.sort_by_key(|f| f.line);
        for p in problems {
            self.error(p);
        }
    }

    pub fn finish(mut self) -> Result<Analysis, FormatError> {
        self.finish_sealed();
        let manifest = self
            .manifest
            .take()
            .ok_or_else(|| FormatError::new("the archive has no manifest.json"))?;
        if self.expected == ScopeKind::Project && self.projects.is_empty() {
            self.error(Finding::new("no_projects", "the archive holds no project"));
        }
        if self.expected == ScopeKind::Space && self.spaces.is_empty() {
            self.error(Finding::new(
                "no_space",
                "the archive holds no personal project",
            ));
        }
        self.finish_pages();
        self.finish_files();
        if self.suppressed > 0 {
            let n = self.suppressed;
            self.errors
                .push(Finding::new("more_errors", format!("… and {n} more problems")).count(n));
        }
        // The owner's own archive says whom they shared their space with, and
        // adds nobody.
        if manifest.scope.kind == ScopeKind::Space {
            self.counts.remove("members");
        }
        Ok(Analysis {
            manifest,
            users: self.users,
            projects: self.projects,
            spaces: self.spaces,
            providers: self.providers,
            settings: self.settings,
            counts: self.counts,
            errors: self.errors,
            warnings: self.warnings,
            outside_refs: self.outside_refs,
        })
    }
}

/// The `work::import` view of a project record, for its validators.
pub fn project_import(p: &ProjectRecord) -> ImportedProject {
    ImportedProject {
        id: p.id,
        key: p.key.clone(),
        name: p.name.clone(),
        description: p.description.clone(),
        lead_id: p.lead_id,
        visibility: p.visibility,
        color: p.color.clone(),
        icon: p.icon.clone(),
        is_archived: p.is_archived,
        transitions_restricted: p.transitions_restricted,
        tickets_enabled: p.tickets_enabled,
        pages_enabled: p.pages_enabled,
        tickets_public: p.tickets_public,
        pages_public: p.pages_public,
        created_by: p.created_by,
        created_at: p.created_at,
        updated_at: p.updated_at,
    }
}

/// The `work::import` view of an issue record, for its validators.
pub fn issue_import(i: &super::format::IssueRecord) -> ImportedIssue {
    ImportedIssue {
        id: i.id,
        number: i.number,
        type_id: i.type_id,
        status_id: i.status_id,
        summary: i.summary.clone(),
        description: i.description.clone(),
        priority: i.priority,
        assignee_id: i.assignee_id,
        reporter_id: i.reporter_id,
        labels: i.labels.clone(),
        due_date: i.due_date,
        estimate: i.estimate,
        parent_id: i.parent_id,
        rank: Some(i.rank.clone()),
        created_at: i.created_at,
        updated_at: i.updated_at,
        resolved_at: i.resolved_at,
    }
}

impl Visitor for Analyzer {
    fn manifest(&mut self, m: &Manifest) -> Result<(), FormatError> {
        // Both are uploaded in the same place.
        if m.scope.kind == ScopeKind::Space && self.expected == ScopeKind::Project {
            self.expected = ScopeKind::Space;
        }
        // Refuse the wrong kind of archive at once, before reading the rest.
        if m.scope.kind != self.expected {
            return Err(FormatError::new(match self.expected {
                ScopeKind::Project | ScopeKind::Space => {
                    "this is a full-instance archive: import it with POST /admin/import"
                }
                ScopeKind::Instance if m.scope.kind == ScopeKind::Space => {
                    "this is the archive of a personal project: import it with POST /projects/import"
                }
                ScopeKind::Instance => {
                    "this is a project archive: import it with POST /projects/import"
                }
            }));
        }
        self.manifest = Some(m.clone());
        Ok(())
    }

    fn record(&mut self, at: At, record: Record) -> Result<(), FormatError> {
        super::format::check_scope(self.expected, at.file(), at.line, &record)?;
        self.check(at, record);
        Ok(())
    }

    fn nul(&mut self, at: At) {
        self.error(Finding::at(
            "invalid_text",
            at,
            &format!("record on line {}", at.line),
            None,
            "contains a NUL character (\\u0000), which cannot be stored",
        ));
    }

    fn end_file(&mut self, entity: Entity) -> Result<(), FormatError> {
        match entity {
            Entity::Issues => self.check_parents(),
            Entity::Pages => self.check_tree(),
            _ => {}
        }
        Ok(())
    }

    fn unknown_member(&mut self, name: &str) {
        self.warn(Finding::new(
            "unknown_file",
            format!(
                "{name} holds data this version of OxiDocket does not know; it will be ignored"
            ),
        ));
    }
}
