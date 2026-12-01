//! The board view: columns → lanes → slim cards with WIP status, in one
//! query plus a few small lookups. Cards carry ids only; names, avatars and
//! parents are in `lookups`, once each, which keeps a 5,000-card board small.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    boards::{Board, BoardKind, Column, Swimlanes},
    filter::{Scope, bind_scope, priority_name, scoped},
    sprints::{self, Sprint},
};
use crate::{
    error::{ApiError, ApiResult},
    users::{self, UserRef},
    work::{issue_types, issues::Priority, statuses, statuses::StatusCategory},
};

/// A card: just what a board tile shows. Look names up in `lookups`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Card {
    pub id: Uuid,
    pub key: String,
    pub summary: String,
    pub type_id: Uuid,
    pub status_id: Uuid,
    pub priority: Priority,
    pub assignee_id: Option<Uuid>,
    /// Story points.
    pub estimate: Option<f64>,
    pub parent_id: Option<Uuid>,
    pub labels: Vec<String>,
    /// Order key: compare as plain strings. `null` (board ordering only) for
    /// cards not yet ranked on the board: they come after every ranked card,
    /// in the order given.
    pub rank: Option<String>,
    /// The open sprint the issue is in.
    pub sprint_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct CardRow {
    id: Uuid,
    number: i64,
    summary: String,
    type_id: Uuid,
    status_id: Uuid,
    priority: Priority,
    assignee_id: Option<Uuid>,
    estimate: Option<f64>,
    parent_id: Option<Uuid>,
    labels: Vec<String>,
    board_rank: Option<String>,
    project_rank: String,
    sprint_id: Option<Uuid>,
}

/// Cards in `scope`, in board order, optionally only in `status_ids` or `ids`.
pub async fn cards(
    conn: &mut PgConnection,
    scope: &Scope,
    project_key: &str,
    status_ids: Option<&[Uuid]>,
    ids: Option<&[Uuid]>,
) -> ApiResult<Vec<Card>> {
    let rows: Vec<CardRow> = bind_scope!(
        sqlx::query_as(scoped!(
            "i.id, i.number, i.summary, i.type_id, i.status_id, i.priority, i.assignee_id,
             i.estimate, i.parent_id, i.labels, br.rank AS board_rank, i.rank AS project_rank,
             si.sprint_id",
            "AND ($13::uuid[] IS NULL OR i.status_id = ANY($13))
             AND ($14::uuid[] IS NULL OR i.id = ANY($14))
             ORDER BY br.rank, i.rank, i.id"
        )),
        scope
    )
    .bind(status_ids)
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let board_order = scope.rank_board.is_some();
    Ok(rows
        .into_iter()
        .map(|r| Card {
            id: r.id,
            key: format!("{project_key}-{}", r.number),
            summary: r.summary,
            type_id: r.type_id,
            status_id: r.status_id,
            priority: r.priority,
            assignee_id: r.assignee_id,
            estimate: r.estimate,
            parent_id: r.parent_id,
            labels: r.labels,
            rank: if board_order {
                r.board_rank
            } else {
                Some(r.project_rank)
            },
            sprint_id: r.sprint_id,
        })
        .collect())
}

/// Number of issues in `scope` with one of `status_ids` (other than
/// `exclude`), and their points.
pub async fn count(
    conn: &mut PgConnection,
    scope: &Scope,
    status_ids: &[Uuid],
    exclude: Option<Uuid>,
) -> ApiResult<(i64, f64)> {
    Ok(bind_scope!(
        sqlx::query_as(scoped!(
            "count(*), COALESCE(sum(i.estimate), 0)::float8",
            "AND i.status_id = ANY($13) AND ($14::uuid IS NULL OR i.id <> $14)"
        )),
        scope
    )
    .bind(status_ids)
    .bind(exclude)
    .fetch_one(&mut *conn)
    .await?)
}

