//! Card moves (status + rank + optional lane in one transaction and one
//! event) and multi-card reordering.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    audit,
    boards::{Board, Ordering, Swimlanes},
    filter::Scope,
    publish,
    ranks::{self, BoardRanks},
    view::{self, Card, ColumnStats},
};
use crate::{
    auth::authz::ProjectRole,
    coord::events::{Event, Events},
    error::{ApiError, ApiResult},
    work::{
        issue_topic,
        issues::{self, Enforce, IssueChanges, Priority, ProjectRanks, RankPlacement},
        lock_project,
        rank::{self, Placement, RankStore},
        statuses,
    },
};

/// Move a card to a column, optionally next to another card and into another lane.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveCard {
    /// Issue key or id.
    pub issue: String,
    pub to_column: Uuid,
    /// A specific status of the column. Default: the card's current status
    /// if the column shows it, else the column's first status the workflow
    /// allows.
    pub to_status: Option<Uuid>,
    /// Place immediately before this card (key or id).
    pub before: Option<String>,
    /// Place immediately after this card (key or id). Without `before` or
    /// `after` the card keeps its rank.
    pub after: Option<String>,
    /// Lane id from the board view: sets the assignee, parent, priority or
    /// type the lane stands for (`none` clears assignee or parent).
    pub to_lane: Option<String>,
    /// Scrum: the sprint the board shows (default: the active sprints).
    pub sprint: Option<Uuid>,
    /// Project admins: move even if the column's `max_wip` is reached.
    #[serde(default, rename = "override")]
    pub override_wip: bool,
}

/// Why a move was refused: the target column is full.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WipViolation {
    pub column_id: Uuid,
    pub column: String,
    pub max_wip: i32,
    /// Cards in the column now.
    pub count: i64,
    /// Whether the caller could retry with `override: true`.
    pub can_override: bool,
}

pub enum MoveError {
    Api(ApiError),
    Wip(WipViolation),
}

impl From<ApiError> for MoveError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

