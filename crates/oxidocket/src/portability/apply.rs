// SPDX-License-Identifier: MPL-2.0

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

use std::collections::BTreeMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::sealed_json;

use super::{
    Heartbeat,
    analysis::Analysis,
    codec::{self, At},
    format::{FormatError, ScopeKind, clip},
    limits_for,
    plan::{self, Failure, ImportOptions, Upload},
    references::Renames,
    store,
    write::{Forward, Import, InFlight, Writer},
};
use crate::{
    admin::settings::{self, Lock},
    audit,
    config::origin,
    coord::jobs::{Job, Permanent},
    error::ApiError,
    state::AppState,
    work::publish_project,
};

/// The import job's payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportJob {
    pub import_id: Uuid,
    /// [`Analysis::scope`](super::analysis::Analysis::scope): who may know of the job.
    pub scope: ScopeKind,
    pub options: ImportOptions,
    /// The plan this job carries out (kept with a failure).
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// A failed apply, with the record it failed on.
#[derive(Debug)]
pub struct ApplyError {
    pub error: ApiError,
    pub at: Option<(At, String)>,
    /// The plan is not the one that was reviewed. That one did not fail.
    pub not_tried: bool,
}

impl From<ApiError> for ApplyError {
    fn from(error: ApiError) -> Self {
        Self {
            error,
            at: None,
            not_tried: false,
        }
    }
}

impl From<sqlx::Error> for ApplyError {
    fn from(e: sqlx::Error) -> Self {
        ApiError::from(e).into()
    }
}

impl ApplyError {
    fn not_tried(error: ApiError) -> Self {
        Self {
            not_tried: true,
            ..error.into()
        }
    }

    /// Retrying cannot help: invalid data or a conflict, not an outage.
    pub fn permanent(&self) -> bool {
        !super::transient(&self.error)
    }

    /// A readable message: field errors spelled out, database errors in
    /// words, and where it happened.
    pub fn message(&self) -> String {
        let what = describe(&self.error);
        match &self.at {
            Some((at, record)) => {
                format!(
                    "{} line {} ({}): {what}",
                    at.file(),
                    at.line,
                    clip(&crate::pi::redact(record))
                )
            }
            None => what,
        }
    }

    /// The same without what it quotes, which can name people: for the log and the
    /// job. The import has the rest, sealed.
    fn outline(&self) -> String {
        let place = (self.at.as_ref())
            .map(|(at, _)| format!("{} line {}: ", at.file(), at.line))
            .unwrap_or_default();
        let what = match &self.error {
            ApiError::Internal(err) => internal_words(err),
            ApiError::Overloaded | ApiError::SettingsBusy => self.error.to_string(),
            _ if self.not_tried => self.error.to_string(),
            ApiError::Validation(_) => "invalid data".to_owned(),
            _ => "refused".to_owned(),
        };
        format!("{place}{what} (the review of the import says more)")
    }

    pub fn failure(&self, job_id: Option<Uuid>) -> Failure {
        Failure {
            at: Utc::now(),
            job_id,
            // What failed may quote the record: never an address.
            message: crate::pi::redact(&self.message()),
            file: self.at.as_ref().map(|(a, _)| a.file().to_owned()),
            line: self.at.as_ref().map(|(a, _)| a.line),
            record: self.at.as_ref().map(|(_, r)| clip(&crate::pi::redact(r))),
            permanent: self.permanent(),
            fingerprint: None,
        }
    }
}

/// What the database refused, without its message, which can quote a value.
fn database_words(db: &dyn sqlx::error::DatabaseError) -> String {
    let what = match db.kind() {
        sqlx::error::ErrorKind::UniqueViolation => "already exists here",
        sqlx::error::ErrorKind::ForeignKeyViolation => "refers to a record that does not exist",
        sqlx::error::ErrorKind::CheckViolation => "breaks a data rule",
        sqlx::error::ErrorKind::NotNullViolation => "is missing a required value",
        _ => "was refused by the database",
    };
    let detail = db.constraint().map(str::to_owned);
    let detail = detail.or_else(|| db.code().map(|c| format!("SQLSTATE {c}")));
    detail.map_or_else(|| what.to_owned(), |d| format!("{what} ({d})"))
}

/// An unexpected error, without what it can quote.
pub(super) fn internal_words(err: &anyhow::Error) -> String {
    match err.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(db)) => database_words(&**db),
        Some(other) => format!("database unavailable: {other}"),
        None => "internal error".to_owned(),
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
                format!("{}: {}", database_words(&**db), clip(db.message()))
            }
            Some(other) => format!("database unavailable: {other}"),
            None => format!("{err:#}"),
        },
        other => other.to_string(),
    }
}

/// What the sealed names in an import's stored result are bound to.
pub const RESULT_DOMAIN: &str = "portability.import.result";

