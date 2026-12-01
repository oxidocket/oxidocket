//! Apply an import: one transaction, all or nothing. The plan is recomputed
//! inside the transaction (the instance may have changed since the dry run)
//! and the import refuses to run while it has errors. Ids, numbers, ranks,
//! timestamps, authors and history are preserved; ids are regenerated only
//! for projects whose ids already exist here.
//!
//! Idempotent: the upload row is locked and marked applied in the same
//! transaction, so a retried job returns the stored result.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{
    LIMITS, archive,
    format::{Dataset, ScopeKind, UserRecord},
    plan::{self, ImportOptions, Resolution, Upload},
    store,
};
use crate::{
    audit,
    auth::authz::ProjectRole,
    coord::{
        events::Events,
        jobs::{self, Job},
    },
    error::{ApiError, ApiResult},
    state::AppState,
    work::{
        import::{
            self, ImportedChange, ImportedComment, ImportedIssue, ImportedIssueType,
            ImportedProject, ImportedStatus,
        },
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

pub fn scope_of(stored: &store::StoredArchive) -> ScopeKind {
    if stored.scope == "instance" {
        ScopeKind::Instance
    } else {
        ScopeKind::Project
    }
}

pub fn upload_meta(stored: &store::StoredArchive) -> Upload {
    Upload {
        id: stored.id,
        source: stored.source.clone(),
        expires_at: stored.expires_at,
        job_id: stored.apply_job_id,
        applied_at: stored.applied_at,
    }
}

/// Reports progress (and renews the job lease) every so many records.
struct Progress<'a> {
    db: &'a PgPool,
    job: Option<Uuid>,
    total: u64,
    done: u64,
}

impl Progress<'_> {
    async fn tick(&mut self) -> ApiResult<()> {
        self.done += 1;
        if let Some(job) = self.job
            && self.done.is_multiple_of(250)
        {
            #[allow(clippy::cast_precision_loss)]
            let p = 0.1 + 0.85 * (self.done as f32 / self.total.max(1) as f32);
            jobs::set_progress(self.db, job, p).await?;
        }
        Ok(())
    }
}

/// Run an import. `job` is the job id used for progress reports.
pub async fn apply(
    state: &AppState,
    import_id: Uuid,
    options: &ImportOptions,
    job: Option<Uuid>,
) -> ApiResult<Value> {
    let mut tx = state.db.begin().await?;
    let stored = store::lock(&mut tx, import_id)
        .await?
        .filter(|s| s.kind == "upload")
        .ok_or_else(|| ApiError::not_found("import"))?;
    if let (Some(_), Some(result)) = (stored.applied_at, &stored.result) {
        return Ok(result.clone());
    }
    let bytes = store::load(&mut *tx, import_id).await?;
    let archive = archive::read(&bytes, &LIMITS)?;
    let (plan, res) = plan::build(
        &mut tx,
        upload_meta(&stored),
        &archive,
        scope_of(&stored),
        options,
    )
    .await?;
    if !plan.ready {
        return Err(ApiError::conflict(format!(
            "the import cannot be applied: {}",
            plan.errors.join("; ")
        )));
    }
    if let Some(job) = job {
        jobs::set_progress(&state.db, job, 0.1).await?;
    }
    let ds = &archive.dataset;
    let mut progress = Progress {
        db: &state.db,
        job,
        total: ds.counts().values().sum(),
        done: 0,
    };
    let ids = write(&mut tx, &state.events, ds, &res, plan.scope, &mut progress).await?;

    let projects: Vec<Value> = ds
        .projects
        .iter()
        .map(|p| json!({ "archive_key": p.key, "key": res.keys[&p.id], "id": ids.get(p.id) }))
        .collect();
    let user_map: BTreeMap<String, Uuid> =
        res.users.iter().map(|(a, l)| (a.to_string(), *l)).collect();
    let result = json!({
        "import_id": import_id,
        "counts": ds.counts(),
        "projects": projects,
        "user_map": user_map,
        "users_created": res.creates.len(),
    });
    record(&mut tx, &state.events, &stored, ds, &res, &ids, plan.scope).await?;
    sqlx::query("UPDATE portability_archives SET applied_at = now(), result = $2 WHERE id = $1")
        .bind(import_id)
        .bind(&result)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(result)
}

