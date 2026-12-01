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
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    analysis::{issue_import, project_import},
    apply::ApplyError,
    codec::{At, Visitor},
    format::{
        Entity, FilterStarRecord, FormatError, LinkKind, Manifest, Record, SavedFilterRecord,
        ScopeKind, UserRecord, clip, instance_only, scope_error,
    },
    plan::Resolution,
};
use crate::{
    admin::settings::{self, Settings},
    agile::import::{self as agile_import, AgileData},
    auth::authz::ProjectRole,
    coord::events::Events,
    error::{ApiError, ApiResult},
    work::{
        import::{
            self, ImportedChange, ImportedComment, ImportedIssue, ImportedIssueType, ImportedStatus,
        },
        issues::Priority,
        lock_project,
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
    fn remapped(&self, id: Uuid) -> bool {
        self.map.contains_key(&id)
    }
    /// The id of a record whose owner may be remapped: fresh if so.
    fn own(&mut self, remap: bool, id: Uuid) -> Uuid {
        if remap {
            *self.map.entry(id).or_insert_with(Uuid::now_v7)
        } else {
            id
        }
    }
    /// A new id for a record whose id already exists here.
    fn fresh(&mut self, id: Uuid) {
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

/// Replace `prefix` + `old` with `prefix` + `new` where `old` stands as a
/// whole word, `word` deciding which characters belong to words. With
/// `sentence_dot`, a `.` that is followed by a non-word character ends a
/// word (a mention at the end of a sentence).
fn replace_word(
    text: &str,
    old: &str,
    new: &str,
    prefix: &str,
    word: fn(char) -> bool,
    sentence_dot: bool,
) -> String {
    let needle = format!("{prefix}{old}");
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(&needle) {
        let before_ok = rest[..at].chars().next_back().is_none_or(|c| !word(c));
        let after = &rest[at + needle.len()..];
        let after_ok = after
            .chars()
            .next()
            .is_none_or(|c| !word(c) || sentence_dot && c == '.' && !after[1..].starts_with(word));
        result.push_str(&rest[..at]);
        result.push_str(prefix);
        result.push_str(if before_ok && after_ok { new } else { old });
        rest = after;
    }
    result.push_str(rest);
    result
}

fn username_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

fn rewrite_mentions(text: &str, pairs: &[(String, String)]) -> String {
    pairs.iter().fold(text.to_owned(), |t, (old, new)| {
        replace_word(&t, old, new, "@", username_char, true)
    })
}

/// Project keys renamed in OQL, read with the search lexer: the values of
/// `project`, `key` (and its aliases) and `parent` conditions that are a
/// renamed key or one of its issue keys (`OLD`, `old-12`, `"OLD"`), matched
/// case-insensitively. Everything else, such as quoted text searched in
/// other fields, stays as written; so does a query the lexer cannot read.
fn rekey_oql(oql: &str, renamed: &[(String, String)]) -> String {
    use crate::search::oql::{
        fields::{self, Kind},
        lexer::{self, Tok},
    };
    let Ok(tokens) = lexer::tokenize(oql, false) else {
        return oql.to_owned();
    };
    let rekey = |value: &str| {
        renamed.iter().find_map(|(old, new)| {
            let rest = value
                .get(..old.len())
                .filter(|head| head.eq_ignore_ascii_case(old))
                .map(|_| &value[old.len()..])?;
            let issue = rest
                .strip_prefix('-')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            (rest.is_empty() || issue).then(|| format!("{new}{rest}"))
        })
    };
    let chars: Vec<char> = oql.chars().collect();
    let (mut out, mut copied, mut keyed) = (String::new(), 0, false);
    for (n, t) in tokens.iter().enumerate() {
        if let Tok::Word(w) = &t.tok {
            let condition = tokens.get(n + 1).is_some_and(|next| {
                matches!(next.tok, Tok::Cmp(_)) || ["in", "not", "is"].iter().any(|k| next.is_kw(k))
            });
            if let Some(field) = fields::find(w).filter(|_| condition) {
                keyed = matches!(field.kind, Kind::Project | Kind::Key | Kind::Parent);
                continue;
            }
            if ["and", "or", "order"].iter().any(|k| t.is_kw(k)) {
                keyed = false;
                continue;
            }
        }
        let replacement = match &t.tok {
            Tok::Word(w) if keyed => rekey(w),
            Tok::Str {
                value,
                closed: true,
            } if keyed => rekey(value).map(|v| {
                let quote = chars[t.start];
                format!("{quote}{v}{quote}")
            }),
            _ => None,
        };
        if let Some(r) = replacement {
            out.extend(&chars[copied..t.start]);
            out.push_str(&r);
            copied = t.end;
        }
    }
    out.extend(&chars[copied..]);
    out
}

fn user(res: &Resolution, id: Uuid) -> Uuid {
    res.users.get(&id).copied().unwrap_or(id)
}

fn user_opt(res: &Resolution, id: Option<Uuid>) -> Option<Uuid> {
    id.map(|i| user(res, i))
}

fn issue_key(keys: &HashMap<Uuid, String>, project: Uuid, number: i64) -> String {
    format!(
        "{}-{number}",
        keys.get(&project).map_or("?", String::as_str)
    )
}

fn at_error(at: At, record: &str) -> impl Fn(ApiError) -> ApplyError + '_ {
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
    }
}

/// Inserts records as they arrive, in file order.
pub struct Writer<'a> {
    conn: &'a mut PgConnection,
    events: &'a Events,
    res: &'a Resolution,
    scope: ScopeKind,
    actor: Uuid,
    pub ids: IdMap,
    renamed: Vec<(String, String)>,
    issue_seq: HashMap<Uuid, i64>,
    locked: HashSet<Uuid>,
    /// (issue, archive parent) to attach once every issue exists.
    parents: Vec<(Uuid, Uuid)>,
    issues_done: bool,
    members: HashMap<(Uuid, Uuid), ProjectRole>,
    /// Archive project id -> key here.
    pub keys: HashMap<Uuid, String>,
    /// Jira imports: `@archive_name` -> `@local_name`.
    mentions: Vec<(String, String)>,
    pending: Pending,
    agile: AgileData,
    /// New ids of the issues of copied projects (for their agile history).
    copied_issues: Vec<Uuid>,
    filters: Vec<(At, SavedFilterRecord)>,
    stars: Vec<FilterStarRecord>,
    /// Records given new ids because theirs already existed here.
    pub regenerated: u64,
}

