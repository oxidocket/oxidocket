//! Reports, derived from `issue_history` (so they are right after an
//! import): sprint burndown/burnup, velocity, cumulative flow and cycle/lead
//! time. Every report returns chart-ready series.
//!
//! The engine replays field timelines: the value of a field at time `t` is
//! the `new_value` of its last change at or before `t`, or, before the first
//! change, that change's `old_value` (else the current value). Days are UTC.
//! "Done" means a status in the `done` category, as it was at the time.

use std::collections::HashMap;

use chrono::{DateTime, Duration, NaiveDate, TimeDelta, Utc};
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
    work::statuses::StatusCategory,
};

pub const MAX_DAYS: i64 = 366;
pub const MAX_VELOCITY_SPRINTS: u32 = 50;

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

fn end_of_day(d: NaiveDate) -> DateTime<Utc> {
    (d + Duration::days(1))
        .and_hms_opt(0, 0, 0)
        .map_or_else(Utc::now, |t| t.and_utc())
        - TimeDelta::microseconds(1)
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

/// Every issue that was ever in the sprint.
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
    /// `null` for days that have not happened yet.
    pub scope: Option<f64>,
    pub completed: Option<f64>,
    pub remaining: Option<f64>,
    /// Ideal remaining work: a straight line from `committed` to 0.
    pub ideal: f64,
}

/// Burndown (`remaining` vs `ideal`) and burnup (`scope` vs `completed`)
/// series of a sprint, one point per day (values at the end of the UTC day).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SprintChart {
    pub sprint_id: Uuid,
    pub unit: Unit,
    /// Scope when the sprint started.
    pub committed: f64,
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

pub async fn sprint_chart(
    conn: &mut PgConnection,
    sprint: &Sprint,
    unit: Unit,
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
    let (committed, _) = pick(unit, &sprint_at(&issues, sprint.id, started));
    let (scope, completed) = pick(unit, &sprint_at(&issues, sprint.id, cutoff));
    let days = dates(start, end.max(start));
    let span = (end - start).num_days().max(1);
    let points = days
        .iter()
        .map(|d| {
            #[allow(clippy::cast_precision_loss)]
            let ideal = round2(committed * ((end - *d).num_days().max(0) as f64) / span as f64);
            let eod = end_of_day(*d);
            // Days that have not begun (before completion, or now) have no values yet.
            if eod - TimeDelta::days(1) >= cutoff {
                return BurnPoint {
                    date: *d,
                    scope: None,
                    completed: None,
                    remaining: None,
                    ideal,
                };
            }
            let (s, c) = pick(
                unit,
                &sprint_at(&issues, sprint.id, eod.min(cutoff).max(started)),
            );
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
        committed,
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
    let mut closed: Vec<Sprint> = sprints::list(conn, board.id)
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

/// Date range of a board report (inclusive, UTC days).
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Range {
    /// First day (default: `to` minus 29 days for flow, 89 for cycle time).
    pub from: Option<NaiveDate>,
    /// Last day (default: today).
    pub to: Option<NaiveDate>,
}

impl Range {
    fn resolve(&self, default_days: i64) -> ApiResult<(NaiveDate, NaiveDate)> {
        let to = self.to.unwrap_or_else(|| Utc::now().date_naive());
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
    pub dates: Vec<NaiveDate>,
    /// Ordered by board column, then unmapped statuses.
    pub statuses: Vec<FlowSeries>,
    pub columns: Vec<ColumnFlow>,
}

pub async fn cfd(db: &PgPool, user_id: Uuid, board: &Board, range: &Range) -> ApiResult<Cfd> {
    let (from, to) = range.resolve(30)?;
    let (oql, _) = super::filter::oql_ids(db, user_id, board).await?;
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
    let mut cells: Vec<(usize, usize)> = Vec::new();
    for (n, d) in days.iter().enumerate() {
        let t = end_of_day(*d);
        for i in issues.values().filter(|i| i.created_at <= t) {
            let s = i.status.at(t);
            cells.push((series_of(s.id, &s.name, s.category), n));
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
    let columns = board
        .columns
        .iter()
        .map(|c| ColumnFlow {
            id: c.id,
            name: c.name.clone(),
            counts: (0..days.len())
                .map(|n| {
                    series
                        .iter()
                        .filter(|s| s.column_id == Some(c.id))
                        .map(|s| s.counts[n])
                        .sum()
                })
                .collect(),
        })
        .collect();
    Ok(Cfd {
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
    pub cycle_hours: f64,
}

/// Lead time (created → done) and cycle time (work started → done) of the
/// issues finished in the range. Work starts when an issue first leaves the
/// `todo` category; done is the last move into `done`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CycleTime {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub lead_time: Percentiles,
    pub cycle_time: Percentiles,
    /// One point per issue, by `done_at` (for a scatter chart).
    pub issues: Vec<CyclePoint>,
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

/// `(done_at, started_at)` of a finished issue, or `None` if it is not done.
fn finished(i: &IssueTimes) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let now = i.status.changes.last().map_or(&i.status.initial, |c| &c.1);
    if !now.done() {
        return None;
    }
    let mut prev = &i.status.initial;
    let mut done_at = None;
    let mut started = (prev.category != Some(StatusCategory::Todo)).then_some(i.created_at);
    for (at, s) in &i.status.changes {
        if s.done() && !prev.done() {
            done_at = Some(*at);
        }
        if started.is_none() && s.category != Some(StatusCategory::Todo) {
            started = Some(*at);
        }
        prev = s;
    }
    let done_at = done_at.or(i.resolved_at).unwrap_or(i.created_at);
    Some((done_at, started.unwrap_or(done_at).min(done_at)))
}

pub async fn cycle_time(
    db: &PgPool,
    user_id: Uuid,
    board: &Board,
    range: &Range,
) -> ApiResult<CycleTime> {
    let (from, to) = range.resolve(90)?;
    let (oql, _) = super::filter::oql_ids(db, user_id, board).await?;
    let mut conn = db.acquire().await?;
    let ids = board_issue_ids(&mut conn, board, oql).await?;
    let issues = load(&mut conn, &ids).await?;
    let lo = end_of_day(from) - TimeDelta::days(1) + TimeDelta::microseconds(1);
    let hi = end_of_day(to);
    let mut points: Vec<CyclePoint> = issues
        .iter()
        .filter_map(|(id, i)| {
            let (done_at, started) = finished(i)?;
            (done_at >= lo && done_at <= hi).then(|| CyclePoint {
                id: *id,
                done_at,
                lead_hours: hours(done_at - i.created_at),
                cycle_hours: hours(done_at - started),
            })
        })
        .collect();
    points.sort_by_key(|p| (p.done_at, p.id));
    Ok(CycleTime {
        from,
        to,
        lead_time: percentiles(points.iter().map(|p| p.lead_hours).collect()),
        cycle_time: percentiles(points.iter().map(|p| p.cycle_hours).collect()),
        issues: points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
