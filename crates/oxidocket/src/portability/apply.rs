//! Apply an import: one transaction, all or nothing. The plan is recomputed
//! inside the transaction (the instance may have changed since the dry run)
//! and the import refuses to run while it has errors. The archive is read
//! again as a stream (and re-verified): a blocking thread decodes records and
//! hands them over a bounded channel to the inserter, so memory stays
//! bounded whatever the archive size.
//!
//! Ids, numbers, ranks, timestamps, authors and history are preserved; ids
//! are regenerated only for projects whose ids already exist here, and ids
//! embedded in history values follow. Every failure names the file, line and
//! record it happened on and is kept on the upload for the dry run to show.
//!
//! Idempotent: the upload row is locked and marked applied in the same
//! transaction, so a retried job returns the stored result.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    Heartbeat,
    analysis::{Analysis, issue_import, project_import},
    codec::{self, At, Visitor},
    format::{Entity, FormatError, Manifest, Record, ScopeKind, UserRecord, clip},
    limits_for,
    plan::{self, Failure, ImportOptions, Resolution, Upload},
    store,
};
use crate::{
    admin::settings::{self, Settings},
    audit,
    auth::authz::ProjectRole,
    coord::{
        events::Events,
        jobs::{Job, Permanent},
    },
    error::{ApiError, ApiResult},
    state::AppState,
    work::{
        import::{self, ImportedChange, ImportedComment, ImportedIssueType, ImportedStatus},
        publish_project,
        statuses::Transition,
    },
};

/// The import job's payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportJob {
    pub import_id: Uuid,
    pub options: ImportOptions,
}

/// A failed apply, with the record it failed on.
#[derive(Debug)]
pub struct ApplyError {
    pub error: ApiError,
    pub at: Option<(At, String)>,
}

impl From<ApiError> for ApplyError {
    fn from(error: ApiError) -> Self {
        Self { error, at: None }
    }
}

impl From<sqlx::Error> for ApplyError {
    fn from(e: sqlx::Error) -> Self {
        ApiError::from(e).into()
    }
}

impl ApplyError {
    /// Retrying cannot help: invalid data or a conflict, not an outage.
    pub fn permanent(&self) -> bool {
        match &self.error {
            ApiError::Internal(e) => match e.downcast_ref::<sqlx::Error>() {
                // Connection loss, shutdown, deadlocks, serialization and
                // resource errors pass; the rest is about the data.
                Some(sqlx::Error::Database(db)) => !db.code().is_some_and(|c| {
                    ["08", "40", "53", "57", "58"]
                        .iter()
                        .any(|class| c.starts_with(class))
                }),
                Some(_) => false,
                None => !e.is::<std::io::Error>(),
            },
            _ => true,
        }
    }

    /// A readable message: field errors spelled out, database errors in
    /// words, and where it happened.
    pub fn message(&self) -> String {
        let what = describe(&self.error);
        match &self.at {
            Some((at, record)) => {
                format!("{} line {} ({}): {what}", at.file(), at.line, clip(record))
            }
            None => what,
        }
    }

    pub fn failure(&self, job_id: Option<Uuid>) -> Failure {
        Failure {
            at: Utc::now(),
            job_id,
            message: self.message(),
            file: self.at.as_ref().map(|(a, _)| a.file().to_owned()),
            line: self.at.as_ref().map(|(a, _)| a.line),
            record: self.at.as_ref().map(|(_, r)| clip(r)),
            permanent: self.permanent(),
        }
    }
}

/// Human text for an error (never "validation failed" without the fields).
pub fn describe(e: &ApiError) -> String {
    match e {
        ApiError::Validation(fields) => fields
            .iter()
            .map(|(f, m)| format!("{f} {}", m.join(", ")))
            .collect::<Vec<_>>()
            .join("; "),
        ApiError::Internal(err) => match err.downcast_ref::<sqlx::Error>() {
            Some(sqlx::Error::Database(db)) => {
                let what = match db.kind() {
                    sqlx::error::ErrorKind::UniqueViolation => "already exists here",
                    sqlx::error::ErrorKind::ForeignKeyViolation => {
                        "refers to a record that does not exist"
                    }
                    sqlx::error::ErrorKind::CheckViolation => "breaks a data rule",
                    sqlx::error::ErrorKind::NotNullViolation => "is missing a required value",
                    _ => "was refused by the database",
                };
                match db.constraint() {
                    Some(c) => format!("{what} ({c}): {}", clip(db.message())),
                    None => format!("{what}: {}", clip(db.message())),
                }
            }
            Some(other) => format!("database unavailable: {other}"),
            None => format!("{err:#}"),
        },
        other => other.to_string(),
    }
}

