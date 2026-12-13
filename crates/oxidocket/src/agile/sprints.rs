// SPDX-License-Identifier: MPL-2.0

//! Sprints of scrum boards: `future → active → closed`, scope (which issues
//! are in a sprint), completion with carry-over, the backlog, and the
//! `currentSprint()` hook for search.
//!
//! Membership of open sprints lives in `sprint_issues` (an issue is in at
//! most one open sprint). Every membership change is also recorded in the
//! issue's history as field `sprint` (`{id, name}` or `null`), which is what
//! the reports replay. Export/import of boards and sprints goes through
//! [`super::import`]; sprint ids inside history must be remapped with it
//! when an import regenerates ids.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    audit,
    boards::{Board, BoardKind},
    filter::Scope,
    publish,
    view::{self, Card, Lookups},
};
use crate::{
    auth::authz::ProjectRole,
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    users::directory::People,
    work::{
        FieldErrors, history, hooks::ProposedValues, issues, lock_project, rank::Placement,
        statuses::StatusCategory,
    },
};

pub const MAX_ISSUES_PER_CALL: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum SprintState {
    Future,
    Active,
    Closed,
}

/// Recorded at start (committed) and completion (completed, incomplete).
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct SprintSnapshot {
    pub committed_count: Option<i32>,
    pub committed_points: Option<f64>,
    pub completed_count: Option<i32>,
    pub completed_points: Option<f64>,
    pub incomplete_count: Option<i32>,
    pub incomplete_points: Option<f64>,
    /// Closed sprints: `{completed: [issue id], incomplete: [issue id], moved_to: sprint id | null}`.
    pub issues: Option<Value>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Sprint {
    pub id: Uuid,
    pub board_id: Uuid,
    pub project_id: Uuid,
    /// Sequence within the board (1, 2, ...).
    pub number: i32,
    pub name: String,
    pub goal: String,
    pub state: SprintState,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    /// Open sprints: issues in the sprint now (closed: see `snapshot`).
    pub issue_count: i64,
    pub points: f64,
    pub snapshot: SprintSnapshot,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    board_id: Uuid,
    project_id: Uuid,
    number: i32,
    name: String,
    goal: String,
    state: SprintState,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
    started_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    committed_count: Option<i32>,
    committed_points: Option<f64>,
    completed_count: Option<i32>,
    completed_points: Option<f64>,
    incomplete_count: Option<i32>,
    incomplete_points: Option<f64>,
    snapshot: Option<Value>,
    issue_count: i64,
    points: f64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<Row> for Sprint {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            board_id: r.board_id,
            project_id: r.project_id,
            number: r.number,
            name: r.name,
            goal: r.goal,
            state: r.state,
            start_date: r.start_date,
            end_date: r.end_date,
            started_at: r.started_at,
            completed_at: r.completed_at,
            issue_count: r.issue_count,
            points: r.points,
            snapshot: SprintSnapshot {
                committed_count: r.committed_count,
                committed_points: r.committed_points,
                completed_count: r.completed_count,
                completed_points: r.completed_points,
                incomplete_count: r.incomplete_count,
                incomplete_points: r.incomplete_points,
                issues: r.snapshot,
            },
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT s.id, s.board_id, s.project_id, s.number, s.name, s.goal, s.state,
                    s.start_date, s.end_date, s.started_at, s.completed_at,
                    s.committed_count, s.committed_points, s.completed_count,
                    s.completed_points, s.incomplete_count, s.incomplete_points, s.snapshot,
                    COALESCE(m.n, 0) AS issue_count, COALESCE(m.points, 0)::float8 AS points,
                    s.created_at, s.updated_at
               FROM sprints s
          LEFT JOIN LATERAL (SELECT count(*) AS n, sum(i.estimate) AS points
                               FROM sprint_issues si JOIN issues i ON i.id = si.issue_id
                              WHERE si.sprint_id = s.id) m ON true ",
            $rest
        )
    };
}

/// A board's sprints: closed (oldest first), then active, then future, each by number.
fn goal_owner(sprint_id: Uuid) -> Owner {
    Owner::new("sprints", sprint_id, "goal")
}

/// Put the original goals (see `crate::pi`) into `sprints`, with one query.
async fn interpolate(
    conn: &mut PgConnection,
    key: &SecretKey,
    sprints: &mut [Sprint],
) -> ApiResult<()> {
    let mut batch = pi::Batch::new();
    for s in sprints.iter_mut() {
        batch.text(goal_owner(s.id), &mut s.goal);
    }
    batch.resolve(conn, key).await
}

pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    board_id: Uuid,
) -> ApiResult<Vec<Sprint>> {
    let mut sprints = list_stored(conn, board_id).await?;
    interpolate(conn, key, &mut sprints).await?;
    Ok(sprints)
}

/// [`list`] with each goal as stored (tokenised, see `crate::pi`): for
/// callers that only look at ids, states and numbers and never show a goal.
pub(super) async fn list_stored(conn: &mut PgConnection, board_id: Uuid) -> ApiResult<Vec<Sprint>> {
    let rows: Vec<Row> = sqlx::query_as(select!(
        "WHERE s.board_id = $1
         ORDER BY CASE s.state WHEN 'closed' THEN 0 WHEN 'active' THEN 1 ELSE 2 END, s.number"
    ))
    .bind(board_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn find(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Option<Sprint>> {
    let row: Option<Row> = sqlx::query_as(select!("WHERE s.id = $1"))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else { return Ok(None) };
    let mut sprint = [Sprint::from(row)];
    interpolate(conn, key, &mut sprint).await?;
    let [sprint] = sprint;
    Ok(Some(sprint))
}

pub async fn get(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Sprint> {
    find(conn, key, id)
        .await?
        .ok_or_else(|| ApiError::not_found("sprint"))
}

/// The sprint's board id, without any permission check (`None` if absent).
pub async fn board_of(db: &PgPool, ident: &str) -> ApiResult<Option<Uuid>> {
    let Ok(id) = Uuid::try_parse(ident) else {
        return Ok(None);
    };
    Ok(
        sqlx::query_scalar("SELECT board_id FROM sprints WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?,
    )
}

/// Take the project lock, then lock the sprint row and read it.
async fn lock(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Sprint> {
    let project_id = get(conn, key, id).await?.project_id;
    lock_project(conn, project_id).await?;
    get_for_update(conn, key, id).await
}

/// Lock the sprint row (after the project lock) and read it.
async fn get_for_update(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Sprint> {
    sqlx::query("SELECT 1 FROM sprints WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("sprint"))?;
    get(conn, key, id).await
}

/// Starting and completing sprints (and editing started ones) needs the
/// board's `sprint_manager_role`.
fn require_manager(board: &Board, role: ProjectRole) -> ApiResult<()> {
    if role >= board.sprint_manager_role {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!(
            "this board lets only the {:?} role start and complete sprints",
            board.sprint_manager_role
        )))
    }
}

fn ensure_scrum(board: &Board) -> ApiResult<()> {
    if board.kind == BoardKind::Scrum {
        Ok(())
    } else {
        Err(ApiError::conflict("kanban boards have no sprints"))
    }
}

fn sprint_ref(s: &Sprint) -> Value {
    json!({ "id": s.id, "name": s.name })
}

fn event_data(s: &Sprint) -> Value {
    json!({ "id": s.id, "board_id": s.board_id, "state": s.state })
}

// -------------------------------------------------------------- create/edit

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSprint {
    /// Defaults to "Sprint <number>".
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub goal: String,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
}

/// A partial update. Dates of a closed sprint cannot change.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SprintChanges {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::null_clears")]
    pub goal: Option<String>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<NaiveDate>)]
    pub start_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<NaiveDate>)]
    pub end_date: Option<Option<NaiveDate>>,
}

fn check_dates(errors: &mut FieldErrors, start: Option<NaiveDate>, end: Option<NaiveDate>) {
    if let (Some(s), Some(e)) = (start, end)
        && s > e
    {
        errors.add("end_date", "must not be before start_date");
    }
}

pub async fn create(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    board: &Board,
    s: NewSprint,
) -> ApiResult<Sprint> {
    ensure_scrum(board)?;
    lock_project(conn, board.project_id).await?;
    let mut errors = FieldErrors::default();
    let name = s.name.as_deref().map(|n| errors.text("name", n, 1, 80));
    let goal = errors.text("goal", &s.goal, 0, 2000);
    check_dates(&mut errors, s.start_date, s.end_date);
    errors.finish()?;
    let number: i32 = sqlx::query_scalar(
        "UPDATE boards SET sprint_seq = sprint_seq + 1 WHERE id = $1 RETURNING sprint_seq",
    )
    .bind(board.id)
    .fetch_one(&mut *conn)
    .await?;
    let id = Uuid::now_v7();
    let name = name.unwrap_or_else(|| format!("Sprint {number}"));
    let stored_goal = pi::tokenise(
        conn,
        key,
        &goal_owner(id),
        pi::Scope::Project(board.project_id),
        pi::Mode::New,
        &goal,
    )
    .await?;
    sqlx::query(
        "INSERT INTO sprints (id, board_id, project_id, number, name, goal, start_date, end_date, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(board.id)
    .bind(board.project_id)
    .bind(number)
    .bind(&name)
    .bind(&stored_goal)
    .bind(s.start_date)
    .bind(s.end_date)
    .bind(actor)
    .execute(&mut *conn)
    .await?;
    let sprint = get(conn, key, id).await?;
    audit(
        conn,
        actor,
        "sprint.create",
        ("sprint", id),
        board.project_id,
        json!({ "name": name, "board_id": board.id }),
    )
    .await?;
    publish(
        conn,
        events,
        board.project_id,
        "sprint.created",
        event_data(&sprint),
    )
    .await?;
    Ok(sprint)
}

/// Members may edit future sprints; editing an active or closed one needs
/// the board's `sprint_manager_role`.
pub async fn update(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: (Uuid, ProjectRole),
    sprint_id: Uuid,
    c: SprintChanges,
) -> ApiResult<Sprint> {
    let (actor, role) = actor;
    let before = lock(conn, key, sprint_id).await?;
    if before.state != SprintState::Future {
        let board = super::boards::get(conn, key, before.board_id).await?;
        require_manager(&board, role)?;
    }
    let project_id = before.project_id;
    let mut errors = FieldErrors::default();
    let name = c
        .name
        .as_deref()
        .map_or_else(|| before.name.clone(), |n| errors.text("name", n, 1, 80));
    let goal = c
        .goal
        .as_deref()
        .map_or_else(|| before.goal.clone(), |g| errors.text("goal", g, 0, 2000));
    let start = c.start_date.unwrap_or(before.start_date);
    let end = c.end_date.unwrap_or(before.end_date);
    if before.state == SprintState::Closed && (start != before.start_date || end != before.end_date)
    {
        return Err(ApiError::conflict(
            "the sprint is closed; its dates cannot change",
        ));
    }
    if before.state == SprintState::Active {
        if start.is_none() {
            errors.add("start_date", "an active sprint needs a start date");
        }
        if end.is_none() {
            errors.add("end_date", "an active sprint needs an end date");
        }
    }
    check_dates(&mut errors, start, end);
    errors.finish()?;
    let mut fields = Vec::new();
    for (f, changed) in [
        ("name", name != before.name),
        ("goal", goal != before.goal),
        ("start_date", start != before.start_date),
        ("end_date", end != before.end_date),
    ] {
        if changed {
            fields.push(f);
        }
    }
    if fields.is_empty() {
        return Ok(before);
    }
    let stored_goal = pi::tokenise(
        conn,
        key,
        &goal_owner(sprint_id),
        pi::Scope::Project(project_id),
        pi::Mode::Replace,
        &goal,
    )
    .await?;
    sqlx::query(
        "UPDATE sprints SET name = $2, goal = $3, start_date = $4, end_date = $5, updated_at = now()
          WHERE id = $1",
    )
    .bind(sprint_id)
    .bind(&name)
    .bind(&stored_goal)
    .bind(start)
    .bind(end)
    .execute(&mut *conn)
    .await?;
    audit(
        conn,
        actor,
        "sprint.update",
        ("sprint", sprint_id),
        project_id,
        json!({ "fields": fields }),
    )
    .await?;
    let mut data = event_data(&before);
    data["fields"] = json!(fields);
    publish(conn, events, project_id, "sprint.updated", data).await?;
    get(conn, key, sprint_id).await
}

/// Delete a future sprint; its issues return to the backlog.
pub async fn delete(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    sprint_id: Uuid,
) -> ApiResult<()> {
    let sprint = lock(conn, key, sprint_id).await?;
    let project_id = sprint.project_id;
    if sprint.state != SprintState::Future {
        return Err(ApiError::conflict(
            "only future sprints can be deleted; complete an active sprint instead",
        ));
    }
    let members = member_ids(conn, sprint_id).await?;
    set_membership(conn, actor, &members, None).await?;
    sqlx::query("DELETE FROM sprints WHERE id = $1")
        .bind(sprint_id)
        .execute(&mut *conn)
        .await?;
    audit(
        conn,
        actor,
        "sprint.delete",
        ("sprint", sprint_id),
        project_id,
        json!({ "name": sprint.name, "issues": members.len() }),
    )
    .await?;
    publish(
        conn,
        events,
        project_id,
        "sprint.deleted",
        event_data(&sprint),
    )
    .await
}

// -------------------------------------------------------------- membership

async fn member_ids(conn: &mut PgConnection, sprint_id: Uuid) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT si.issue_id FROM sprint_issues si JOIN issues i ON i.id = si.issue_id
          WHERE si.sprint_id = $1 ORDER BY i.rank",
    )
    .bind(sprint_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// Move issues into `to` (or out of any open sprint), recording each change
/// in the issue's history. Returns how many changed. Caller holds the
/// project lock and checked that the issues are in the sprint's project.
async fn set_membership(
    conn: &mut PgConnection,
    actor: Uuid,
    issue_ids: &[Uuid],
    to: Option<&Sprint>,
) -> ApiResult<usize> {
    let current: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT si.issue_id, s.id, s.name FROM sprint_issues si JOIN sprints s ON s.id = si.sprint_id
          WHERE si.issue_id = ANY($1)",
    )
    .bind(issue_ids)
    .fetch_all(&mut *conn)
    .await?;
    let new = to.map_or(Value::Null, sprint_ref);
    let mut changed = Vec::new();
    for id in issue_ids {
        let old = current.iter().find(|c| c.0 == *id);
        if old.map(|c| c.1) == to.map(|s| s.id) {
            continue;
        }
        let old = old.map_or(Value::Null, |c| json!({ "id": c.1, "name": c.2 }));
        history::record(conn, actor, *id, "sprint", &old, &new).await?;
        changed.push(*id);
    }
    if changed.is_empty() {
        return Ok(0);
    }
    sqlx::query("DELETE FROM sprint_issues WHERE issue_id = ANY($1)")
        .bind(&changed)
        .execute(&mut *conn)
        .await?;
    if let Some(s) = to {
        sqlx::query(
            "INSERT INTO sprint_issues (issue_id, sprint_id, project_id)
             SELECT x, $2, $3 FROM unnest($1::uuid[]) AS x",
        )
        .bind(&changed)
        .bind(s.id)
        .bind(s.project_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(changed.len())
}

/// Resolve issue keys or ids to issues of `project_id` (422 naming the first
/// unknown one); duplicates are dropped, order is kept.
pub async fn resolve_issues(
    conn: &mut PgConnection,
    project_id: Uuid,
    idents: &[String],
) -> ApiResult<Vec<Uuid>> {
    if idents.is_empty() || idents.len() > MAX_ISSUES_PER_CALL {
        return Err(ApiError::invalid(
            "issues",
            format!("give 1-{MAX_ISSUES_PER_CALL} issues"),
        ));
    }
    let mut ids = Vec::with_capacity(idents.len());
    for ident in idents {
        let id = issues::resolve_in_project(conn, project_id, ident)
            .await?
            .ok_or_else(|| {
                ApiError::invalid("issues", format!("no issue {ident:?} in this project"))
            })?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Add issues to an open sprint (moving them from any other open sprint).
async fn add_issues(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    sprint_id: Uuid,
    issue_ids: &[Uuid],
) -> ApiResult<Sprint> {
    let sprint = lock(conn, key, sprint_id).await?;
    if sprint.state == SprintState::Closed {
        return Err(ApiError::conflict("the sprint is closed"));
    }
    let n = set_membership(conn, actor, issue_ids, Some(&sprint)).await?;
    scope_event(conn, events, &sprint, "sprint.issues_added", n).await?;
    get(conn, key, sprint_id).await
}

/// Resolve `idents` in the board's project and add them to the sprint,
/// optionally ranking them (in order) before or after another issue, all in
/// the caller's transaction.
#[allow(clippy::too_many_arguments)]
pub async fn add_issues_at(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    secret: &crate::crypto::SecretKey,
    actor: Uuid,
    target: AddTarget,
    idents: &[String],
    before: Option<&str>,
    after: Option<&str>,
) -> ApiResult<Sprint> {
    let board = &super::boards::lock(conn, key, target.board_id).await?;
    let ids = resolve_issues(conn, board.project_id, idents).await?;
    check_on_board(conn, board, target.oql_ids, &ids, idents).await?;
    if !target.force {
        check_not_in_other_active(conn, board.id, &ids).await?;
    }
    let placement = super::moves::anchor(conn, board.project_id, None, before, after).await?;
    if let Some(Placement::Before(a) | Placement::After(a)) = placement
        && ids.contains(&a)
    {
        return Err(ApiError::invalid(
            "issues",
            "the anchor cannot be one of the added issues",
        ));
    }
    // Joining an active sprint puts the issues on the board: hard WIP applies.
    let active = get(conn, key, target.sprint_id).await?.state == SprintState::Active;
    let mut values = Vec::with_capacity(ids.len());
    for id in &ids {
        values.push(ProposedValues::load(&mut *conn, *id).await?);
    }
    super::wip::sprint_add(conn, secret, board, active, &values).await?;
    let sprint = add_issues(conn, key, events, actor, target.sprint_id, &ids).await?;
    if let Some(p) = placement {
        super::moves::place_ranks(conn, events, board, &ids, p).await?;
    }
    Ok(sprint)
}

/// Where [`add_issues_at`] adds issues.
pub struct AddTarget {
    pub board_id: Uuid,
    pub sprint_id: Uuid,
    /// The board's evaluated OQL scope ([`super::filter::oql_ids`]).
    pub oql_ids: Option<Vec<Uuid>>,
    /// Take issues out of another board's active sprint.
    pub force: bool,
}

/// 422 unless every issue is in the board's filter.
async fn check_on_board(
    conn: &mut PgConnection,
    board: &Board,
    oql_ids: Option<Vec<Uuid>>,
    ids: &[Uuid],
    idents: &[String],
) -> ApiResult<()> {
    let scope = Scope::for_board(board, oql_ids);
    let scope = Scope {
        hide_done_days: None,
        ..scope
    };
    let on: Vec<Uuid> = super::filter::bind_scope!(
        sqlx::query_scalar(super::filter::scoped!("i.id", "AND i.id = ANY($13)")),
        scope
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let missing: Vec<&str> = ids
        .iter()
        .zip(idents)
        .filter(|(id, _)| !on.contains(id))
        .map(|(_, ident)| ident.as_str())
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(ApiError::invalid(
            "issues",
            format!(
                "not on this board (outside its filter): {}",
                missing.join(", ")
            ),
        ))
    }
}

/// 409 if an issue is in an active sprint of another board.
async fn check_not_in_other_active(
    conn: &mut PgConnection,
    board_id: Uuid,
    ids: &[Uuid],
) -> ApiResult<()> {
    let taken: Option<(String, String, String)> = sqlx::query_as(
        "SELECT p.key || '-' || i.number, s.name, b.name FROM sprint_issues si
           JOIN sprints s ON s.id = si.sprint_id
           JOIN boards b ON b.id = s.board_id
           JOIN issues i ON i.id = si.issue_id
           JOIN projects p ON p.id = i.project_id
          WHERE si.issue_id = ANY($1) AND s.state = 'active' AND s.board_id <> $2
          ORDER BY i.number LIMIT 1",
    )
    .bind(ids)
    .bind(board_id)
    .fetch_optional(&mut *conn)
    .await?;
    match taken {
        Some((key, sprint, board)) => Err(ApiError::conflict(format!(
            "{key} is in the active sprint {sprint:?} of board {board:?}; \
             pass \"force\": true to move it"
        ))),
        None => Ok(()),
    }
}

/// Remove issues from an open sprint (back to the backlog).
pub async fn remove_issues(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    sprint_id: Uuid,
    issue_ids: &[Uuid],
) -> ApiResult<Sprint> {
    let sprint = lock(conn, key, sprint_id).await?;
    if sprint.state == SprintState::Closed {
        return Err(ApiError::conflict("the sprint is closed"));
    }
    let members: Vec<Uuid> = sqlx::query_scalar(
        "SELECT issue_id FROM sprint_issues WHERE sprint_id = $1 AND issue_id = ANY($2)",
    )
    .bind(sprint_id)
    .bind(issue_ids)
    .fetch_all(&mut *conn)
    .await?;
    let n = set_membership(conn, actor, &members, None).await?;
    scope_event(conn, events, &sprint, "sprint.issues_removed", n).await?;
    get(conn, key, sprint_id).await
}

/// Scope events carry a count, not ids: bulk changes would exceed the NOTIFY
/// payload. Clients refetch the backlog or board.
async fn scope_event(
    conn: &mut PgConnection,
    events: &Events,
    sprint: &Sprint,
    kind: &str,
    count: usize,
) -> ApiResult<()> {
    if count == 0 {
        return Ok(());
    }
    let mut data = event_data(sprint);
    data["count"] = json!(count);
    publish(conn, events, sprint.project_id, kind, data).await
}

// --------------------------------------------------------------- lifecycle

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartSprint {
    /// Defaults to the sprint's start date, else today (UTC).
    pub start_date: Option<NaiveDate>,
    /// Required unless the sprint already has one.
    pub end_date: Option<NaiveDate>,
}

/// Points and count of the open sprint's issues, split by done-ness.
#[derive(sqlx::FromRow)]
struct Tally {
    done: bool,
    ids: Vec<Uuid>,
    points: f64,
}

async fn tally(conn: &mut PgConnection, sprint_id: Uuid) -> ApiResult<Vec<Tally>> {
    Ok(sqlx::query_as(
        "SELECT st.category = 'done' AS done,
                array_agg(i.id ORDER BY i.rank) AS ids,
                COALESCE(sum(i.estimate), 0)::float8 AS points
           FROM sprint_issues si
           JOIN issues i ON i.id = si.issue_id
           JOIN statuses st ON st.id = i.status_id
          WHERE si.sprint_id = $1
       GROUP BY 1",
    )
    .bind(sprint_id)
    .fetch_all(&mut *conn)
    .await?)
}

fn count_of(ids: &[Uuid]) -> i32 {
    i32::try_from(ids.len()).unwrap_or(i32::MAX)
}

#[allow(clippy::too_many_arguments)]
pub async fn start(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    secret: &crate::crypto::SecretKey,
    actor: (Uuid, ProjectRole),
    board_id: Uuid,
    sprint_id: Uuid,
    body: StartSprint,
) -> ApiResult<Sprint> {
    let (actor, role) = actor;
    let board = &super::boards::lock(conn, key, board_id).await?;
    require_manager(board, role)?;
    let sprint = get_for_update(conn, key, sprint_id).await?;
    if sprint.state != SprintState::Future {
        return Err(ApiError::conflict(format!(
            "only a future sprint can be started (this one is {})",
            if sprint.state == SprintState::Active {
                "already active"
            } else {
                "closed"
            }
        )));
    }
    if !board.allow_parallel_sprints {
        let active: Option<String> = sqlx::query_scalar(
            "SELECT name FROM sprints WHERE board_id = $1 AND state = 'active' LIMIT 1",
        )
        .bind(board.id)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(name) = active {
            return Err(ApiError::conflict(format!(
                "{name:?} is already active; complete it first, or allow parallel sprints on the board"
            )));
        }
    }
    let start = body
        .start_date
        .or(sprint.start_date)
        .unwrap_or_else(|| Utc::now().date_naive());
    let mut errors = FieldErrors::default();
    let end = body.end_date.or(sprint.end_date);
    if end.is_none() {
        errors.add("end_date", "is required to start a sprint");
    }
    check_dates(&mut errors, Some(start), end);
    errors.finish()?;
    let t = tally(conn, sprint_id).await?;
    let ids: Vec<Uuid> = t.iter().flat_map(|t| t.ids.iter().copied()).collect();
    let points: f64 = t.iter().map(|t| t.points).sum();
    // Starting puts the sprint's issues on the board at once: hard WIP applies.
    let mut values = Vec::with_capacity(ids.len());
    for id in &ids {
        values.push(ProposedValues::load(&mut *conn, *id).await?);
    }
    super::wip::sprint_add(conn, secret, board, true, &values).await?;
    sqlx::query(
        "UPDATE sprints SET state = 'active', start_date = $2, end_date = $3, started_at = clock_timestamp(),
                committed_count = $4, committed_points = $5, updated_at = now()
          WHERE id = $1",
    )
    .bind(sprint_id)
    .bind(start)
    .bind(end)
    .bind(count_of(&ids))
    .bind(points)
    .execute(&mut *conn)
    .await?;
    let after = get(conn, key, sprint_id).await?;
    audit(
        conn,
        actor,
        "sprint.start",
        ("sprint", sprint_id),
        board.project_id,
        json!({ "committed_count": ids.len(), "committed_points": points }),
    )
    .await?;
    publish(
        conn,
        events,
        board.project_id,
        "sprint.started",
        event_data(&after),
    )
    .await?;
    Ok(after)
}

/// Where a completed sprint's unfinished issues go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CarryOver {
    #[default]
    Backlog,
    /// The board's next future sprint (created if there is none).
    Next,
    /// A specific open sprint of the same board.
    Sprint(Uuid),
}

impl<'de> Deserialize<'de> for CarryOver {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let s = String::deserialize(de)?;
        match s.as_str() {
            "backlog" => Ok(Self::Backlog),
            "next" => Ok(Self::Next),
            other => Uuid::try_parse(other).map(Self::Sprint).map_err(|_| {
                serde::de::Error::custom("must be \"backlog\", \"next\" or a sprint id")
            }),
        }
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CompleteSprint {
    /// `"backlog"` (default), `"next"` (the next future sprint, created if
    /// needed) or the id of an open sprint of this board.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub move_incomplete_to: CarryOver,
}

/// Close an active sprint: record the snapshot and carry unfinished issues
/// over. An issue counts as completed when its status is in the `done`
/// category.
pub async fn complete(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: (Uuid, ProjectRole),
    board_id: Uuid,
    sprint_id: Uuid,
    body: CompleteSprint,
) -> ApiResult<Sprint> {
    let (actor, role) = actor;
    let board = &super::boards::lock(conn, key, board_id).await?;
    require_manager(board, role)?;
    let sprint = get_for_update(conn, key, sprint_id).await?;
    if sprint.state != SprintState::Active {
        return Err(ApiError::conflict("only an active sprint can be completed"));
    }
    let target = match body.move_incomplete_to {
        CarryOver::Backlog => None,
        CarryOver::Sprint(id) => {
            let s = find(conn, key, id).await?.filter(|s| {
                s.board_id == board.id && s.id != sprint_id && s.state != SprintState::Closed
            });
            Some(s.ok_or_else(|| {
                ApiError::invalid("move_incomplete_to", "no such open sprint on this board")
            })?)
        }
        CarryOver::Next => {
            let next: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM sprints WHERE board_id = $1 AND state = 'future'
                  ORDER BY number LIMIT 1",
            )
            .bind(board.id)
            .fetch_optional(&mut *conn)
            .await?;
            Some(match next {
                Some(id) => get(conn, key, id).await?,
                None => create(conn, key, events, actor, board, NewSprint::default()).await?,
            })
        }
    };
    let t = tally(conn, sprint_id).await?;
    let part = |done: bool| {
        t.iter()
            .find(|t| t.done == done)
            .map_or((Vec::new(), 0.0), |t| (t.ids.clone(), t.points))
    };
    let (completed, completed_points) = part(true);
    let (incomplete, incomplete_points) = part(false);
    let moved_to = target.as_ref().map(|s| s.id);
    // Close first: `completed_at` must precede the carry-over history rows
    // written below, which reports leave out of the sprint's last moment.
    sqlx::query(
        "UPDATE sprints SET state = 'closed', completed_at = clock_timestamp(),
                completed_count = $2, completed_points = $3,
                incomplete_count = $4, incomplete_points = $5, snapshot = $6, updated_at = now()
          WHERE id = $1",
    )
    .bind(sprint_id)
    .bind(count_of(&completed))
    .bind(completed_points)
    .bind(count_of(&incomplete))
    .bind(incomplete_points)
    .bind(json!({ "completed": completed, "incomplete": incomplete, "moved_to": moved_to }))
    .execute(&mut *conn)
    .await?;
    // Completed issues stay in this sprint's history; they just leave the
    // open-sprint membership table.
    sqlx::query("DELETE FROM sprint_issues WHERE issue_id = ANY($1)")
        .bind(&completed)
        .execute(&mut *conn)
        .await?;
    set_membership(conn, actor, &incomplete, target.as_ref()).await?;
    let after = get(conn, key, sprint_id).await?;
    audit(
        conn,
        actor,
        "sprint.complete",
        ("sprint", sprint_id),
        board.project_id,
        json!({ "completed": completed.len(), "incomplete": incomplete.len(), "moved_to": moved_to }),
    )
    .await?;
    let mut data = event_data(&after);
    data["moved_to"] = json!(moved_to);
    data["completed_count"] = json!(completed.len());
    data["incomplete_count"] = json!(incomplete.len());
    publish(conn, events, board.project_id, "sprint.completed", data).await?;
    Ok(after)
}

// ------------------------------------------------------------ search hook

/// Ids of sprints in `states` that `user_id` can see, optionally only in one
/// project. Search implements `currentSprint()` / `openSprints()` with this.
pub async fn sprint_ids(
    db: &PgPool,
    user_id: Uuid,
    project_id: Option<Uuid>,
    states: &[SprintState],
) -> ApiResult<Vec<Uuid>> {
    let states: Vec<&str> = states
        .iter()
        .map(|s| match s {
            SprintState::Future => "future",
            SprintState::Active => "active",
            SprintState::Closed => "closed",
        })
        .collect();
    Ok(sqlx::query_scalar(
        "SELECT s.id FROM sprints s
          WHERE s.state = ANY($3)
            AND ($2::uuid IS NULL OR s.project_id = $2)
            AND project_role_of($1, s.project_id) IS NOT NULL
          ORDER BY s.started_at NULLS LAST, s.number, s.id",
    )
    .bind(user_id)
    .bind(project_id)
    .bind(&states)
    .fetch_all(db)
    .await?)
}

/// `currentSprint()`: the active sprints `user_id` can see (in `project_id`
/// if given). Issues in them: `SELECT issue_id FROM sprint_issues WHERE
/// sprint_id = ANY($ids)`.
pub async fn current_sprint_ids(
    db: &PgPool,
    user_id: Uuid,
    project_id: Option<Uuid>,
) -> ApiResult<Vec<Uuid>> {
    sprint_ids(db, user_id, project_id, &[SprintState::Active]).await
}

// ----------------------------------------------------------------- backlog

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SprintCards {
    pub sprint: Sprint,
    pub cards: Vec<Card>,
}

/// One page of the backlog (issues in no open sprint and not done).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BacklogPage {
    pub items: Vec<Card>,
    pub next_cursor: Option<String>,
    /// The whole backlog, not just this page.
    pub total: i64,
    pub points: f64,
}

/// A scrum board's planning view: open sprints with all their cards, then
/// the first page of the backlog, each in board order. Further backlog
/// pages: `?cursor=<backlog.next_cursor>`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Backlog {
    pub sprints: Vec<SprintCards>,
    pub backlog: BacklogPage,
    pub filter_applied: bool,
    pub lookups: Lookups,
}

pub const DEFAULT_BACKLOG_PAGE: i64 = 100;

pub async fn backlog(
    db: &PgPool,
    people: People<'_>,
    user_id: Uuid,
    board: &Board,
    project_key: &str,
    page: &crate::api::pagination::PageParams,
) -> ApiResult<Backlog> {
    ensure_scrum(board)?;
    let limit = page
        .limit
        .map_or(DEFAULT_BACKLOG_PAGE, |l| i64::from(l.clamp(1, 1000)));
    let after: Option<view::CardKey> = page.after()?;
    let (scope, filter_applied) = Scope::of_board(db, people, user_id, board).await?;
    let mut conn = db.acquire().await?;
    let open: Vec<Sprint> = list(&mut conn, people.key, board.id)
        .await?
        .into_iter()
        .filter(|s| s.state != SprintState::Closed)
        .collect();
    // The sprints come with the first page only.
    let sprint_cards = if after.is_none() {
        let in_sprints = Scope {
            sprint_ids: Some(open.iter().map(|s| s.id).collect()),
            ..scope.clone()
        };
        view::cards(&mut conn, people.key, &in_sprints, project_key, None, None).await?
    } else {
        Vec::new()
    };
    let not_done: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM statuses WHERE project_id = $1 AND category <> $2")
            .bind(board.project_id)
            .bind(StatusCategory::Done)
            .fetch_all(&mut *conn)
            .await?;
    let backlog_scope = Scope {
        backlog: Some(true),
        ..scope
    };
    let q = view::CardQuery {
        status_ids: Some(&not_done),
        after,
        limit: Some(limit + 1),
        ..view::CardQuery::default()
    };
    let mut items =
        view::query_cards(&mut conn, people.key, &backlog_scope, project_key, &q).await?;
    let more = i64::try_from(items.len()).unwrap_or(i64::MAX) > limit;
    items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let (total, points) = view::count(&mut conn, &backlog_scope, &not_done, None).await?;
    let mut all = sprint_cards.clone();
    all.extend(items.iter().cloned());
    let lookups = Lookups::build(
        &mut conn,
        people.key,
        board.project_id,
        project_key,
        &all,
        &[],
    )
    .await?;
    let sprints = if sprint_cards.is_empty() && !open.is_empty() && q.after.is_some() {
        Vec::new()
    } else {
        open.into_iter()
            .map(|s| SprintCards {
                cards: sprint_cards
                    .iter()
                    .filter(|c| c.sprint_id == Some(s.id))
                    .cloned()
                    .collect(),
                sprint: s,
            })
            .collect()
    };
    Ok(Backlog {
        sprints,
        backlog: BacklogPage {
            next_cursor: more.then(|| items.last().map(Card::cursor)).flatten(),
            items,
            total,
            points,
        },
        filter_applied,
        lookups,
    })
}
