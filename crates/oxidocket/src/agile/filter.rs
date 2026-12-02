//! Which issues a board shows: a structured filter or an OQL string, plus the
//! sprint scope of scrum boards. Every board query (view, WIP counts, backlog,
//! reports) shares one SQL scope clause ([`scoped!`]) bound from a [`Scope`],
//! so they always agree on what is "on the board".
//!
//! OQL is owned by the search feature. It plugs in at startup through
//! [`register_oql_evaluator`]; until then OQL scopes are stored but not
//! applied, and the board view says so (`filter_applied: false`).

use std::sync::{Arc, OnceLock};

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

pub use crate::users::directory::People;
use crate::{
    error::ApiResult,
    work::{FieldErrors, hooks::ProposedValues, issues::Priority},
};

const MAX_VALUES: usize = 100;
pub const MAX_OQL: usize = 2000;

/// A simple saved filter: issues matching every given criterion. Empty or
/// absent criteria match everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardFilter {
    /// Issue types (ids).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_ids: Option<Vec<Uuid>>,
    /// Issues with any of these labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    /// Assigned to any of these users.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_ids: Option<Vec<Uuid>>,
    /// With `assignee_ids`: also unassigned issues. Alone: only unassigned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unassigned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priorities: Option<Vec<Priority>>,
    /// Children of these issues (e.g. epics).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_ids: Option<Vec<Uuid>>,
}

impl BoardFilter {
    /// Validate sizes and that referenced types and parents are in the project.
    pub async fn validate(
        &self,
        conn: &mut PgConnection,
        errors: &mut FieldErrors,
        project_id: Uuid,
    ) -> ApiResult<()> {
        let lists = [
            ("filter.type_ids", self.type_ids.as_ref().map(Vec::len)),
            ("filter.labels", self.labels.as_ref().map(Vec::len)),
            (
                "filter.assignee_ids",
                self.assignee_ids.as_ref().map(Vec::len),
            ),
            ("filter.priorities", self.priorities.as_ref().map(Vec::len)),
            ("filter.parent_ids", self.parent_ids.as_ref().map(Vec::len)),
        ];
        for (field, len) in lists {
            if len.is_some_and(|n| n > MAX_VALUES) {
                errors.add(field, format!("at most {MAX_VALUES} values"));
            }
        }
        for l in self.labels.iter().flatten() {
            errors.no_nul("filter.labels", l);
        }
        if let Some(ids) = &self.type_ids {
            let known: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM issue_types WHERE project_id = $1 AND id = ANY($2)",
            )
            .bind(project_id)
            .bind(ids)
            .fetch_one(&mut *conn)
            .await?;
            if usize::try_from(known).unwrap_or(0) != dedup_len(ids) {
                errors.add("filter.type_ids", "no such issue type in this project");
            }
        }
        if let Some(ids) = &self.parent_ids {
            let known: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM issues WHERE project_id = $1 AND id = ANY($2)",
            )
            .bind(project_id)
            .bind(ids)
            .fetch_one(&mut *conn)
            .await?;
            if usize::try_from(known).unwrap_or(0) != dedup_len(ids) {
                errors.add("filter.parent_ids", "no such issue in this project");
            }
        }
        Ok(())
    }

    /// Whether an issue with values `v` matches, with the same rules as the
    /// SQL scope (empty criteria match everything).
    pub fn matches(&self, v: &ProposedValues) -> bool {
        fn given<T>(x: Option<&Vec<T>>) -> Option<&Vec<T>> {
            x.filter(|l| !l.is_empty())
        }
        let assignee_ok = match (given(self.assignee_ids.as_ref()), self.unassigned) {
            (None, false) => true,
            (ids, unassigned) => v
                .assignee_id
                .map_or(unassigned, |a| ids.is_some_and(|ids| ids.contains(&a))),
        };
        assignee_ok
            && given(self.type_ids.as_ref()).is_none_or(|t| t.contains(&v.type_id))
            && given(self.labels.as_ref()).is_none_or(|l| l.iter().any(|x| v.labels.contains(x)))
            && given(self.priorities.as_ref()).is_none_or(|p| p.contains(&v.priority))
            && given(self.parent_ids.as_ref())
                .is_none_or(|p| v.parent_id.is_some_and(|id| p.contains(&id)))
    }

    fn priority_names(&self) -> Option<Vec<String>> {
        self.priorities
            .as_ref()
            .map(|ps| ps.iter().map(|p| priority_name(*p).to_owned()).collect())
    }
}

