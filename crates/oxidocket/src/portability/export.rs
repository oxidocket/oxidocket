//! Export: read a consistent snapshot of a project (or every project) into a
//! [`Dataset`], encode it and store the archive for download.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    archive,
    format::{AccountRecord, Dataset, Includes, ProjectRecord, Scope, ScopeKind, UserRecord},
    store::{self, NewArchive},
};
use crate::{
    coord::jobs::{self, Job},
    error::{ApiError, ApiResult},
    state::AppState,
};

/// The export job's payload (ids and flags only: it is shown to the requester).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportJob {
    pub scope: ScopeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    /// Emails and external ids (when the requester is an instance admin).
    pub include_emails: bool,
    /// Password hashes (instance scope, explicit admin opt-in).
    pub include_password_hashes: bool,
}

macro_rules! user_select {
    () => {
        "id, username, display_name, email, avatar_url, auth_source, external_id, is_admin,
         is_active, preferences, created_at, updated_at, last_login_at, password_hash"
    };
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: Uuid,
    username: String,
    display_name: String,
    email: Option<String>,
    avatar_url: Option<String>,
    auth_source: String,
    external_id: Option<String>,
    is_admin: bool,
    is_active: bool,
    preferences: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_login_at: Option<DateTime<Utc>>,
    password_hash: Option<String>,
}

impl UserRow {
    fn into_record(self, req: &ExportJob) -> UserRecord {
        let account = (req.scope == ScopeKind::Instance).then(|| AccountRecord {
            is_admin: self.is_admin,
            is_active: self.is_active,
            preferences: self.preferences,
            created_at: self.created_at,
            updated_at: self.updated_at,
            last_login_at: self.last_login_at,
            password_hash: self.password_hash.filter(|_| req.include_password_hashes),
        });
        UserRecord {
            id: self.id,
            username: self.username,
            display_name: self.display_name,
            email: self.email.filter(|_| req.include_emails),
            avatar_url: self.avatar_url,
            auth_source: self.auth_source,
            external_id: self.external_id.filter(|_| req.include_emails),
            account,
        }
    }
}

/// Issues of the exported projects (`$1`), for the per-issue tables.
const ISSUES_OF: &str = "SELECT id FROM issues WHERE project_id = ANY($1)";

/// Read the data in scope. Run inside a `REPEATABLE READ` transaction so every
/// table comes from the same snapshot (no dangling references).
pub async fn collect(conn: &mut PgConnection, req: &ExportJob) -> ApiResult<Dataset> {
    let projects: Vec<ProjectRecord> = sqlx::query_as(
        "SELECT id, key, name, description, lead_id, visibility, color, icon, is_archived,
                transitions_restricted, issue_seq, created_by, created_at, updated_at
           FROM projects WHERE $1::uuid IS NULL OR id = $1 ORDER BY key",
    )
    .bind(req.project_id)
    .fetch_all(&mut *conn)
    .await?;
    if req.scope == ScopeKind::Project && projects.is_empty() {
        return Err(ApiError::not_found("project"));
    }
    let ids: Vec<Uuid> = projects.iter().map(|p| p.id).collect();
    macro_rules! rows {
        ($sql:expr) => {
            sqlx::query_as(sqlx::AssertSqlSafe($sql))
                .bind(&ids)
                .fetch_all(&mut *conn)
                .await?
        };
    }
    let mut ds = Dataset {
        members: rows!(
            "SELECT project_id, user_id, role, added_at FROM project_members
              WHERE project_id = ANY($1) ORDER BY project_id, user_id"
                .to_owned()
        ),
        issue_types: rows!(
            "SELECT id, project_id, name, description, icon, color, level, position, created_at
               FROM issue_types WHERE project_id = ANY($1)"
                .to_owned()
        ),
        statuses: rows!(
            "SELECT id, project_id, name, category, color, position, created_at
               FROM statuses WHERE project_id = ANY($1)"
                .to_owned()
        ),
        transitions: rows!(
            "SELECT project_id, from_status_id, to_status_id FROM workflow_transitions
              WHERE project_id = ANY($1)"
                .to_owned()
        ),
        issues: rows!(
            "SELECT id, project_id, number, type_id, status_id, summary, description, priority,
                    assignee_id, reporter_id, labels, due_date, estimate, parent_id, rank,
                    created_at, updated_at, resolved_at
               FROM issues WHERE project_id = ANY($1)"
                .to_owned()
        ),
        comments: rows!(format!(
            "SELECT id, issue_id, author_id, body, created_at, updated_at
               FROM comments WHERE issue_id IN ({ISSUES_OF})"
        )),
        // Both ends must be exported; links leaving a project are dropped.
        links: rows!(format!(
            "SELECT id, source_id, target_id, kind, created_by, created_at FROM issue_links
              WHERE source_id IN ({ISSUES_OF}) AND target_id IN ({ISSUES_OF})"
        )),
        watchers: rows!(format!(
            "SELECT issue_id, user_id, added_at FROM issue_watchers WHERE issue_id IN ({ISSUES_OF})"
        )),
        // Insertion order breaks ties; the importer re-inserts in file order.
        history: rows!(format!(
            "SELECT issue_id, actor_id, at, field, old_value, new_value FROM issue_history
              WHERE issue_id IN ({ISSUES_OF}) ORDER BY issue_id, at, id"
        )),
        projects,
        ..Dataset::default()
    };

    let users: Vec<UserRow> = if req.scope == ScopeKind::Instance {
        sqlx::query_as(concat!("SELECT ", user_select!(), " FROM users"))
            .fetch_all(&mut *conn)
            .await?
    } else {
        let refs: Vec<Uuid> = referenced_users(&ds).into_iter().collect();
        sqlx::query_as(concat!(
            "SELECT ",
            user_select!(),
            " FROM users WHERE id = ANY($1)"
        ))
        .bind(refs)
        .fetch_all(&mut *conn)
        .await?
    };
    ds.users = users.into_iter().map(|u| u.into_record(req)).collect();
    Ok(ds)
}

