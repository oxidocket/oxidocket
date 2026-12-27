// SPDX-License-Identifier: MPL-2.0

//! The inserter of an import: records arrive in file order and are written
//! in the import's one transaction. The bulky entities (issues, comments,
//! links, watchers, history) are written in batches with multi-row inserts,
//! each inside a savepoint: if a batch fails, it is retried row by row to
//! name the record that caused it. Every row is still checked by the work
//! team's field validators first, and the project is locked once, so an
//! import scales linearly with its size.
//!
//! Ids are kept unless they already exist here: a project whose ids exist
//! is copied with new ids throughout, and single issues, comments, links and
//! filters whose ids happen to exist get new ids. Ids inside history values
//! (and boards, sprints and their history) follow.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{
    analysis::{issue_import, project_import},
    apply::ApplyError,
    codec::{At, Visitor},
    format::{
        Entity, FilterStarRecord, FormatError, LinkKind, Manifest, MemberRecord, Record,
        SavedFilterRecord, ScopeKind, SealedSpaceRecord, SettingsRecord, UserRecord, check_scope,
        clip,
    },
    oql::rekey_oql,
    plan::Resolution,
    sealed::{Opener, person_digest},
    text::{rekey_references, rewrite_mentions},
    write_pages::Contents,
};
use crate::{
    admin::settings::{self, Lock, Settings},
    agile::import::{self as agile_import, AgileData},
    attachments::{Owner, import::refer},
    auth::authz::ProjectRole,
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pages::import::ImportedVersion,
    pi,
    spaces::{self, import::ImportedSpace},
    text_links::{self, Source},
    work::{
        import::{
            self, ImportedChange, ImportedComment, ImportedIssue, ImportedIssueType, ImportedStatus,
        },
        issues::Priority,
        lock_project,
        projects::Visibility,
        statuses::Transition,
    },
};

/// Rows per multi-row insert.
const BATCH: usize = 500;
/// …or once its rows hold this much text, whichever comes first, so a few
/// huge rows (history values up to the 8 MiB line limit) stay bounded.
const BATCH_BYTES: usize = 8 << 20;
/// Decoded records in flight between the reader thread and the inserter.
pub const IN_FLIGHT_BYTES: usize = 16 << 20;

/// Old id -> new id for records whose ids are regenerated.
#[derive(Default)]
pub struct IdMap {
    /// Archive ids of projects copied with new ids.
    projects: HashSet<Uuid>,
    map: HashMap<Uuid, Uuid>,
}

impl IdMap {
    pub fn get(&self, id: Uuid) -> Uuid {
        self.map.get(&id).copied().unwrap_or(id)
    }
    /// The new id, if it got one.
    pub(super) fn changed(&self, id: Uuid) -> Option<Uuid> {
        self.map.get(&id).copied()
    }
    /// The archive's project is copied with new ids throughout.
    pub(super) fn is_copy(&self, project: Uuid) -> bool {
        self.projects.contains(&project)
    }
    pub(super) fn remapped(&self, id: Uuid) -> bool {
        self.map.contains_key(&id)
    }
    /// The id of a record whose owner may be remapped: fresh if so.
    pub(super) fn own(&mut self, remap: bool, id: Uuid) -> Uuid {
        if remap {
            *self.map.entry(id).or_insert_with(Uuid::now_v7)
        } else {
            id
        }
    }
    /// A new id for a record whose id already exists here.
    pub(super) fn fresh(&mut self, id: Uuid) {
        self.map.insert(id, Uuid::now_v7());
    }
}

/// Rewrite ids (and renamed issue keys) inside a history value, at any depth.
fn remap_value(v: &mut Value, ids: &IdMap, users: &HashMap<Uuid, Uuid>, keys: &[(String, String)]) {
    match v {
        Value::String(s) => {
            if let Ok(id) = Uuid::try_parse(s) {
                let new = users.get(&id).copied().unwrap_or_else(|| ids.get(id));
                if new != id {
                    *s = new.to_string();
                }
            } else if let Some((old, new)) = keys.iter().find(|(old, _)| {
                s.strip_prefix(old.as_str())
                    .and_then(|r| r.strip_prefix('-'))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            }) {
                *s = format!("{new}{}", &s[old.len()..]);
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|i| remap_value(i, ids, users, keys)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|i| remap_value(i, ids, users, keys)),
        _ => {}
    }
}

fn user(res: &Resolution, id: Uuid) -> Uuid {
    res.users.get(&id).copied().unwrap_or(id)
}

pub(super) fn user_opt(res: &Resolution, id: Option<Uuid>) -> Option<Uuid> {
    id.map(|i| user(res, i))
}

fn issue_key(keys: &HashMap<Uuid, String>, project: Uuid, number: i64) -> String {
    format!(
        "{}-{number}",
        keys.get(&project).map_or("?", String::as_str)
    )
}

pub(super) fn at_error(at: At, record: &str) -> impl Fn(ApiError) -> ApplyError + '_ {
    move |error| ApplyError {
        error,
        at: Some((at, record.to_owned())),
    }
}

/// A link row, ready to insert.
struct LinkRow {
    id: Uuid,
    source: Uuid,
    target: Uuid,
    kind: LinkKind,
    created_by: Option<Uuid>,
    created_at: DateTime<Utc>,
}

struct WatcherRow {
    issue_id: Uuid,
    user_id: Uuid,
    added_at: DateTime<Utc>,
}

/// Rows waiting for their multi-row insert, with where they came from.
#[derive(Default)]
struct Pending {
    issues: Vec<(At, String, Uuid, ImportedIssue)>,
    comments: Vec<(At, String, ImportedComment)>,
    links: Vec<(At, String, LinkRow)>,
    watchers: Vec<(At, String, WatcherRow)>,
    history: Vec<(At, String, ImportedChange)>,
    versions: Vec<(At, String, ImportedVersion)>,
    /// What the queued rows hold ([`Record::weight`]).
    bytes: usize,
}

impl Pending {
    /// Time for the multi-row inserts: by rows or by bytes.
    fn full(&self) -> bool {
        self.len() >= BATCH || self.bytes >= BATCH_BYTES
    }

    fn len(&self) -> usize {
        self.issues.len()
            + self.comments.len()
            + self.links.len()
            + self.watchers.len()
            + self.history.len()
            + self.versions.len()
    }
}

/// Which import it is, of what, and who started it.
#[derive(Debug, Clone, Copy)]
pub struct Import {
    pub id: Uuid,
    pub scope: ScopeKind,
    pub by: Uuid,
}

