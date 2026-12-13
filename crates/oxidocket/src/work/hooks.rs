// SPDX-License-Identifier: MPL-2.0

//! Extension points for features built on work tracking (boards, ...), so
//! `work` never depends on them: they register hooks once per process with
//! [`install`]. `AppState::new` does this, and every server, worker and test
//! app is built from an `AppState`.
//!
//! * [`IssueChangeGuard`]: may veto an issue create or change. Guards that
//!   are [active](IssueChangeGuard::active) for the project run under the
//!   project lock, after validation and before the write, on create, update,
//!   bulk update and status deletion with replacement, whenever the status or
//!   a field a board can filter on (type, priority, assignee, labels, parent)
//!   changes. They see the values the issue will have ([`ProposedValues`]).
//!   Guards that judge fields beyond those (e.g. an OQL board scope on the
//!   summary or estimate) say so with
//!   [`watches_any_field`](IssueChangeGuard::watches_any_field): then every
//!   change is guarded, and after the write, in the same transaction and
//!   still under the lock, [`check_written`] lets them judge the row exactly
//!   as it will be committed (an error rolls the change back). What a guard
//!   needs from before the write it returns from
//!   [`before_write`](IssueChangeGuard::before_write).
//! * [`StatusDeletedListener`]: told before a workflow status is deleted.
//!
//! Guards **fail closed**: guarded changes are refused (500) if no hooks
//! were installed, so a process that forgot to install them cannot silently
//! skip rules such as hard WIP limits.

use std::sync::{Arc, OnceLock};

use futures_util::future::BoxFuture;
use sqlx::PgConnection;
use uuid::Uuid;

use super::issues::{Issue, Priority};
use crate::{
    coord::events::Events,
    error::{ApiError, ApiResult},
};

/// The values an issue will have after a create or change.
#[derive(Debug, Clone, PartialEq)]
pub struct ProposedValues {
    pub issue_id: Uuid,
    pub status_id: Uuid,
    pub type_id: Uuid,
    pub priority: Priority,
    pub assignee_id: Option<Uuid>,
    pub labels: Vec<String>,
    pub parent_id: Option<Uuid>,
}

impl ProposedValues {
    /// The values of the issue as stored, read without joining anyone's
    /// name (a guard judges ids and categories, not people).
    pub async fn load(conn: &mut sqlx::PgConnection, id: Uuid) -> crate::error::ApiResult<Self> {
        #[derive(sqlx::FromRow)]
        struct Stored {
            status_id: Uuid,
            type_id: Uuid,
            priority: super::issues::Priority,
            assignee_id: Option<Uuid>,
            labels: Vec<String>,
            parent_id: Option<Uuid>,
        }
        let s: Stored = sqlx::query_as(
            "SELECT status_id, type_id, priority, assignee_id, labels, parent_id
               FROM issues WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| crate::error::ApiError::not_found("issue"))?;
        Ok(Self {
            issue_id: id,
            status_id: s.status_id,
            type_id: s.type_id,
            priority: s.priority,
            assignee_id: s.assignee_id,
            labels: s.labels,
            parent_id: s.parent_id,
        })
    }

    pub fn of(issue: &Issue) -> Self {
        Self {
            issue_id: issue.id,
            status_id: issue.status.id,
            type_id: issue.issue_type.id,
            priority: issue.priority,
            assignee_id: issue.assignee.as_ref().map(|a| a.id),
            labels: issue.labels.clone(),
            parent_id: issue.parent.as_ref().map(|p| p.id),
        }
    }
}

/// How guards apply to one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Guards {
    /// Every guard checks.
    #[default]
    On,
    /// An audited admin override scoped to one target (a board id): guards
    /// skip their checks for that target only.
    Override(Uuid),
}

/// What a guard is asked to judge. New inputs are added here, not to the
/// trait's signature.
#[derive(Debug, Clone, Copy)]
pub struct GuardContext<'a> {
    pub project_id: Uuid,
    /// The issue now (`None` when it is being created).
    pub before: Option<&'a Issue>,
    /// The values it will have.
    pub after: &'a ProposedValues,
    pub guards: Guards,
    /// The instance key, for guards that evaluate names (a board's OQL).
    pub secret: &'a crate::crypto::SecretKey,
}