impl<'a> Writer<'a> {
    pub fn new(
        conn: &'a mut PgConnection,
        events: &'a Events,
        res: &'a Resolution,
        scope: ScopeKind,
        actor: Uuid,
        mentions: Vec<(String, String)>,
    ) -> Self {
        Self {
            conn,
            events,
            res,
            scope,
            actor,
            ids: IdMap::default(),
            renamed: Vec::new(),
            issue_seq: HashMap::new(),
            locked: HashSet::new(),
            parents: Vec::new(),
            issues_done: false,
            members: HashMap::new(),
            keys: HashMap::new(),
            mentions,
            pending: Pending::default(),
            agile: AgileData::default(),
            copied_issues: Vec::new(),
            filters: Vec::new(),
            stars: Vec::new(),
            regenerated: 0,
        }
    }

    /// Write one record (or queue it for its batch).
    pub async fn record(&mut self, at: At, record: Record) -> Result<(), ApplyError> {
        // Checked again here, whatever the dry run said: a project archive
        // never touches instance-wide data.
        if self.scope == ScopeKind::Project
            && let Some(what) = instance_only(&record)
        {
            return Err(ApiError::from(scope_error(at.file(), at.line, what)).into());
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
        );
        let size = record.weight();
        match record {
            Record::Issues(i) => self.queue_issue(at, what, &i),
            Record::Comments(c) => {
                let body = rewrite_mentions(&c.body, &self.mentions);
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
            Record::Boards(b) => self.agile.boards.push(b),
            Record::BoardColumns(c) => self.agile.columns.push(c),
            Record::BoardRanks(r) => self.agile.board_ranks.push(r),
            Record::Sprints(s) => self.agile.sprints.push(s),
            Record::SprintIssues(s) => self.agile.sprint_issues.push(s),
            Record::SavedFilters(f) => self.filters.push((at, f)),
            Record::FilterStars(s) => self.stars.push(s),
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
        imported.description = rewrite_mentions(&imported.description, &self.mentions);
        self.pending
            .issues
            .push((at, what, self.ids.get(i.project_id), imported));
    }

    /// Records written one by one (few of them).
    #[allow(clippy::too_many_lines)] // one arm per entity type
    async fn single(&mut self, record: Record) -> ApiResult<()> {
        let conn = &mut *self.conn;
        match record {
            Record::Users(u) => {
                if let Some(id) = self.res.creates.get(&u.id) {
                    let name = self.res.usernames.get(&u.id).unwrap_or(&u.username);
                    insert_user(conn, &u, *id, name, self.scope).await?;
                }
            }
            Record::Settings(s) => {
                restore_settings(
                    conn,
                    self.events,
                    &s.settings,
                    s.local_login_enabled,
                    self.actor,
                )
                .await?;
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
                import::insert_project(conn, imported).await?;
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
    async fn flush(&mut self) -> Result<(), ApplyError> {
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
        Ok(())
    }

    /// Ids of `table` that already exist here.
    async fn existing(&mut self, table: &str, ids: &[Uuid]) -> ApiResult<HashSet<Uuid>> {
        let found: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE id = ANY($1)"
        )))
        .bind(ids)
        .fetch_all(&mut *self.conn)
        .await?;
        Ok(found.into_iter().collect())
    }

    async fn savepoint(&mut self) -> Result<(), ApplyError> {
        sqlx::query("SAVEPOINT portability_batch")
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }

    /// End a multi-row insert's savepoint: kept on success, rolled back on
    /// failure (the caller then retries row by row to name the record).
    async fn settle(
        &mut self,
        result: sqlx::Result<()>,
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
                    error: ApiError::from(e),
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
        let inserted = IssueColumns::of(&checked).insert(self.conn).await;
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            // Name the row: retry one by one through the work team's insert.
            for (at, what, project, issue, _, _) in checked {
                import::insert_issue(self.conn, self.events, project, issue)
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
        let inserted = sqlx::query(
            "INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
             SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::text[], $5::timestamptz[], $6::timestamptz[])",
        )
        .bind(id).bind(issue).bind(author).bind(body).bind(created).bind(updated)
        .execute(&mut *self.conn)
        .await
        .map(|_| ());
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            for (at, what, c) in rows {
                import::insert_comment(self.conn, c)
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
            old.push(h.old.clone());
            new.push(h.new.clone());
        }
        self.savepoint().await?;
        // In file order, so ids (and ties) keep the archive's order.
        let inserted = sqlx::query(
            "INSERT INTO issue_history (issue_id, actor_id, at, field, old_value, new_value)
     SELECT i, a, t, f, o, n
       FROM unnest($1::uuid[], $2::uuid[], $3::timestamptz[], $4::text[], $5::jsonb[], $6::jsonb[])
            WITH ORDINALITY AS u(i, a, t, f, o, n, ord)
      ORDER BY ord",
        )
        .bind(issue)
        .bind(actor)
        .bind(at)
        .bind(field)
        .bind(old)
        .bind(new)
        .execute(&mut *self.conn)
        .await
        .map(|_| ());
        let result = self.settle(inserted, first).await;
        if result.is_err() {
            for (at, what, h) in rows {
                import::insert_change(self.conn, h)
                    .await
                    .map_err(at_error(at, &what))?;
            }
        }
        result
    }

    /// After the last issue: the hierarchy (checked in the dry run) and the
    /// key counters, once per project.
    async fn finish_issues(&mut self) -> Result<(), ApplyError> {
        if self.issues_done {
            return Ok(());
        }
        self.flush().await?;
        self.issues_done = true;
        let (child, parent): (Vec<Uuid>, Vec<Uuid>) = std::mem::take(&mut self.parents)
            .into_iter()
            .map(|(c, p)| (c, self.ids.get(p)))
            .unzip();
        sqlx::query(
            "UPDATE issues i SET parent_id = u.parent FROM unnest($1::uuid[], $2::uuid[]) AS u(child, parent)
              WHERE i.id = u.child",
        )
        .bind(child)
        .bind(parent)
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
        self.finish_issues().await?;
        self.flush().await?;
        self.write_agile().await?;
        self.write_filters().await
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
        agile_import::insert(self.conn, &mapped)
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
                "SELECT EXISTS (SELECT 1 FROM saved_filters WHERE owner_id = $1 AND lower(name) = lower($2))",
            )
            .bind(owner)
            .bind(&name)
            .fetch_one(&mut *self.conn)
            .await?
            {
                n += 1;
                name = format!("{} (imported{})", clip(&f.name), if n > 2 { format!(" {}", n - 1) } else { String::new() });
            }
            let oql = rekey_oql(&f.oql, &self.renamed);
            sqlx::query(
                "INSERT INTO saved_filters (id, owner_id, name, description, oql, visibility, project_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(id)
            .bind(owner)
            .bind(&name)
            .bind(&f.description)
            .bind(&oql)
            .bind(f.visibility)
            .bind(f.project_id.map(|p| self.ids.get(p)))
            .bind(f.created_at)
            .bind(f.updated_at)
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

    async fn insert(self, conn: &mut PgConnection) -> sqlx::Result<()> {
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
        .bind(self.id)
        .bind(self.project)
        .bind(self.number)
        .bind(self.type_id)
        .bind(self.status_id)
        .bind(self.summary)
        .bind(self.description)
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
        .execute(conn)
        .await?;
        Ok(())
    }
}

/// Restore the instance settings through the settings save path (so other
/// pods refresh their cache), validated by the settings rules (the dry run
/// already reported problems as errors).
async fn restore_settings(
    conn: &mut PgConnection,
    events: &Events,
    archived: &Value,
    local_login_enabled: bool,
    actor: Uuid,
) -> ApiResult<()> {
    let current = settings::load(&mut *conn, true).await?;
    let patch = archived.as_object().cloned().unwrap_or_default();
    let restored: Settings = current.settings.patched(&patch)?;
    let saved = settings::save(&mut *conn, &restored, &restored.to_map(), actor).await?;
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
    u: &UserRecord,
    id: Uuid,
    username: &str,
    scope: ScopeKind,
) -> ApiResult<()> {
    let full = scope == ScopeKind::Instance;
    let account = u.account.as_ref().filter(|_| full);
    sqlx::query(
        "INSERT INTO users (id, username, email, display_name, password_hash, auth_source, external_id,
                            is_admin, is_active, avatar_url, preferences, created_at, updated_at, last_login_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                 COALESCE($12, now()), COALESCE($13, now()), $14)",
    )
    .bind(id)
    .bind(username)
    .bind(u.email.as_ref().filter(|_| full))
    .bind(&u.display_name)
    .bind(account.and_then(|a| a.password_hash.as_ref()))
    .bind(if full { u.auth_source.as_deref().unwrap_or("local") } else { "local" })
    .bind(u.external_id.as_ref().filter(|_| full))
    .bind(account.is_some_and(|a| a.is_admin))
    .bind(account.is_some_and(|a| a.is_active))
    .bind(&u.avatar_url)
    .bind(account.map_or_else(|| json!({}), |a| a.preferences.clone()))
    .bind(account.map(|a| a.created_at))
    .bind(account.map(|a| a.updated_at))
    .bind(account.and_then(|a| a.last_login_at))
    .execute(&mut *conn)
    .await
    .map_err(crate::users::map_unique_violation)?;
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
}

impl Forward {
    /// Call from the runtime; use the visitor on a blocking thread.
    pub fn new(tx: tokio::sync::mpsc::Sender<InFlight>) -> Self {
        Self {
            tx,
            budget: std::sync::Arc::new(tokio::sync::Semaphore::new(IN_FLIGHT_BYTES >> 10)),
            runtime: tokio::runtime::Handle::current(),
        }
    }
}

impl Visitor for Forward {
    fn manifest(&mut self, _: &Manifest) -> Result<(), FormatError> {
        Ok(())
    }
    fn record(&mut self, at: At, record: Record) -> Result<(), FormatError> {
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
}

/// A short reference to a record, for failure messages.
fn reference(record: &Record, keys: &HashMap<Uuid, String>) -> String {
    match record {
        Record::Users(u) => u.username.clone(),
        Record::Settings(_) => "settings".into(),
        Record::Providers(p) => p.name.clone(),
        Record::Projects(p) => p.key.clone(),
        Record::Members(m) => format!("member {}", m.user_id),
        Record::IssueTypes(t) => t.name.clone(),
        Record::Statuses(s) => s.name.clone(),
        Record::Transitions(_) => "transition".into(),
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

    #[test]
    fn words_are_replaced_whole_only() {
        let pairs = [("bob".to_owned(), "bobby".to_owned())];
        assert_eq!(
            rewrite_mentions("ask @bob. or @bob, not @bobcat or x@bob", &pairs),
            "ask @bobby. or @bobby, not @bobcat or x@bob"
        );
        assert_eq!(
            rewrite_mentions("@bob.smith stays", &pairs),
            "@bob.smith stays"
        );
        let renamed = [("OXI".to_owned(), "NEW".to_owned())];
        assert_eq!(
            rekey_oql("project = OXI AND key = OXI-4 or OXIDE", &renamed),
            "project = NEW AND key = NEW-4 or OXIDE"
        );
    }

    #[test]
    fn oql_rekeys_key_values_only_and_ignores_case() {
        let renamed = [("ALPHA".to_owned(), "BETA".to_owned())];
        let rekey = |q: &str| rekey_oql(q, &renamed);
        assert_eq!(
            rekey(r#"summary ~ "ALPHA-1 ALPHA""#),
            r#"summary ~ "ALPHA-1 ALPHA""#
        );
        assert_eq!(rekey("project = alpha"), "project = BETA");
        assert_eq!(
            rekey(r#"project in ("ALPHA", other) and issue = 'alpha-12' or text ~ ALPHA"#),
            r#"project in ("BETA", other) and issue = 'BETA-12' or text ~ ALPHA"#
        );
        assert_eq!(
            rekey("parent = ALPHA-3 AND key != ALPHA-x ORDER BY key"),
            "parent = BETA-3 AND key != ALPHA-x ORDER BY key"
        );
        assert_eq!(
            rekey(r#"project = "ALPHA"#),
            r#"project = "ALPHA"#,
            "unreadable: kept"
        );
    }
}