/// Inserts records as they arrive, in file order.
pub struct Writer<'a> {
    pub(super) conn: &'a mut PgConnection,
    events: &'a Events,
    /// Seals imported email addresses for their new rows.
    pub(super) key: &'a SecretKey,
    pub(super) res: &'a Resolution,
    import: Import,
    pub ids: IdMap,
    pub(super) renamed: Vec<(String, String)>,
    issue_seq: HashMap<Uuid, i64>,
    locked: HashSet<Uuid>,
    /// (issue, archive parent) to attach once every issue exists.
    parents: Vec<(Uuid, Uuid)>,
    issues_done: bool,
    members: HashMap<(Uuid, Uuid), ProjectRole>,
    /// The personal space that is being written, and its owner here.
    space_owner: Option<(Uuid, Option<Uuid>)>,
    /// Archive project id -> key here.
    pub keys: HashMap<Uuid, String>,
    /// Jira imports: `@archive_name` -> `@local_name`.
    mentions: Vec<(String, String)>,
    pending: Pending,
    agile: AgileData,
    /// New ids of the issues of copied projects (for their agile history).
    copied_issues: Vec<Uuid>,
    filters: Vec<(At, SavedFilterRecord)>,
    pub(super) contents: Contents,
    stars: Vec<FilterStarRecord>,
    settings: Vec<(At, SettingsRecord)>,
    /// Records given new ids because theirs already existed here.
    pub regenerated: u64,
}

impl<'a> Writer<'a> {
    pub fn new(
        conn: &'a mut PgConnection,
        events: &'a Events,
        key: &'a SecretKey,
        res: &'a Resolution,
        import: Import,
        mentions: Vec<(String, String)>,
    ) -> Self {
        Self {
            conn,
            events,
            key,
            res,
            import,
            ids: IdMap::default(),
            renamed: Vec::new(),
            issue_seq: HashMap::new(),
            locked: HashSet::new(),
            parents: Vec::new(),
            issues_done: false,
            members: HashMap::new(),
            space_owner: None,
            keys: HashMap::new(),
            mentions,
            pending: Pending::default(),
            agile: AgileData::default(),
            copied_issues: Vec::new(),
            filters: Vec::new(),
            contents: Contents::default(),
            stars: Vec::new(),
            settings: Vec::new(),
            regenerated: 0,
        }
    }

    /// Write one record (or queue it for its batch).
    #[allow(clippy::too_many_lines)] // one arm for each kind of record
    pub async fn record(&mut self, at: At, record: Record) -> Result<(), ApplyError> {
        if at.entity == Entity::Spaces {
            self.begin_space().await?;
        }
        // What comes later is written with the ids that these get.
        if at.entity > Entity::Attachments {
            self.write_files().await?;
        }
        if at.entity > Entity::Pages {
            self.write_pages().await?;
        }
        if at.entity > Entity::Issues {
            self.finish_issues().await?;
        }
        let what = reference(&record, &self.keys);
        let batched = matches!(
            record,
            Record::Issues(_)
                | Record::Comments(_)
                | Record::Links(_)
                | Record::Watchers(_)
                | Record::History(_)
                | Record::PageVersions(_)
        );
        let size = record.weight();
        match record {
            Record::Issues(i) => self.queue_issue(at, what, &i),
            Record::Comments(c) => {
                let body = self.rewrite(&c.body);
                let comment = ImportedComment {
                    id: c.id,
                    issue_id: self.ids.get(c.issue_id),
                    author_id: user_opt(self.res, c.author_id),
                    body,
                    created_at: c.created_at,
                    updated_at: c.updated_at,
                };
                comment.checked().map(|_| ()).map_err(at_error(at, &what))?;
                let copy = self.ids.remapped(c.issue_id);
                let mut comment = comment;
                comment.id = self.ids.own(copy, c.id);
                self.pending.comments.push((at, what, comment));
            }
            Record::Links(l) => {
                let copy = self.ids.remapped(l.source_id);
                let row = LinkRow {
                    id: self.ids.own(copy, l.id),
                    source: self.ids.get(l.source_id),
                    target: self.ids.get(l.target_id),
                    kind: l.kind,
                    created_by: user_opt(self.res, l.created_by),
                    created_at: l.created_at,
                };
                self.pending.links.push((at, what, row));
            }
            Record::Watchers(w) => {
                let row = WatcherRow {
                    issue_id: self.ids.get(w.issue_id),
                    user_id: user(self.res, w.user_id),
                    added_at: w.added_at,
                };
                self.pending.watchers.push((at, what, row));
            }
            Record::History(h) => {
                let mut old = h.old_value.unwrap_or(Value::Null);
                let mut new = h.new_value.unwrap_or(Value::Null);
                remap_value(&mut old, &self.ids, &self.res.users, &self.renamed);
                remap_value(&mut new, &self.ids, &self.res.users, &self.renamed);
                let change = ImportedChange {
                    issue_id: self.ids.get(h.issue_id),
                    actor_id: user_opt(self.res, h.actor_id),
                    at: h.at,
                    field: h.field,
                    old,
                    new,
                };
                change.validate().map_err(at_error(at, &what))?;
                self.pending.history.push((at, what, change));
            }
            Record::PageVersions(v) => {
                let version = self.version(&v).ok_or_else(|| {
                    at_error(at, &what)(ApiError::invalid("page_id", "refers to no page"))
                })?;
                self.pending.versions.push((at, what, version));
            }
            Record::Attachments(a) => return self.queue_file(at, a).await,
            Record::Pages(p) => return self.queue_page(at, p).await,
            Record::AttachmentData(d) => {
                self.flush().await?;
                return self.file_data(d).await;
            }
            Record::Boards(b) => self.agile.boards.push(b),
            Record::BoardColumns(c) => self.agile.columns.push(c),
            Record::BoardRanks(r) => self.agile.board_ranks.push(r),
            Record::Sprints(s) => self.agile.sprints.push(s),
            Record::SprintIssues(s) => self.agile.sprint_issues.push(s),
            Record::SavedFilters(f) => self.filters.push((at, f)),
            Record::FilterStars(s) => self.stars.push(s),
            Record::Settings(s) => self.settings.push((at, s)),
            other => {
                self.flush().await?;
                return self.single(other).await.map_err(at_error(at, &what));
            }
        }
        if batched {
            self.pending.bytes += size;
        }
        if self.pending.full() {
            self.flush().await?;
        }
        Ok(())
    }

