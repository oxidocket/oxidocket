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

/// Evaluates an OQL board scope. The search feature implements this and
/// registers it once at startup with [`register_oql_evaluator`].
pub trait OqlEvaluator: Send + Sync {
    /// Ids of the issues of `project_id` that match `oql`, as seen by
    /// `user_id` (for functions such as `currentUser()`). A query error
    /// should be an `ApiError::Validation` on the field `filter_oql`.
    fn matching<'a>(
        &'a self,
        db: &'a PgPool,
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
    user_id: Uuid,
    board: &super::boards::Board,
) -> ApiResult<(Option<Vec<Uuid>>, bool)> {
    let Some(oql) = board.filter_oql.as_deref() else {
        return Ok((None, true));
    };
    match oql_evaluator() {
        Some(e) => Ok((
            Some(e.matching(db, user_id, board.project_id, oql).await?),
            true,
        )),
        None => Ok((None, false)),
    }
}

impl Scope {
    /// The scope of a board, given its evaluated OQL ids (see [`oql_ids`]).
    pub fn for_board(board: &super::boards::Board, oql_ids: Option<Vec<Uuid>>) -> Self {
        let f = board.filter.clone().unwrap_or_default();
        Self {
            project_id: board.project_id,
            type_ids: f.type_ids.clone().filter(|v| !v.is_empty()),
            labels: f.labels.clone().filter(|v| !v.is_empty()),
            assignees: f.assignee_ids.clone().filter(|v| !v.is_empty()),
            unassigned: f.unassigned,
            priorities: f.priority_names().filter(|v| !v.is_empty()),
            parent_ids: f.parent_ids.clone().filter(|v| !v.is_empty()),
            issue_ids: oql_ids,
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
        user_id: Uuid,
        board: &super::boards::Board,
    ) -> ApiResult<(Self, bool)> {
        let (ids, applied) = oql_ids(db, user_id, board).await?;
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