/// The stored result of an import with its sealed usernames opened, for the
/// people who may read it (the job's creator and administrators).
pub fn reveal_result(key: &crate::crypto::SecretKey, import_id: Uuid, result: &mut Value) {
    sealed_json::open_all(key, RESULT_DOMAIN, Some(import_id), result);
}

/// Run an import. `beat` reports progress for a job.
#[allow(clippy::too_many_lines)] // check, stream, record: one transaction
pub async fn apply(
    state: &AppState,
    import_id: Uuid,
    options: &ImportOptions,
    beat: Option<&Heartbeat>,
) -> Result<Value, ApplyError> {
    let mut conn = super::job_connection(&state.portability_db).await?;
    let mut tx = sqlx::Connection::begin(&mut *conn).await?;
    let stored = store::lock(&mut tx, import_id)
        .await?
        .filter(|s| s.kind == "upload")
        .ok_or_else(|| ApiError::not_found("import"))?;
    if let (Some(_), Some(result)) = (stored.applied_at, &stored.result) {
        return Ok(result.clone());
    }
    let analysis: Analysis = super::staged::stored_analysis(&stored, &state.config.secret_key)?
        .ok_or_else(|| ApiError::conflict("the upload was not analyzed; upload it again"))?;
    // First in the lock order, and written last (`Writer::finish`). What the plan
    // compares stays as it is from here on.
    if analysis.scope() == ScopeKind::Instance {
        settings::load(&mut *tx, Lock::Update).await?;
    }
    let mut upload = Upload::of(&stored, &state.config.secret_key);
    upload.failure = None;
    let (plan, res) = plan::build(
        &mut tx,
        &state.config.secret_key,
        upload,
        &analysis,
        options,
    )
    .await?;
    // First: whoever looks again sees the errors in the review.
    if let Some(reviewed) = &options.fingerprint {
        plan.check_reviewed(reviewed)
            .map_err(ApplyError::not_tried)?;
    }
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
    let (tx_records, mut rx) = tokio::sync::mpsc::channel::<InFlight>(64);
    let source = store::ChunkReader::new(
        state.portability_db.clone(),
        state.config.secret_key.clone(),
        import_id,
    );
    let cause = source.cause();
    let limits = limits_for(&stored.source);
    let mut forward = Forward::new(
        tx_records,
        &state.config.secret_key,
        plan.scope,
        res.spaces.clone(),
    );
    let reader =
        tokio::task::spawn_blocking(move || codec::read(source, &limits, &mut forward).map(|_| ()));
    let total = analysis.counts.values().sum::<u64>().max(1);
    // People who arrive under another username: their @mentions follow.
    let people = plan
        .users
        .iter()
        .filter(|u| u.username != u.local_username)
        .map(|u| (u.username.to_lowercase(), u.local_username.clone()))
        .collect();
    let mut writer = Writer::new(
        &mut tx,
        &state.events,
        &state.config.secret_key,
        &res,
        Import {
            id: import_id,
            scope: plan.scope,
            by: stored.created_by,
        },
        Renames {
            people,
            server: origin(&state.config.public_url),
            ..Renames::default()
        },
    );
    let mut done = 0u64;
    while let Some((at, record, permit)) = rx.recv().await {
        writer.record(at, record).await?;
        drop(permit);
        done += 1;
        if let Some(beat) = beat {
            #[allow(clippy::cast_precision_loss)]
            beat.set(0.05 + 0.9 * done as f32 / total as f32);
        }
    }
    reader
        .await
        .map_err(|e| ApiError::Internal(e.into()))?
        .map_err(|e| reread_error(&e, cause.lock().ok().and_then(|mut c| c.take())))?;
    writer.finish().await?;
    let regenerated = writer.regenerated;
    let ids = writer.ids;
    let keys = writer.keys;

    let projects: Vec<Value> = analysis
        .projects
        .iter()
        .map(|p| json!({ "archive_key": p.record.key, "key": keys.get(&p.record.id), "id": ids.get(p.record.id) }))
        .collect();
    let user_map: BTreeMap<String, Uuid> =
        res.users.iter().map(|(a, l)| (a.to_string(), *l)).collect();
    // They name people.
    let warnings: Vec<Value> = (plan.warnings.iter().enumerate())
        .map(|(n, w)| {
            let at = sealed_json::path(&sealed_json::path("warnings", n), "message");
            let key = &state.config.secret_key;
            let message = sealed_json::seal(key, RESULT_DOMAIN, import_id, &at, &w.message);
            json!({ "code": w.code, "message": message })
        })
        .collect();
    // Every account created, under the username it got here (another one
    // when the archive's was taken: `archive_username` differs then).
    let users_created: Vec<Value> = plan
        .users
        .iter()
        .filter(|u| res.creates.contains_key(&u.archive_id))
        .enumerate()
        .map(|(n, u)| {
            let key = &state.config.secret_key;
            let at = |field: &str| sealed_json::path(&sealed_json::path("users_created", n), field);
            json!({
                "id": u.local_id,
                "archive_id": u.archive_id,
                "archive_username": sealed_json::seal(key, RESULT_DOMAIN, import_id, &at("archive_username"), &u.username),
                "username": sealed_json::seal(key, RESULT_DOMAIN, import_id, &at("username"), &u.local_username),
            })
        })
        .collect();
    let result = json!({
        "import_id": import_id,
        "counts": analysis.counts,
        "projects": projects,
        "spaces": res.spaces.len(),
        "user_map": user_map,
        "users_created": users_created,
        "ids_regenerated": regenerated,
        "warnings": warnings,
    });
    // The accounts an import creates are named in the audit entry, with their
    // usernames sealed inside it (see `crate::audit`).
    let entry = Uuid::now_v7();
    let created: Vec<Value> = plan
        .users
        .iter()
        .filter(|u| res.creates.contains_key(&u.archive_id))
        .enumerate()
        .map(|(n, u)| json!({ "id": u.local_id, "username": audit::sealed(&state.config.secret_key, entry, &format!("users_created.{n}.username"), &u.local_username), "is_admin": u.is_admin, "is_active": u.is_active, "has_password": u.has_password }))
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
    // What is in someone's space is not for the log.
    let counts = (plan.scope != ScopeKind::Space).then(|| {
        let mut counts = analysis.counts.clone();
        super::plan::uncount_spaces(&mut counts);
        counts
    });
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
                "counts": counts,
                (audit::IN_SPACES): { "imported": res.spaces.len() },
                // Imports can create accounts (and administrators): name them.
                "users_created": created,
                "entry": entry,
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
    super::close_job_connection(conn).await;
    Ok(result)
}