    fn queue_issue(&mut self, at: At, what: String, i: &super::format::IssueRecord) {
        let copy = self.ids.projects.contains(&i.project_id);
        let id = self.ids.own(copy, i.id);
        if copy {
            self.copied_issues.push(id);
        }
        if let Some(parent) = i.parent_id {
            self.parents.push((id, parent));
        }
        let mut imported = issue_import(i);
        imported.id = id;
        imported.type_id = self.ids.get(i.type_id);
        imported.status_id = self.ids.get(i.status_id);
        imported.assignee_id = user_opt(self.res, i.assignee_id);
        imported.reporter_id = user_opt(self.res, i.reporter_id);
        imported.parent_id = None;
        imported.description = self.rewrite(&imported.description);
        imported.summary = rekey_references(&imported.summary, &self.renamed);
        self.pending
            .issues
            .push((at, what, self.ids.get(i.project_id), imported));
    }

    /// Imported Markdown with renamed people's mentions, renamed projects'
    /// issue keys, and pages and files with new ids following (code left alone,
    /// but for the ids of files).
    pub(super) fn rewrite(&self, text: &str) -> String {
        let text = rekey_references(&rewrite_mentions(text, &self.mentions), &self.renamed);
        self.rewrite_ids(&text)
    }

    /// Whether the archive's member of a personal space becomes one here: its
    /// owner is none, and a backup does not share a space with another account
    /// than its owner chose, or with an account that only has their id. The
    /// archive of one space is not sealed, so nothing proves that its owner
    /// chose anyone.
    fn may_share(&self, m: &MemberRecord) -> bool {
        let Some((_, owner)) = self.space_owner.filter(|(id, _)| *id == m.project_id) else {
            return true;
        };
        let local = user(self.res, m.user_id);
        self.import.scope == ScopeKind::Instance
            && owner != Some(local)
            && local == m.user_id
            && !self.res.strangers.contains(&local)
    }

    /// Records written one by one (few of them).
    #[allow(clippy::too_many_lines)] // one arm per entity type
    async fn single(&mut self, record: Record) -> ApiResult<()> {
        if let Record::Members(m) = &record
            && !self.may_share(m)
        {
            return Ok(());
        }
        let conn = &mut *self.conn;
        match record {
            Record::Users(u) => {
                if let Some(id) = self.res.creates.get(&u.id) {
                    let name = self.res.usernames.get(&u.id).unwrap_or(&u.username);
                    insert_user(conn, self.key, &u, *id, name, self.import.scope).await?;
                }
            }
            Record::NotificationSettings(n) => {
                // The archive wins over settings a matched local account already has.
                sqlx::query(
                    "INSERT INTO notification_settings (user_id, mentioned, assigned, commented, updated, resolved, updated_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)
                     ON CONFLICT (user_id) DO UPDATE SET mentioned = EXCLUDED.mentioned, assigned = EXCLUDED.assigned,
                        commented = EXCLUDED.commented, updated = EXCLUDED.updated, resolved = EXCLUDED.resolved,
                        updated_at = EXCLUDED.updated_at",
                )
                .bind(user(self.res, n.user_id))
                .bind(n.mentioned)
                .bind(n.assigned)
                .bind(n.commented)
                .bind(n.updated)
                .bind(n.resolved)
                .bind(n.updated_at)
                .execute(&mut *conn)
                .await?;
            }
            Record::Providers(p) => {
                // Always disabled: an administrator reviews and enables it.
                if self.res.providers.contains(&p.id) {
                    sqlx::query(
                        "INSERT INTO auth_providers (id, kind, name, enabled, position, config, created_at, updated_at)
                         VALUES ($1, $2, $3, false, $4, $5, $6, $7)",
                    )
                    .bind(p.id)
                    .bind(&p.kind)
                    .bind(&p.name)
                    .bind(p.position)
                    .bind(&p.config)
                    .bind(p.created_at)
                    .bind(p.updated_at)
                    .execute(&mut *conn)
                    .await?;
                }
            }
            Record::Projects(p) => {
                let copy = self.res.remap.contains(&p.id);
                if copy {
                    self.ids.projects.insert(p.id);
                }
                let key = self.res.keys[&p.id].clone();
                if key != p.key {
                    self.renamed.push((p.key.clone(), key.clone()));
                }
                let id = self.ids.own(copy, p.id);
                self.keys.insert(p.id, key.clone());
                self.issue_seq.insert(id, p.issue_seq);
                let mut imported = project_import(&p);
                imported.id = id;
                imported.key = key;
                // A copy's own name and colour (`project_details`), if chosen.
                if let Some(d) = self.res.details.get(&p.id) {
                    imported.name = d.name.clone().unwrap_or(imported.name);
                    imported.color = d.color.clone().or(imported.color);
                }
                imported.lead_id = user_opt(self.res, p.lead_id);
                imported.created_by = user_opt(self.res, p.created_by);
                import::insert_project(conn, self.key, imported).await?;
            }
            Record::Spaces(s) => {
                let copy = self.res.remap.contains(&s.id);
                if copy {
                    self.ids.projects.insert(s.id);
                }
                let space = ImportedSpace {
                    id: self.ids.own(copy, s.id),
                    owner: user_opt(self.res, s.owner_id),
                    name: s.name,
                    visibility: if self.import.scope == ScopeKind::Instance {
                        s.visibility
                    } else {
                        Visibility::Private
                    },
                    created_at: s.created_at,
                    updated_at: s.updated_at,
                };
                self.space_owner = Some((s.id, space.owner));
                let mut w = spaces::Writer {
                    conn,
                    events: self.events,
                    secret: self.key,
                };
                spaces::import::insert(&mut w, self.import.by, self.import.id, space).await?;
            }
            Record::Members(m) => {
                // Two archive users merged into one account keep the higher role.
                let key = (self.ids.get(m.project_id), user(self.res, m.user_id));
                match self.members.get(&key).copied() {
                    None => {
                        import::insert_member(conn, key.0, key.1, m.role, m.added_at).await?;
                        self.members.insert(key, m.role);
                    }
                    Some(role) if m.role > role => {
                        sqlx::query("UPDATE project_members SET role = $3 WHERE project_id = $1 AND user_id = $2")
                            .bind(key.0)
                            .bind(key.1)
                            .bind(m.role)
                            .execute(&mut *conn)
                            .await?;
                        self.members.insert(key, m.role);
                    }
                    Some(_) => {}
                }
            }
            Record::IssueTypes(t) => {
                let copy = self.ids.projects.contains(&t.project_id);
                let id = self.ids.own(copy, t.id);
                import::insert_issue_type(
                    conn,
                    self.ids.get(t.project_id),
                    ImportedIssueType {
                        id,
                        name: t.name,
                        description: t.description,
                        icon: t.icon,
                        color: t.color,
                        level: t.level,
                        position: t.position,
                        created_at: t.created_at,
                    },
                )
                .await?;
            }
            Record::Statuses(s) => {
                let copy = self.ids.projects.contains(&s.project_id);
                let id = self.ids.own(copy, s.id);
                import::insert_status(
                    conn,
                    self.ids.get(s.project_id),
                    ImportedStatus {
                        id,
                        name: s.name,
                        category: s.category,
                        color: s.color,
                        position: s.position,
                        created_at: s.created_at,
                    },
                )
                .await?;
            }
            Record::Transitions(t) => {
                let transition = Transition {
                    from_status_id: self.ids.get(t.from_status_id),
                    to_status_id: self.ids.get(t.to_status_id),
                };
                import::set_transitions(conn, self.ids.get(t.project_id), &[transition]).await?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Write every queued batch.
    pub(super) async fn flush(&mut self) -> Result<(), ApplyError> {
        if self.pending.len() == 0 {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending);
        if !pending.issues.is_empty() {
            self.issues(pending.issues).await?;
        }
        if !pending.comments.is_empty() {
            self.comments(pending.comments).await?;
        }
        if !pending.links.is_empty() {
            self.links(pending.links).await?;
        }
        if !pending.watchers.is_empty() {
            self.watchers(pending.watchers).await?;
        }
        if !pending.history.is_empty() {
            self.history(pending.history).await?;
        }
        if !pending.versions.is_empty() {
            self.versions(pending.versions).await?;
        }
        Ok(())
    }

    /// Ids of `table` that already exist here.
    pub(super) async fn existing(&mut self, table: &str, ids: &[Uuid]) -> ApiResult<HashSet<Uuid>> {
        let found: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE id = ANY($1)"
        )))
        .persistent(false)
        .bind(ids)
        .fetch_all(&mut *self.conn)
        .await?;
        Ok(found.into_iter().collect())
    }