// ------------------------------------------------------------------ lookups

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TypeInfo {
    pub name: String,
    pub icon: String,
    pub color: String,
    pub level: i16,
    /// Display order.
    pub position: i32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StatusInfo {
    pub name: String,
    pub category: StatusCategory,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ParentInfo {
    pub key: String,
    pub summary: String,
    pub type_id: Uuid,
}

/// Everything cards refer to, keyed by id.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Lookups {
    pub users: BTreeMap<String, UserRef>,
    pub types: BTreeMap<String, TypeInfo>,
    pub statuses: BTreeMap<String, StatusInfo>,
    pub parents: BTreeMap<String, ParentInfo>,
}

#[derive(sqlx::FromRow)]
struct ParentRow {
    id: Uuid,
    number: i64,
    summary: String,
    type_id: Uuid,
}

impl Lookups {
    pub async fn build(
        conn: &mut PgConnection,
        project_id: Uuid,
        project_key: &str,
        cards: &[Card],
    ) -> ApiResult<Self> {
        let mut user_ids: Vec<Uuid> = cards.iter().filter_map(|c| c.assignee_id).collect();
        user_ids.sort_unstable();
        user_ids.dedup();
        let mut parent_ids: Vec<Uuid> = cards.iter().filter_map(|c| c.parent_id).collect();
        parent_ids.sort_unstable();
        parent_ids.dedup();
        let users = users::refs_by_ids(&mut *conn, &user_ids).await?;
        let parents: Vec<ParentRow> = sqlx::query_as(
            "SELECT id, number, summary, type_id FROM issues
              WHERE project_id = $1 AND id = ANY($2)",
        )
        .bind(project_id)
        .bind(&parent_ids)
        .fetch_all(&mut *conn)
        .await?;
        Ok(Self {
            users: users
                .into_iter()
                .map(|(id, u)| (id.to_string(), u))
                .collect(),
            types: issue_types::list(&mut *conn, project_id)
                .await?
                .into_iter()
                .map(|t| {
                    let info = TypeInfo {
                        name: t.name,
                        icon: t.icon,
                        color: t.color,
                        level: t.level,
                        position: t.position,
                    };
                    (t.id.to_string(), info)
                })
                .collect(),
            statuses: statuses::list(&mut *conn, project_id)
                .await?
                .into_iter()
                .map(|s| {
                    let info = StatusInfo {
                        name: s.name,
                        category: s.category,
                        color: s.color,
                    };
                    (s.id.to_string(), info)
                })
                .collect(),
            parents: parents
                .into_iter()
                .map(|p| {
                    let info = ParentInfo {
                        key: format!("{project_key}-{}", p.number),
                        summary: p.summary,
                        type_id: p.type_id,
                    };
                    (p.id.to_string(), info)
                })
                .collect(),
        })
    }
}

// -------------------------------------------------------------------- lanes

/// The lane id of a card: a user, parent or type id, a priority name, `none`
/// (no assignee / parent), or `all` without swimlanes.
pub fn lane_of(kind: Swimlanes, card: &Card) -> String {
    let id_or_none = |id: Option<Uuid>| id.map_or_else(|| "none".to_owned(), |i| i.to_string());
    match kind {
        Swimlanes::None => "all".to_owned(),
        Swimlanes::Assignee => id_or_none(card.assignee_id),
        Swimlanes::Parent => id_or_none(card.parent_id),
        Swimlanes::Priority => priority_name(card.priority).to_owned(),
        Swimlanes::Type => card.type_id.to_string(),
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Lane {
    /// See [`lane_of`]: pass it as `to_lane` when moving a card.
    pub id: String,
    pub label: String,
    pub count: usize,
    pub points: f64,
}

const PRIORITY_ORDER: [&str; 5] = ["highest", "high", "medium", "low", "lowest"];

/// Lanes that have cards, in display order (`none` last).
fn lanes(kind: Swimlanes, cards: &[Card], lookups: &Lookups) -> Vec<Lane> {
    let mut by_id: HashMap<String, Lane> = HashMap::new();
    for c in cards {
        let id = lane_of(kind, c);
        let lane = by_id.entry(id.clone()).or_insert_with(|| Lane {
            label: lane_label(kind, &id, lookups),
            id,
            count: 0,
            points: 0.0,
        });
        lane.count += 1;
        lane.points += c.estimate.unwrap_or(0.0);
    }
    let mut out: Vec<Lane> = by_id.into_values().collect();
    out.sort_by_key(|l| {
        let none = l.id == "none";
        let pos = match kind {
            Swimlanes::Priority => PRIORITY_ORDER.iter().position(|p| *p == l.id).unwrap_or(9),
            Swimlanes::Type => lookups
                .types
                .get(&l.id)
                .map_or(usize::MAX, |t| usize::try_from(t.position).unwrap_or(0)),
            _ => 0,
        };
        (none, pos, l.label.to_lowercase(), l.id.clone())
    });
    out
}

fn lane_label(kind: Swimlanes, id: &str, l: &Lookups) -> String {
    match kind {
        Swimlanes::None => "All issues".to_owned(),
        Swimlanes::Assignee if id == "none" => "Unassigned".to_owned(),
        Swimlanes::Parent if id == "none" => "No parent".to_owned(),
        Swimlanes::Assignee => l
            .users
            .get(id)
            .map_or_else(|| id.to_owned(), |u| u.display_name.clone()),
        Swimlanes::Parent => l
            .parents
            .get(id)
            .map_or_else(|| id.to_owned(), |p| format!("{} {}", p.key, p.summary)),
        Swimlanes::Type => l
            .types
            .get(id)
            .map_or_else(|| id.to_owned(), |t| t.name.clone()),
        Swimlanes::Priority => {
            let mut s = id.to_owned();
            if let Some(f) = s.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            s
        }
    }
}

// ---------------------------------------------------------------------- WIP

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WipState {
    /// Within limits (or no limits).
    Ok,
    /// Below `min_wip`.
    Under,
    /// Exactly `max_wip`: the next card needs an admin override.
    AtLimit,
    /// Above `max_wip` (an override, or status changes made outside the board).
    Over,
}

pub fn wip_state(column: &Column, count: i64) -> WipState {
    match (column.min_wip, column.max_wip) {
        (_, Some(max)) if count > i64::from(max) => WipState::Over,
        (_, Some(max)) if count == i64::from(max) => WipState::AtLimit,
        (Some(min), _) if count < i64::from(min) => WipState::Under,
        _ => WipState::Ok,
    }
}

/// A column's size and limit status (also returned by moves).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ColumnStats {
    pub id: Uuid,
    pub count: i64,
    pub points: f64,
    pub min_wip: Option<i32>,
    pub max_wip: Option<i32>,
    pub wip: WipState,
}

impl ColumnStats {
    pub fn new(column: &Column, count: i64, points: f64) -> Self {
        Self {
            id: column.id,
            count,
            points,
            min_wip: column.min_wip,
            max_wip: column.max_wip,
            wip: wip_state(column, count),
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LaneCards {
    pub lane: String,
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ColumnView {
    pub id: Uuid,
    pub name: String,
    pub status_ids: Vec<Uuid>,
    #[serde(flatten)]
    pub stats: ColumnStats,
    /// One entry per board lane (same order as `lanes`), possibly empty.
    pub lanes: Vec<LaneCards>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BoardView {
    pub board: Board,
    /// Scrum: the sprint(s) shown (the active ones unless `?sprint=` is given).
    pub sprints: Vec<Sprint>,
    /// `false` when the board has an OQL filter that could not be evaluated
    /// (no search engine available): the cards are then unfiltered.
    pub filter_applied: bool,
    pub lanes: Vec<Lane>,
    pub columns: Vec<ColumnView>,
    pub lookups: Lookups,
    /// Cards on the board.
    pub total: usize,
}

/// The sprint scope of a scrum board: `sprint` (an open sprint of the board)
/// or the active sprints. Kanban boards have none.
pub async fn sprint_scope(
    conn: &mut PgConnection,
    board: &Board,
    sprint: Option<Uuid>,
) -> ApiResult<Option<Vec<Sprint>>> {
    if board.kind != BoardKind::Scrum {
        return match sprint {
            Some(_) => Err(ApiError::invalid("sprint", "kanban boards have no sprints")),
            None => Ok(None),
        };
    }
    let all = sprints::list(&mut *conn, board.id).await?;
    let shown: Vec<Sprint> = match sprint {
        Some(id) => vec![
            all.into_iter()
                .find(|s| s.id == id && s.state != sprints::SprintState::Closed)
                .ok_or_else(|| ApiError::invalid("sprint", "no such open sprint on this board"))?,
        ],
        None => all
            .into_iter()
            .filter(|s| s.state == sprints::SprintState::Active)
            .collect(),
    };
    Ok(Some(shown))
}

pub async fn view(
    db: &PgPool,
    user_id: Uuid,
    board: Board,
    project_key: &str,
    sprint: Option<Uuid>,
) -> ApiResult<BoardView> {
    let (mut scope, filter_applied) = Scope::of_board(db, user_id, &board).await?;
    let mut conn = db.acquire().await?;
    let shown = sprint_scope(&mut conn, &board, sprint).await?;
    scope.sprint_ids = shown.as_ref().map(|s| s.iter().map(|s| s.id).collect());
    let mapped = board.mapped_status_ids();
    let all = cards(&mut conn, &scope, project_key, Some(&mapped), None).await?;
    let lookups = Lookups::build(&mut conn, board.project_id, project_key, &all).await?;
    let lanes = lanes(board.swimlanes, &all, &lookups);
    let lane_index: HashMap<&str, usize> = lanes
        .iter()
        .enumerate()
        .map(|(n, l)| (l.id.as_str(), n))
        .collect();
    let col_index: HashMap<Uuid, usize> = board
        .columns
        .iter()
        .enumerate()
        .flat_map(|(n, c)| c.status_ids.iter().map(move |s| (*s, n)))
        .collect();
    let mut grid: Vec<Vec<Vec<Card>>> = vec![vec![Vec::new(); lanes.len()]; board.columns.len()];
    let total = all.len();
    for card in all {
        let lane = lane_of(board.swimlanes, &card);
        if let (Some(c), Some(l)) = (
            col_index.get(&card.status_id),
            lane_index.get(lane.as_str()),
        ) {
            grid[*c][*l].push(card);
        }
    }
    let columns = board
        .columns
        .iter()
        .zip(grid)
        .map(|(col, cells)| {
            let n: usize = cells.iter().map(Vec::len).sum();
            let points: f64 = cells
                .iter()
                .flatten()
                .map(|c| c.estimate.unwrap_or(0.0))
                .sum();
            ColumnView {
                id: col.id,
                name: col.name.clone(),
                status_ids: col.status_ids.clone(),
                stats: ColumnStats::new(col, i64::try_from(n).unwrap_or(i64::MAX), points),
                lanes: lanes
                    .iter()
                    .zip(cells)
                    .map(|(l, cards)| LaneCards {
                        lane: l.id.clone(),
                        cards,
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(BoardView {
        board,
        sprints: shown.unwrap_or_default(),
        filter_applied,
        lanes,
        columns,
        lookups,
        total,
    })
}
