//! Extension points for features built on work tracking (boards, ...), so
//! `work` never depends on them: they register hooks once at startup with
//! [`install`] (the app does this in `app::build`).
//!
//! * [`IssueChangeGuard`]: may veto an issue create or change. Guards run
//!   under the project lock, after validation and before the write, on
//!   create, update, bulk update and status deletion with replacement,
//!   whenever the status or a field a board can filter on (type, priority,
//!   assignee, labels, parent) changes. They see the values the issue will
//!   have ([`ProposedValues`]).
//! * [`StatusDeletedListener`]: told before a workflow status is deleted.

use std::sync::{Arc, OnceLock};

use futures_util::future::BoxFuture;
use sqlx::PgConnection;
use uuid::Uuid;

use super::issues::{Issue, Priority};
use crate::{coord::events::Events, error::ApiResult};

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

/// Vetoes issue changes (e.g. hard WIP limits). Return an error to refuse.
pub trait IssueChangeGuard: Send + Sync {
    fn check<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        project_id: Uuid,
        before: Option<&'a Issue>,
        after: &'a ProposedValues,
        guards: Guards,
    ) -> BoxFuture<'a, ApiResult<()>>;
}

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

/// Run every guard. The caller holds the project lock.
pub async fn check(
    conn: &mut PgConnection,
    project_id: Uuid,
    before: Option<&Issue>,
    after: &ProposedValues,
    guards: Guards,
) -> ApiResult<()> {
    for g in installed().map(|h| h.guards.as_slice()).unwrap_or_default() {
        g.check(conn, project_id, before, after, guards).await?;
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
    for l in installed()
        .map(|h| h.status_deleted.as_slice())
        .unwrap_or_default()
    {
        l.on_status_deleted(conn, events, project_id, status_id)
            .await?;
    }
    Ok(())
}