fn dedup_len(ids: &[Uuid]) -> usize {
    let mut v = ids.to_vec();
    v.sort_unstable();
    v.dedup();
    v.len()
}

pub fn priority_name(p: Priority) -> &'static str {
    match p {
        Priority::Lowest => "lowest",
        Priority::Low => "low",
        Priority::Medium => "medium",
        Priority::High => "high",
        Priority::Highest => "highest",
    }
}

// ---------------------------------------------------------------------- OQL

/// Most issues an OQL board scope holds; beyond it the view says
/// `truncated` (the evaluator returns up to one more, in a stable order).
pub const MAX_OQL_ISSUES: usize = 10_000;

/// Which issues a WIP evaluation of a board's OQL considers.
#[derive(Debug, Clone, Copy)]
pub enum WipScope<'a> {
    /// The issues in these statuses (one column).
    Statuses(&'a [Uuid]),
    /// One issue as the database has it now: `[its id]` or `[]`.
    Issue(Uuid),
    /// One issue with these proposed values (before they are written).
    Proposed(&'a ProposedValues),
}

/// What a board's OQL depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OqlInfo {
    /// It depends on who looks (e.g. `me()`), so it cannot define a shared
    /// set such as the cards a hard WIP limit counts.
    pub viewer_dependent: bool,
    /// What the OQL costs, and the most a board with hard WIP limits allows
    /// (its OQL runs under the project lock on every change).
    pub cost: u32,
    pub hard_wip_budget: u32,
    /// Fields it uses whose values live in other rows (comments, watchers,
    /// sprints...): they change without the issue changing, so no WIP check
    /// would see them change.
    pub related_fields: Vec<String>,
    /// It names people (`assignee = alice`) or sorts by them. Names are
    /// encrypted and read from a per-pod directory, which a check under the
    /// project lock does not have.
    pub names_people: bool,
}

impl OqlInfo {
    /// Nothing known (no evaluator): nothing to refuse.
    pub fn unchecked() -> Self {
        Self {
            viewer_dependent: false,
            cost: 0,
            hard_wip_budget: u32::MAX,
            related_fields: Vec::new(),
            names_people: false,
        }
    }

    /// Whether a board with hard WIP limits may use this OQL; the reason if not.
    pub fn hard_wip_problem(&self) -> Option<String> {
        if self.viewer_dependent {
            Some("this OQL depends on who looks at the board (such as me()), but a hard WIP limit needs the same cards for everyone: remove the hard limits or the viewer-dependent condition".to_owned())
        } else if let Some(field) = self.related_fields.first() {
            Some(format!(
                "this OQL uses `{field}`, whose values live outside the issue (adding a comment, a watcher or a sprint does not change the issue), so a hard WIP limit could not be checked when they change: remove the hard limits or the `{field}` condition"
            ))
        } else if self.names_people {
            Some("this OQL matches people by name (such as `assignee = alice` or `assignee ~ ali`), which a hard WIP limit cannot check when an issue changes: use ids, remove the hard limits or the name condition".to_owned())
        } else if self.cost > self.hard_wip_budget {
            Some(format!(
                "boards with hard WIP limits allow OQL costing at most {} (this costs {}), because it is checked on every issue change: simplify it or remove the hard limits",
                self.hard_wip_budget, self.cost
            ))
        } else {
            None
        }
    }
}

/// Evaluates an OQL board scope. The search feature implements this and
/// registers it once at startup with [`register_oql_evaluator`].
pub trait OqlEvaluator: Send + Sync {
    /// Check `oql` when a board is saved: a 422 on `filter_oql` if it is
    /// invalid or too expensive.
    fn inspect(&self, _oql: &str) -> ApiResult<OqlInfo> {
        Ok(OqlInfo::unchecked())
    }

