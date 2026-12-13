// SPDX-License-Identifier: MPL-2.0

//! The board view: columns → lanes → slim cards with WIP status, in one
//! round trip. Cards carry ids only; names, avatars and parents are in
//! `lookups`, once each.
//!
//! The view stays bounded however big the board is: each column returns at
//! most `limit` cards (default [`DEFAULT_COLUMN_LIMIT`]) while its counts,
//! points and WIP state are always the true totals. Columns and lane cells
//! that hold more carry a `next_cursor` for
//! `GET /boards/{id}/columns/{column}/cards`. A weak `ETag` lets clients
//! revalidate cheaply (304).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    boards::{Board, BoardKind, Column, Swimlanes},
    filter::{Scope, bind_scope, lane_expr, priority_name, scoped},
    sprints::{self, Sprint},
};
use crate::{
    api::pagination::encode_cursor,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi,
    users::{self, UserRef},
    work::{
        issue_types,
        issues::{self, Priority},
        statuses,
        statuses::StatusCategory,
    },
};

pub const DEFAULT_COLUMN_LIMIT: i64 = 200;
pub const MAX_COLUMN_LIMIT: i64 = 1000;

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
    #[serde(skip)]
    order: CardKey,
}

/// Position of a card in board order: (board rank, project rank, id).
pub type CardKey = (Option<String>, String, Uuid);

impl Card {
    /// Opaque cursor for continuing after this card.
    pub fn cursor(&self) -> String {
        encode_cursor(&self.order)
    }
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

/// Which cards of a scope to read.
#[derive(Debug, Clone, Default)]
pub struct CardQuery<'a> {
    pub status_ids: Option<&'a [Uuid]>,
    pub ids: Option<&'a [Uuid]>,
    /// Only cards in this lane of the board's swimlanes.
    pub lane: Option<(Swimlanes, &'a str)>,
    /// Only cards after this position.
    pub after: Option<CardKey>,
    pub limit: Option<i64>,
}

pub fn swimlane_name(kind: Swimlanes) -> &'static str {
    match kind {
        Swimlanes::None => "none",
        Swimlanes::Assignee => "assignee",
        Swimlanes::Parent => "parent",
        Swimlanes::Priority => "priority",
        Swimlanes::Type => "type",
    }
}

/// Cards in `scope`, in board order.
pub async fn query_cards(
    conn: &mut PgConnection,
    key: &SecretKey,
    scope: &Scope,
    project_key: &str,
    q: &CardQuery<'_>,
) -> ApiResult<Vec<Card>> {
    let (after_board, after_rank, after_id) = match &q.after {
        Some((b, r, id)) => (b.clone(), Some(r.clone()), Some(*id)),
        None => (None, None, None),
    };
    let rows: Vec<CardRow> = bind_scope!(
        sqlx::query_as(scoped!(
            "i.id, i.number, i.summary, i.type_id, i.status_id, i.priority, i.assignee_id,
             i.estimate, i.parent_id, i.labels, br.rank AS board_rank, i.rank AS project_rank,
             si.sprint_id",
            concat!(
                "AND ($13::uuid[] IS NULL OR i.status_id = ANY($13))
                 AND ($14::uuid[] IS NULL OR i.id = ANY($14))
                 AND ($15::text IS NULL OR ",
                lane_expr!("$16"),
                " = $15)
                 AND ($18::text IS NULL OR CASE
                      WHEN $17::text IS NULL
                      THEN br.rank IS NULL AND (i.rank, i.id) > ($18, $19::uuid)
                      ELSE br.rank > $17 OR br.rank IS NULL
                           OR (br.rank = $17 AND (i.rank, i.id) > ($18, $19::uuid)) END)
                 ORDER BY br.rank, i.rank, i.id LIMIT $20"
            )
        )),
        scope
    )
    .bind(q.status_ids)
    .bind(q.ids)
    .bind(q.lane.map(|l| l.1))
    .bind(q.lane.map(|l| swimlane_name(l.0)))
    .bind(after_board)
    .bind(after_rank)
    .bind(after_id)
    .bind(q.limit)
    .fetch_all(&mut *conn)
    .await?;
    let board_order = scope.rank_board.is_some();
    let mut cards: Vec<Card> = rows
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
                r.board_rank.clone()
            } else {
                Some(r.project_rank.clone())
            },
            sprint_id: r.sprint_id,
            order: (r.board_rank, r.project_rank, r.id),
        })
        .collect();
    let mut batch = pi::Batch::new();
    for c in &mut cards {
        batch.text(issues::text_owner(c.id, "summary"), &mut c.summary);
    }
    batch.resolve(conn, key).await?;
    Ok(cards)
}

