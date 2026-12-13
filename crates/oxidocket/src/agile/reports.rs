// SPDX-License-Identifier: MPL-2.0

//! Reports, derived from `issue_history`: sprint burndown/burnup, velocity,
//! cumulative flow and cycle/lead time. Every report returns chart-ready
//! series. An imported copy reports correctly once its history ids are
//! remapped (`agile::import::remap_history`); CFD also tolerates unknown
//! status ids by matching names and categories.
//!
//! The engine replays field timelines: the value of a field at time `t` is
//! the `new_value` of its last change at or before `t`, or, before the first
//! change, that change's `old_value` (else the current value). Days are
//! local days in the report's time zone (`?tz=`, default the viewer's
//! `timezone` preference, else UTC).
//! "Done" means a status in the `done` category, as it was at the time.

use std::collections::HashMap;

use chrono::{DateTime, Duration, LocalResult, NaiveDate, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{
    boards::Board,
    filter::{Scope, bind_scope, scoped},
    sprints::{self, Sprint, SprintState},
};
use crate::{
    error::{ApiError, ApiResult},
    users::directory::People,
    work::statuses::StatusCategory,
};

pub const MAX_DAYS: i64 = 366;
pub const MAX_VELOCITY_SPRINTS: u32 = 50;
/// Most scatter points a cycle-time report returns.
pub const MAX_SCATTER: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// Story points (`estimate`); unestimated issues count 0.
    #[default]
    Points,
    /// Issues.
    Count,
}

// ------------------------------------------------------------------- engine

/// A field's value over time.
#[derive(Debug, Clone)]
struct Timeline<T> {
    initial: T,
    changes: Vec<(DateTime<Utc>, T)>,
}