/// Every user a dataset refers to (outside history values).
pub fn referenced_users(ds: &Dataset) -> BTreeSet<Uuid> {
    let mut ids = BTreeSet::new();
    ids.extend(
        ds.projects
            .iter()
            .flat_map(|p| [p.lead_id, p.created_by])
            .flatten(),
    );
    ids.extend(ds.members.iter().map(|m| m.user_id));
    ids.extend(
        ds.issues
            .iter()
            .flat_map(|i| [i.assignee_id, i.reporter_id])
            .flatten(),
    );
    ids.extend(ds.comments.iter().filter_map(|c| c.author_id));
    ids.extend(ds.links.iter().filter_map(|l| l.created_by));
    ids.extend(ds.watchers.iter().map(|w| w.user_id));
    ids.extend(ds.history.iter().filter_map(|h| h.actor_id));
    ids
}

/// Snapshot and encode an export; returns the archive bytes.
pub async fn build(state: &AppState, req: &ExportJob) -> ApiResult<(Vec<u8>, Scope)> {
    let mut tx = state.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let mut ds = collect(&mut tx, req).await?;
    tx.commit().await?;
    let scope = Scope {
        kind: req.scope,
        project_key: (req.scope == ScopeKind::Project)
            .then(|| ds.projects.first().map(|p| p.key.clone()))
            .flatten(),
    };
    let includes = Includes {
        emails: req.include_emails,
        password_hashes: req.include_password_hashes && req.scope == ScopeKind::Instance,
    };
    let (bytes, _) = archive::write(&mut ds, scope.clone(), includes, Utc::now())
        .map_err(|e| ApiError::Internal(e.into()))?;
    Ok((bytes, scope))
}

pub fn filename(scope: &Scope, at: DateTime<Utc>) -> String {
    let name = scope
        .project_key
        .as_deref()
        .map_or_else(|| "instance".to_owned(), str::to_lowercase);
    format!("oxidocket-{name}-{}.tar.zst", at.format("%Y%m%dT%H%M%SZ"))
}

pub fn download_url(id: Uuid) -> String {
    format!("/api/v1/exports/{id}/download")
}

pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let req: ExportJob = serde_json::from_value(job.payload.clone())?;
    let requester = job
        .created_by
        .ok_or_else(|| anyhow::anyhow!("the requesting user no longer exists"))?;
    jobs::set_progress(&state.db, job.id, 0.1).await?;
    let (bytes, scope) = build(&state, &req).await?;
    jobs::set_progress(&state.db, job.id, 0.7).await?;
    let mut tx = state.db.begin().await?;
    let stored = store::save(
        &mut tx,
        NewArchive {
            id: job.id,
            kind: "export",
            scope: req.scope,
            source: "oxidocket",
            project_id: req.project_id,
            created_by: requester,
            filename: filename(&scope, Utc::now()),
        },
        &bytes,
    )
    .await?;
    tx.commit().await?;
    Ok(json!({
        "archive_id": stored.id,
        "filename": stored.filename,
        "bytes": stored.size_bytes,
        "sha256": stored.sha256,
        "expires_at": stored.expires_at,
        "download_url": download_url(stored.id),
    }))
}
