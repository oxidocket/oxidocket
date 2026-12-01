//! WIP limits.
//!
//! * **Soft** (the default, like Jira): a move past `max_wip` succeeds; the
//!   move response carries a warning and the column shows `over`.
//! * **Hard** (`enforce: "hard"` on a column): any change that would add an
//!   issue to a full column is refused, whatever the path. [`HardWipGuard`]
//!   is registered as a `work::hooks::IssueChangeGuard`, so it runs under the
//!   project lock on create, update, bulk update and status deletion with
//!   replacement, against the issue's **post-change** values: a status
//!   change, but also an assignee, label, type, priority or parent change
//!   that brings the issue into a filtered board's scope. Adding an issue to
//!   an active sprint of a scrum board, or starting a sprint, is checked too
//!   ([`sprint_add`]). Board configuration changes (filters, column mapping,
//!   a lower `max_wip`, switching to hard) are never refused: the column then
//!   simply shows `over`.
//!   When several boards have hard limits, all apply (the strictest wins).
//!   A project admin may override on a board move; the override covers that
//!   board only and is audited with the columns it exceeded.
//!
//! Counting uses each board's structured filter and sprint scope. An OQL
//! filter cannot be evaluated under the lock, so for hard limits an OQL board
//! treats every issue as in scope (never less strict).

use futures_util::future::BoxFuture;
use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    boards::{self, Board, BoardKind, Column, WipEnforce},
    filter::{self, Scope},
    sprints::{self, SprintState},
    view,
};
use crate::{
    error::{ApiError, ApiResult},
    work::hooks::{GuardContext, Guards, IssueChangeGuard, ProposedValues},
};

/// A column that is full (or that a move took over its limit).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WipViolation {
    pub board_id: Uuid,
    pub board: String,
    pub column_id: Uuid,
    pub column: String,
    pub max_wip: i32,
    /// Cards in the column: before the move when it is refused, after the
    /// move in a soft-limit warning.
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

/// The board's card scope for WIP counting: its filter (OQL as given) and,
/// for scrum boards, its active sprints.
pub async fn counting_scope(
    conn: &mut PgConnection,
    board: &Board,
    oql_ids: Option<Vec<Uuid>>,
) -> ApiResult<Scope> {
    let mut scope = Scope::for_board(board, oql_ids);
    if board.kind == BoardKind::Scrum {
        scope.sprint_ids = Some(active_sprints(conn, board.id).await?);
    }
    Ok(scope)
}

async fn active_sprints(conn: &mut PgConnection, board_id: Uuid) -> ApiResult<Vec<Uuid>> {
    Ok(sprints::list(conn, board_id)
        .await?
        .into_iter()
        .filter(|s| s.state == SprintState::Active)
        .map(|s| s.id)
        .collect())
}

/// Is the issue (with values `v`) on the board? Its filter is evaluated on
/// `v`; scrum boards also need it in one of `active` sprints.
async fn on_board(
    conn: &mut PgConnection,
    board: &Board,
    v: &ProposedValues,
    active: Option<&[Uuid]>,
) -> ApiResult<bool> {
    if !board.filter.clone().unwrap_or_default().matches(v) {
        return Ok(false);
    }
    // An OQL scope is judged on the proposed values, for no viewer.
    if let Some(ids) = filter::wip_oql_ids(conn, board, Some(v)).await?
        && ids.is_empty()
    {
        return Ok(false);
    }
    let Some(active) = active else {
        return Ok(true);
    };
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sprint_issues WHERE issue_id = $1 AND sprint_id = ANY($2))",
    )
    .bind(v.issue_id)
    .bind(active)
    .fetch_one(&mut *conn)
    .await?)
}

/// Which boards [`over_limits`] looks at.
#[derive(Debug, Clone, Copy)]
pub enum Boards {
    /// Every board with a hard limit on the target status.
    Hard,
    /// One board, whatever its enforcement.
    One(Uuid),
}

/// Columns whose limit the change `before → after` would exceed (the issue
/// would newly count there and the column is already full); strictest
/// (least headroom) first. The caller holds the project lock. `before` is
/// `None` for a new issue.
pub async fn over_limits(
    conn: &mut PgConnection,
    project_id: Uuid,
    before: Option<&ProposedValues>,
    after: &ProposedValues,
    which: Boards,
) -> ApiResult<Vec<WipViolation>> {
    let board_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT c.board_id FROM board_column_statuses m
           JOIN board_columns c ON c.id = m.column_id
          WHERE m.project_id = $1 AND m.status_id = $2 AND c.max_wip IS NOT NULL
            AND ($3::uuid IS NULL OR c.board_id = $3)
            AND ($3::uuid IS NOT NULL OR c.wip_enforce = 'hard')",
    )
    .bind(project_id)
    .bind(after.status_id)
    .bind(match which {
        Boards::One(id) => Some(id),
        Boards::Hard => None,
    })
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for id in board_ids {
        let board = boards::get(conn, id).await?;
        let Some(column) = board.column_of(after.status_id).cloned() else {
            continue;
        };
        let active = match board.kind {
            BoardKind::Scrum => Some(active_sprints(conn, board.id).await?),
            BoardKind::Kanban => None,
        };
        if !on_board(conn, &board, after, active.as_deref()).await? {
            continue;
        }
        if let Some(b) = before
            && column.status_ids.contains(&b.status_id)
            && on_board(conn, &board, b, active.as_deref()).await?
        {
            continue; // already counted in this column
        }
        if let Some(v) = check(conn, &board, &column, active, after.issue_id).await? {
            out.push(v);
        }
    }
    out.sort_by_key(|v| i64::from(v.max_wip) - v.count);
    Ok(out)
}