    pub(super) async fn savepoint(&mut self) -> Result<(), ApplyError> {
        sqlx::query("SAVEPOINT portability_batch")
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    /// End a multi-row insert's savepoint: kept on success, rolled back on
    /// failure (the caller then retries row by row to name the record).
    pub(super) async fn settle(
        &mut self,
        result: Result<(), impl Into<ApiError>>,
        first: Option<(At, String)>,
    ) -> Result<(), ApplyError> {
        match result {
            Ok(()) => {
                sqlx::query("RELEASE SAVEPOINT portability_batch")
                    .execute(&mut *self.conn)
                    .await?;
                Ok(())
            }
            Err(e) => {
                sqlx::query("ROLLBACK TO SAVEPOINT portability_batch")
                    .execute(&mut *self.conn)
                    .await?;
                Err(ApplyError {
                    error: e.into(),
                    at: first,
                })
            }
        }
    }

    async fn issues(
        &mut self,
        rows: Vec<(At, String, Uuid, ImportedIssue)>,
    ) -> Result<(), ApplyError> {
        let mut checked = Vec::with_capacity(rows.len());
        for (at, what, project, issue) in rows {
            let (summary, labels) = issue.checked().map_err(at_error(at, &what))?;
            if self.locked.insert(project) {
                lock_project(self.conn, project).await?;
            }
            checked.push((at, what, project, issue, summary, labels));
        }
        let ids: Vec<Uuid> = checked.iter().map(|r| r.3.id).collect();
        let taken = self.existing("issues", &ids).await?;
        for row in &mut checked {
            if taken.contains(&row.3.id) {
                let old = row.3.id;
                self.ids.fresh(old);
                row.3.id = self.ids.get(old);
                self.regenerated += 1;
                for p in &mut self.parents {
                    if p.0 == old {
                        p.0 = row.3.id;
                    }
                }
            }
        }
        let first = checked.first().map(|r| (r.0, r.1.clone()));
        self.savepoint().await?;
        let inserted: sqlx::Result<()> = async {
            IssueColumns::of(&checked)
                .insert(self.conn, self.key)
                .await?;
            let texts: Vec<_> = (checked.iter())
                .map(|(_, _, project, issue, _, _)| {
                    (*project, Owner::Issue(issue.id), issue.description.as_str())
                })
                .collect();
            refer(self.conn, &texts).await
        }
        .await;
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            // Name the row: retry one by one through the work team's insert.
            for (at, what, project, issue, _, _) in checked {
                import::insert_issue(self.conn, self.key, self.events, project, issue)
                    .await
                    .map_err(at_error(at, &what))?;
            }
        }
        result
    }