impl From<sqlx::Error> for MoveError {
    fn from(e: sqlx::Error) -> Self {
        Self::Api(e.into())
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Moved {
    /// The card as the board shows it now (`null` if the change took it off
    /// the board, e.g. a lane change outside the board's filter).
    pub card: Option<Card>,
    pub from_column: Option<Uuid>,
    pub to_column: Uuid,
    /// Fresh counts and WIP status of the columns involved.
    pub columns: Vec<ColumnStats>,
    pub wip_overridden: bool,
}

type MakePlacement = fn(Uuid) -> Placement<Uuid>;

/// One of `before`/`after` (or neither), resolved in the project.
pub async fn anchor(
    conn: &mut PgConnection,
    project_id: Uuid,
    item: Option<Uuid>,
    before: Option<&str>,
    after: Option<&str>,
) -> ApiResult<Option<Placement<Uuid>>> {
    let (field, ident, make): (&str, &str, MakePlacement) = match (before, after) {
        (None, None) => return Ok(None),
        (Some(b), None) => ("before", b, Placement::Before),
        (None, Some(a)) => ("after", a, Placement::After),
        _ => {
            return Err(ApiError::invalid(
                "before",
                "give at most one of before or after",
            ));
        }
    };
    let id = issues::resolve_in_project(conn, project_id, ident)
        .await?
        .ok_or_else(|| ApiError::invalid(field, "no such issue in this project"))?;
    if Some(id) == item {
        return Err(ApiError::invalid(
            field,
            "cannot place a card next to itself",
        ));
    }
    Ok(Some(make(id)))
}

/// The status a card dropped in `column_ids` gets.
async fn target_status(
    conn: &mut PgConnection,
    project_id: Uuid,
    current: Uuid,
    column: &super::boards::Column,
    requested: Option<Uuid>,
    key: &str,
) -> ApiResult<Uuid> {
    if let Some(s) = requested {
        return if column.status_ids.contains(&s) {
            Ok(s)
        } else {
            Err(ApiError::invalid(
                "to_status",
                "the column does not show this status",
            ))
        };
    }
    if column.status_ids.contains(&current) {
        return Ok(current);
    }
    for s in &column.status_ids {
        if statuses::transition_allowed(conn, project_id, current, *s).await? {
            return Ok(*s);
        }
    }
    let from = statuses::get(&mut *conn, project_id, current).await?.name;
    Err(ApiError::invalid(
        "to_column",
        format!(
            "the workflow does not allow moving {key} from {from} to any status of {}",
            column.name
        ),
    ))
}

/// Turn a lane id into the issue change it stands for.
fn lane_changes(kind: Swimlanes, lane: &str, changes: &mut IssueChanges) -> ApiResult<()> {
    let bad = || ApiError::invalid("to_lane", "no such lane for this board's swimlanes");
    let id = || Uuid::try_parse(lane).map_err(|_| bad());
    match kind {
        Swimlanes::None => {
            if lane != "all" {
                return Err(bad());
            }
        }
        Swimlanes::Assignee => {
            changes.assignee_id = Some(if lane == "none" { None } else { Some(id()?) });
        }
        Swimlanes::Parent => {
            changes.parent = Some(if lane == "none" {
                None
            } else {
                Some(id()?.to_string())
            });
        }
        Swimlanes::Priority => {
            changes.priority =
                Some(serde_json::from_value::<Priority>(json!(lane)).map_err(|_| bad())?);
        }
        Swimlanes::Type => changes.type_id = Some(id()?),
    }
    Ok(())
}

/// Issue validation errors name issue fields; name the move's fields instead.
fn rename_fields(e: ApiError) -> ApiError {
    match e {
        ApiError::Validation(map) => ApiError::Validation(
            map.into_iter()
                .map(|(f, m)| {
                    let f = match f.as_str() {
                        "rank.before" => "before".to_owned(),
                        "rank.after" => "after".to_owned(),
                        "status_id" => "to_column".to_owned(),
                        "assignee_id" | "type_id" | "parent" | "priority" => "to_lane".to_owned(),
                        _ => f,
                    };
                    (f, m)
                })
                .collect(),
        ),
        other => other,
    }
}

async fn card(
    conn: &mut PgConnection,
    scope: &Scope,
    key: &str,
    id: Uuid,
) -> ApiResult<Option<Card>> {
    Ok(view::cards(conn, scope, key, None, Some(&[id]))
        .await?
        .into_iter()
        .next())
}

/// Move a card. `oql_ids` is the board's evaluated OQL scope
/// ([`super::filter::oql_ids`], resolved before the transaction). Runs in the caller's transaction: on any error nothing
/// changes. Publishes exactly one `board.card_moved` on the project topic
/// (plus `board.reranked` / `issues.reranked` when neighbours were respaced)
/// and `issue.updated` on the issue's own topic.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub async fn move_card(
    conn: &mut PgConnection,
    events: &Events,
    actor: Uuid,
    role: ProjectRole,
    board_id: Uuid,
    project_key: &str,
    oql_ids: Option<Vec<Uuid>>,
    req: MoveCard,
) -> Result<Moved, MoveError> {
    let project_id: Uuid = sqlx::query_scalar("SELECT project_id FROM boards WHERE id = $1")
        .bind(board_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("board"))?;
    lock_project(conn, project_id).await?;
    let board = super::boards::get(conn, board_id).await?;
    let mut scope = Scope::for_board(&board, oql_ids);
    scope.sprint_ids = view::sprint_scope(conn, &board, req.sprint)
        .await?
        .map(|s| s.iter().map(|s| s.id).collect());

    let issue_id = issues::resolve_in_project(conn, project_id, &req.issue)
        .await?
        .ok_or_else(|| ApiError::invalid("issue", "no such issue in this project"))?;
    let before = card(conn, &scope, project_key, issue_id)
        .await?
        .ok_or_else(|| ApiError::invalid("issue", "the issue is not on this board"))?;
    let to = board
        .columns
        .iter()
        .find(|c| c.id == req.to_column)
        .ok_or_else(|| ApiError::invalid("to_column", "no such column on this board"))?;
    if to.status_ids.is_empty() {
        return Err(ApiError::invalid("to_column", "the column shows no statuses").into());
    }
    let from = board.column_of(before.status_id).map(|c| c.id);
    let status = target_status(
        conn,
        project_id,
        before.status_id,
        to,
        req.to_status,
        &before.key,
    )
    .await?;

    let mut overridden = false;
    if from != Some(to.id)
        && let Some(max) = to.max_wip
    {
        let (count, _) = view::count(conn, &scope, &to.status_ids, Some(issue_id)).await?;
        if count >= i64::from(max) {
            let can_override = role >= ProjectRole::Admin;
            if !req.override_wip {
                return Err(MoveError::Wip(WipViolation {
                    column_id: to.id,
                    column: to.name.clone(),
                    max_wip: max,
                    count,
                    can_override,
                }));
            }
            if !can_override {
                return Err(
                    ApiError::forbidden("only project admins can override WIP limits").into(),
                );
            }
            overridden = true;
        }
    }

    let placement = anchor(
        conn,
        project_id,
        Some(issue_id),
        req.before.as_deref(),
        req.after.as_deref(),
    )
    .await?;
    let mut changes = IssueChanges::default();
    if status != before.status_id {
        changes.status_id = Some(status);
    }
    if let Some(lane) = req.to_lane.as_deref()
        && lane != view::lane_of(board.swimlanes, &before)
    {
        lane_changes(board.swimlanes, lane, &mut changes)?;
    }
    if board.ordering == Ordering::Project
        && let Some(p) = placement
    {
        changes.rank = Some(match p {
            Placement::Before(a) => RankPlacement {
                before: Some(a.to_string()),
                after: None,
            },
            Placement::After(a) => RankPlacement {
                before: None,
                after: Some(a.to_string()),
            },
        });
    }
    let (issue, issue_fields) =
        issues::apply(conn, events, actor, issue_id, changes, Enforce::default())
            .await
            .map_err(rename_fields)?;

    let mut board_rank_changed = false;
    if board.ordering == Ordering::Board
        && let Some(p) = placement
    {
        ranks::materialize(conn, board_id, project_id).await?;
        let mut store = BoardRanks {
            conn: &mut *conn,
            board_id,
        };
        let respaced = rank::place(&mut store, issue_id, p).await?;
        ranks::publish_reranked(
            conn,
            events,
            project_id,
            board_id,
            &respaced,
            Some(issue_id),
        )
        .await?;
        board_rank_changed = true;
    }

    let after = card(conn, &scope, project_key, issue_id).await?;
    let mut columns = Vec::new();
    for id in [from, Some(to.id)].into_iter().flatten() {
        if columns.iter().any(|c: &ColumnStats| c.id == id) {
            continue;
        }
        if let Some(col) = board.columns.iter().find(|c| c.id == id) {
            let (n, points) = view::count(conn, &scope, &col.status_ids, None).await?;
            columns.push(ColumnStats::new(col, n, points));
        }
    }
    if overridden {
        audit(
            conn,
            actor,
            "board.wip_override",
            ("board", board_id),
            project_id,
            json!({ "issue": issue.key, "column_id": to.id, "max_wip": to.max_wip }),
        )
        .await?;
    }

    let mut fields: Vec<&str> = issue_fields.clone();
    if board_rank_changed && !fields.contains(&"rank") {
        fields.push("rank");
    }
    if !fields.is_empty() {
        if !issue_fields.is_empty() {
            let data = issues::updated_data(&issue, &issue_fields);
            events
                .publish(
                    &mut *conn,
                    &Event::new(issue_topic(issue_id), "issue.updated", data),
                )
                .await?;
        }
        let rank_now = after.as_ref().and_then(|c| c.rank.clone());
        let lane = after.as_ref().map(|c| view::lane_of(board.swimlanes, c));
        publish(
            conn,
            events,
            project_id,
            "board.card_moved",
            json!({
                "board_id": board_id,
                "id": issue_id,
                "key": issue.key,
                "fields": fields,
                "status_id": issue.status.id,
                "from_column": from,
                "to_column": to.id,
                "lane": lane,
                "rank": rank_now,
                "rank_scope": board.ordering,
                "wip_overridden": overridden,
            }),
        )
        .await?;
    }
    Ok(Moved {
        card: after,
        from_column: from,
        to_column: to.id,
        columns,
        wip_overridden: overridden,
    })
}

/// Reorder several cards: they end up contiguous, in the given order,
/// before or after the anchor.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RankCards {
    /// Issue keys or ids (1-100), in the order they should end up.
    pub issues: Vec<String>,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RankChange {
    pub id: Uuid,
    pub rank: String,
}

pub const MAX_RANK_CARDS: usize = 100;

async fn place_all<S: RankStore<Id = Uuid>>(
    store: &mut S,
    ids: &[Uuid],
    first: Placement<Uuid>,
) -> ApiResult<Vec<(Uuid, String)>> {
    let mut out: Vec<(Uuid, String)> = Vec::new();
    let mut placement = first;
    for id in ids {
        for (k, r) in rank::place(store, *id, placement).await? {
            match out.iter_mut().find(|x| x.0 == k) {
                Some(x) => x.1 = r,
                None => out.push((k, r)),
            }
        }
        placement = Placement::After(*id);
    }
    Ok(out)
}

/// Reorder cards on `board` (its own ranks, or the project's). Publishes one
/// `board.reranked` (board ordering) or `issues.reranked` (project ordering)
/// listing every rank that changed.
pub async fn rank_cards(
    conn: &mut PgConnection,
    events: &Events,
    board: &Board,
    req: &RankCards,
) -> ApiResult<Vec<RankChange>> {
    lock_project(conn, board.project_id).await?;
    if req.issues.is_empty() || req.issues.len() > MAX_RANK_CARDS {
        return Err(ApiError::invalid(
            "issues",
            format!("give 1-{MAX_RANK_CARDS} issues"),
        ));
    }
    let ids = super::sprints::resolve_issues(conn, board.project_id, &req.issues).await?;
    let first = anchor(
        conn,
        board.project_id,
        None,
        req.before.as_deref(),
        req.after.as_deref(),
    )
    .await?
    .ok_or_else(|| ApiError::invalid("before", "give one of before or after"))?;
    if let Placement::Before(a) | Placement::After(a) = first
        && ids.contains(&a)
    {
        return Err(ApiError::invalid(
            "issues",
            "the anchor cannot be one of the moved issues",
        ));
    }
    let changes = place_ranks(conn, events, board, &ids, first).await?;
    Ok(changes
        .into_iter()
        .map(|(id, rank)| RankChange { id, rank })
        .collect())
}

/// Place `ids` (in order) at `first` in the board's ordering and publish
/// the changed ranks. Caller holds the project lock.
pub async fn place_ranks(
    conn: &mut PgConnection,
    events: &Events,
    board: &Board,
    ids: &[Uuid],
    first: Placement<Uuid>,
) -> ApiResult<Vec<(Uuid, String)>> {
    let changes = match board.ordering {
        Ordering::Project => {
            let mut store = ProjectRanks {
                conn: &mut *conn,
                project_id: board.project_id,
            };
            place_all(&mut store, ids, first).await?
        }
        Ordering::Board => {
            ranks::materialize(conn, board.id, board.project_id).await?;
            let mut store = BoardRanks {
                conn: &mut *conn,
                board_id: board.id,
            };
            place_all(&mut store, ids, first).await?
        }
    };
    match board.ordering {
        Ordering::Project => {
            let data = json!({ "project_id": board.project_id,
                               "ranks": ranks::rank_list(&changes, None) });
            publish(conn, events, board.project_id, "issues.reranked", data).await?;
        }
        Ordering::Board => {
            ranks::publish_reranked(conn, events, board.project_id, board.id, &changes, None)
                .await?;
        }
    }
    Ok(changes)
}