/// The column's count without `issue_id`; a violation if it is full.
async fn check(
    conn: &mut PgConnection,
    board: &Board,
    column: &Column,
    active: Option<Vec<Uuid>>,
    issue_id: Uuid,
) -> ApiResult<Option<WipViolation>> {
    let Some(max) = column.max_wip else {
        return Ok(None);
    };
    // The cards the limit counts: the board's scope, with an OQL scope
    // evaluated for no viewer (see `filter::OqlEvaluator::matching_for_wip`).
    let oql = filter::wip_oql_ids(conn, board, None).await?;
    let scope = Scope {
        sprint_ids: active,
        ..Scope::for_board(board, oql)
    };
    let (count, _) = view::count(conn, &scope, &column.status_ids, Some(issue_id)).await?;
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

/// Issues joining a sprint cannot be overridden: free room first.
fn refuse_sprint(v: &WipViolation) -> ApiError {
    ApiError::conflict(format!(
        "{}; move cards out of that column (or raise its limit) before adding to or starting the sprint",
        v.message()
    ))
}

fn refuse(v: &WipViolation) -> ApiError {
    ApiError::conflict(format!(
        "{}; a project admin can override it by moving the card on that board",
        v.message()
    ))
}

/// Hard WIP limits as a `work::hooks::IssueChangeGuard`.
pub struct HardWipGuard;

impl IssueChangeGuard for HardWipGuard {
    fn active<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        project_id: Uuid,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async move {
            Ok(sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM board_columns c JOIN boards b ON b.id = c.board_id
                                 WHERE b.project_id = $1 AND c.wip_enforce = 'hard'
                                   AND c.max_wip IS NOT NULL)",
            )
            .bind(project_id)
            .fetch_one(&mut *conn)
            .await?)
        })
    }

    fn check<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ctx: GuardContext<'a>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let before = ctx.before.map(ProposedValues::of);
            let exempt = match ctx.guards {
                Guards::Override(board) => Some(board),
                Guards::On => None,
            };
            let blocking = over_limits(
                conn,
                ctx.project_id,
                before.as_ref(),
                ctx.after,
                Boards::Hard,
            )
            .await?
            .into_iter()
            .find(|v| Some(v.board_id) != exempt);
            blocking.map_or(Ok(()), |v| Err(refuse(&v)))
        })
    }
}

/// Issues joining a scrum board's active scope (added to an active sprint,
/// or a sprint being started): each joins the board's columns, so hard
/// limits apply (no override).
pub async fn sprint_add(
    conn: &mut PgConnection,
    board: &Board,
    sprint_active: bool,
    issues: &[ProposedValues],
) -> ApiResult<()> {
    if board.kind != BoardKind::Scrum || !sprint_active {
        return Ok(());
    }
    let active = active_sprints(conn, board.id).await?;
    let mut added: Vec<(Uuid, i64)> = Vec::new(); // column id, cards added so far
    for v in issues {
        let Some(column) = board.column_of(v.status_id) else {
            continue;
        };
        if column.enforce != WipEnforce::Hard
            || on_board(conn, board, v, Some(&active)).await?
            || !board.filter.clone().unwrap_or_default().matches(v)
            || filter::wip_oql_ids(conn, board, Some(v))
                .await?
                .is_some_and(|ids| ids.is_empty())
        {
            continue; // soft, already on the board, or outside its filter
        }
        let Some(max) = column.max_wip else {
            continue;
        };
        let oql = filter::wip_oql_ids(conn, board, None).await?;
        let scope = Scope {
            sprint_ids: Some(active.clone()),
            ..Scope::for_board(board, oql)
        };
        let (count, _) = view::count(conn, &scope, &column.status_ids, Some(v.issue_id)).await?;
        let pending = added
            .iter()
            .find(|(c, _)| *c == column.id)
            .map_or(0, |x| x.1);
        if count + pending >= i64::from(max) {
            return Err(refuse_sprint(&WipViolation {
                board_id: board.id,
                board: board.name.clone(),
                column_id: column.id,
                column: column.name.clone(),
                max_wip: max,
                count: count + pending,
                enforce: WipEnforce::Hard,
                can_override: false,
            }));
        }
        match added.iter_mut().find(|(c, _)| *c == column.id) {
            Some(x) => x.1 += 1,
            None => added.push((column.id, 1)),
        }
    }
    Ok(())
}
