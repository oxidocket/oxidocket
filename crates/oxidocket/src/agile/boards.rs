// SPDX-License-Identifier: MPL-2.0

//! Boards: configuration (kind, columns with WIP limits, scope filter,
//! swimlanes, ordering) and access control.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{audit, filter::BoardFilter, publish, ranks};
use crate::{
    auth::{AuthUser, authz::ProjectRole},
    coord::events::Events,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    work::{
        FieldErrors,
        access::{self, ProjectAccess},
        lock_project, statuses,
    },
};

pub const MAX_COLUMNS: usize = 30;
pub const MAX_BOARDS: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum BoardKind {
    Kanban,
    Scrum,
}

/// How cards are grouped into horizontal lanes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Swimlanes {
    #[default]
    None,
    Assignee,
    /// The parent issue (e.g. the epic).
    Parent,
    Priority,
    Type,
}

/// Where card order comes from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Ordering {
    /// The issues' project rank (shared with the backlog and other boards).
    #[default]
    Project,
    /// This board's own order (`board_ranks`).
    Board,
}

/// How a column's `max_wip` applies.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum WipEnforce {
    /// Moves past the limit succeed with a warning; the column shows `over`.
    #[default]
    Soft,
    /// Every status change into the full column is refused (409), on every
    /// path, unless a project admin overrides it on a board move.
    Hard,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Column {
    pub id: Uuid,
    pub name: String,
    /// Workflow statuses shown in this column, in order. The first one the
    /// workflow allows is used when a card is dropped here.
    pub status_ids: Vec<Uuid>,
    pub min_wip: Option<i32>,
    pub max_wip: Option<i32>,
    pub enforce: WipEnforce,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Board {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub kind: BoardKind,
    pub filter: Option<BoardFilter>,
    /// OQL scope (evaluated by the search feature when available).
    pub filter_oql: Option<String>,
    pub swimlanes: Swimlanes,
    pub ordering: Ordering,
    /// Scrum: allow more than one active sprint.
    pub allow_parallel_sprints: bool,
    /// Kanban: hide done issues resolved more than this many days ago.
    pub hide_done_after_days: Option<i32>,
    /// Scrum: the least role that may start and complete sprints (`member`
    /// or `admin`).
    pub sprint_manager_role: ProjectRole,
    /// Increases with every configuration change; send it as `If-Match`
    /// when replacing columns.
    pub version: i32,
    /// Left to right.
    pub columns: Vec<Column>,
    /// Project statuses not mapped to any column (their issues are hidden).
    pub unmapped_status_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Board {
    /// The column showing `status_id`, if any.
    pub fn column_of(&self, status_id: Uuid) -> Option<&Column> {
        self.columns
            .iter()
            .find(|c| c.status_ids.contains(&status_id))
    }

    pub fn mapped_status_ids(&self) -> Vec<Uuid> {
        self.columns
            .iter()
            .flat_map(|c| c.status_ids.iter().copied())
            .collect()
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    project_id: Uuid,
    name: String,
    kind: BoardKind,
    filter: Option<Value>,
    filter_oql: Option<String>,
    swimlanes: Swimlanes,
    ordering: Ordering,
    allow_parallel_sprints: bool,
    hide_done_after_days: Option<i32>,
    sprint_manager_role: ProjectRole,
    version: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct ColumnRow {
    id: Uuid,
    name: String,
    min_wip: Option<i32>,
    max_wip: Option<i32>,
    wip_enforce: WipEnforce,
    status_ids: Vec<Uuid>,
}

/// Load a board with its columns (`None` if it does not exist).
pub async fn find(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Option<Board>> {
    let Some(r): Option<Row> = sqlx::query_as(
        "SELECT id, project_id, name, kind, filter, filter_oql, swimlanes, ordering,
                allow_parallel_sprints, hide_done_after_days, sprint_manager_role, version,
                created_at, updated_at
           FROM boards WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let columns: Vec<ColumnRow> = sqlx::query_as(
        "SELECT c.id, c.name, c.min_wip, c.max_wip, c.wip_enforce,
                COALESCE(array_agg(m.status_id ORDER BY m.position, m.status_id)
                         FILTER (WHERE m.status_id IS NOT NULL), '{}') AS status_ids
           FROM board_columns c
      LEFT JOIN board_column_statuses m ON m.board_id = c.board_id AND m.column_id = c.id
          WHERE c.board_id = $1
       GROUP BY c.id ORDER BY c.position",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let unmapped_status_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT s.id FROM statuses s
          WHERE s.project_id = $1
            AND NOT EXISTS (SELECT 1 FROM board_column_statuses m
                             WHERE m.board_id = $2 AND m.status_id = s.id)
       ORDER BY s.position, s.created_at, s.id",
    )
    .bind(r.project_id)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut board = Board {
        id: r.id,
        project_id: r.project_id,
        name: r.name,
        kind: r.kind,
        filter: r.filter.and_then(|f| serde_json::from_value(f).ok()),
        filter_oql: r.filter_oql,
        swimlanes: r.swimlanes,
        ordering: r.ordering,
        allow_parallel_sprints: r.allow_parallel_sprints,
        hide_done_after_days: r.hide_done_after_days,
        sprint_manager_role: r.sprint_manager_role,
        version: r.version,
        columns: columns
            .into_iter()
            .map(|c| Column {
                id: c.id,
                name: c.name,
                status_ids: c.status_ids,
                min_wip: c.min_wip,
                max_wip: c.max_wip,
                enforce: c.wip_enforce,
            })
            .collect(),
        unmapped_status_ids,
        created_at: r.created_at,
        updated_at: r.updated_at,
    };
    // The scope is stored tokenised (`crate::pi`); everything else sees the
    // query as it was written, so it parses.
    let mut batch = pi::Batch::new();
    batch.opt(oql_owner(board.id), &mut board.filter_oql);
    batch.resolve(conn, key).await?;
    Ok(Some(board))
}

fn oql_owner(board_id: Uuid) -> Owner {
    Owner::new("boards", board_id, "filter_oql")
}

/// The form of the scope to store: addresses in it tokenised. `None` (no
/// scope) still clears the values a replaced scope owned.
async fn tokenise_oql(
    conn: &mut PgConnection,
    key: &SecretKey,
    board: (Uuid, Uuid),
    oql: Option<&str>,
    mode: pi::Mode,
) -> ApiResult<Option<String>> {
    let (board_id, project_id) = board;
    let mut texts: Vec<String> = oql.map(str::to_owned).into_iter().collect();
    let mut refs: Vec<&mut String> = texts.iter_mut().collect();
    pi::tokenise_in_place(
        conn,
        key,
        &oql_owner(board_id),
        pi::Scope::Project(project_id),
        mode,
        &mut refs,
    )
    .await?;
    Ok(texts.pop())
}

pub async fn get(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Board> {
    find(conn, key, id)
        .await?
        .ok_or_else(|| ApiError::not_found("board"))
}

/// Take the project lock, lock the board row, then read the board: callers
/// decide on the state as of the lock, not on a stale read.
pub async fn lock(conn: &mut PgConnection, key: &SecretKey, id: Uuid) -> ApiResult<Board> {
    let project_id: Uuid = sqlx::query_scalar("SELECT project_id FROM boards WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("board"))?;
    lock_project(conn, project_id).await?;
    sqlx::query("SELECT 1 FROM boards WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    get(conn, key, id).await
}

/// A board the caller may access with at least `min`, and their project access.
#[derive(Debug, Clone)]
pub struct BoardAccess {
    pub board: Board,
    pub project: ProjectAccess,
}

/// Look up a board by id and require `min` in its project. Unknown and
/// invisible boards are the same 404.
pub async fn access(
    db: &PgPool,
    key: &SecretKey,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<BoardAccess> {
    let not_found = || ApiError::not_found("board");
    let id = Uuid::try_parse(ident).map_err(|_| not_found())?;
    let project_id: Uuid = sqlx::query_scalar("SELECT project_id FROM boards WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(not_found)?;
    let project = match access::ticket_project(db, user, &project_id.to_string(), min).await {
        Err(ApiError::NotFound(_)) => return Err(not_found()),
        other => other?,
    };
    let mut conn = db.acquire().await?;
    let board = find(&mut conn, key, id).await?.ok_or_else(not_found)?;
    Ok(BoardAccess { board, project })
}

/// Same as [`access`] for changes: also rejects archived projects.
pub async fn active_access(
    db: &PgPool,
    key: &SecretKey,
    user: &AuthUser,
    ident: &str,
    min: ProjectRole,
) -> ApiResult<BoardAccess> {
    let a = access(db, key, user, ident, min).await?;
    a.project.ensure_active()?;
    Ok(a)
}

/// Ids of a project's boards, oldest first.
pub async fn list(db: &PgPool, project_id: Uuid) -> ApiResult<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT id FROM boards WHERE project_id = $1 ORDER BY created_at, id")
            .bind(project_id)
            .fetch_all(db)
            .await?,
    )
}

// ------------------------------------------------------------------ columns

/// One column of a layout. Give `id` to keep (rename, remap, reorder) an
/// existing column; leave it out to add one. Columns left out are removed.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ColumnSpec {
    pub id: Option<Uuid>,
    pub name: String,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub status_ids: Vec<Uuid>,
    pub min_wip: Option<i32>,
    pub max_wip: Option<i32>,
    /// `soft` (default) or `hard`.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub enforce: WipEnforce,
}

async fn validate_columns(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    board: Option<&Board>,
    project_id: Uuid,
    columns: &mut [ColumnSpec],
) -> ApiResult<()> {
    if columns.is_empty() || columns.len() > MAX_COLUMNS {
        errors.add("columns", format!("give 1-{MAX_COLUMNS} columns"));
    }
    let known_statuses: HashSet<Uuid> = statuses::list(&mut *conn, project_id)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let mut seen_status = HashSet::new();
    let mut seen_id = HashSet::new();
    for (n, c) in columns.iter_mut().enumerate() {
        let f = |name: &str| format!("columns[{n}].{name}");
        c.name = errors.text(&f("name"), &c.name, 1, 60);
        if let Some(id) = c.id {
            let exists = board.is_some_and(|b| b.columns.iter().any(|x| x.id == id));
            if !exists {
                errors.add(&f("id"), "no such column on this board");
            } else if !seen_id.insert(id) {
                errors.add(&f("id"), "listed twice");
            }
        }
        for s in &c.status_ids {
            if !known_statuses.contains(s) {
                errors.add(&f("status_ids"), "no such status in this project");
            } else if !seen_status.insert(*s) {
                errors.add(&f("status_ids"), "a status can be in only one column");
            }
        }
        if c.min_wip.is_some_and(|m| !(0..=10_000).contains(&m)) {
            errors.add(&f("min_wip"), "must be between 0 and 10000");
        }
        if c.max_wip.is_some_and(|m| !(1..=10_000).contains(&m)) {
            errors.add(&f("max_wip"), "must be between 1 and 10000");
        }
        if let (Some(lo), Some(hi)) = (c.min_wip, c.max_wip)
            && lo > hi
        {
            errors.add(&f("min_wip"), "must not exceed max_wip");
        }
    }
    Ok(())
}

/// Replace the board's column layout (caller validated it).
async fn write_columns(
    conn: &mut PgConnection,
    board_id: Uuid,
    project_id: Uuid,
    columns: &[ColumnSpec],
) -> ApiResult<()> {
    let ids: Vec<Uuid> = columns
        .iter()
        .map(|c| c.id.unwrap_or_else(Uuid::now_v7))
        .collect();
    sqlx::query("DELETE FROM board_column_statuses WHERE board_id = $1")
        .bind(board_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM board_columns WHERE board_id = $1 AND NOT (id = ANY($2))")
        .bind(board_id)
        .bind(&ids)
        .execute(&mut *conn)
        .await?;
    for (position, (id, c)) in (0..).zip(ids.iter().zip(columns)) {
        sqlx::query(
            "INSERT INTO board_columns (id, board_id, name, position, min_wip, max_wip, wip_enforce)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (id) DO UPDATE
                SET name = $3, position = $4, min_wip = $5, max_wip = $6, wip_enforce = $7",
        )
        .bind(id)
        .bind(board_id)
        .bind(&c.name)
        .bind::<i32>(position)
        .bind(c.min_wip)
        .bind(c.max_wip)
        .bind(c.enforce)
        .execute(&mut *conn)
        .await?;
        let positions: Vec<i32> = (0..).take(c.status_ids.len()).collect();
        sqlx::query(
            "INSERT INTO board_column_statuses (board_id, column_id, project_id, status_id, position)
             SELECT $1, $2, $3, x.status_id, x.position
               FROM unnest($4::uuid[], $5::int[]) AS x(status_id, position)",
        )
        .bind(board_id)
        .bind(id)
        .bind(project_id)
        .bind(&c.status_ids)
        .bind(&positions)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// One column per status, in workflow order.
async fn default_columns(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<Vec<ColumnSpec>> {
    Ok(statuses::list(&mut *conn, project_id)
        .await?
        .into_iter()
        .map(|s| ColumnSpec {
            id: None,
            name: s.name,
            status_ids: vec![s.id],
            min_wip: None,
            max_wip: None,
            enforce: WipEnforce::Soft,
        })
        .collect())
}

/// Replace the column layout (rename, reorder, remap, WIP limits) in one go.
/// With `if_match`, refuse (409) unless the board is still at that version.
pub async fn set_columns(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    board_id: Uuid,
    mut columns: Vec<ColumnSpec>,
    if_match: Option<i32>,
) -> ApiResult<Board> {
    let board = lock(conn, key, board_id).await?;
    if let Some(v) = if_match.filter(|v| *v != board.version) {
        return Err(ApiError::conflict(format!(
            "the board changed (it is at version {}, not {v}); reload it and try again",
            board.version
        )));
    }
    if has_hard_limit(columns.iter().map(|c| (c.enforce, c.max_wip)))
        && let Some(q) = board.filter_oql.as_deref()
        && let Some(why) = super::filter::inspect_oql(q)
            .ok()
            .and_then(|i| i.hard_wip_problem())
    {
        return Err(ApiError::conflict(why));
    }
    let mut errors = FieldErrors::default();
    validate_columns(
        conn,
        &mut errors,
        Some(&board),
        board.project_id,
        &mut columns,
    )
    .await?;
    errors.finish()?;
    write_columns(conn, board_id, board.project_id, &columns).await?;
    touch(conn, board_id).await?;
    let after = get(conn, key, board_id).await?;
    let layout: Vec<Value> = after
        .columns
        .iter()
        .map(|c| {
            json!({ "id": c.id, "name": c.name, "status_ids": c.status_ids,
                         "min_wip": c.min_wip, "max_wip": c.max_wip, "enforce": c.enforce })
        })
        .collect();
    audit(
        conn,
        actor,
        "board.columns",
        ("board", board_id),
        board.project_id,
        json!({ "columns": layout }),
    )
    .await?;
    publish(
        conn,
        events,
        board.project_id,
        "board.updated",
        json!({ "id": board_id, "fields": ["columns"], "actor_id": actor }),
    )
    .await?;
    Ok(after)
}

/// Record a configuration change: bump `version` and `updated_at`.
async fn touch(conn: &mut PgConnection, board_id: Uuid) -> ApiResult<()> {
    sqlx::query(
        "UPDATE boards SET updated_at = clock_timestamp(), version = version + 1 WHERE id = $1",
    )
    .bind(board_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ------------------------------------------------------------ create/update

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewBoard {
    pub name: String,
    pub kind: BoardKind,
    /// Defaults to one column per workflow status.
    pub columns: Option<Vec<ColumnSpec>>,
    pub filter: Option<BoardFilter>,
    pub filter_oql: Option<String>,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub swimlanes: Swimlanes,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub ordering: Ordering,
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub allow_parallel_sprints: bool,
    /// Kanban default: 14; `null` shows every done issue.
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<i32>)]
    pub hide_done_after_days: Option<Option<i32>>,
    /// Default `member`.
    pub sprint_manager_role: Option<ProjectRole>,
}

/// New kanban boards hide done issues resolved more than two weeks ago.
pub const DEFAULT_HIDE_DONE_DAYS: i32 = 14;

/// A partial update; `null` clears `filter`, `filter_oql` and `hide_done_after_days`.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardChanges {
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<BoardFilter>)]
    pub filter: Option<Option<BoardFilter>>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub filter_oql: Option<Option<String>>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub swimlanes: Option<Swimlanes>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub ordering: Option<Ordering>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub allow_parallel_sprints: Option<bool>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<i32>)]
    pub hide_done_after_days: Option<Option<i32>>,
    #[serde(default, deserialize_with = "crate::api::body::non_null")]
    #[schema(nullable = false)]
    pub sprint_manager_role: Option<ProjectRole>,
}

fn check_manager_role(errors: &mut FieldErrors, role: ProjectRole) {
    if role == ProjectRole::Viewer {
        errors.add("sprint_manager_role", "must be member or admin");
    }
}

async fn validate_scope(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    project_id: Uuid,
    filter: Option<&BoardFilter>,
    oql: Option<&str>,
    hide_done: Option<i32>,
) -> ApiResult<super::filter::OqlInfo> {
    if let Some(f) = filter {
        f.validate(conn, errors, project_id).await?;
    }
    let mut info = super::filter::OqlInfo::unchecked();
    if let Some(q) = oql {
        errors.text("filter_oql", q, 1, super::filter::MAX_OQL);
        // Compiles, within the cost budget (when search is available).
        match super::filter::inspect_oql(q) {
            Ok(i) => info = i,
            Err(ApiError::Validation(map)) => {
                for (field, messages) in map {
                    for m in messages {
                        errors.add(&field, m);
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    if filter.is_some() && oql.is_some() {
        errors.add("filter_oql", "give either filter or filter_oql, not both");
    }
    if hide_done.is_some_and(|d| !(0..=3650).contains(&d)) {
        errors.add("hide_done_after_days", "must be between 0 and 3650");
    }
    Ok(info)
}

/// Refuse OQL a board with hard limits in `columns` cannot use
/// (viewer-dependent, on related rows, or over the stricter budget).
fn refuse_for_hard_wip(
    errors: &mut FieldErrors,
    info: &super::filter::OqlInfo,
    columns: &[Column],
) {
    if has_hard_limit(columns.iter().map(|c| (c.enforce, c.max_wip)))
        && let Some(why) = info.hard_wip_problem()
    {
        errors.add("filter_oql", why);
    }
}

/// Whether any column has a hard limit (`enforce: hard` with a maximum).
fn has_hard_limit(columns: impl IntoIterator<Item = (WipEnforce, Option<i32>)>) -> bool {
    columns
        .into_iter()
        .any(|(e, max)| e == WipEnforce::Hard && max.is_some())
}

async fn check_single_active(
    conn: &mut PgConnection,
    errors: &mut FieldErrors,
    board_id: Uuid,
) -> ApiResult<()> {
    let active: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sprints WHERE board_id = $1 AND state = 'active'")
            .bind(board_id)
            .fetch_one(&mut *conn)
            .await?;
    if active > 1 {
        errors.add(
            "allow_parallel_sprints",
            "complete the extra active sprints first",
        );
    }
    Ok(())
}

fn filter_json(f: Option<&BoardFilter>) -> Option<Value> {
    f.and_then(|f| serde_json::to_value(f).ok())
}

pub async fn create(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    project_id: Uuid,
    mut b: NewBoard,
) -> ApiResult<Board> {
    lock_project(conn, project_id).await?;
    let mut errors = FieldErrors::default();
    let name = errors.text("name", &b.name, 1, 80);
    let oql = b.filter_oql.as_deref().map(str::trim).map(str::to_owned);
    let hide_done = b
        .hide_done_after_days
        .unwrap_or((b.kind == BoardKind::Kanban).then_some(DEFAULT_HIDE_DONE_DAYS));
    let manager = b.sprint_manager_role.unwrap_or(ProjectRole::Member);
    check_manager_role(&mut errors, manager);
    let oql_info = validate_scope(
        conn,
        &mut errors,
        project_id,
        b.filter.as_ref(),
        oql.as_deref(),
        hide_done,
    )
    .await?;
    let mut columns = match b.columns.take() {
        Some(c) => c,
        None => default_columns(conn, project_id).await?,
    };
    validate_columns(conn, &mut errors, None, project_id, &mut columns).await?;
    if has_hard_limit(columns.iter().map(|c| (c.enforce, c.max_wip)))
        && let Some(why) = oql_info.hard_wip_problem()
    {
        errors.add("filter_oql", why);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM boards WHERE project_id = $1")
        .bind(project_id)
        .fetch_one(&mut *conn)
        .await?;
    if count >= MAX_BOARDS {
        errors.add(
            "name",
            format!("a project can have at most {MAX_BOARDS} boards"),
        );
    }
    errors.finish()?;
    let id = Uuid::now_v7();
    let stored_oql =
        tokenise_oql(conn, key, (id, project_id), oql.as_deref(), pi::Mode::New).await?;
    sqlx::query(
        "INSERT INTO boards (id, project_id, name, kind, filter, filter_oql, swimlanes, ordering,
                             allow_parallel_sprints, hide_done_after_days, created_by,
                             sprint_manager_role)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(id)
    .bind(project_id)
    .bind(&name)
    .bind(b.kind)
    .bind(filter_json(b.filter.as_ref()))
    .bind(&stored_oql)
    .bind(b.swimlanes)
    .bind(b.ordering)
    .bind(b.allow_parallel_sprints)
    .bind(hide_done)
    .bind(actor)
    .bind(manager)
    .execute(&mut *conn)
    .await?;
    write_columns(conn, id, project_id, &columns).await?;
    if b.ordering == Ordering::Board {
        ranks::materialize(conn, id, project_id).await?;
    }
    audit(
        conn,
        actor,
        "board.create",
        ("board", id),
        project_id,
        json!({ "name": name, "kind": b.kind }),
    )
    .await?;
    publish(
        conn,
        events,
        project_id,
        "board.created",
        json!({ "id": id, "name": name, "kind": b.kind }),
    )
    .await?;
    get(conn, key, id).await
}

#[allow(clippy::too_many_lines)]
pub async fn update(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    board_id: Uuid,
    c: BoardChanges,
) -> ApiResult<Board> {
    let before = lock(conn, key, board_id).await?;
    let mut errors = FieldErrors::default();
    let name = c
        .name
        .as_deref()
        .map_or_else(|| before.name.clone(), |n| errors.text("name", n, 1, 80));
    let filter = c.filter.clone().unwrap_or_else(|| before.filter.clone());
    let oql = c
        .filter_oql
        .clone()
        .unwrap_or_else(|| before.filter_oql.clone())
        .map(|q| q.trim().to_owned());
    let hide_done = c
        .hide_done_after_days
        .unwrap_or(before.hide_done_after_days);
    let oql_info = validate_scope(
        conn,
        &mut errors,
        before.project_id,
        filter.as_ref(),
        oql.as_deref(),
        hide_done,
    )
    .await?;
    refuse_for_hard_wip(&mut errors, &oql_info, &before.columns);
    let swimlanes = c.swimlanes.unwrap_or(before.swimlanes);
    let ordering = c.ordering.unwrap_or(before.ordering);
    let parallel = c
        .allow_parallel_sprints
        .unwrap_or(before.allow_parallel_sprints);
    if !parallel && before.allow_parallel_sprints {
        check_single_active(conn, &mut errors, board_id).await?;
    }
    let manager = c.sprint_manager_role.unwrap_or(before.sprint_manager_role);
    check_manager_role(&mut errors, manager);
    errors.finish()?;

    let mut fields = Vec::new();
    let mut note = |f: &'static str, changed: bool| {
        if changed {
            fields.push(f);
        }
    };
    note("name", name != before.name);
    note("filter", filter != before.filter);
    note("filter_oql", oql != before.filter_oql);
    note("swimlanes", swimlanes != before.swimlanes);
    note("ordering", ordering != before.ordering);
    note(
        "allow_parallel_sprints",
        parallel != before.allow_parallel_sprints,
    );
    note(
        "hide_done_after_days",
        hide_done != before.hide_done_after_days,
    );
    note("sprint_manager_role", manager != before.sprint_manager_role);
    if fields.is_empty() {
        return Ok(before);
    }
    let stored_oql = tokenise_oql(
        conn,
        key,
        (board_id, before.project_id),
        oql.as_deref(),
        pi::Mode::Replace,
    )
    .await?;
    sqlx::query(
        "UPDATE boards SET name = $2, filter = $3, filter_oql = $4, swimlanes = $5,
                ordering = $6, allow_parallel_sprints = $7, hide_done_after_days = $8,
                sprint_manager_role = $9
          WHERE id = $1",
    )
    .bind(board_id)
    .bind(&name)
    .bind(filter_json(filter.as_ref()))
    .bind(&stored_oql)
    .bind(swimlanes)
    .bind(ordering)
    .bind(parallel)
    .bind(hide_done)
    .bind(manager)
    .execute(&mut *conn)
    .await?;
    touch(conn, board_id).await?;
    if ordering == Ordering::Board && before.ordering != Ordering::Board {
        ranks::materialize(conn, board_id, before.project_id).await?;
    }
    audit(
        conn,
        actor,
        "board.update",
        ("board", board_id),
        before.project_id,
        json!({ "fields": fields }),
    )
    .await?;
    publish(
        conn,
        events,
        before.project_id,
        "board.updated",
        json!({ "id": board_id, "fields": fields, "actor_id": actor }),
    )
    .await?;
    get(conn, key, board_id).await
}

/// Delete a board with its columns, ranks and sprints. Issues are untouched.
/// A board with an active sprint cannot be deleted: complete it first.
pub async fn delete(
    conn: &mut PgConnection,
    key: &SecretKey,
    events: &Events,
    actor: Uuid,
    board_id: Uuid,
) -> ApiResult<()> {
    let board = lock(conn, key, board_id).await?;
    let active: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sprints WHERE board_id = $1 AND state = 'active' LIMIT 1",
    )
    .bind(board_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(name) = active {
        return Err(ApiError::conflict(format!(
            "sprint {name:?} is active; complete it before deleting the board"
        )));
    }
    sqlx::query("DELETE FROM boards WHERE id = $1")
        .bind(board_id)
        .execute(&mut *conn)
        .await?;
    audit(
        conn,
        actor,
        "board.delete",
        ("board", board_id),
        board.project_id,
        json!({ "name": board.name, "kind": board.kind }),
    )
    .await?;
    publish(
        conn,
        events,
        board.project_id,
        "board.deleted",
        json!({ "id": board_id }),
    )
    .await
}

/// [`status_deleted`] as a `work::hooks::StatusDeletedListener`.
pub struct StatusDeletedHook;

impl crate::work::hooks::StatusDeletedListener for StatusDeletedHook {
    fn on_status_deleted<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        events: &'a Events,
        project_id: Uuid,
        status_id: Uuid,
    ) -> futures_util::future::BoxFuture<'a, ApiResult<()>> {
        Box::pin(status_deleted(conn, events, project_id, status_id))
    }
}

/// A workflow status is about to be deleted: every board showing it loses it
/// from a column. Bump those boards' version and announce `board.updated`.
pub async fn status_deleted(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    status_id: Uuid,
) -> ApiResult<()> {
    let boards: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE boards b SET version = version + 1, updated_at = clock_timestamp()
          WHERE b.project_id = $1
            AND EXISTS (SELECT 1 FROM board_column_statuses m
                         WHERE m.board_id = b.id AND m.status_id = $2)
      RETURNING b.id",
    )
    .bind(project_id)
    .bind(status_id)
    .fetch_all(&mut *conn)
    .await?;
    for id in boards {
        publish(
            conn,
            events,
            project_id,
            "board.updated",
            json!({ "id": id, "fields": ["columns"] }),
        )
        .await?;
    }
    Ok(())
}