/// Cards in `scope`, in board order, optionally only in `status_ids` or `ids`.
pub async fn cards(
    conn: &mut PgConnection,
    key: &SecretKey,
    scope: &Scope,
    project_key: &str,
    status_ids: Option<&[Uuid]>,
    ids: Option<&[Uuid]>,
) -> ApiResult<Vec<Card>> {
    let q = CardQuery {
        status_ids,
        ids,
        ..CardQuery::default()
    };
    query_cards(conn, key, scope, project_key, &q).await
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

/// Like [`count`], for one lane.
pub async fn count_lane(
    conn: &mut PgConnection,
    scope: &Scope,
    status_ids: &[Uuid],
    kind: Swimlanes,
    lane: &str,
) -> ApiResult<(i64, f64)> {
    Ok(bind_scope!(
        sqlx::query_as(scoped!(
            "count(*), COALESCE(sum(i.estimate), 0)::float8",
            concat!(
                "AND i.status_id = ANY($13) AND ",
                lane_expr!("$14"),
                " = $15"
            )
        )),
        scope
    )
    .bind(status_ids)
    .bind(swimlane_name(kind))
    .bind(lane)
    .fetch_one(&mut *conn)
    .await?)
}

#[derive(sqlx::FromRow)]
struct CellRow {
    status_id: Uuid,
    lane: String,
    n: i64,
    points: f64,
}

/// True card counts and points per (status, lane).
async fn cells(
    conn: &mut PgConnection,
    scope: &Scope,
    status_ids: &[Uuid],
    kind: Swimlanes,
) -> ApiResult<Vec<CellRow>> {
    Ok(bind_scope!(
        sqlx::query_as(scoped!(
            concat!(
                "i.status_id, ",
                lane_expr!("$14"),
                " AS lane, count(*) AS n, COALESCE(sum(i.estimate), 0)::float8 AS points"
            ),
            "AND i.status_id = ANY($13) GROUP BY 1, 2"
        )),
        scope
    )
    .bind(status_ids)
    .bind(swimlane_name(kind))
    .fetch_all(&mut *conn)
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

fn sorted(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

impl Lookups {
    /// Lookups for `cards`, plus `extra` ids (lane ids) as users and parents.
    pub async fn build(
        conn: &mut PgConnection,
        key: &SecretKey,
        project_id: Uuid,
        project_key: &str,
        cards: &[Card],
        extra: &[Uuid],
    ) -> ApiResult<Self> {
        let user_ids = sorted(
            cards
                .iter()
                .filter_map(|c| c.assignee_id)
                .chain(extra.iter().copied())
                .collect(),
        );
        let parent_ids = sorted(
            cards
                .iter()
                .filter_map(|c| c.parent_id)
                .chain(extra.iter().copied())
                .collect(),
        );
        let users = users::refs_by_ids(&mut *conn, key, &user_ids).await?;
        let parents: Vec<ParentRow> = sqlx::query_as(
            "SELECT id, number, summary, type_id FROM issues
              WHERE project_id = $1 AND id = ANY($2)",
        )
        .bind(project_id)
        .bind(&parent_ids)
        .fetch_all(&mut *conn)
        .await?;
        let mut parents = parents;
        let mut batch = pi::Batch::new();
        for p in &mut parents {
            batch.text(issues::text_owner(p.id, "summary"), &mut p.summary);
        }
        batch.resolve(conn, key).await?;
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
    /// True totals over the whole board.
    pub count: i64,
    pub points: f64,
}

const PRIORITY_ORDER: [&str; 5] = ["highest", "high", "medium", "low", "lowest"];

/// Lanes that have cards, in display order (`none` last).
fn sort_lanes(kind: Swimlanes, mut lanes: Vec<Lane>, lookups: &Lookups) -> Vec<Lane> {
    lanes.sort_by_key(|l| {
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
    lanes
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
    /// Exactly `max_wip`: one more card goes over (soft) or is refused (hard).
    AtLimit,
    /// Above `max_wip`.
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
    pub enforce: super::boards::WipEnforce,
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
            enforce: column.enforce,
            wip: wip_state(column, count),
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LaneCards {
    pub lane: String,
    /// True number of cards (and points) in this cell.
    pub count: i64,
    pub points: f64,
    /// The first cards of the cell (the column's limit applies across lanes).
    pub cards: Vec<Card>,
    /// Set when the cell has more cards: pass it with `lane` to the column
    /// cards endpoint. A cell with `count > 0` and no cards here starts from
    /// no cursor.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ColumnView {
    pub id: Uuid,
    pub name: String,
    pub status_ids: Vec<Uuid>,
    /// True totals and WIP state.
    #[serde(flatten)]
    pub stats: ColumnStats,
    /// One entry per board lane (same order as `lanes`), possibly empty.
    pub lanes: Vec<LaneCards>,
    /// Set when the column holds more cards than returned.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BoardView {
    pub board: Board,
    /// Scrum: the sprint(s) shown (the active ones unless `?sprint=` is given).
    pub sprints: Vec<Sprint>,
    /// `false` when the board has an OQL filter that could not be evaluated
    /// (no search engine available): the cards are then unfiltered.
    pub filter_applied: bool,
    /// The OQL filter matched more issues than a board holds (10,000); the
    /// first ones in project rank order are shown.
    pub truncated: bool,
    pub lanes: Vec<Lane>,
    pub columns: Vec<ColumnView>,
    pub lookups: Lookups,
    /// Cards on the board (true total, not just those returned).
    pub total: i64,
    /// Most cards returned per column.
    pub column_limit: i64,
}

/// The sprint scope of a scrum board: `sprint` (an open sprint of the board)
/// or the active sprints. Kanban boards have none.
pub async fn sprint_scope(
    conn: &mut PgConnection,
    key: &SecretKey,
    board: &Board,
    sprint: Option<Uuid>,
) -> ApiResult<Option<Vec<Sprint>>> {
    if board.kind != BoardKind::Scrum {
        return match sprint {
            Some(_) => Err(ApiError::invalid("sprint", "kanban boards have no sprints")),
            None => Ok(None),
        };
    }
    let all = sprints::list(&mut *conn, key, board.id).await?;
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

/// What a view or a card page needs: the board's scope as `user_id` sees it.
pub struct Prepared {
    pub board: Board,
    pub scope: Scope,
    pub sprints: Option<Vec<Sprint>>,
    pub filter_applied: bool,
}

/// Add the sprint scope to a board's scope (already evaluated with
/// [`Scope::of_board`], *before* acquiring `conn`: evaluating OQL needs other
/// connections and search slots, so holding one meanwhile could stall the
/// pool).
pub async fn prepare(
    conn: &mut PgConnection,
    key: &SecretKey,
    board: Board,
    (mut scope, filter_applied): (Scope, bool),
    sprint: Option<Uuid>,
) -> ApiResult<Prepared> {
    let sprints = sprint_scope(conn, key, &board, sprint).await?;
    scope.sprint_ids = sprints.as_ref().map(|s| s.iter().map(|s| s.id).collect());
    Ok(Prepared {
        board,
        scope,
        sprints,
        filter_applied,
    })
}

/// A weak validator for the view: it changes whenever the board's settings,
/// its sprints, or any card on it (status, rank, sprint, any field via
/// `updated_at`, additions and removals) changes. `extra` adds request
/// parameters. Lookup names (statuses, types, assignees, parents) count too.
pub async fn etag(conn: &mut PgConnection, p: &Prepared, extra: &str) -> ApiResult<String> {
    let mapped = p.board.mapped_status_ids();
    let (n, digest): (i64, Option<String>) = bind_scope!(
        sqlx::query_as(scoped!(
            "count(*), md5(string_agg(i.id::text || i.status_id::text || i.rank
                 || COALESCE(br.rank, '') || COALESCE(si.sprint_id::text, '')
                 || i.updated_at::text, ',' ORDER BY i.id))",
            "AND i.status_id = ANY($13)"
        )),
        p.scope
    )
    .bind(&mapped)
    .fetch_one(&mut *conn)
    .await?;
    // Names the lookups show: statuses, types, assignees and parents.
    let names: Option<String> = sqlx::query_scalar(
        "SELECT md5(string_agg(x, ',' ORDER BY x)) FROM (
             SELECT id::text || name || category || color FROM statuses WHERE project_id = $1
             UNION ALL
             SELECT id::text || name || icon || color || level::text || position::text
               FROM issue_types WHERE project_id = $1
             UNION ALL
             SELECT u.id::text || md5(COALESCE(u.username_ct, ''::bytea) || COALESCE(u.display_name_ct, ''::bytea)
                                     || COALESCE(u.avatar_url_ct, ''::bytea))
               FROM users u
              WHERE u.id IN (SELECT assignee_id FROM issues WHERE project_id = $1)
             UNION ALL
             SELECT p.id::text || p.summary || p.type_id::text
               FROM issues p
              WHERE p.id IN (SELECT parent_id FROM issues WHERE project_id = $1)
         ) t(x)",
    )
    .bind(p.board.project_id)
    .fetch_one(&mut *conn)
    .await?;
    let sprints: Option<String> = sqlx::query_scalar(
        "SELECT max(updated_at)::text || count(*)::text FROM sprints WHERE board_id = $1",
    )
    .bind(p.board.id)
    .fetch_one(&mut *conn)
    .await?;
    // Erasing a person's address (`crate::pi`) rewrites no row, but the texts
    // the view shows change: the count of the project's values is part of it.
    let values: String = sqlx::query_scalar(
        "SELECT count(*)::text || ':' || COALESCE(max(id::text), '') FROM pi_values WHERE project_id = $1",
    )
    .bind(p.board.project_id)
    .fetch_one(&mut *conn)
    .await?;
    // Hidden done issues age out daily.
    let day = p
        .board
        .hide_done_after_days
        .map(|_| chrono::Utc::now().date_naive().to_string());
    let mut h = Sha256::new();
    for part in [
        p.board.id.to_string(),
        p.board.version.to_string(),
        p.board.updated_at.to_rfc3339(),
        n.to_string(),
        digest.unwrap_or_default(),
        names.unwrap_or_default(),
        sprints.unwrap_or_default(),
        values,
        day.unwrap_or_default(),
        p.filter_applied.to_string(),
        extra.to_owned(),
    ] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    Ok(format!("W/\"{}\"", hex::encode(&h.finalize()[..16])))
}

type Totals = HashMap<String, (i64, f64)>;
type CellTotals = HashMap<(usize, String), (i64, f64)>;

/// Count and points per lane, and per (column index, lane).
fn totals(board: &Board, cell_rows: &[CellRow]) -> (Totals, CellTotals) {
    let col_of: HashMap<Uuid, usize> = board
        .columns
        .iter()
        .enumerate()
        .flat_map(|(n, c)| c.status_ids.iter().map(move |s| (*s, n)))
        .collect();
    let mut lanes = Totals::new();
    let mut cells = CellTotals::new();
    for c in cell_rows {
        let Some(col) = col_of.get(&c.status_id) else {
            continue;
        };
        let t = lanes.entry(c.lane.clone()).or_default();
        t.0 += c.n;
        t.1 += c.points;
        let t = cells.entry((*col, c.lane.clone())).or_default();
        t.0 += c.n;
        t.1 += c.points;
    }
    (lanes, cells)
}

/// Build the view: true totals per column and lane, and the first `limit`
/// cards of each column.
pub async fn render(
    conn: &mut PgConnection,
    key: &SecretKey,
    p: Prepared,
    project_key: &str,
    limit: i64,
) -> ApiResult<BoardView> {
    let Prepared {
        board,
        scope,
        sprints,
        filter_applied,
    } = p;
    let scope_truncated = scope.oql_truncated;
    let kind = board.swimlanes;
    let mapped = board.mapped_status_ids();
    let cell_rows = cells(conn, &scope, &mapped, kind).await?;
    let mut columns_cards: Vec<Vec<Card>> = Vec::with_capacity(board.columns.len());
    for col in &board.columns {
        let q = CardQuery {
            status_ids: Some(&col.status_ids),
            limit: Some(limit),
            ..CardQuery::default()
        };
        columns_cards.push(query_cards(conn, key, &scope, project_key, &q).await?);
    }
    let lane_ids: Vec<Uuid> = cell_rows
        .iter()
        .filter_map(|c| Uuid::try_parse(&c.lane).ok())
        .collect();
    let all: Vec<Card> = columns_cards.iter().flatten().cloned().collect();
    let lookups = Lookups::build(conn, key, board.project_id, project_key, &all, &lane_ids).await?;

    let (lane_totals, cell_totals) = totals(&board, &cell_rows);
    let lanes = sort_lanes(
        kind,
        lane_totals
            .iter()
            .map(|(id, (n, pts))| Lane {
                label: lane_label(kind, id, &lookups),
                id: id.clone(),
                count: *n,
                points: *pts,
            })
            .collect(),
        &lookups,
    );
    let total = lanes.iter().map(|l| l.count).sum();
    let columns = board
        .columns
        .iter()
        .zip(columns_cards)
        .enumerate()
        .map(|(n, (col, cards))| {
            let returned = i64::try_from(cards.len()).unwrap_or(i64::MAX);
            let next_cursor = cards.last().map(Card::cursor);
            let mut by_lane: HashMap<String, Vec<Card>> = HashMap::new();
            for c in cards {
                by_lane.entry(lane_of(kind, &c)).or_default().push(c);
            }
            let (mut count, mut points) = (0, 0.0);
            let cells = lanes
                .iter()
                .map(|l| {
                    let (cnt, pts) = cell_totals
                        .get(&(n, l.id.clone()))
                        .copied()
                        .unwrap_or_default();
                    count += cnt;
                    points += pts;
                    let cards = by_lane.remove(&l.id).unwrap_or_default();
                    let shown = i64::try_from(cards.len()).unwrap_or(i64::MAX);
                    LaneCards {
                        lane: l.id.clone(),
                        count: cnt,
                        points: pts,
                        next_cursor: (cnt > shown && shown > 0)
                            .then(|| cards.last().map(Card::cursor))
                            .flatten(),
                        cards,
                    }
                })
                .collect();
            ColumnView {
                id: col.id,
                name: col.name.clone(),
                status_ids: col.status_ids.clone(),
                stats: ColumnStats::new(col, count, points),
                lanes: cells,
                next_cursor: next_cursor.filter(|_| count > returned),
            }
        })
        .collect();
    Ok(BoardView {
        board,
        sprints: sprints.unwrap_or_default(),
        filter_applied,
        truncated: scope_truncated,
        lanes,
        columns,
        lookups,
        total,
        column_limit: limit,
    })
}

/// Parameters of the column cards endpoint.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CardPageQuery {
    /// Only this lane (a lane id from the view).
    pub lane: Option<String>,
    /// `next_cursor` from the view or a previous page.
    pub cursor: Option<String>,
    /// 1-1000, default 200.
    pub limit: Option<i64>,
    /// Scrum: the open sprint shown (default: the active ones).
    pub sprint: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CardPage {
    pub items: Vec<Card>,
    pub next_cursor: Option<String>,
    pub lookups: Lookups,
}

/// Validate a column limit (default [`DEFAULT_COLUMN_LIMIT`]).
pub fn column_limit(limit: Option<i64>) -> ApiResult<i64> {
    let l = limit.unwrap_or(DEFAULT_COLUMN_LIMIT);
    if (1..=MAX_COLUMN_LIMIT).contains(&l) {
        Ok(l)
    } else {
        Err(ApiError::invalid(
            "limit",
            format!("must be between 1 and {MAX_COLUMN_LIMIT}"),
        ))
    }
}

/// The next cards of one column (optionally one lane), after `cursor`.
pub async fn column_cards(
    conn: &mut PgConnection,
    key: &SecretKey,
    p: &Prepared,
    project_key: &str,
    column_id: Uuid,
    q: &CardPageQuery,
) -> ApiResult<CardPage> {
    let col = p
        .board
        .columns
        .iter()
        .find(|c| c.id == column_id)
        .ok_or_else(|| ApiError::not_found("column"))?;
    let limit = column_limit(q.limit)?;
    let after: Option<CardKey> = crate::api::pagination::PageParams {
        limit: None,
        cursor: q.cursor.clone(),
    }
    .after()?;
    let query = CardQuery {
        status_ids: Some(&col.status_ids),
        lane: q.lane.as_deref().map(|l| (p.board.swimlanes, l)),
        after,
        limit: Some(limit + 1),
        ..CardQuery::default()
    };
    let mut items = query_cards(conn, key, &p.scope, project_key, &query).await?;
    let more = i64::try_from(items.len()).unwrap_or(i64::MAX) > limit;
    items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let lookups = Lookups::build(conn, key, p.board.project_id, project_key, &items, &[]).await?;
    Ok(CardPage {
        next_cursor: more.then(|| items.last().map(Card::cursor)).flatten(),
        items,
        lookups,
    })
}