    /// The board's issues for WIP limits, independent of any viewer: ids of
    /// `project_id`'s issues in `scope` matching `oql`, read through `conn`
    /// (which may hold the project lock).
    fn matching_for_wip<'a>(
        &'a self,
        _conn: &'a mut PgConnection,
        _project_id: Uuid,
        _oql: &'a str,
        _scope: WipScope<'a>,
    ) -> BoxFuture<'a, ApiResult<Option<Vec<Uuid>>>> {
        Box::pin(async { Ok(None) })
    }

    /// Ids of the issues of `project_id` that match `oql`, as seen by
    /// `user_id` (for functions such as `currentUser()`). A query error
    /// should be an `ApiError::Validation` on the field `filter_oql`.
    fn matching<'a>(
        &'a self,
        db: &'a PgPool,
        people: People<'a>,
        user_id: Uuid,
        project_id: Uuid,
        oql: &'a str,
    ) -> BoxFuture<'a, ApiResult<Vec<Uuid>>>;
}

static OQL: OnceLock<Arc<dyn OqlEvaluator>> = OnceLock::new();

/// Plug in OQL evaluation. Returns `false` if an evaluator was already set.
pub fn register_oql_evaluator(evaluator: Arc<dyn OqlEvaluator>) -> bool {
    OQL.set(evaluator).is_ok()
}

pub fn oql_evaluator() -> Option<&'static Arc<dyn OqlEvaluator>> {
    OQL.get()
}

/// Check a board's OQL on save (nothing to check without an evaluator).
pub fn inspect_oql(oql: &str) -> ApiResult<OqlInfo> {
    oql_evaluator().map_or(Ok(OqlInfo::unchecked()), |e| e.inspect(oql))
}

/// A board's OQL scope for WIP counting (`None`: no OQL, or no evaluator).
pub async fn wip_oql_ids(
    conn: &mut PgConnection,
    board: &super::boards::Board,
    scope: WipScope<'_>,
) -> ApiResult<Option<Vec<Uuid>>> {
    match (board.filter_oql.as_deref(), oql_evaluator()) {
        (Some(oql), Some(e)) => e.matching_for_wip(conn, board.project_id, oql, scope).await,
        _ => Ok(None),
    }
}

// -------------------------------------------------------------------- scope

/// The bound values of the shared scope clause (see [`scoped!`]).
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub project_id: Uuid,
    pub type_ids: Option<Vec<Uuid>>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<Uuid>>,
    pub unassigned: bool,
    pub priorities: Option<Vec<String>>,
    pub parent_ids: Option<Vec<Uuid>>,
    /// Issues matched by an evaluated OQL scope.
    pub issue_ids: Option<Vec<Uuid>>,
    /// The OQL scope matched more than [`MAX_OQL_ISSUES`] issues (the first
    /// ones, in project rank order, are shown).
    pub oql_truncated: bool,
    /// Only issues in these (open) sprints.
    pub sprint_ids: Option<Vec<Uuid>>,
    /// Board whose `board_ranks` order the cards (`None`: project order).
    pub rank_board: Option<Uuid>,
    /// Hide done issues resolved more than this many days ago.
    pub hide_done_days: Option<i32>,
    /// `Some(true)`: only issues in no open sprint (the backlog).
    pub backlog: Option<bool>,
}

/// Issues matching a board's OQL scope: `(None, true)` without OQL,
/// `(None, false)` when OQL cannot be evaluated (no search engine).
/// Call it before taking locks: the evaluator uses its own connection.
pub async fn oql_ids(
    db: &PgPool,
    people: People<'_>,
    user_id: Uuid,
    board: &super::boards::Board,
) -> ApiResult<(Option<Vec<Uuid>>, bool)> {
    let Some(oql) = board.filter_oql.as_deref() else {
        return Ok((None, true));
    };
    match oql_evaluator() {
        Some(e) => Ok((
            Some(
                e.matching(db, people, user_id, board.project_id, oql)
                    .await?,
            ),
            true,
        )),
        None => Ok((None, false)),
    }
}

impl Scope {
    /// The scope of a board, given its evaluated OQL ids (see [`oql_ids`]).
    pub fn for_board(board: &super::boards::Board, oql_ids: Option<Vec<Uuid>>) -> Self {
        let f = board.filter.clone().unwrap_or_default();
        let oql_truncated = oql_ids
            .as_ref()
            .is_some_and(|ids| ids.len() > MAX_OQL_ISSUES);
        let oql_ids = oql_ids.map(|mut ids| {
            ids.truncate(MAX_OQL_ISSUES);
            ids
        });
        Self {
            project_id: board.project_id,
            type_ids: f.type_ids.clone().filter(|v| !v.is_empty()),
            labels: f.labels.clone().filter(|v| !v.is_empty()),
            assignees: f.assignee_ids.clone().filter(|v| !v.is_empty()),
            unassigned: f.unassigned,
            priorities: f.priority_names().filter(|v| !v.is_empty()),
            parent_ids: f.parent_ids.clone().filter(|v| !v.is_empty()),
            issue_ids: oql_ids,
            oql_truncated,
            rank_board: (board.ordering == super::boards::Ordering::Board).then_some(board.id),
            hide_done_days: (board.kind == super::boards::BoardKind::Kanban)
                .then_some(board.hide_done_after_days)
                .flatten(),
            ..Self::default()
        }
    }