/// Audit the import (naming every account it created) and announce the
/// new projects, inside the import transaction.
async fn record(
    conn: &mut PgConnection,
    events: &Events,
    stored: &store::StoredArchive,
    ds: &Dataset,
    res: &Resolution,
    ids: &IdMap,
    scope: ScopeKind,
) -> ApiResult<()> {
    let import_id = stored.id;
    for p in &ds.projects {
        let id = ids.get(p.id);
        audit::record(
            &mut *conn,
            audit::Entry {
                actor_id: Some(stored.created_by),
                action: "project.import",
                target_type: "project",
                target_id: id.to_string(),
                project_id: Some(id),
                data: json!({ "import_id": import_id, "key": res.keys[&p.id], "archive_key": p.key }),
            },
        )
        .await?;
        publish_project(
            conn,
            events,
            id,
            "project.created",
            json!({ "id": id, "key": res.keys[&p.id] }),
        )
        .await?;
    }
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(stored.created_by),
            action: "import.apply",
            target_type: "import",
            target_id: import_id.to_string(),
            project_id: None,
            data: json!({
                "scope": scope.as_str(),
                "source": stored.source,
                "counts": ds.counts(),
                // Imports can create accounts (and administrators): name them.
                "users_created": res.creates.iter().map(|(u, id)| json!({
                    "id": id,
                    "username": u.username,
                    "is_admin": scope == ScopeKind::Instance && u.account.as_ref().is_some_and(|a| a.is_admin),
                })).collect::<Vec<_>>(),
            }),
        },
    )
    .await?;
    Ok(())
}

/// Old id -> new id for records whose ids are regenerated.
#[derive(Default)]
struct IdMap(HashMap<Uuid, Uuid>);

impl IdMap {
    fn get(&self, id: Uuid) -> Uuid {
        self.0.get(&id).copied().unwrap_or(id)
    }
    fn opt(&self, id: Option<Uuid>) -> Option<Uuid> {
        id.map(|i| self.get(i))
    }
    fn fresh(&mut self, id: Uuid) {
        self.0.insert(id, Uuid::now_v7());
    }

    fn for_remapped(ds: &Dataset, res: &Resolution) -> Self {
        let mut m = Self::default();
        for p in ds.projects.iter().filter(|p| res.remap.contains(&p.id)) {
            m.fresh(p.id);
            ds.issue_types
                .iter()
                .filter(|t| t.project_id == p.id)
                .for_each(|t| m.fresh(t.id));
            ds.statuses
                .iter()
                .filter(|s| s.project_id == p.id)
                .for_each(|s| m.fresh(s.id));
            let issues: Vec<Uuid> = ds
                .issues
                .iter()
                .filter(|i| i.project_id == p.id)
                .map(|i| i.id)
                .collect();
            for i in &issues {
                m.fresh(*i);
            }
            ds.comments
                .iter()
                .filter(|c| issues.contains(&c.issue_id))
                .for_each(|c| m.fresh(c.id));
            ds.links
                .iter()
                .filter(|l| issues.contains(&l.source_id))
                .for_each(|l| m.fresh(l.id));
        }
        m
    }
}

async fn insert_user(
    conn: &mut PgConnection,
    u: &UserRecord,
    id: Uuid,
    scope: ScopeKind,
) -> ApiResult<()> {
    let account = u.account.as_ref().filter(|_| scope == ScopeKind::Instance);
    sqlx::query(
        "INSERT INTO users (id, username, email, display_name, password_hash, auth_source, external_id,
                            is_admin, is_active, avatar_url, preferences, created_at, updated_at, last_login_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                 COALESCE($12, now()), COALESCE($13, now()), $14)",
    )
    .bind(id)
    .bind(&u.username)
    .bind(&u.email)
    .bind(&u.display_name)
    .bind(account.and_then(|a| a.password_hash.as_ref()))
    .bind(&u.auth_source)
    .bind(&u.external_id)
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