    async fn comments(
        &mut self,
        mut rows: Vec<(At, String, ImportedComment)>,
    ) -> Result<(), ApplyError> {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.2.id).collect();
        let taken = self.existing("comments", &ids).await?;
        for row in &mut rows {
            if taken.contains(&row.2.id) {
                row.2.id = Uuid::now_v7();
                self.regenerated += 1;
            }
        }
        let first = rows.first().map(|r| (r.0, r.1.clone()));
        let (mut id, mut issue, mut author, mut body, mut created, mut updated) =
            (vec![], vec![], vec![], vec![], vec![], vec![]);
        for (_, _, c) in &rows {
            id.push(c.id);
            issue.push(c.issue_id);
            author.push(c.author_id);
            body.push(c.body.trim().to_owned());
            created.push(c.created_at);
            updated.push(c.updated_at);
        }
        self.savepoint().await?;
        let mut slots: Vec<pi::Slot<'_>> = id
            .iter()
            .zip(&issue)
            .zip(body.iter_mut())
            .map(|((id, issue), text)| pi::Slot {
                owner: pi::Owner::new("comments", id, "body"),
                scope: pi::Scope::Issue(*issue),
                text,
            })
            .collect();
        let tokenised = pi::tokenise_new_batch(self.conn, self.key, &mut slots)
            .await
            .map_err(|e| sqlx::Error::Protocol(e.to_string()));
        let inserted = match tokenised {
            Err(e) => Err(e),
            Ok(()) => insert_comments(self.conn, id, issue, author, body, created, updated).await,
        };
        let inserted: sqlx::Result<()> = async {
            inserted?;
            let comments: Vec<&ImportedComment> = rows.iter().map(|r| &r.2).collect();
            import::comment_refs(self.conn, &comments).await
        }
        .await;
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            for (at, what, c) in rows {
                import::insert_comment(self.conn, self.key, c)
                    .await
                    .map_err(at_error(at, &what))?;
            }
        }
        result
    }

    async fn links(&mut self, mut rows: Vec<(At, String, LinkRow)>) -> Result<(), ApplyError> {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.2.id).collect();
        let taken = self.existing("issue_links", &ids).await?;
        for row in &mut rows {
            if taken.contains(&row.2.id) {
                row.2.id = Uuid::now_v7();
                self.regenerated += 1;
            }
        }
        let first = rows.first().map(|r| (r.0, r.1.clone()));
        let (mut id, mut source, mut target, mut kind, mut by, mut at) =
            (vec![], vec![], vec![], vec![], vec![], vec![]);
        for (_, _, l) in &rows {
            id.push(l.id);
            source.push(l.source);
            target.push(l.target);
            kind.push(
                serde_json::to_value(l.kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
            );
            by.push(l.created_by);
            at.push(l.created_at);
        }
        self.savepoint().await?;
        let inserted = sqlx::query(
        "INSERT INTO issue_links (id, source_id, target_id, kind, created_by, created_at)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::text[], $5::uuid[], $6::timestamptz[])",
    )
    .bind(id).bind(source).bind(target).bind(kind).bind(by).bind(at)
    .execute(&mut *self.conn)
    .await
    .map(|_| ());
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            for (at, what, l) in rows {
                sqlx::query(
                "INSERT INTO issue_links (id, source_id, target_id, kind, created_by, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(l.id).bind(l.source).bind(l.target).bind(l.kind).bind(l.created_by).bind(l.created_at)
            .execute(&mut *self.conn)
            .await
            .map_err(|e| ApplyError { error: e.into(), at: Some((at, what)) })?;
            }
        }
        result
    }

    async fn watchers(&mut self, rows: Vec<(At, String, WatcherRow)>) -> Result<(), ApplyError> {
        let first = rows.first().map(|r| (r.0, r.1.clone()));
        let (mut issue, mut user, mut added) = (vec![], vec![], vec![]);
        for (_, _, w) in &rows {
            issue.push(w.issue_id);
            user.push(w.user_id);
            added.push(w.added_at);
        }
        self.savepoint().await?;
        // Two archive users merged into one account watch once.
        let inserted = sqlx::query(
            "INSERT INTO issue_watchers (issue_id, user_id, added_at)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::timestamptz[])
         ON CONFLICT DO NOTHING",
        )
        .bind(issue)
        .bind(user)
        .bind(added)
        .execute(&mut *self.conn)
        .await
        .map(|_| ());
        self.settle(inserted, first).await
    }

    async fn history(&mut self, rows: Vec<(At, String, ImportedChange)>) -> Result<(), ApplyError> {
        let first = rows.first().map(|r| (r.0, r.1.clone()));
        let (mut issue, mut actor, mut at, mut field, mut old, mut new) =
            (vec![], vec![], vec![], vec![], vec![], vec![]);
        for (_, _, h) in &rows {
            issue.push(h.issue_id);
            actor.push(h.actor_id);
            at.push(h.at);
            field.push(h.field.clone());
            old.push(crate::work::history::recorded(&h.field, &h.old));
            new.push(crate::work::history::recorded(&h.field, &h.new));
        }
        self.savepoint().await?;
        let prepared = self.tokenise_history(&issue, &mut old, &mut new).await;
        // In file order, so ids (and ties) keep the archive's order.
        let inserted = match prepared {
            Err(e) => Err(e),
            Ok(row_ids) => sqlx::query(
            "INSERT INTO issue_history (id, issue_id, actor_id, at, field, old_value, new_value)
     SELECT d, i, a, t, f, o, n
       FROM unnest($7::int8[], $1::uuid[], $2::uuid[], $3::timestamptz[], $4::text[], $5::jsonb[], $6::jsonb[])
            WITH ORDINALITY AS u(d, i, a, t, f, o, n, ord)
      ORDER BY ord",
        )
        .bind(issue)
        .bind(actor)
        .bind(at)
        .bind(field)
        .bind(old)
        .bind(new)
        .bind(row_ids)
        .execute(&mut *self.conn)
        .await
        .map(|_| ()),
        };
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            for (at, what, h) in rows {
                import::insert_change(self.conn, self.key, h)
                    .await
                    .map_err(at_error(at, &what))?;
            }
        }
        result
    }

    /// Ids for these history rows (ascending, so the archive's order is the
    /// id order), and their values tokenised for those ids.
    async fn tokenise_history(
        &mut self,
        issue: &[Uuid],
        old: &mut [Value],
        new: &mut [Value],
    ) -> sqlx::Result<Vec<i64>> {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT nextval(pg_get_serial_sequence('issue_history', 'id'))
               FROM generate_series(1, $1::int8) AS g ORDER BY 1",
        )
        .bind(i64::try_from(issue.len()).unwrap_or(i64::MAX))
        .fetch_all(&mut *self.conn)
        .await?;
        let mut docs: Vec<(pi::Owner, pi::Scope, &mut Value)> = Vec::with_capacity(ids.len() * 2);
        for (((id, issue), old), new) in ids.iter().zip(issue).zip(old).zip(new) {
            let scope = pi::Scope::Issue(*issue);
            docs.push((pi::Owner::new("issue_history", id, "old_value"), scope, old));
            docs.push((pi::Owner::new("issue_history", id, "new_value"), scope, new));
        }
        pi::tokenise_json_new_batch(self.conn, self.key, &mut docs)
            .await
            .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
        Ok(ids)
    }

    /// After the last issue: the hierarchy (checked in the dry run) and the
    /// key counters, once per project.
    async fn finish_issues(&mut self) -> Result<(), ApplyError> {
        if self.issues_done {
            return Ok(());
        }
        self.flush().await?;
        self.issues_done = true;
        let parents: HashMap<Uuid, Uuid> = std::mem::take(&mut self.parents)
            .into_iter()
            .map(|(c, p)| (c, self.ids.get(p)))
            .collect();
        sqlx::query("UPDATE issues SET parent_id = ($2 ->> id::text)::uuid WHERE id = ANY($1)")
            .persistent(false)
            .bind(parents.keys().copied().collect::<Vec<_>>())
            .bind(Json(parents))
            .execute(&mut *self.conn)
            .await?;
        for (project, seq) in &self.issue_seq {
            sqlx::query(
                "UPDATE projects SET issue_seq = GREATEST(issue_seq, $2,
                        (SELECT coalesce(max(number), 0) FROM issues WHERE project_id = $1))
                  WHERE id = $1",
            )
            .bind(project)
            .bind(seq)
            .execute(&mut *self.conn)
            .await?;
        }
        Ok(())
    }

    /// The end of the stream: remaining batches, then boards, sprints and
    /// saved filters (they refer to everything else).
    pub async fn finish(&mut self) -> Result<(), ApplyError> {
        self.write_files().await?;
        self.write_pages().await?;
        self.finish_issues().await?;
        self.flush().await?;
        self.finish_contents().await?;
        self.finish_mentions().await?;
        self.write_agile().await?;
        self.write_filters().await?;
        self.write_settings().await
    }

    /// Last: nobody can use the settings until the import ends, and a change of
    /// them can hold what notifications need (docs/ARCHITECTURE.md, Database).
    async fn write_settings(&mut self) -> Result<(), ApplyError> {
        for (at, s) in std::mem::take(&mut self.settings) {
            restore_settings(
                self.conn,
                self.events,
                &s.settings,
                s.local_login_enabled,
                self.import.by,
            )
            .await
            .map_err(at_error(at, "the settings"))?;
        }
        Ok(())
    }

    async fn write_agile(&mut self) -> Result<(), ApplyError> {
        let data = std::mem::take(&mut self.agile);
        if data == AgileData::default() {
            return Ok(());
        }
        // Copied projects: boards, columns and sprints get new ids too.
        let copied: HashSet<Uuid> = data
            .boards
            .iter()
            .filter(|b| self.ids.projects.contains(&b.project_id))
            .map(|b| b.id)
            .collect();
        for b in &data.boards {
            self.ids.own(copied.contains(&b.id), b.id);
        }
        for c in &data.columns {
            self.ids.own(copied.contains(&c.board_id), c.id);
        }
        for s in &data.sprints {
            self.ids.own(copied.contains(&s.board_id), s.id);
        }
        let (ids, users) = (&self.ids, &self.res.users);
        let f = |id: Uuid| users.get(&id).copied().unwrap_or_else(|| ids.get(id));
        let mut mapped = data.remap(&f);
        for b in &mut mapped.boards {
            if let Some(q) = &b.filter_oql {
                b.filter_oql = Some(rekey_oql(q, &self.renamed));
            }
        }
        agile_import::insert(self.conn, self.key, &mapped)
            .await
            .map_err(|error| ApplyError {
                error,
                at: Some((
                    At {
                        entity: Entity::Boards,
                        line: 0,
                    },
                    "boards and sprints".into(),
                )),
            })?;
        if !self.copied_issues.is_empty() {
            let copied_issues = std::mem::take(&mut self.copied_issues);
            agile_import::remap_history(self.conn, &copied_issues, &f).await?;
        }
        Ok(())
    }

    async fn write_filters(&mut self) -> Result<(), ApplyError> {
        for (at, f) in std::mem::take(&mut self.filters) {
            let what = f.name.clone();
            let mut id = f.id;
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM saved_filters WHERE id = $1)")
                    .bind(id)
                    .fetch_one(&mut *self.conn)
                    .await?;
            if exists {
                self.ids.fresh(f.id);
                id = self.ids.get(f.id);
                self.regenerated += 1;
            }
            let owner = user(self.res, f.owner_id);
            // Names are unique per owner: an imported duplicate is renamed.
            let mut name = f.name.clone();
            let mut n = 1;
            while sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM saved_filters WHERE owner_id = $1 AND name_bidx = $2)",
            )
            .bind(owner)
            .bind(crate::search::filters::name_index(self.key, &name))
            .fetch_one(&mut *self.conn)
            .await?
            {
                n += 1;
                name = format!("{} (imported{})", clip(&f.name), if n > 2 { format!(" {}", n - 1) } else { String::new() });
            }
            let mut oql = rekey_oql(&f.oql, &self.renamed);
            let mut description = f.description.clone();
            let scope = f
                .project_id
                .map_or(pi::Scope::None, |p| pi::Scope::Project(self.ids.get(p)));
            let mut stored_name = name.clone();
            let mut slots: Vec<pi::Slot<'_>> = [
                ("name", &mut stored_name),
                ("description", &mut description),
                ("oql", &mut oql),
            ]
            .into_iter()
            .map(|(column, text)| pi::Slot {
                owner: pi::Owner::new("saved_filters", id, column),
                scope,
                text,
            })
            .collect();
            pi::tokenise_new_batch(self.conn, self.key, &mut slots)
                .await
                .map_err(|e| ApplyError {
                    error: e,
                    at: Some((at, what.clone())),
                })?;
            sqlx::query(
                "INSERT INTO saved_filters (id, owner_id, name, description, oql, visibility, project_id,
                                           created_at, updated_at, name_bidx, name_sort)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
            .bind(id)
            .bind(owner)
            .bind(&stored_name)
            .bind(&description)
            .bind(&oql)
            .bind(f.visibility)
            .bind(f.project_id.map(|p| self.ids.get(p)))
            .bind(f.created_at)
            .bind(f.updated_at)
            .bind(crate::search::filters::name_index(self.key, &name))
            .bind(crate::pi::redact(&name).to_lowercase())
            .execute(&mut *self.conn)
            .await
            .map_err(|e| ApplyError { error: e.into(), at: Some((at, what)) })?;
        }
        for s in std::mem::take(&mut self.stars) {
            sqlx::query(
                "INSERT INTO saved_filter_stars (user_id, filter_id, starred_at) VALUES ($1, $2, $3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(user(self.res, s.user_id))
            .bind(self.ids.get(s.filter_id))
            .bind(s.starred_at)
            .execute(&mut *self.conn)
            .await?;
        }
        Ok(())
    }
}