/// Vetoes issue changes (e.g. hard WIP limits). Return an error to refuse.
pub trait IssueChangeGuard: Send + Sync {
    /// Whether the guard has anything to check in this project. When no
    /// guard is active, changes skip the project lock and the checks.
    fn active<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        project_id: Uuid,
    ) -> BoxFuture<'a, ApiResult<bool>>;

    /// Judge a change. Runs under the project lock.
    fn check<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ctx: GuardContext<'a>,
    ) -> BoxFuture<'a, ApiResult<()>>;

    /// Whether a change of *any* field can matter in this project (not just
    /// those in [`ProposedValues`]); then every change is guarded.
    fn watches_any_field<'a>(
        &'a self,
        _conn: &'a mut PgConnection,
        _project_id: Uuid,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async { Ok(false) })
    }

    /// Before the write (after [`check`](Self::check)): remember what
    /// [`check_written`](Self::check_written) will need.
    fn before_write<'a>(
        &'a self,
        _conn: &'a mut PgConnection,
        _ctx: GuardContext<'a>,
    ) -> BoxFuture<'a, ApiResult<GuardState>> {
        Box::pin(async { Ok(None) })
    }

    /// After the write, in the same transaction and under the project lock:
    /// judge the issue as written. An error rolls the change back.
    fn check_written<'a>(
        &'a self,
        _conn: &'a mut PgConnection,
        _ctx: GuardContext<'a>,
        _state: GuardState,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// What a guard remembers from before a write (see
/// [`IssueChangeGuard::before_write`]).
pub type GuardState = Option<Box<dyn std::any::Any + Send>>;

/// The guards' states between [`check`] and [`check_written`].
pub struct Pending(Vec<GuardState>);

/// Told (in the deleting transaction) that a status is about to be deleted.
pub trait StatusDeletedListener: Send + Sync {
    fn on_status_deleted<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        events: &'a Events,
        project_id: Uuid,
        status_id: Uuid,
    ) -> BoxFuture<'a, ApiResult<()>>;
}

/// Everything registered.
#[derive(Default)]
pub struct Hooks {
    pub guards: Vec<Arc<dyn IssueChangeGuard>>,
    pub status_deleted: Vec<Arc<dyn StatusDeletedListener>>,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Register hooks once for the process. Returns `false` if already done.
pub fn install(hooks: Hooks) -> bool {
    HOOKS.set(hooks).is_ok()
}

/// The registered hooks, if any.
pub fn installed() -> Option<&'static Hooks> {
    HOOKS.get()
}

fn hooks() -> ApiResult<&'static Hooks> {
    installed().ok_or_else(|| {
        ApiError::Internal(anyhow::anyhow!(
            "work hooks are not installed: build an AppState first"
        ))
    })
}

/// Whether any guard is active for the project (then the caller takes the
/// project lock and calls [`check`]).
pub async fn active(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<bool> {
    for g in &hooks()?.guards {
        if g.active(conn, project_id).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a change of any field must be guarded in the project (see
/// [`IssueChangeGuard::watches_any_field`]).
pub async fn watches_any_field(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<bool> {
    for g in &hooks()?.guards {
        if g.watches_any_field(conn, project_id).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Run every guard before the write. The caller holds the project lock,
/// writes, then calls [`check_written`] with the result.
pub async fn check(conn: &mut PgConnection, ctx: GuardContext<'_>) -> ApiResult<Pending> {
    let mut states = Vec::new();
    for g in &hooks()?.guards {
        g.check(conn, ctx).await?;
        states.push(g.before_write(conn, ctx).await?);
    }
    Ok(Pending(states))
}

/// Run every guard on the written issue (same transaction, still under the
/// project lock). An error must abort the transaction.
pub async fn check_written(
    conn: &mut PgConnection,
    ctx: GuardContext<'_>,
    pending: Pending,
) -> ApiResult<()> {
    for (g, state) in hooks()?.guards.iter().zip(pending.0) {
        g.check_written(conn, ctx, state).await?;
    }
    Ok(())
}

/// Tell every listener that a status is about to be deleted.
pub async fn status_deleted(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    status_id: Uuid,
) -> ApiResult<()> {
    for l in &hooks()?.status_deleted {
        l.on_status_deleted(conn, events, project_id, status_id)
            .await?;
    }
    Ok(())
}