/// Insert everything. Returns the id map so callers can report new ids.
#[allow(clippy::too_many_lines)] // one linear mapping, clearer in one place
async fn write(
    conn: &mut PgConnection,
    events: &Events,
    ds: &Dataset,
    res: &Resolution,
    scope: ScopeKind,
    progress: &mut Progress<'_>,
) -> ApiResult<IdMap> {
    for (u, id) in &res.creates {
        insert_user(conn, u, *id, scope).await?;
    }
    let user = |id: Uuid| res.users.get(&id).copied().unwrap_or(id);
    let user_opt = |id: Option<Uuid>| id.map(user);
    let ids = IdMap::for_remapped(ds, res);

    for p in &ds.projects {
        import::insert_project(
            conn,
            ImportedProject {
                id: ids.get(p.id),
                key: res.keys[&p.id].clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                lead_id: user_opt(p.lead_id),
                visibility: p.visibility,
                color: p.color.clone(),
                icon: p.icon.clone(),
                is_archived: p.is_archived,
                transitions_restricted: p.transitions_restricted,
                created_by: user_opt(p.created_by),
                created_at: p.created_at,
                updated_at: p.updated_at,
            },
        )
        .await?;
        progress.tick().await?;
    }

    // Two archive users merged into one account keep the higher role.
    let mut members: BTreeMap<(Uuid, Uuid), (ProjectRole, chrono::DateTime<chrono::Utc>)> =
        BTreeMap::new();
    for m in &ds.members {
        let entry = members
            .entry((ids.get(m.project_id), user(m.user_id)))
            .or_insert((m.role, m.added_at));
        entry.0 = entry.0.max(m.role);
    }
    for ((project, user_id), (role, added_at)) in members {
        import::insert_member(conn, project, user_id, role, added_at).await?;
        progress.tick().await?;
    }

    for t in &ds.issue_types {
        import::insert_issue_type(
            conn,
            ids.get(t.project_id),
            ImportedIssueType {
                id: ids.get(t.id),
                name: t.name.clone(),
                description: t.description.clone(),
                icon: t.icon.clone(),
                color: t.color.clone(),
                level: t.level,
                position: t.position,
                created_at: t.created_at,
            },
        )
        .await?;
        progress.tick().await?;
    }
    for s in &ds.statuses {
        import::insert_status(
            conn,
            ids.get(s.project_id),
            ImportedStatus {
                id: ids.get(s.id),
                name: s.name.clone(),
                category: s.category,
                color: s.color.clone(),
                position: s.position,
                created_at: s.created_at,
            },
        )
        .await?;
        progress.tick().await?;
    }
    for p in &ds.projects {
        let transitions: Vec<Transition> = ds
            .transitions
            .iter()
            .filter(|t| t.project_id == p.id)
            .map(|t| Transition {
                from_status_id: ids.get(t.from_status_id),
                to_status_id: ids.get(t.to_status_id),
            })
            .collect();
        import::set_transitions(conn, ids.get(p.id), &transitions).await?;
    }

    // Issues first without parents, then the hierarchy.
    for i in &ds.issues {
        import::insert_issue(
            conn,
            events,
            ids.get(i.project_id),
            ImportedIssue {
                id: ids.get(i.id),
                number: i.number,
                type_id: ids.get(i.type_id),
                status_id: ids.get(i.status_id),
                summary: i.summary.clone(),
                description: i.description.clone(),
                priority: i.priority,
                assignee_id: user_opt(i.assignee_id),
                reporter_id: user_opt(i.reporter_id),
                labels: i.labels.clone(),
                due_date: i.due_date,
                estimate: i.estimate,
                parent_id: None,
                rank: Some(i.rank.clone()),
                created_at: i.created_at,
                updated_at: i.updated_at,
                resolved_at: i.resolved_at,
            },
        )
        .await
        .map_err(|e| context(e, &format!("issue #{}", i.number)))?;
        progress.tick().await?;
    }
    for i in ds.issues.iter().filter(|i| i.parent_id.is_some()) {
        import::set_parent(conn, ids.get(i.id), ids.opt(i.parent_id))
            .await
            .map_err(|e| context(e, &format!("parent of issue #{}", i.number)))?;
    }
    for p in &ds.projects {
        sqlx::query("UPDATE projects SET issue_seq = GREATEST(issue_seq, $2) WHERE id = $1")
            .bind(ids.get(p.id))
            .bind(p.issue_seq)
            .execute(&mut *conn)
            .await?;
    }

    for c in &ds.comments {
        import::insert_comment(
            conn,
            ImportedComment {
                id: ids.get(c.id),
                issue_id: ids.get(c.issue_id),
                author_id: user_opt(c.author_id),
                body: c.body.clone(),
                created_at: c.created_at,
                updated_at: c.updated_at,
            },
        )
        .await?;
        progress.tick().await?;
    }
    for l in &ds.links {
        sqlx::query(
            "INSERT INTO issue_links (id, source_id, target_id, kind, created_by, created_at)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ids.get(l.id))
        .bind(ids.get(l.source_id))
        .bind(ids.get(l.target_id))
        .bind(l.kind)
        .bind(user_opt(l.created_by))
        .bind(l.created_at)
        .execute(&mut *conn)
        .await?;
        progress.tick().await?;
    }
    for w in &ds.watchers {
        sqlx::query(
            "INSERT INTO issue_watchers (issue_id, user_id, added_at) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(ids.get(w.issue_id))
        .bind(user(w.user_id))
        .bind(w.added_at)
        .execute(&mut *conn)
        .await?;
        progress.tick().await?;
    }
    for h in &ds.history {
        import::insert_change(
            conn,
            ImportedChange {
                issue_id: ids.get(h.issue_id),
                actor_id: user_opt(h.actor_id),
                at: h.at,
                field: h.field.clone(),
                old: h.old_value.clone().unwrap_or(Value::Null),
                new: h.new_value.clone().unwrap_or(Value::Null),
            },
        )
        .await?;
        progress.tick().await?;
    }
    Ok(ids)
}

/// Name the record a validation error is about.
fn context(e: ApiError, what: &str) -> ApiError {
    match e {
        ApiError::Validation(map) => ApiError::conflict(format!(
            "{what}: {}",
            map.iter()
                .map(|(f, m)| format!("{f} {}", m.join(", ")))
                .collect::<Vec<_>>()
                .join("; ")
        )),
        ApiError::Conflict(m) => ApiError::conflict(format!("{what}: {m}")),
        other => other,
    }
}

pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let req: ImportJob = serde_json::from_value(job.payload.clone())?;
    Ok(apply(&state, req.import_id, &req.options, Some(job.id)).await?)
}
