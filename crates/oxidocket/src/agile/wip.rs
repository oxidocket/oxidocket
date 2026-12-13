// SPDX-License-Identifier: MPL-2.0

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
//!   A project admin may override on a board move; the override covers every
//!   board's limits (the move checked and listed them first) and is audited
//!   with the columns it exceeded.
//!
//! Counting uses each board's structured filter and sprint scope. An OQL
//! board's filter is evaluated by the registered `OqlEvaluator` for no
//! particular viewer, on the written issue, after the write and still under
//! the lock (`check_written`), so any field the OQL uses is covered. For
//! that, a hard-limited board refuses OQL that depends on the viewer, on
//! related rows (`comment`, `watcher`, `sprint`: adding one does not change
//! the issue, so no check would run) or that exceeds the stricter budget
//! (see [`filter::OqlInfo::hard_wip_problem`]).
//!
//! Not covered: configuration changes (renaming a status, type or user,
//! moving a status to another category) may change what an OQL filter
//! matches; the column then shows `over`. And because every field may affect
//! an OQL match, every change in a project with a hard OQL board takes the
//! project lock (`watches_any_field`): the validator measured about 470
//! writes/s at p95 26 ms with ten writers, against 2,550/s without, which is
//! ample for human edits.

use futures_util::future::BoxFuture;
use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    boards::{self, Board, BoardKind, Column, WipEnforce},
    filter::{self, Scope, WipScope},
    sprints::{self, SprintState},
    view,
};
use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    work::hooks::{GuardContext, GuardState, Guards, IssueChangeGuard, ProposedValues},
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
    Ok(sprints::list_stored(conn, board_id)
        .await?
        .into_iter()
        .filter(|s| s.state == SprintState::Active)
        .map(|s| s.id)
        .collect())
}

/// The board's OQL scope for WIP counting. A filter that cannot be
/// evaluated in time (or is no longer valid) makes the check unavailable:
/// a 409 naming the board, never an error about the issue's fields.
async fn board_oql_ids(
    conn: &mut PgConnection,
    secret: &SecretKey,
    board: &Board,
    scope: WipScope<'_>,
) -> ApiResult<Option<Vec<Uuid>>> {
    filter::wip_oql_ids(conn, secret, board, scope)
        .await
        .map_err(|e| match e {
            ApiError::Validation(_) => ApiError::ConflictOf(
                "wip_check_unavailable",
                format!(
                    "board {:?}'s filter is too slow (or invalid) to check its WIP limit; ask a project admin to simplify it",
                    board.name
                ),
            ),
            e => e,
        })
}

/// Is the issue (with values `v`) on the board? Its filter is evaluated on
/// `v`; scrum boards also need it in one of `active` sprints.
async fn on_board(
    conn: &mut PgConnection,
    secret: &SecretKey,
    board: &Board,
    v: &ProposedValues,
    active: Option<&[Uuid]>,
) -> ApiResult<bool> {
    if !board.filter.clone().unwrap_or_default().matches(v) {
        return Ok(false);
    }
    // An OQL scope is judged on the proposed values, for no viewer.
    if let Some(ids) = board_oql_ids(conn, secret, board, WipScope::Proposed(v)).await?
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
    /// Those without an OQL scope: OQL boards are judged on the written row
    /// (`HardWipGuard::check_written`).
    HardStructured,
    /// One board, whatever its enforcement.
    One(Uuid),
}

/// Columns whose limit the change `before → after` would exceed (the issue
/// would newly count there and the column is already full); strictest
/// (least headroom) first. The caller holds the project lock. `before` is
/// `None` for a new issue.
pub async fn over_limits(
    conn: &mut PgConnection,
    secret: &SecretKey,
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
        Boards::Hard | Boards::HardStructured => None,
    })
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for id in board_ids {
        let board = boards::get(conn, secret, id).await?;
        if matches!(which, Boards::HardStructured) && board.filter_oql.is_some() {
            continue;
        }
        let Some(column) = board.column_of(after.status_id).cloned() else {
            continue;
        };
        let active = match board.kind {
            BoardKind::Scrum => Some(active_sprints(conn, board.id).await?),
            BoardKind::Kanban => None,
        };
        if !on_board(conn, secret, &board, after, active.as_deref()).await? {
            continue;
        }
        if let Some(b) = before
            && column.status_ids.contains(&b.status_id)
            && on_board(conn, secret, &board, b, active.as_deref()).await?
        {
            continue; // already counted in this column
        }
        if let Some(v) = check(conn, secret, &board, &column, active, after.issue_id).await? {
            out.push(v);
        }
    }
    out.sort_by_key(|v| i64::from(v.max_wip) - v.count);
    Ok(out)
}

