// SPDX-License-Identifier: MPL-2.0

//! Agile: boards (kanban and scrum), card moves, per-board ranks, sprints and
//! reports.
//!
//! Like `work`, these functions take a connection (usually a transaction) and
//! never look at HTTP; authorization is the caller's job (see
//! [`boards::access`]). Issue changes go through `work::issues`, so history,
//! workflow transitions and `resolved_at` stay in one place, and reports are
//! derived from `issue_history`.
//!
//! Lock order: project (`work::lock_project`), then board or sprint rows, then
//! issues. Every write that depends on board or sprint state takes the project
//! lock first, which serialises moves, WIP checks and sprint changes within a
//! project.
//!
//! Realtime: every change publishes one `board.*` or `sprint.*` event on the
//! `project:<id>` topic with a small payload (ids and changed fields).

pub mod boards;
pub mod filter;
pub mod import;
pub mod moves;
pub mod ranks;
pub mod reports;
pub mod sprints;
pub mod view;
pub mod wip;

use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{audit, coord::events::Events, error::ApiResult};

/// Register agile's `work::hooks`: hard WIP limits as an issue-change guard
/// and the board update on status deletion. Called by `AppState::new`
/// (later calls are no-ops); returns whether this call installed them.
pub fn install_hooks() -> bool {
    use std::sync::Arc;

    use crate::work::hooks::{self, Hooks};
    hooks::install(Hooks {
        guards: vec![Arc::new(wip::HardWipGuard)],
        status_deleted: vec![Arc::new(boards::StatusDeletedHook)],
    })
}

/// Publish a `board.*` / `sprint.*` event on the project topic (delivered on commit).
pub async fn publish(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    kind: &str,
    data: Value,
) -> ApiResult<()> {
    crate::work::publish_project(conn, events, project_id, kind, data).await
}

/// Record a privileged agile change in the audit log (same transaction).
pub async fn audit(
    conn: &mut PgConnection,
    actor: Uuid,
    action: &str,
    target: (&str, Uuid),
    project_id: Uuid,
    data: Value,
) -> ApiResult<()> {
    audit::record(
        &mut *conn,
        audit::Entry {
            actor_id: Some(actor),
            action,
            target_type: target.0,
            target_id: target.1.to_string(),
            project_id: Some(project_id),
            data,
        },
    )
    .await?;
    Ok(())
}
