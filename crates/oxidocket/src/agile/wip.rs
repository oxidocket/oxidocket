//! WIP limits.
//!
//! * **Soft** (the default, like Jira): a move past `max_wip` succeeds; the
//!   move response carries a warning and the column shows `over`.
//! * **Hard** (`enforce: "hard"` on a column): every status change into a
//!   full column is refused, whatever the path (board move, `PATCH
//!   /issues`, bulk update, status delete with replacement). `work::issues`
//!   calls [`enforce_hard`] under the project lock, so concurrent changes
//!   cannot race past the limit. When an issue is on several boards with
//!   hard limits, all of them apply (the strictest wins). Only a project
//!   admin's board move with `override: true` may exceed one, and that is
//!   audited.
//!
//! Counting uses each board's structured filter and sprint scope. An OQL
//! filter cannot be evaluated under the lock, so for hard limits an OQL board
//! counts every issue of the project in the column (never less strict).

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    boards::{self, Board, BoardKind, Column, WipEnforce},
    filter::{Scope, bind_scope, scoped},
    sprints::{self, SprintState},
    view,
};
use crate::error::{ApiError, ApiResult};

/// A column that is full (or would be over its limit after a move).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WipViolation {
    pub board_id: Uuid,
    pub board: String,
    pub column_id: Uuid,
    pub column: String,
    pub max_wip: i32,
    /// Cards in the column before the move.
    pub count: i64,
    pub enforce: WipEnforce,
    /// Whether the caller could repeat the move with `override: true`.
    pub can_override: bool,
}

impl WipViolation {
    pub fn message(&self) -> String {
        let kind = match self.enforce {
            WipEnforce::Hard => "hard WIP limit",
            WipEnforce::Soft => "WIP limit",
        };
        format!(
            "{kind}: column {:?} of board {:?} allows at most {} issues and has {}",
            self.column, self.board, self.max_wip, self.count
        )
    }
}

/// The board's card scope for WIP counting: its filter (without OQL, see
/// the module docs) and, for scrum boards, its active sprints.
pub async fn counting_scope(
    conn: &mut PgConnection,
    board: &Board,
    oql_ids: Option<Vec<Uuid>>,
) -> ApiResult<Scope> {
    let mut scope = Scope::for_board(board, oql_ids);
    if board.kind == BoardKind::Scrum {
        scope.sprint_ids = Some(
            sprints::list(conn, board.id)
                .await?
                .into_iter()
                .filter(|s| s.state == SprintState::Active)
                .map(|s| s.id)
                .collect(),
        );
    }
    Ok(scope)
}

async fn in_scope(conn: &mut PgConnection, scope: &Scope, issue_id: Uuid) -> ApiResult<bool> {
    let scope = Scope {
        hide_done_days: None,
        ..scope.clone()
    };
    let n: i64 = bind_scope!(
        sqlx::query_scalar(scoped!("count(*)", "AND i.id = $13")),
        scope
    )
    .bind(issue_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(n > 0)
}

/// Would moving `issue_id` from `from` into `column` exceed its limit?
pub async fn check_column(
    conn: &mut PgConnection,
    board: &Board,
    column: &Column,
    scope: &Scope,
    issue_id: Uuid,
    from: Uuid,
) -> ApiResult<Option<WipViolation>> {
    let Some(max) = column.max_wip else {
        return Ok(None);
    };
    if column.status_ids.contains(&from) {
        return Ok(None); // already counted there
    }
    let (count, _) = view::count(conn, scope, &column.status_ids, Some(issue_id)).await?;
    Ok((count >= i64::from(max)).then(|| WipViolation {
        board_id: board.id,
        board: board.name.clone(),
        column_id: column.id,
        column: column.name.clone(),
        max_wip: max,
        count,
        enforce: column.enforce,
        can_override: false,
    }))
}

/// Hard-limited columns, on any board of the project, that moving `issue_id`
/// from `from` to `to` would overfill; strictest (least headroom) first.
/// The caller holds the project lock.
pub async fn hard_violations(
    conn: &mut PgConnection,
    project_id: Uuid,
    issue_id: Uuid,
    from: Uuid,
    to: Uuid,
) -> ApiResult<Vec<WipViolation>> {
    let board_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT c.board_id FROM board_column_statuses m
           JOIN board_columns c ON c.id = m.column_id
          WHERE m.project_id = $1 AND m.status_id = $2
            AND c.wip_enforce = 'hard' AND c.max_wip IS NOT NULL",
    )
    .bind(project_id)
    .bind(to)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for id in board_ids {
        let board = boards::get(conn, id).await?;
        let Some(column) = board.column_of(to).cloned() else {
            continue;
        };
        let scope = counting_scope(conn, &board, None).await?;
        if !in_scope(conn, &scope, issue_id).await? {
            continue;
        }
        if let Some(v) = check_column(conn, &board, &column, &scope, issue_id, from).await? {
            out.push(v);
        }
    }
    out.sort_by_key(|v| i64::from(v.max_wip) - v.count);
    Ok(out)
}

/// Refuse (409) a status change that would overfill a hard-limited column.
pub async fn enforce_hard(
    conn: &mut PgConnection,
    project_id: Uuid,
    issue_id: Uuid,
    from: Uuid,
    to: Uuid,
) -> ApiResult<()> {
    match hard_violations(conn, project_id, issue_id, from, to)
        .await?
        .first()
    {
        Some(v) => Err(ApiError::conflict(format!(
            "{}; a project admin can override it by moving the card on that board",
            v.message()
        ))),
        None => Ok(()),
    }
}