/// Why the stored upload could not be read again: a database error (busy,
/// unreachable: [`super::transient`] decides whether to retry) or, if
/// reading itself worked, an archive that no longer matches its check.
fn reread_error(format: &FormatError, cause: Option<sqlx::Error>) -> ApiError {
    cause.map_or_else(
        || ApiError::conflict(format!("the archive could not be read again: {format}")),
        ApiError::from,
    )
}

/// Keep a failure on the upload (after the rollback) for the dry run to show.
pub async fn record_failure(state: &AppState, import_id: Uuid, failure: &Failure) {
    let stored = failure.sealed(&state.config.secret_key, import_id);
    let saved = sqlx::query("UPDATE portability_archives SET failure = $2 WHERE id = $1")
        .bind(import_id)
        .bind(stored.unwrap_or_default())
        .execute(&state.portability_db)
        .await;
    if let Err(e) = saved {
        tracing::warn!(error = %e, import = %import_id, "could not record the import failure");
    }
}

pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let req: ImportJob = serde_json::from_value(job.payload.clone())?;
    let beat = Heartbeat::start(state.portability_db.clone(), job.id);
    match apply(&state, req.import_id, &req.options, Some(&beat)).await {
        Ok(result) => Ok(result),
        Err(e) => {
            let mut failure = e.failure(Some(job.id));
            // Else that plan could not be applied when everything is as reviewed again.
            failure.fingerprint = req.fingerprint.clone().filter(|_| !e.not_tried);
            record_failure(&state, req.import_id, &failure).await;
            if failure.permanent {
                Err(Permanent(e.outline()).into())
            } else {
                Err(anyhow::anyhow!(e.outline()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_connections_are_retried_bad_data_is_not() {
        let transient = ApplyError::from(ApiError::Internal(sqlx::Error::PoolTimedOut.into()));
        assert!(!transient.permanent());
        let bad = ApplyError::from(ApiError::invalid("summary", "too long"));
        assert!(bad.permanent());
    }

    #[test]
    fn rereading_errors_keep_their_cause() {
        let format = FormatError::new("chunk read failed");
        assert!(super::super::transient(&reread_error(
            &format,
            Some(sqlx::Error::PoolTimedOut)
        )));
        assert!(super::super::transient(&reread_error(
            &format,
            Some(sqlx::Error::Io(std::io::Error::other("connection reset")))
        )));
        assert!(!super::super::transient(&reread_error(&format, None)));
    }

    #[test]
    fn an_exhausted_or_unreachable_database_is_retried() {
        for e in [
            sqlx::Error::PoolTimedOut,
            sqlx::Error::PoolClosed,
            sqlx::Error::Io(std::io::Error::other("connection refused")),
        ] {
            let what = e.to_string();
            let error = ApplyError::from(e);
            assert!(!error.permanent(), "{what}");
            assert!(
                super::super::job_error(error.error)
                    .downcast_ref::<crate::coord::jobs::Permanent>()
                    .is_none(),
                "{what}"
            );
        }
        assert!(
            super::super::job_error(ApiError::invalid("x", "y"))
                .is::<crate::coord::jobs::Permanent>()
        );
    }
}