/// Old id -> new id for records whose ids are regenerated.
#[derive(Default)]
struct IdMap {
    projects: HashSet<Uuid>,
    map: HashMap<Uuid, Uuid>,
}

impl IdMap {
    fn get(&self, id: Uuid) -> Uuid {
        self.map.get(&id).copied().unwrap_or(id)
    }
    fn remapped(&self, id: Uuid) -> bool {
        self.map.contains_key(&id)
    }
    /// The id of a record owned by `owner`: fresh when the owner is remapped.
    fn own(&mut self, remap: bool, id: Uuid) -> Uuid {
        if remap {
            *self.map.entry(id).or_insert_with(Uuid::now_v7)
        } else {
            id
        }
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

/// Replace `@old` mentions (whole usernames only) with `@new`.
fn rewrite_mentions(text: &str, pairs: &[(String, String)]) -> String {
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let mut out = text.to_owned();
    for (old, new) in pairs {
        let needle = format!("@{old}");
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(at) = rest.find(&needle) {
            let before_ok = rest[..at].chars().next_back().is_none_or(|c| !name_char(c));
            let after = &rest[at + needle.len()..];
            let after_ok = after
                .chars()
                .next()
                .is_none_or(|c| !name_char(c) || c == '.' && !after[1..].starts_with(name_char));
            result.push_str(&rest[..at]);
            result.push('@');
            result.push_str(if before_ok && after_ok { new } else { old });
            rest = after;
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// Inserts records as they arrive, in file order.
struct Writer<'a> {
    conn: &'a mut PgConnection,
    events: &'a Events,
    res: &'a Resolution,
    scope: ScopeKind,
    actor: Uuid,
    ids: IdMap,
    renamed: Vec<(String, String)>,
    issue_seq: HashMap<Uuid, i64>,
    /// (issue, parent, key, line) to attach once every issue exists.
    parents: Vec<(Uuid, Uuid, String, u64)>,
    /// The line of the record being written.
    line: u64,
    issues_done: bool,
    members: HashMap<(Uuid, Uuid), ProjectRole>,
    keys: HashMap<Uuid, String>,
    /// Jira imports: `@archive_name` -> `@local_name` for people matched to
    /// an existing account with another username.
    mentions: Vec<(String, String)>,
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

impl Writer<'_> {
    /// After the last issue: the hierarchy and the key counters.
    async fn finish_issues(&mut self) -> Result<(), ApplyError> {
        if self.issues_done {
            return Ok(());
        }
        self.issues_done = true;
        for (issue, parent, key, line) in std::mem::take(&mut self.parents) {
            let parent = self.ids.get(parent);
            import::set_parent(self.conn, issue, Some(parent))
                .await
                .map_err(|error| ApplyError {
                    error,
                    at: Some((
                        At {
                            entity: Entity::Issues,
                            line,
                        },
                        format!("parent of {key}"),
                    )),
                })?;
        }
        for (project, seq) in &self.issue_seq {
            sqlx::query("UPDATE projects SET issue_seq = GREATEST(issue_seq, $2) WHERE id = $1")
                .bind(project)
                .bind(seq)
                .execute(&mut *self.conn)
                .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // one arm per entity type
    async fn record(&mut self, record: Record) -> ApiResult<()> {
        let conn = &mut *self.conn;
        match record {
            Record::Users(u) => {
                if let Some(id) = self.res.creates.get(&u.id) {
                    insert_user(conn, &u, *id, self.scope).await?;
                }
            }
            Record::Settings(s) => {
                let (settings, _) = Settings::from_stored(&s.settings);
                restore_settings(
                    conn,
                    self.events,
                    &settings,
                    s.local_login_enabled,
                    self.actor,
                )
                .await?;
            }
            Record::Providers(p) => {
                if self.res.providers.contains(&p.id) {
                    sqlx::query(
                        "INSERT INTO auth_providers (id, kind, name, enabled, position, config, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                    )
                    .bind(p.id)
                    .bind(&p.kind)
                    .bind(&p.name)
                    .bind(p.enabled)
                    .bind(p.position)
                    .bind(&p.config)
                    .bind(p.created_at)
                    .bind(p.updated_at)
                    .execute(&mut *conn)
                    .await?;
                }
            }
            Record::Projects(p) => {
                let remap = self.res.remap.contains(&p.id);
                if remap {
                    self.ids.projects.insert(p.id);
                }
                let key = self.res.keys[&p.id].clone();
                if key != p.key {
                    self.renamed.push((p.key.clone(), key.clone()));
                }
                let id = self.ids.own(remap, p.id);
                self.keys.insert(p.id, key.clone());
                self.issue_seq.insert(id, p.issue_seq);
                let mut imported = project_import(&p);
                imported.id = id;
                imported.key = key;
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
                let remap = self.ids.projects.contains(&t.project_id);
                let id = self.ids.own(remap, t.id);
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
                let remap = self.ids.projects.contains(&s.project_id);
                let id = self.ids.own(remap, s.id);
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
            Record::Issues(i) => {
                let remap = self.ids.projects.contains(&i.project_id);
                let id = self.ids.own(remap, i.id);
                let project = self.ids.get(i.project_id);
                if let Some(parent) = i.parent_id {
                    self.parents.push((
                        id,
                        parent,
                        issue_key(&self.keys, i.project_id, i.number),
                        self.line,
                    ));
                }
                let mut imported = issue_import(&i);
                imported.id = id;
                imported.type_id = self.ids.get(i.type_id);
                imported.status_id = self.ids.get(i.status_id);
                imported.assignee_id = user_opt(self.res, i.assignee_id);
                imported.reporter_id = user_opt(self.res, i.reporter_id);
                imported.parent_id = None;
                imported.description = rewrite_mentions(&imported.description, &self.mentions);
                import::insert_issue(conn, self.events, project, imported).await?;
            }
            Record::Comments(c) => {
                let remap = self.ids.remapped(c.issue_id);
                let id = self.ids.own(remap, c.id);
                let author_id = user_opt(self.res, c.author_id);
                import::insert_comment(
                    conn,
                    ImportedComment {
                        id,
                        issue_id: self.ids.get(c.issue_id),
                        author_id,
                        body: rewrite_mentions(&c.body, &self.mentions),
                        created_at: c.created_at,
                        updated_at: c.updated_at,
                    },
                )
                .await?;
            }
            Record::Links(l) => {
                let remap = self.ids.remapped(l.source_id);
                let id = self.ids.own(remap, l.id);
                sqlx::query(
                    "INSERT INTO issue_links (id, source_id, target_id, kind, created_by, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(id)
                .bind(self.ids.get(l.source_id))
                .bind(self.ids.get(l.target_id))
                .bind(l.kind)
                .bind(user_opt(self.res, l.created_by))
                .bind(l.created_at)
                .execute(&mut *self.conn)
                .await?;
            }
            Record::Watchers(w) => {
                sqlx::query(
                    "INSERT INTO issue_watchers (issue_id, user_id, added_at) VALUES ($1, $2, $3)
                     ON CONFLICT DO NOTHING",
                )
                .bind(self.ids.get(w.issue_id))
                .bind(user(self.res, w.user_id))
                .bind(w.added_at)
                .execute(&mut *conn)
                .await?;
            }
            Record::History(h) => {
                let mut old = h.old_value.unwrap_or(Value::Null);
                let mut new = h.new_value.unwrap_or(Value::Null);
                remap_value(&mut old, &self.ids, &self.res.users, &self.renamed);
                remap_value(&mut new, &self.ids, &self.res.users, &self.renamed);
                let actor_id = user_opt(self.res, h.actor_id);
                import::insert_change(
                    conn,
                    ImportedChange {
                        issue_id: self.ids.get(h.issue_id),
                        actor_id,
                        at: h.at,
                        field: h.field,
                        old,
                        new,
                    },
                )
                .await?;
            }
        }
        Ok(())
    }
}

/// Replace the instance settings through the settings save path (so other
/// pods refresh their cache) and restore the local-login switch.
async fn restore_settings(
    conn: &mut PgConnection,
    events: &Events,
    restored: &Settings,
    local_login_enabled: bool,
    actor: Uuid,
) -> ApiResult<()> {
    settings::load(&mut *conn, true).await?;
    let saved = settings::save(&mut *conn, restored, &restored.to_map(), actor).await?;
    events
        .publish(&mut *conn, &settings::updated_event(saved.version))
        .await?;
    // Local login is only ever switched on here: an archive that had it off
    // brings SSO providers without their secrets, so switching it off would
    // lock everyone out (the plan warns).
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
    .bind(&u.username)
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

/// Passes records from the reader thread to the inserter.
struct Forward(tokio::sync::mpsc::Sender<(At, Record)>);

impl Visitor for Forward {
    fn manifest(&mut self, _: &Manifest) -> Result<(), FormatError> {
        Ok(())
    }
    fn record(&mut self, at: At, record: Record) -> Result<(), FormatError> {
        self.0
            .blocking_send((at, record))
            .map_err(|_| FormatError::new("the import stopped"))
    }
}

/// A short reference to a record, for failure messages.
fn reference(record: &Record, keys: &HashMap<Uuid, String>) -> String {
    let key = |p: &Uuid, n: i64| format!("{}-{n}", keys.get(p).map_or("?", String::as_str));
    match record {
        Record::Users(u) => u.username.clone(),
        Record::Settings(_) => "settings".into(),
        Record::Providers(p) => p.name.clone(),
        Record::Projects(p) => p.key.clone(),
        Record::Members(m) => format!("member {}", m.user_id),
        Record::IssueTypes(t) => t.name.clone(),
        Record::Statuses(s) => s.name.clone(),
        Record::Transitions(_) => "transition".into(),
        Record::Issues(i) => key(&i.project_id, i.number),
        Record::Comments(c) => format!("comment {}", c.id),
        Record::Links(l) => format!("link {}", l.id),
        Record::Watchers(w) => format!("watcher {} of {}", w.user_id, w.issue_id),
        Record::History(h) => format!("{} change of {}", h.field, h.issue_id),
    }
}

/// Run an import. `beat` reports progress for a job.
#[allow(clippy::too_many_lines)] // check, stream, record: one transaction
pub async fn apply(
    state: &AppState,
    import_id: Uuid,
    options: &ImportOptions,
    beat: Option<&Heartbeat>,
) -> Result<Value, ApplyError> {
    let mut tx = state.db.begin().await?;
    let stored = store::lock(&mut tx, import_id)
        .await?
        .filter(|s| s.kind == "upload")
        .ok_or_else(|| ApiError::not_found("import"))?;
    if let (Some(_), Some(result)) = (stored.applied_at, &stored.result) {
        return Ok(result.clone());
    }
    let analysis: Analysis = stored
        .analysis
        .clone()
        .and_then(|a| serde_json::from_value(a).ok())
        .ok_or_else(|| ApiError::conflict("the upload was not analyzed; upload it again"))?;
    let mut upload = Upload::of(&stored);
    upload.failure = None;
    let (plan, res) = plan::build(&mut tx, upload, &analysis, options).await?;
    if !plan.errors.is_empty() {
        return Err(ApiError::conflict(format!(
            "the import cannot be applied: {}",
            plan.errors
                .iter()
                .map(|f| f.message.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        ))
        .into());
    }

    let (tx_records, mut rx) = tokio::sync::mpsc::channel::<(At, Record)>(64);
    let source = store::ChunkReader::new(state.db.clone(), import_id);
    let limits = limits_for(&stored.source);
    let reader = tokio::task::spawn_blocking(move || {
        codec::read(source, &limits, &mut Forward(tx_records)).map(|_| ())
    });
    let total = analysis.counts.values().sum::<u64>().max(1);
    let mut writer = Writer {
        conn: &mut tx,
        events: &state.events,
        res: &res,
        scope: plan.scope,
        actor: stored.created_by,
        ids: IdMap::default(),
        renamed: Vec::new(),
        issue_seq: HashMap::new(),
        parents: Vec::new(),
        line: 0,
        issues_done: false,
        members: HashMap::new(),
        keys: HashMap::new(),
        mentions: if stored.source.starts_with("jira") {
            plan.users
                .iter()
                .filter(|u| u.matched_by.is_some() && u.username != u.local_username)
                .map(|u| (u.username.clone(), u.local_username.clone()))
                .collect()
        } else {
            Vec::new()
        },
    };
    let mut done = 0u64;
    while let Some((at, record)) = rx.recv().await {
        if at.entity > Entity::Issues {
            writer.finish_issues().await?;
        }
        let what = reference(&record, &writer.keys);
        writer.line = at.line;
        writer.record(record).await.map_err(|error| ApplyError {
            error,
            at: Some((at, what)),
        })?;
        done += 1;
        if let Some(beat) = beat {
            #[allow(clippy::cast_precision_loss)]
            beat.set(0.05 + 0.9 * done as f32 / total as f32);
        }
    }
    reader
        .await
        .map_err(|e| ApiError::Internal(e.into()))?
        .map_err(|e| ApiError::conflict(format!("the archive could not be read again: {e}")))?;
    writer.finish_issues().await?;
    let ids = writer.ids;
    let keys = writer.keys;

    let projects: Vec<Value> = analysis
        .projects
        .iter()
        .map(|p| json!({ "archive_key": p.record.key, "key": keys.get(&p.record.id), "id": ids.get(p.record.id) }))
        .collect();
    let user_map: BTreeMap<String, Uuid> =
        res.users.iter().map(|(a, l)| (a.to_string(), *l)).collect();
    let warnings: Vec<Value> = plan
        .warnings
        .iter()
        .map(|w| json!({ "code": w.code, "message": w.message }))
        .collect();
    let result = json!({
        "import_id": import_id,
        "counts": analysis.counts,
        "projects": projects,
        "user_map": user_map,
        "users_created": res.creates.len(),
        "warnings": warnings,
    });
    let created: Vec<Value> = plan
        .users
        .iter()
        .filter(|u| res.creates.contains_key(&u.archive_id))
        .map(|u| json!({ "id": u.local_id, "username": u.username, "is_admin": u.is_admin, "is_active": u.is_active, "has_password": u.has_password }))
        .collect();
    for p in &analysis.projects {
        let id = ids.get(p.record.id);
        let key = keys.get(&p.record.id);
        audit::record(
            &mut *tx,
            audit::Entry {
                actor_id: Some(stored.created_by),
                action: "project.import",
                target_type: "project",
                target_id: id.to_string(),
                project_id: Some(id),
                data: json!({ "import_id": import_id, "key": key, "archive_key": p.record.key }),
            },
        )
        .await?;
        publish_project(
            &mut tx,
            &state.events,
            id,
            "project.created",
            json!({ "id": id, "key": key }),
        )
        .await?;
    }
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(stored.created_by),
            action: "import.apply",
            target_type: "import",
            target_id: import_id.to_string(),
            project_id: None,
            data: json!({
                "scope": plan.scope.as_str(),
                "source": stored.source,
                "counts": analysis.counts,
                // Imports can create accounts (and administrators): name them.
                "users_created": created,
                "replaced_settings": plan.privileges.replaces_settings,
                "providers_added": plan.privileges.providers_added,
            }),
        },
    )
    .await?;
    sqlx::query("UPDATE portability_archives SET applied_at = now(), result = $2, failure = NULL WHERE id = $1")
        .bind(import_id)
        .bind(&result)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(result)
}

/// Keep a failure on the upload (after the rollback) for the dry run to show.
pub async fn record_failure(state: &AppState, import_id: Uuid, failure: &Failure) {
    let saved = sqlx::query("UPDATE portability_archives SET failure = $2 WHERE id = $1")
        .bind(import_id)
        .bind(serde_json::to_value(failure).unwrap_or_default())
        .execute(&state.db)
        .await;
    if let Err(e) = saved {
        tracing::warn!(error = %e, import = %import_id, "could not record the import failure");
    }
}

pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let req: ImportJob = serde_json::from_value(job.payload.clone())?;
    let beat = Heartbeat::start(state.db.clone(), job.id);
    match apply(&state, req.import_id, &req.options, Some(&beat)).await {
        Ok(result) => Ok(result),
        Err(e) => {
            let failure = e.failure(Some(job.id));
            record_failure(&state, req.import_id, &failure).await;
            if failure.permanent {
                Err(Permanent(failure.message).into())
            } else {
                Err(anyhow::anyhow!(failure.message))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_rewritten_as_whole_names_only() {
        let pairs = [("bob".to_owned(), "bobby".to_owned())];
        assert_eq!(
            rewrite_mentions("ask @bob. or @bob, not @bobcat or x@bob", &pairs),
            "ask @bobby. or @bobby, not @bobcat or x@bob"
        );
        assert_eq!(
            rewrite_mentions("@bob.smith stays", &pairs),
            "@bob.smith stays"
        );
    }

    #[test]
    fn lost_connections_are_retried_bad_data_is_not() {
        let transient = ApplyError::from(ApiError::Internal(sqlx::Error::PoolTimedOut.into()));
        assert!(!transient.permanent());
        let bad = ApplyError::from(ApiError::invalid("summary", "too long"));
        assert!(bad.permanent());
    }
}