impl<T: Clone> Timeline<T> {
    fn at(&self, t: DateTime<Utc>) -> &T {
        self.changes
            .iter()
            .rev()
            .find(|(at, _)| *at <= t)
            .map_or(&self.initial, |(_, v)| v)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct StatusVal {
    id: Option<Uuid>,
    name: String,
    category: Option<StatusCategory>,
}

impl StatusVal {
    fn from_json(v: &Value) -> Self {
        Self {
            id: v["id"].as_str().and_then(|s| Uuid::try_parse(s).ok()),
            name: v["name"].as_str().unwrap_or_default().to_owned(),
            category: serde_json::from_value(v["category"].clone()).ok(),
        }
    }
    fn done(&self) -> bool {
        self.category == Some(StatusCategory::Done)
    }
}

struct IssueTimes {
    created_at: DateTime<Utc>,
    resolved_at: Option<DateTime<Utc>>,
    status: Timeline<StatusVal>,
    estimate: Timeline<Option<f64>>,
    sprint: Timeline<Option<Uuid>>,
}

#[derive(sqlx::FromRow)]
struct CurrentRow {
    id: Uuid,
    created_at: DateTime<Utc>,
    resolved_at: Option<DateTime<Utc>>,
    status_id: Uuid,
    status_name: String,
    category: StatusCategory,
    estimate: Option<f64>,
    sprint_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct ChangeRow {
    issue_id: Uuid,
    at: DateTime<Utc>,
    field: String,
    old_value: Option<Value>,
    new_value: Option<Value>,
}

fn timeline<T: Clone>(
    current: T,
    changes: &[&ChangeRow],
    parse: impl Fn(&Value) -> T,
) -> Timeline<T> {
    let initial = changes.first().map_or(current, |c| {
        parse(c.old_value.as_ref().unwrap_or(&Value::Null))
    });
    Timeline {
        initial,
        changes: changes
            .iter()
            .map(|c| (c.at, parse(c.new_value.as_ref().unwrap_or(&Value::Null))))
            .collect(),
    }
}

/// Load the timelines of `ids`.
async fn load(conn: &mut PgConnection, ids: &[Uuid]) -> ApiResult<HashMap<Uuid, IssueTimes>> {
    let current: Vec<CurrentRow> = sqlx::query_as(
        "SELECT i.id, i.created_at, i.resolved_at, i.status_id, s.name AS status_name,
                s.category, i.estimate, si.sprint_id
           FROM issues i JOIN statuses s ON s.id = i.status_id
      LEFT JOIN sprint_issues si ON si.issue_id = i.id
          WHERE i.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let changes: Vec<ChangeRow> = sqlx::query_as(
        "SELECT issue_id, at, field, old_value, new_value FROM issue_history
          WHERE issue_id = ANY($1) AND field IN ('status', 'estimate', 'sprint')
          ORDER BY issue_id, at, id",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut by_issue: HashMap<Uuid, Vec<&ChangeRow>> = HashMap::new();
    for c in &changes {
        by_issue.entry(c.issue_id).or_default().push(c);
    }
    let empty = Vec::new();
    Ok(current
        .into_iter()
        .map(|r| {
            let ch = by_issue.get(&r.id).unwrap_or(&empty);
            let of = |f: &str| {
                ch.iter()
                    .copied()
                    .filter(|c| c.field == f)
                    .collect::<Vec<_>>()
            };
            let times = IssueTimes {
                created_at: r.created_at,
                resolved_at: r.resolved_at,
                status: timeline(
                    StatusVal {
                        id: Some(r.status_id),
                        name: r.status_name,
                        category: Some(r.category),
                    },
                    &of("status"),
                    StatusVal::from_json,
                ),
                estimate: timeline(r.estimate, &of("estimate"), Value::as_f64),
                sprint: timeline(r.sprint_id, &of("sprint"), |v| {
                    v["id"].as_str().and_then(|s| Uuid::try_parse(s).ok())
                }),
            };
            (r.id, times)
        })
        .collect())
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// The first instant of local day `d` in `tz` (the earliest one when a DST
/// change makes midnight ambiguous or skips it).
fn start_of_day(d: NaiveDate, tz: Tz) -> DateTime<Utc> {
    let midnight = d.and_hms_opt(0, 0, 0).unwrap_or_default();
    match tz.from_local_datetime(&midnight) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t.with_timezone(&Utc),
        // Midnight skipped by DST: the day starts at the first valid instant.
        LocalResult::None => tz
            .from_local_datetime(&(midnight + TimeDelta::hours(1)))
            .earliest()
            .map_or_else(|| midnight.and_utc(), |t| t.with_timezone(&Utc)),
    }
}

/// The last instant of local day `d` in `tz`.
fn end_of_day(d: NaiveDate, tz: Tz) -> DateTime<Utc> {
    start_of_day(d + Duration::days(1), tz) - TimeDelta::microseconds(1)
}

/// The local date of `t` in `tz`.
fn local_date(t: DateTime<Utc>, tz: Tz) -> NaiveDate {
    t.with_timezone(&tz).date_naive()
}

fn dates(from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    from.iter_days().take_while(|d| *d <= to).collect()
}

// ---------------------------------------------------------------- sprints

/// Scope and completed work of a sprint at one moment.
#[derive(Debug, Clone, Copy, Default)]
struct Totals {
    scope: f64,
    completed: f64,
    scope_count: i64,
    completed_count: i64,
}

fn sprint_at(issues: &HashMap<Uuid, IssueTimes>, sprint: Uuid, t: DateTime<Utc>) -> Totals {
    let mut s = Totals::default();
    for i in issues.values() {
        if i.created_at > t || *i.sprint.at(t) != Some(sprint) {
            continue;
        }
        let points = i.estimate.at(t).unwrap_or(0.0);
        s.scope += points;
        s.scope_count += 1;
        if i.status.at(t).done() {
            s.completed += points;
            s.completed_count += 1;
        }
    }
    s
}

/// Every issue that was ever in the sprint (and still exists).
async fn sprint_issue_ids(conn: &mut PgConnection, sprint: &Sprint) -> ApiResult<Vec<Uuid>> {
    let id = sprint.id.to_string();
    Ok(sqlx::query_scalar(
        "SELECT issue_id FROM issue_history
          WHERE field = 'sprint' AND (new_value ->> 'id' = $1 OR old_value ->> 'id' = $1)
         UNION SELECT issue_id FROM sprint_issues WHERE sprint_id = $2",
    )
    .bind(&id)
    .bind(sprint.id)
    .fetch_all(&mut *conn)
    .await?)
}

/// The last moment the sprint's own state counts: just before completion
/// (completion moves unfinished issues out), or now.
fn sprint_cutoff(sprint: &Sprint) -> DateTime<Utc> {
    sprint
        .completed_at
        .map_or_else(Utc::now, |c| c - TimeDelta::microseconds(1))
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BurnPoint {
    pub date: NaiveDate,
    /// `null` for days that have not begun yet.
    pub scope: Option<f64>,
    pub completed: Option<f64>,
    pub remaining: Option<f64>,
    /// Ideal remaining work: a straight line from `committed_remaining` on
    /// the start date to 0 on the end date.
    pub ideal: f64,
}

/// Burndown (`remaining` vs `ideal`) and burnup (`scope` vs `completed`)
/// series of a sprint, one point per local day (values at the end of the
/// day in the report's time zone), from the start date to the end date, or
/// to the completion date when the sprint ran late.
///
/// These are **live** reports replayed from history: an issue deleted since
/// no longer counts in any day. `committed` comes from the sprint's snapshot
/// (taken when it started), so it agrees with velocity even then.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SprintChart {
    pub sprint_id: Uuid,
    pub unit: Unit,
    pub time_zone: String,
    /// Scope when the sprint started (all issues, done or not).
    pub committed: f64,
    /// Work not yet done when the sprint started: where the ideal line starts.
    pub committed_remaining: f64,
    /// Values now (or at completion).
    pub scope: f64,
    pub completed: f64,
    pub points: Vec<BurnPoint>,
}

fn pick(unit: Unit, s: &Totals) -> (f64, f64) {
    match unit {
        Unit::Points => (round2(s.scope), round2(s.completed)),
        #[allow(clippy::cast_precision_loss)]
        Unit::Count => (s.scope_count as f64, s.completed_count as f64),
    }
}

/// The sprint's committed scope from its snapshot, if it has one.
fn snapshot_committed(sprint: &Sprint, unit: Unit) -> Option<f64> {
    match unit {
        Unit::Points => sprint.snapshot.committed_points.map(round2),
        Unit::Count => sprint.snapshot.committed_count.map(f64::from),
    }
}

pub async fn sprint_chart(
    conn: &mut PgConnection,
    sprint: &Sprint,
    unit: Unit,
    tz: Tz,
) -> ApiResult<SprintChart> {
    let (Some(started), Some(start), Some(end)) =
        (sprint.started_at, sprint.start_date, sprint.end_date)
    else {
        return Err(ApiError::conflict(
            "the sprint has not started yet: it has no burndown",
        ));
    };
    let ids = sprint_issue_ids(conn, sprint).await?;
    let issues = load(conn, &ids).await?;
    let cutoff = sprint_cutoff(sprint);
    let at_start = sprint_at(&issues, sprint.id, started);
    let (replayed, done_at_start) = pick(unit, &at_start);
    let committed = snapshot_committed(sprint, unit).unwrap_or(replayed);
    let committed_remaining = round2((replayed - done_at_start).max(0.0));
    let (scope, completed) = pick(unit, &sprint_at(&issues, sprint.id, cutoff));
    let last = sprint
        .completed_at
        .map_or(end, |c| end.max(local_date(c, tz)))
        .max(start);
    let span = (end - start).num_days().max(1);
    let points = dates(start, last)
        .iter()
        .map(|d| {
            #[allow(clippy::cast_precision_loss)]
            let ideal =
                round2(committed_remaining * ((end - *d).num_days().max(0) as f64) / span as f64);
            if start_of_day(*d, tz) > cutoff {
                return BurnPoint {
                    date: *d,
                    scope: None,
                    completed: None,
                    remaining: None,
                    ideal,
                };
            }
            let t = end_of_day(*d, tz).min(cutoff).max(started);
            let (s, c) = pick(unit, &sprint_at(&issues, sprint.id, t));
            BurnPoint {
                date: *d,
                scope: Some(s),
                completed: Some(c),
                remaining: Some(round2(s - c)),
                ideal,
            }
        })
        .collect();
    Ok(SprintChart {
        sprint_id: sprint.id,
        unit,
        time_zone: tz.name().to_owned(),
        committed,
        committed_remaining,
        scope,
        completed,
        points,
    })
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct VelocityEntry {
    pub sprint_id: Uuid,
    pub name: String,
    pub completed_at: Option<DateTime<Utc>>,
    pub committed_points: f64,
    pub completed_points: f64,
    pub committed_count: i64,
    pub completed_count: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Velocity {
    /// Oldest first.
    pub sprints: Vec<VelocityEntry>,
    pub average_completed_points: f64,
    pub average_completed_count: f64,
}

/// Committed vs completed work of the board's last `n` closed sprints, from
/// their snapshots (replayed from history when a snapshot is missing, e.g.
/// for imported sprints).
pub async fn velocity(conn: &mut PgConnection, board: &Board, n: u32) -> ApiResult<Velocity> {
    let mut closed: Vec<Sprint> = sprints::list_stored(conn, board.id)
        .await?
        .into_iter()
        .filter(|s| s.state == SprintState::Closed)
        .collect();
    closed.sort_by_key(|s| (s.completed_at, s.number));
    let skip = closed.len().saturating_sub(n as usize);
    let mut out = Vec::new();
    for s in closed.into_iter().skip(skip) {
        let snap = &s.snapshot;
        let entry = if let (Some(cc), Some(cp), Some(dc), Some(dp)) = (
            snap.committed_count,
            snap.committed_points,
            snap.completed_count,
            snap.completed_points,
        ) {
            VelocityEntry {
                sprint_id: s.id,
                name: s.name.clone(),
                completed_at: s.completed_at,
                committed_points: round2(cp),
                completed_points: round2(dp),
                committed_count: i64::from(cc),
                completed_count: i64::from(dc),
            }
        } else {
            let ids = sprint_issue_ids(conn, &s).await?;
            let issues = load(conn, &ids).await?;
            let start = sprint_at(&issues, s.id, s.started_at.unwrap_or_else(Utc::now));
            let end = sprint_at(&issues, s.id, sprint_cutoff(&s));
            VelocityEntry {
                sprint_id: s.id,
                name: s.name.clone(),
                completed_at: s.completed_at,
                committed_points: round2(start.scope),
                completed_points: round2(end.completed),
                committed_count: start.scope_count,
                completed_count: end.completed_count,
            }
        };
        out.push(entry);
    }
    #[allow(clippy::cast_precision_loss)]
    let avg = |f: fn(&VelocityEntry) -> f64| {
        if out.is_empty() {
            0.0
        } else {
            round2(out.iter().map(f).sum::<f64>() / out.len() as f64)
        }
    };
    #[allow(clippy::cast_precision_loss)]
    let average_completed_count = avg(|e| e.completed_count as f64);
    Ok(Velocity {
        average_completed_points: avg(|e| e.completed_points),
        average_completed_count,
        sprints: out,
    })
}

// ------------------------------------------------------------ board scope

/// Date range of a board report (inclusive local days).
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Range {
    /// First day (default: `to` minus 29 days for flow, 89 for cycle time).
    pub from: Option<NaiveDate>,
    /// Last day (default: today).
    pub to: Option<NaiveDate>,
    /// IANA time zone of the days, e.g. `Europe/Berlin` (default: your
    /// `timezone` preference, else UTC).
    pub tz: Option<String>,
}

impl Range {
    fn resolve(&self, default_days: i64, tz: Tz) -> ApiResult<(NaiveDate, NaiveDate)> {
        let to = self.to.unwrap_or_else(|| local_date(Utc::now(), tz));
        let from = self
            .from
            .unwrap_or_else(|| to - Duration::days(default_days - 1));
        if from > to {
            return Err(ApiError::invalid("from", "must not be after to"));
        }
        if (to - from).num_days() >= MAX_DAYS {
            return Err(ApiError::invalid(
                "from",
                format!("the range can span at most {MAX_DAYS} days"),
            ));
        }
        Ok((from, to))
    }
}

/// Issues of the board's (filter) scope, ignoring sprints and done-hiding.
async fn board_issue_ids(
    conn: &mut PgConnection,
    board: &Board,
    oql_ids: Option<Vec<Uuid>>,
) -> ApiResult<Vec<Uuid>> {
    let scope = Scope::for_board(board, oql_ids);
    let scope = Scope {
        hide_done_days: None,
        rank_board: None,
        ..scope
    };
    Ok(bind_scope!(sqlx::query_scalar(scoped!("i.id", "")), scope)
        .fetch_all(&mut *conn)
        .await?)
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FlowSeries {
    /// Status id (statuses that no longer exist keep their old id).
    pub id: Option<Uuid>,
    pub name: String,
    pub category: Option<StatusCategory>,
    /// The board column showing this status now, if any.
    pub column_id: Option<Uuid>,
    /// One count per entry of `dates`.
    pub counts: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ColumnFlow {
    pub id: Uuid,
    pub name: String,
    pub counts: Vec<i64>,
}

/// Cumulative flow: issues per status (and per column) at the end of each day.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Cfd {
    pub time_zone: String,
    pub dates: Vec<NaiveDate>,
    /// Ordered by board column, then unmapped statuses.
    pub statuses: Vec<FlowSeries>,
    pub columns: Vec<ColumnFlow>,
}

/// Per-column sums of the status series.
fn column_flows(board: &Board, series: &[FlowSeries], days: usize) -> Vec<ColumnFlow> {
    board
        .columns
        .iter()
        .map(|c| ColumnFlow {
            id: c.id,
            name: c.name.clone(),
            counts: (0..days)
                .map(|n| {
                    series
                        .iter()
                        .filter(|s| s.column_id == Some(c.id))
                        .map(|s| s.counts[n])
                        .sum()
                })
                .collect(),
        })
        .collect()
}

/// Statuses in history that no longer exist under their id (deleted, or
/// an imported copy with new ids) count as the current status of the same
/// name, else the first current status of the same category.
pub async fn cfd(
    db: &PgPool,
    people: People<'_>,
    user_id: Uuid,
    board: &Board,
    range: &Range,
    tz: Tz,
) -> ApiResult<Cfd> {
    let (from, to) = range.resolve(30, tz)?;
    let (oql, _) = super::filter::oql_ids(db, people, user_id, board).await?;
    let mut conn = db.acquire().await?;
    let ids = board_issue_ids(&mut conn, board, oql).await?;
    let issues = load(&mut conn, &ids).await?;
    let days = dates(from, to);
    // Every current status has a series (zeros included), so charts keep a
    // stable set of bands; statuses deleted since then come from history.
    let current: Vec<(Uuid, String, StatusCategory, i32)> =
        sqlx::query_as("SELECT id, name, category, position FROM statuses WHERE project_id = $1")
            .bind(board.project_id)
            .fetch_all(&mut *conn)
            .await?;
    let mut series: Vec<FlowSeries> = Vec::new();
    let mut index: HashMap<(Option<Uuid>, String), usize> = HashMap::new();
    let mut series_of = |id: Option<Uuid>, name: &str, category: Option<StatusCategory>| {
        let key = (
            id,
            if id.is_some() {
                String::new()
            } else {
                name.to_owned()
            },
        );
        *index.entry(key).or_insert_with(|| {
            series.push(FlowSeries {
                id,
                name: name.to_owned(),
                category,
                column_id: id.and_then(|id| board.column_of(id)).map(|c| c.id),
                counts: vec![0; days.len()],
            });
            series.len() - 1
        })
    };
    for (id, name, category, _) in &current {
        series_of(Some(*id), name, Some(*category));
    }
    let canonical = |s: &StatusVal| -> (Option<Uuid>, String, Option<StatusCategory>) {
        let found = current
            .iter()
            .find(|c| Some(c.0) == s.id)
            .or_else(|| current.iter().find(|c| c.1.eq_ignore_ascii_case(&s.name)))
            .or_else(|| {
                current
                    .iter()
                    .filter(|c| Some(c.2) == s.category)
                    .min_by_key(|c| c.3)
            });
        found.map_or_else(
            || (s.id, s.name.clone(), s.category),
            |c| (Some(c.0), c.1.clone(), Some(c.2)),
        )
    };
    let mut cells: Vec<(usize, usize)> = Vec::new();
    for (n, d) in days.iter().enumerate() {
        let t = end_of_day(*d, tz);
        for i in issues.values().filter(|i| i.created_at <= t) {
            let (id, name, category) = canonical(i.status.at(t));
            cells.push((series_of(id, &name, category), n));
        }
    }
    for (k, n) in cells {
        series[k].counts[n] += 1;
    }
    let order = |s: &FlowSeries| {
        let col = board
            .columns
            .iter()
            .position(|c| Some(c.id) == s.column_id)
            .unwrap_or(usize::MAX);
        let within =
            s.id.and_then(|id| {
                board
                    .column_of(id)
                    .and_then(|c| c.status_ids.iter().position(|x| *x == id))
            })
            .unwrap_or(0);
        let pos = current
            .iter()
            .find(|n| Some(n.0) == s.id)
            .map_or(i32::MAX, |n| n.3);
        (col, within, pos, s.name.clone())
    };
    series.sort_by_key(order);
    let columns = column_flows(board, &series, days.len());
    Ok(Cfd {
        time_zone: tz.name().to_owned(),
        dates: days,
        statuses: series,
        columns,
    })
}

// -------------------------------------------------------------- cycle time

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Percentiles {
    pub count: usize,
    /// Hours. Nearest-rank percentiles; `null` without data.
    pub p50: Option<f64>,
    pub p75: Option<f64>,
    pub p85: Option<f64>,
    pub p95: Option<f64>,
    pub mean: Option<f64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CyclePoint {
    pub id: Uuid,
    pub done_at: DateTime<Utc>,
    pub lead_hours: f64,
    /// `null` when the issue never was in progress (e.g. straight from
    /// To Do to Done): it has no cycle time and is left out of `cycle_time`.
    pub cycle_hours: Option<f64>,
}

/// Lead time (created → done) and cycle time (work started → done) of the
/// issues finished in the range. Work starts when an issue first enters an
/// `in_progress` status (at creation if it was created in one); done is the
/// last move into `done`. Issues never in progress have no cycle time.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CycleTime {
    pub time_zone: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub lead_time: Percentiles,
    pub cycle_time: Percentiles,
    /// One point per issue, by `done_at` (for a scatter chart): the most
    /// recent [`MAX_SCATTER`] when more finished (percentiles use all).
    pub issues: Vec<CyclePoint>,
    /// Issues finished in the range (may exceed `issues.len()`).
    pub issue_count: usize,
}

/// Nearest-rank percentile of sorted values.
pub fn percentile(sorted: &[f64], p: u32) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let n = sorted.len();
    let rank = (u64::from(p) * n as u64).div_ceil(100).max(1);
    let idx = usize::try_from(rank).unwrap_or(n).min(n) - 1;
    Some(round2(sorted[idx]))
}

fn percentiles(mut v: Vec<f64>) -> Percentiles {
    v.sort_by(f64::total_cmp);
    #[allow(clippy::cast_precision_loss)]
    let mean = (!v.is_empty()).then(|| round2(v.iter().sum::<f64>() / v.len() as f64));
    Percentiles {
        count: v.len(),
        p50: percentile(&v, 50),
        p75: percentile(&v, 75),
        p85: percentile(&v, 85),
        p95: percentile(&v, 95),
        mean,
    }
}

#[allow(clippy::cast_precision_loss)]
fn hours(d: TimeDelta) -> f64 {
    round2(d.num_seconds() as f64 / 3600.0)
}

/// `(done_at, started_at)` of a finished issue (no start if it was never in
/// progress), or `None` if it is not done.
fn finished(i: &IssueTimes) -> Option<(DateTime<Utc>, Option<DateTime<Utc>>)> {
    let now = i.status.changes.last().map_or(&i.status.initial, |c| &c.1);
    if !now.done() {
        return None;
    }
    let mut prev = &i.status.initial;
    let mut done_at = None;
    let in_progress = |s: &StatusVal| s.category == Some(StatusCategory::InProgress);
    let mut started = in_progress(prev).then_some(i.created_at);
    for (at, s) in &i.status.changes {
        if s.done() && !prev.done() {
            done_at = Some(*at);
        }
        if started.is_none() && in_progress(s) {
            started = Some(*at);
        }
        prev = s;
    }
    let done_at = done_at.or(i.resolved_at).unwrap_or(i.created_at);
    Some((done_at, started.map(|s| s.min(done_at))))
}

pub async fn cycle_time(
    db: &PgPool,
    people: People<'_>,
    user_id: Uuid,
    board: &Board,
    range: &Range,
    tz: Tz,
) -> ApiResult<CycleTime> {
    let (from, to) = range.resolve(90, tz)?;
    let (oql, _) = super::filter::oql_ids(db, people, user_id, board).await?;
    let mut conn = db.acquire().await?;
    let ids = board_issue_ids(&mut conn, board, oql).await?;
    let issues = load(&mut conn, &ids).await?;
    let lo = start_of_day(from, tz);
    let hi = end_of_day(to, tz);
    let mut points: Vec<CyclePoint> = issues
        .iter()
        .filter_map(|(id, i)| {
            let (done_at, started) = finished(i)?;
            (done_at >= lo && done_at <= hi).then(|| CyclePoint {
                id: *id,
                done_at,
                lead_hours: hours(done_at - i.created_at),
                cycle_hours: started.map(|s| hours(done_at - s)),
            })
        })
        .collect();
    points.sort_by_key(|p| (p.done_at, p.id));
    let lead_time = percentiles(points.iter().map(|p| p.lead_hours).collect());
    let cycle_time = percentiles(points.iter().filter_map(|p| p.cycle_hours).collect());
    let issue_count = points.len();
    let points = points.split_off(issue_count.saturating_sub(MAX_SCATTER));
    Ok(CycleTime {
        time_zone: tz.name().to_owned(),
        from,
        to,
        lead_time,
        cycle_time,
        issues: points,
        issue_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(category: StatusCategory) -> StatusVal {
        StatusVal {
            id: None,
            name: format!("{category:?}"),
            category: Some(category),
        }
    }

    fn issue(initial: StatusCategory, changes: &[(i64, StatusCategory)]) -> IssueTimes {
        let t0 = DateTime::<Utc>::from_timestamp(1_767_225_600, 0).unwrap();
        IssueTimes {
            created_at: t0,
            resolved_at: None,
            status: Timeline {
                initial: status(initial),
                changes: changes
                    .iter()
                    .map(|(h, c)| (t0 + Duration::hours(*h), status(*c)))
                    .collect(),
            },
            estimate: Timeline {
                initial: None,
                changes: vec![],
            },
            sprint: Timeline {
                initial: None,
                changes: vec![],
            },
        }
    }

    #[test]
    fn cycle_starts_when_work_starts() {
        use StatusCategory::{Done, InProgress, Todo};
        let t0 = DateTime::<Utc>::from_timestamp(1_767_225_600, 0).unwrap();
        let h = |n| t0 + Duration::hours(n);
        // To Do → In Progress at 10h → Done at 40h: 30 hours of work.
        assert_eq!(
            finished(&issue(Todo, &[(10, InProgress), (40, Done)])),
            Some((h(40), Some(h(10))))
        );
        // Straight from To Do to Done: never in progress, no cycle time.
        assert_eq!(finished(&issue(Todo, &[(40, Done)])), Some((h(40), None)));
        // Created in progress: work started at creation.
        assert_eq!(
            finished(&issue(InProgress, &[(40, Done)])),
            Some((h(40), Some(h(0))))
        );
        // Not done: not finished.
        assert_eq!(finished(&issue(Todo, &[(10, InProgress)])), None);
    }

    #[test]
    fn nearest_rank_percentiles() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(percentile(&v, 50), Some(5.0));
        assert_eq!(percentile(&v, 75), Some(8.0));
        assert_eq!(percentile(&v, 85), Some(9.0));
        assert_eq!(percentile(&v, 95), Some(10.0));
        assert_eq!(percentile(&[4.0], 50), Some(4.0));
        assert_eq!(percentile(&[], 50), None);
    }

    #[test]
    fn timelines_use_old_value_before_first_change() {
        let t0 = Utc::now();
        let tl = Timeline {
            initial: 1,
            changes: vec![(t0, 2), (t0 + TimeDelta::hours(1), 3)],
        };
        assert_eq!(*tl.at(t0 - TimeDelta::seconds(1)), 1);
        assert_eq!(*tl.at(t0), 2);
        assert_eq!(*tl.at(t0 + TimeDelta::hours(2)), 3);
    }
}