/// The column's count without `issue_id`; a violation if it is full.
async fn check(
    conn: &mut PgConnection,
    secret: &SecretKey,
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
    let oql = board_oql_ids(conn, secret, board, WipScope::Statuses(&column.status_ids)).await?;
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
        "{}; a project admin can override it by moving the card on a board",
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
            // An admin's board move with `override` already checked every
            // board's limits (and audits them): nothing more to refuse.
            if matches!(ctx.guards, Guards::Override(_)) {
                return Ok(());
            }
            let before = ctx.before.map(ProposedValues::of);
            // Structured filters judge only proposed values: decide now. OQL
            // boards are judged on the written row (`check_written`).
            let blocking = over_limits(
                conn,
                ctx.secret,
                ctx.project_id,
                before.as_ref(),
                ctx.after,
                Boards::HardStructured,
            )
            .await?
            .into_iter()
            .next();
            blocking.map_or(Ok(()), |v| Err(refuse(&v)))
        })
    }

    fn watches_any_field<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        project_id: Uuid,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async move { Ok(!hard_oql_board_ids(conn, project_id, None).await?.is_empty()) })
    }

    fn before_write<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ctx: GuardContext<'a>,
    ) -> BoxFuture<'a, ApiResult<GuardState>> {
        Box::pin(async move {
            // Was the issue already counted in the column it will be in?
            let mut was = Vec::new();
            for (board, column) in
                hard_oql_columns(conn, ctx.secret, ctx.project_id, ctx.after.status_id).await?
            {
                let counted = match ctx.before {
                    Some(b) if column.status_ids.contains(&b.status.id) => {
                        counted_now(conn, ctx.secret, &board, b.id).await?
                    }
                    _ => false,
                };
                was.push((column.id, counted));
            }
            Ok(Some(Box::new(was) as Box<dyn std::any::Any + Send>))
        })
    }

    fn check_written<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ctx: GuardContext<'a>,
        state: GuardState,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            let was: Vec<(Uuid, bool)> = state
                .and_then(|s| s.downcast::<Vec<(Uuid, bool)>>().ok())
                .map(|b| *b)
                .unwrap_or_default();
            if matches!(ctx.guards, Guards::Override(_)) {
                return Ok(());
            }
            let issue_id = ctx.after.issue_id;
            for (board, column) in
                hard_oql_columns(conn, ctx.secret, ctx.project_id, ctx.after.status_id).await?
            {
                let counted_before = was.iter().any(|(c, w)| *c == column.id && *w);
                // Only an issue that newly counts in the column can overfill
                // it; most changes stop at this one-row check.
                if counted_before || !counted_now(conn, ctx.secret, &board, issue_id).await? {
                    continue;
                }
                let Some(max) = column.max_wip else { continue };
                let oql = board_oql_ids(
                    conn,
                    ctx.secret,
                    &board,
                    WipScope::Statuses(&column.status_ids),
                )
                .await?;
                let active = match board.kind {
                    BoardKind::Scrum => Some(active_sprints(conn, board.id).await?),
                    BoardKind::Kanban => None,
                };
                let scope = Scope {
                    sprint_ids: active,
                    ..Scope::for_board(&board, oql)
                };
                let (count, _) = view::count(conn, &scope, &column.status_ids, None).await?;
                if count > i64::from(max) {
                    return Err(refuse(&WipViolation {
                        board_id: board.id,
                        board: board.name.clone(),
                        column_id: column.id,
                        column: column.name.clone(),
                        max_wip: max,
                        count: count - 1,
                        enforce: WipEnforce::Hard,
                        can_override: false,
                    }));
                }
            }
            Ok(())
        })
    }
}

/// Boards of the project with an OQL scope and a hard limit (on a column
/// holding `status_id`, if given).
async fn hard_oql_board_ids(
    conn: &mut PgConnection,
    project_id: Uuid,
    status_id: Option<Uuid>,
) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT b.id FROM boards b JOIN board_columns c ON c.board_id = b.id
           LEFT JOIN board_column_statuses m ON m.column_id = c.id
          WHERE b.project_id = $1 AND b.filter_oql IS NOT NULL
            AND c.wip_enforce = 'hard' AND c.max_wip IS NOT NULL
            AND ($2::uuid IS NULL OR m.status_id = $2)",
    )
    .bind(project_id)
    .bind(status_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// The hard-limited columns of OQL boards that hold `status_id`.
async fn hard_oql_columns(
    conn: &mut PgConnection,
    secret: &SecretKey,
    project_id: Uuid,
    status_id: Uuid,
) -> ApiResult<Vec<(Board, Column)>> {
    let mut out = Vec::new();
    for id in hard_oql_board_ids(conn, project_id, Some(status_id)).await? {
        let board = boards::get(conn, secret, id).await?;
        if let Some(column) = board.column_of(status_id).cloned()
            && column.enforce == WipEnforce::Hard
            && column.max_wip.is_some()
        {
            out.push((board, column));
        }
    }
    Ok(out)
}

/// Whether the issue, as the database has it now (within a change's
/// transaction: as written), is on the board: its OQL (for no viewer) and,
/// on scrum boards, an active sprint. Its column is the caller's business.
async fn counted_now(
    conn: &mut PgConnection,
    secret: &SecretKey,
    board: &Board,
    issue_id: Uuid,
) -> ApiResult<bool> {
    if board_oql_ids(conn, secret, board, WipScope::Issue(issue_id))
        .await?
        .is_some_and(|ids| ids.is_empty())
    {
        return Ok(false);
    }
    if board.kind == BoardKind::Kanban {
        return Ok(true);
    }
    let active = active_sprints(conn, board.id).await?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sprint_issues WHERE issue_id = $1 AND sprint_id = ANY($2))",
    )
    .bind(issue_id)
    .bind(&active)
    .fetch_one(&mut *conn)
    .await?)
}

/// Issues joining a scrum board's active scope (added to an active sprint,
/// or a sprint being started): each joins the board's columns, so hard
/// limits apply (no override).
pub async fn sprint_add(
    conn: &mut PgConnection,
    secret: &SecretKey,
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
            || on_board(conn, secret, board, v, Some(&active)).await?
            || !board.filter.clone().unwrap_or_default().matches(v)
            || board_oql_ids(conn, secret, board, WipScope::Proposed(v))
                .await?
                .is_some_and(|ids| ids.is_empty())
        {
            continue; // soft, already on the board, or outside its filter
        }
        let Some(max) = column.max_wip else {
            continue;
        };
        let oql =
            board_oql_ids(conn, secret, board, WipScope::Statuses(&column.status_ids)).await?;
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