/// Insert comments, their texts already tokenised, and what they link to.
async fn insert_comments(
    conn: &mut PgConnection,
    id: Vec<Uuid>,
    issue: Vec<Uuid>,
    author: Vec<Option<Uuid>>,
    body: Vec<String>,
    created: Vec<DateTime<Utc>>,
    updated: Vec<DateTime<Utc>>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::text[], $5::timestamptz[], $6::timestamptz[])",
    )
    .bind(&id)
    .bind(issue)
    .bind(author)
    .bind(&body)
    .bind(created)
    .bind(updated)
    .execute(&mut *conn)
    .await?;
    let texts = id.iter().map(|id| Source::Comment(*id));
    text_links::add(conn, texts.zip(body.iter().map(String::as_str))).await
}

/// An issue ready to insert: where it came from, its project here, the
/// record, and its checked summary and labels.
type CheckedIssue = (At, String, Uuid, ImportedIssue, String, Vec<String>);

/// Column arrays for a multi-row issue insert.
struct IssueColumns {
    id: Vec<Uuid>,
    project: Vec<Uuid>,
    number: Vec<i64>,
    type_id: Vec<Uuid>,
    status_id: Vec<Uuid>,
    summary: Vec<String>,
    description: Vec<String>,
    priority: Vec<Priority>,
    assignee: Vec<Option<Uuid>>,
    reporter: Vec<Option<Uuid>>,
    labels: Vec<Value>,
    due: Vec<Option<NaiveDate>>,
    estimate: Vec<Option<f64>>,
    rank: Vec<String>,
    created: Vec<DateTime<Utc>>,
    updated: Vec<DateTime<Utc>>,
    resolved: Vec<Option<DateTime<Utc>>>,
}