    /// The scope of a board for `user_id`, and whether its filter was fully
    /// applied. Evaluates OQL: call it before acquiring other connections.
    pub async fn of_board(
        db: &PgPool,
        people: People<'_>,
        user_id: Uuid,
        board: &super::boards::Board,
    ) -> ApiResult<(Self, bool)> {
        let (ids, applied) = oql_ids(db, people, user_id, board).await?;
        Ok((Self::for_board(board, ids), applied))
    }
}

/// `SELECT <columns> FROM <issues on the board> <rest>`. Binds `$1..$12`
/// (use [`bind_scope!`]); further parameters start at `$13`. Joined aliases:
/// `i` issues, `s` statuses, `si` open sprint membership, `br` board rank.
#[macro_export]
#[doc(hidden)]
macro_rules! agile_scoped {
    ($select:expr, $rest:expr) => {
        concat!(
            "SELECT ",
            $select,
            " FROM issues i
              JOIN statuses s ON s.id = i.status_id
         LEFT JOIN sprint_issues si ON si.issue_id = i.id
         -- A primary-key lookup per issue, whatever the statistics say (a
         -- freshly materialised board has none yet).
         LEFT JOIN LATERAL (SELECT r.rank FROM board_ranks r
                             WHERE r.board_id = $10 AND r.issue_id = i.id) br ON true
             WHERE i.project_id = $1
               AND ($2::uuid[] IS NULL OR i.type_id = ANY($2))
               AND ($3::text[] IS NULL OR i.labels && $3)
               AND (($4::uuid[] IS NULL AND NOT $5)
                    OR i.assignee_id = ANY($4) OR ($5 AND i.assignee_id IS NULL))
               AND ($6::text[] IS NULL OR i.priority = ANY($6))
               AND ($7::uuid[] IS NULL OR i.parent_id = ANY($7))
               AND ($8::uuid[] IS NULL OR i.id = ANY($8))
               AND ($9::uuid[] IS NULL OR si.sprint_id = ANY($9))
               AND ($11::int IS NULL OR s.category <> 'done'
                    OR COALESCE(i.resolved_at, i.updated_at) >= now() - make_interval(days => $11))
               AND ($12::bool IS NULL OR (si.sprint_id IS NULL) = $12) ",
            $rest
        )
    };
}
pub use agile_scoped as scoped;

/// SQL for the lane id of issue `i` (see `view::lane_of`), given the
/// swimlane kind bound as parameter `$p` (`none`, `assignee`, ...).
#[macro_export]
#[doc(hidden)]
macro_rules! agile_lane_expr {
    ($p:literal) => {
        concat!(
            "COALESCE(CASE ",
            $p,
            "::text WHEN 'assignee' THEN i.assignee_id::text
                    WHEN 'parent' THEN i.parent_id::text
                    WHEN 'priority' THEN i.priority
                    WHEN 'type' THEN i.type_id::text
                    WHEN 'none' THEN 'all' END, 'none')"
        )
    };
}
pub use agile_lane_expr as lane_expr;

/// Bind a [`Scope`] as `$1..$12` of a [`scoped!`] query.
#[macro_export]
#[doc(hidden)]
macro_rules! agile_bind_scope {
    ($q:expr, $s:expr) => {
        $q.bind($s.project_id)
            .bind(&$s.type_ids)
            .bind(&$s.labels)
            .bind(&$s.assignees)
            .bind($s.unassigned)
            .bind(&$s.priorities)
            .bind(&$s.parent_ids)
            .bind(&$s.issue_ids)
            .bind(&$s.sprint_ids)
            .bind($s.rank_board)
            .bind($s.hide_done_days)
            .bind($s.backlog)
    };
}
pub use agile_bind_scope as bind_scope;