impl IssueColumns {
    fn of(rows: &[CheckedIssue]) -> Self {
        Self {
            id: rows.iter().map(|r| r.3.id).collect(),
            project: rows.iter().map(|r| r.2).collect(),
            number: rows.iter().map(|r| r.3.number).collect(),
            type_id: rows.iter().map(|r| r.3.type_id).collect(),
            status_id: rows.iter().map(|r| r.3.status_id).collect(),
            summary: rows.iter().map(|r| r.4.clone()).collect(),
            description: rows.iter().map(|r| r.3.description.clone()).collect(),
            priority: rows.iter().map(|r| r.3.priority).collect(),
            assignee: rows.iter().map(|r| r.3.assignee_id).collect(),
            reporter: rows.iter().map(|r| r.3.reporter_id).collect(),
            labels: rows.iter().map(|r| json!(r.5)).collect(),
            due: rows.iter().map(|r| r.3.due_date).collect(),
            estimate: rows.iter().map(|r| r.3.estimate).collect(),
            rank: rows
                .iter()
                .map(|r| r.3.rank.clone().unwrap_or_default())
                .collect(),
            created: rows.iter().map(|r| r.3.created_at).collect(),
            updated: rows.iter().map(|r| r.3.updated_at).collect(),
            resolved: rows.iter().map(|r| r.3.resolved_at).collect(),
        }
    }

    /// Tokenise the texts (their addresses go to `pi_values`), then insert.
    async fn insert(mut self, conn: &mut PgConnection, key: &SecretKey) -> sqlx::Result<()> {
        let mut slots: Vec<pi::Slot<'_>> = Vec::with_capacity(self.id.len() * 2);
        for (column, texts) in [
            ("summary", &mut self.summary),
            ("description", &mut self.description),
        ] {
            for ((id, project), text) in self.id.iter().zip(&self.project).zip(texts.iter_mut()) {
                slots.push(pi::Slot {
                    owner: pi::Owner::new("issues", id, column),
                    scope: pi::Scope::Project(*project),
                    text,
                });
            }
        }
        pi::tokenise_new_batch(conn, key, &mut slots)
            .await
            .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
        sqlx::query(
            "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, description,
                                 priority, assignee_id, reporter_id, labels, due_date, estimate,
                                 rank, created_at, updated_at, resolved_at)
             SELECT id, project_id, number, type_id, status_id, summary, description, priority,
                    assignee_id, reporter_id, ARRAY(SELECT jsonb_array_elements_text(labels)),
                    due_date, estimate, rank, created_at, updated_at, resolved_at
               FROM unnest($1::uuid[], $2::uuid[], $3::int8[], $4::uuid[], $5::uuid[], $6::text[],
                           $7::text[], $8::text[], $9::uuid[], $10::uuid[], $11::jsonb[], $12::date[],
                           $13::float8[], $14::text[], $15::timestamptz[], $16::timestamptz[],
                           $17::timestamptz[])
                    AS u(id, project_id, number, type_id, status_id, summary, description, priority,
                         assignee_id, reporter_id, labels, due_date, estimate, rank, created_at,
                         updated_at, resolved_at)",
        )
        .bind(&self.id)
        .bind(self.project)
        .bind(self.number)
        .bind(self.type_id)
        .bind(self.status_id)
        .bind(self.summary)
        .bind(&self.description)
        .bind(self.priority)
        .bind(self.assignee)
        .bind(self.reporter)
        .bind(self.labels)
        .bind(self.due)
        .bind(self.estimate)
        .bind(self.rank)
        .bind(self.created)
        .bind(self.updated)
        .bind(self.resolved)
        .execute(&mut *conn)
        .await?;
        let texts = self.id.iter().map(|id| Source::Issue(*id));
        text_links::add(conn, texts.zip(self.description.iter().map(String::as_str))).await
    }
}

/// Restore the instance settings through the settings save path (so other
/// pods refresh their cache), validated by the settings rules (the dry run
/// already reported problems as errors). API tokens over a restored maximum
/// lifetime keep their expiry (the plan counts them). The settings are locked
/// since the import began.
async fn restore_settings(
    conn: &mut PgConnection,
    events: &Events,
    archived: &Value,
    local_login_enabled: bool,
    actor: Uuid,
) -> ApiResult<()> {
    let current = settings::load(&mut *conn, Lock::Update).await?;
    let patch = archived.as_object().cloned().unwrap_or_default();
    let restored: Settings = current.settings.patched(&patch)?;
    let saved = settings::save(&mut *conn, &restored, &restored.to_map(), Some(actor)).await?;
    events
        .publish(&mut *conn, &settings::updated_event(saved.version))
        .await?;
    // Local login is only ever switched on here: SSO providers arrive
    // disabled and without secrets, so switching it off would lock everyone
    // out (the plan warns).
    sqlx::query("UPDATE auth_settings SET local_login_enabled = true, updated_at = now() WHERE $1")
        .bind(local_login_enabled)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Create an account. Project archives create inactive placeholders that
/// carry only names: no email, password or sign-in identity, so an archive
/// can never pre-claim someone's login.
async fn insert_user(
    conn: &mut PgConnection,
    key: &SecretKey,
    u: &UserRecord,
    id: Uuid,
    username: &str,
    scope: ScopeKind,
) -> ApiResult<()> {
    let full = scope == ScopeKind::Instance;
    let account = u.account.as_ref().filter(|_| full);
    // Sealed for the row it is written to (the id is already chosen).
    let email = u
        .email
        .as_deref()
        .filter(|_| full)
        .map(|e| crate::users::email::seal(key, id, e));
    let external = u
        .external_id
        .as_deref()
        .filter(|_| full)
        .map(|e| crate::users::external::seal(key, id, e));
    let names =
        crate::users::name::seal(key, id, username, &u.display_name, u.avatar_url.as_deref());
    sqlx::query(
        "INSERT INTO users (id, username_ct, username_bidx, email_ct, email_bidx,
                            display_name_ct, avatar_url_ct,
                            password_hash, auth_source,
                            external_id_ct, external_id_bidx, external_provider_id,
                            is_admin, is_active, preferences, created_at, updated_at, last_login_at, imported)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
                 COALESCE($16, now()), COALESCE($17, now()), $18, true)",
    )
    .bind(id)
    .bind(&names.username.ct)
    .bind(&names.username.bidx)
    .bind(email.as_ref().map(|s| &s.ct))
    .bind(email.as_ref().map(|s| &s.bidx))
    .bind(&names.display_name)
    .bind(&names.avatar_url)
    .bind(account.and_then(|a| a.password_hash.as_ref()))
    .bind(if full {
        u.auth_source.as_deref().unwrap_or("local")
    } else {
        "local"
    })
    .bind(external.as_ref().map(|e| &e.stored.ct))
    .bind(external.as_ref().map(|e| &e.stored.bidx))
    .bind(external.as_ref().and_then(|e| e.provider))
    .bind(account.is_some_and(|a| a.is_admin))
    .bind(account.is_some_and(|a| a.is_active))
    .bind(account.map_or_else(|| json!({}), |a| a.preferences.clone()))
    .bind(account.map(|a| a.created_at))
    .bind(account.map(|a| a.updated_at))
    .bind(account.and_then(|a| a.last_login_at))
    .execute(&mut *conn)
    .await
    .map_err(crate::users::map_unique_violation)?;
    crate::users::directory::announce_change(&mut *conn).await?;
    Ok(())
}

/// A decoded record on its way to the inserter, holding its share of the
/// in-flight budget until the inserter has taken it.
pub type InFlight = (At, Record, tokio::sync::OwnedSemaphorePermit);

/// Passes records from the reader thread (a blocking thread) to the
/// inserter, with at most [`IN_FLIGHT_BYTES`] of them decoded and waiting.
pub struct Forward {
    tx: tokio::sync::mpsc::Sender<InFlight>,
    budget: std::sync::Arc<tokio::sync::Semaphore>,
    runtime: tokio::runtime::Handle,
    key: SecretKey,
    scope: ScopeKind,
    /// The spaces to import: the others are skipped.
    spaces: HashSet<Uuid>,
    /// The digests of the accounts in the archive.
    people: HashMap<Uuid, String>,
    opener: Option<Opener>,
}

impl Forward {
    /// Call from the runtime; use the visitor on a blocking thread.
    pub fn new(
        tx: tokio::sync::mpsc::Sender<InFlight>,
        key: &SecretKey,
        scope: ScopeKind,
        spaces: HashSet<Uuid>,
    ) -> Self {
        Self {
            tx,
            budget: std::sync::Arc::new(tokio::sync::Semaphore::new(IN_FLIGHT_BYTES >> 10)),
            runtime: tokio::runtime::Handle::current(),
            key: key.clone(),
            scope,
            spaces,
            people: HashMap::new(),
            opener: None,
        }
    }

    fn send(&self, at: At, record: Record) -> Result<(), FormatError> {
        let stopped = || FormatError::new("the import stopped");
        #[allow(clippy::cast_possible_truncation)] // at most IN_FLIGHT_BYTES >> 10
        let kib = (record.weight() >> 10).clamp(1, IN_FLIGHT_BYTES >> 10) as u32;
        let permit = self
            .runtime
            .block_on(self.budget.clone().acquire_many_owned(kib))
            .map_err(|_| stopped())?;
        self.tx
            .blocking_send((at, record, permit))
            .map_err(|_| stopped())
    }

    /// Pass on what is in a block of a sealed space.
    fn open(&mut self, b: &SealedSpaceRecord) -> Result<(), FormatError> {
        let mut opener = (self.opener.take())
            .filter(|o| o.is_for(b))
            .unwrap_or_else(|| Opener::new(&self.key, b));
        opener.open(b, &self.people, &mut |at, record| {
            check_scope(ScopeKind::Space, at.file(), at.line, &record)?;
            self.send(at, record)
        })?;
        self.opener = Some(opener);
        Ok(())
    }
}

impl Visitor for Forward {
    fn manifest(&mut self, _: &Manifest) -> Result<(), FormatError> {
        Ok(())
    }
    fn record(&mut self, at: At, record: Record) -> Result<(), FormatError> {
        // Checked again here, whatever the dry run said.
        check_scope(self.scope, at.file(), at.line, &record)?;
        match record {
            Record::SealedSpaces(b) if self.spaces.contains(&b.space_id) => self.open(&b),
            Record::SealedSpaces(_) => Ok(()),
            record => {
                if let Record::Users(u) = &record {
                    self.people.insert(u.id, person_digest(u));
                }
                self.send(at, record)
            }
        }
    }
}

/// A short reference to a record, for failure messages.
fn reference(record: &Record, keys: &HashMap<Uuid, String>) -> String {
    match record {
        Record::Users(u) => u.username.clone(),
        Record::Settings(_) => "settings".into(),
        Record::Providers(p) => p.name.clone(),
        Record::Projects(p) => p.key.clone(),
        Record::Spaces(_) | Record::SealedSpaces(_) => "personal space".into(),
        Record::Members(m) => format!("member {}", m.user_id),
        Record::IssueTypes(t) => t.name.clone(),
        Record::Statuses(s) => s.name.clone(),
        Record::Transitions(_) => "transition".into(),
        Record::Attachments(a) => format!("file {}", a.id),
        Record::Pages(p) => format!("page {}", clip(&p.short_id)),
        Record::PageVersions(v) => format!("version {}", v.id),
        Record::AttachmentData(d) => format!("content {}", d.content_id),
        Record::Issues(i) => issue_key(keys, i.project_id, i.number),
        Record::Comments(c) => format!("comment {}", c.id),
        Record::Links(l) => format!("link {}", l.id),
        Record::Watchers(w) => format!("watcher {} of {}", w.user_id, w.issue_id),
        Record::History(h) => format!("{} change of {}", h.field, h.issue_id),
        Record::Boards(b) => b.name.clone(),
        Record::BoardColumns(c) => c.name.clone(),
        Record::BoardRanks(r) => format!("rank of {} on board {}", r.issue_id, r.board_id),
        Record::Sprints(s) => s.name.clone(),
        Record::SprintIssues(s) => format!("{} in sprint {}", s.issue_id, s.sprint_id),
        Record::SavedFilters(f) => f.name.clone(),
        Record::FilterStars(s) => format!("star on {}", s.filter_id),
        Record::NotificationSettings(n) => format!("notification settings of {}", n.user_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_flush_by_rows_or_by_bytes() {
        let mut p = Pending::default();
        assert!(!p.full());
        p.bytes = BATCH_BYTES;
        assert!(p.full(), "a few huge rows fill a batch");
        let history = |value: Value| {
            Record::History(
                serde_json::from_value(serde_json::json!({
                    "issue_id": Uuid::nil(), "actor_id": null,
                    "at": "2026-01-01T00:00:00Z", "field": "description",
                    "old_value": null, "new_value": value
                }))
                .unwrap(),
            )
        };
        let big = history(Value::String("x".repeat(7 << 20))).weight();
        assert!(big > 7 << 20 && big < (7 << 20) + 1024, "{big}");
        let nested = history(serde_json::json!({ "a": ["y".repeat(1000)] })).weight();
        assert!(nested > 1000, "{nested}");
    }
}
