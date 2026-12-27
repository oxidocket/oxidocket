// SPDX-License-Identifier: MPL-2.0

//! Export and import primitives for boards and sprints, mirroring
//! `work::import`: records are serialised as they are stored (ids, versions,
//! timestamps, snapshots), so an export → import → export round trip is
//! identical. They publish no events and write no audit entries; the import
//! job announces its result once. Authorization is the caller's.
//!
//! For the portability feature:
//! 1. **Export:** [`export_project`] returns an [`AgileData`] (stable serde
//!    form, [`FORMAT_VERSION`]) for a project.
//! 2. **Import as is:** after the project's statuses, issue types, issues
//!    and history exist, call [`insert`].
//! 3. **Import as a copy** (ids regenerated): map the data with
//!    [`AgileData::remap`] using the same old → new id function used for
//!    projects, statuses, types, issues and users (unknown ids map to
//!    themselves), and, under a new project key, [`AgileData::rekey`] for
//!    OQL filters; then [`insert`], then [`remap_history`] for the copied
//!    issues, so `sprint` and `status` history values point at the new ids
//!    (burndown, velocity and CFD replay history by id).

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    boards::{BoardKind, Ordering, Swimlanes, WipEnforce},
    sprints::SprintState,
};
use crate::{
    auth::authz::ProjectRole,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pi::{self, Owner},
    work::{FieldErrors, rank},
};

/// Bump when the serialised shape changes incompatibly.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct BoardRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub kind: BoardKind,
    /// `agile::filter::BoardFilter` as JSON.
    pub filter: Option<Value>,
    pub filter_oql: Option<String>,
    pub swimlanes: Swimlanes,
    pub ordering: Ordering,
    pub allow_parallel_sprints: bool,
    pub hide_done_after_days: Option<i32>,
    pub sprint_manager_role: ProjectRole,
    pub sprint_seq: i32,
    pub version: i32,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ColumnRecord {
    pub id: Uuid,
    pub board_id: Uuid,
    pub name: String,
    pub position: i32,
    pub min_wip: Option<i32>,
    pub max_wip: Option<i32>,
    pub wip_enforce: WipEnforce,
    /// In column order.
    pub status_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct BoardRankRecord {
    pub board_id: Uuid,
    pub issue_id: Uuid,
    pub rank: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct SprintRecord {
    pub id: Uuid,
    pub board_id: Uuid,
    pub project_id: Uuid,
    pub number: i32,
    pub name: String,
    pub goal: String,
    pub state: SprintState,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub committed_count: Option<i32>,
    pub committed_points: Option<f64>,
    pub completed_count: Option<i32>,
    pub completed_points: Option<f64>,
    pub incomplete_count: Option<i32>,
    pub incomplete_points: Option<f64>,
    /// `{completed: [issue id], incomplete: [issue id], moved_to: sprint id | null}`.
    pub snapshot: Option<Value>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Membership of an open sprint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct SprintIssueRecord {
    pub issue_id: Uuid,
    pub sprint_id: Uuid,
    pub project_id: Uuid,
    pub added_at: DateTime<Utc>,
}

/// Everything agile about a set of projects, in a deterministic order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgileData {
    pub boards: Vec<BoardRecord>,
    pub columns: Vec<ColumnRecord>,
    pub board_ranks: Vec<BoardRankRecord>,
    pub sprints: Vec<SprintRecord>,
    pub sprint_issues: Vec<SprintIssueRecord>,
}

/// Read a project's boards and sprints.
pub async fn export_project(
    conn: &mut PgConnection,
    key: &SecretKey,
    project_id: Uuid,
) -> ApiResult<AgileData> {
    let mut boards: Vec<BoardRecord> = sqlx::query_as(
        "SELECT id, project_id, name, kind, filter, filter_oql, swimlanes, ordering,
                allow_parallel_sprints, hide_done_after_days, sprint_manager_role, sprint_seq,
                version, created_by, created_at, updated_at
           FROM boards WHERE project_id = $1 ORDER BY created_at, id",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let columns: Vec<ColumnRecord> = sqlx::query_as(
        "SELECT c.id, c.board_id, c.name, c.position, c.min_wip, c.max_wip, c.wip_enforce,
                COALESCE(array_agg(m.status_id ORDER BY m.position, m.status_id)
                         FILTER (WHERE m.status_id IS NOT NULL), '{}') AS status_ids
           FROM board_columns c
           JOIN boards b ON b.id = c.board_id
      LEFT JOIN board_column_statuses m ON m.board_id = c.board_id AND m.column_id = c.id
          WHERE b.project_id = $1
       GROUP BY c.id, b.created_at ORDER BY b.created_at, c.board_id, c.position",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let board_ranks: Vec<BoardRankRecord> = sqlx::query_as(
        "SELECT r.board_id, r.issue_id, r.rank FROM board_ranks r
           JOIN boards b ON b.id = r.board_id
          WHERE b.project_id = $1 ORDER BY b.created_at, r.board_id, r.rank",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut sprints: Vec<SprintRecord> = sqlx::query_as(
        "SELECT id, board_id, project_id, number, name, goal, state, start_date, end_date,
                started_at, completed_at, committed_count, committed_points, completed_count,
                completed_points, incomplete_count, incomplete_points, snapshot, created_by,
                created_at, updated_at
           FROM sprints WHERE project_id = $1 ORDER BY board_id, number",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let sprint_issues: Vec<SprintIssueRecord> = sqlx::query_as(
        "SELECT issue_id, sprint_id, project_id, added_at FROM sprint_issues
          WHERE project_id = $1 ORDER BY sprint_id, issue_id",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    // The archive carries the text as written (see `crate::pi`).
    let mut batch = pi::Batch::new();
    for b in &mut boards {
        batch.opt(Owner::new("boards", b.id, "filter_oql"), &mut b.filter_oql);
    }
    for s in &mut sprints {
        batch.text(Owner::new("sprints", s.id, "goal"), &mut s.goal);
    }
    batch.resolve(conn, key).await?;
    Ok(AgileData {
        boards,
        columns,
        board_ranks,
        sprints,
        sprint_issues,
    })
}

/// Map every id inside a JSON value: strings that are UUIDs, recursively.
fn remap_json(v: &Value, f: &dyn Fn(Uuid) -> Uuid) -> Value {
    match v {
        Value::String(s) => {
            Uuid::try_parse(s).map_or_else(|_| v.clone(), |id| Value::String(f(id).to_string()))
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| remap_json(x, f)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), remap_json(x, f)))
                .collect(),
        ),
        other => other.clone(),
    }
}

impl AgileData {
    /// The same data with every id (boards, columns, sprints, projects,
    /// statuses, issues, users, and the ids inside filters and snapshots)
    /// passed through `f`. `f` returns unknown ids unchanged.
    #[must_use]
    pub fn remap(&self, f: &dyn Fn(Uuid) -> Uuid) -> Self {
        let opt = |id: Option<Uuid>| id.map(f);
        Self {
            boards: self
                .boards
                .iter()
                .map(|b| BoardRecord {
                    id: f(b.id),
                    project_id: f(b.project_id),
                    filter: b.filter.as_ref().map(|x| remap_json(x, f)),
                    created_by: opt(b.created_by),
                    ..b.clone()
                })
                .collect(),
            columns: self
                .columns
                .iter()
                .map(|c| ColumnRecord {
                    id: f(c.id),
                    board_id: f(c.board_id),
                    status_ids: c.status_ids.iter().map(|s| f(*s)).collect(),
                    ..c.clone()
                })
                .collect(),
            board_ranks: self
                .board_ranks
                .iter()
                .map(|r| BoardRankRecord {
                    board_id: f(r.board_id),
                    issue_id: f(r.issue_id),
                    ..r.clone()
                })
                .collect(),
            sprints: self
                .sprints
                .iter()
                .map(|s| SprintRecord {
                    id: f(s.id),
                    board_id: f(s.board_id),
                    project_id: f(s.project_id),
                    snapshot: s.snapshot.as_ref().map(|x| remap_json(x, f)),
                    created_by: opt(s.created_by),
                    ..s.clone()
                })
                .collect(),
            sprint_issues: self
                .sprint_issues
                .iter()
                .map(|m| SprintIssueRecord {
                    issue_id: f(m.issue_id),
                    sprint_id: f(m.sprint_id),
                    project_id: f(m.project_id),
                    ..m.clone()
                })
                .collect(),
        }
    }
}

/// Replace whole-word occurrences of `old` with `new` (case-insensitive):
/// `OLD`, `old-12` and `project = OLD` change; `OLDER` and `XOLD` do not.
fn replace_word(text: &str, old: &str, new: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let (lower, needle) = (text.to_ascii_lowercase(), old.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find(&needle) {
        let start = i + pos;
        let end = start + needle.len();
        let before_ok = !text[..start].chars().next_back().is_some_and(word);
        let after_ok = !text[end..].chars().next().is_some_and(word);
        out.push_str(&text[i..start]);
        out.push_str(if before_ok && after_ok {
            new
        } else {
            &text[start..end]
        });
        i = end;
    }
    out.push_str(&text[i..]);
    out
}

impl AgileData {
    /// Rewrite a project key inside OQL board filters (when a copy is
    /// imported under another key): a textual, whole-word replacement, so
    /// `project = OLD` and issue keys such as `OLD-12` follow. Structured
    /// filters hold ids and are handled by [`AgileData::remap`].
    pub fn rekey(&mut self, old_key: &str, new_key: &str) {
        for b in &mut self.boards {
            if let Some(q) = &b.filter_oql {
                b.filter_oql = Some(replace_word(q, old_key, new_key));
            }
        }
    }
}

fn exists(what: String) -> impl FnOnce(sqlx::Error) -> ApiError {
    move |e| match ApiError::from(e) {
        ApiError::Conflict(_) => ApiError::conflict(format!("{what} already exists")),
        other => other,
    }
}

fn validate(data: &AgileData) -> ApiResult<()> {
    let mut errors = FieldErrors::default();
    for b in &data.boards {
        errors.text("boards.name", &b.name, 1, 80);
    }
    for c in &data.columns {
        errors.text("columns.name", &c.name, 1, 60);
    }
    for s in &data.sprints {
        errors.text("sprints.name", &s.name, 1, 80);
        errors.text("sprints.goal", &s.goal, 0, 2000);
    }
    if data.board_ranks.iter().any(|r| !rank::is_valid(&r.rank)) {
        errors.add("board_ranks.rank", "must be a 12-character rank");
    }
    errors.finish()
}

async fn insert_columns(conn: &mut PgConnection, data: &AgileData) -> ApiResult<()> {
    let project_of: HashMap<Uuid, Uuid> =
        data.boards.iter().map(|b| (b.id, b.project_id)).collect();
    for c in &data.columns {
        sqlx::query(
            "INSERT INTO board_columns (id, board_id, name, position, min_wip, max_wip, wip_enforce)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(c.id)
        .bind(c.board_id)
        .bind(&c.name)
        .bind(c.position)
        .bind(c.min_wip)
        .bind(c.max_wip)
        .bind(c.wip_enforce)
        .execute(&mut *conn)
        .await
        .map_err(exists(format!("column {}", c.id)))?;
        let project_id = project_of
            .get(&c.board_id)
            .copied()
            .ok_or_else(|| ApiError::bad_request("a column refers to a board not in the data"))?;
        let positions: Vec<i32> = (0..).take(c.status_ids.len()).collect();
        sqlx::query(
            "INSERT INTO board_column_statuses (board_id, column_id, project_id, status_id, position)
             SELECT $1, $2, $3, x.status_id, x.position
               FROM unnest($4::uuid[], $5::int[]) AS x(status_id, position)",
        )
        .bind(c.board_id)
        .bind(c.id)
        .bind(project_id)
        .bind(&c.status_ids)
        .bind(&positions)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Insert boards, columns, board ranks, sprints and open-sprint membership
/// exactly as given. The projects, statuses, issues and users they refer to
/// must exist; a reference that does not is a 400, a duplicate id a 409.
#[allow(clippy::too_many_lines)]
pub async fn insert(conn: &mut PgConnection, key: &SecretKey, data: &AgileData) -> ApiResult<()> {
    validate(data)?;
    for b in &data.boards {
        let mut oql = b.filter_oql.clone();
        if let Some(q) = &mut oql {
            pi::tokenise_in_place(
                conn,
                key,
                &Owner::new("boards", b.id, "filter_oql"),
                pi::Scope::Project(b.project_id),
                pi::Mode::New,
                &mut [q],
            )
            .await?;
        }
        sqlx::query(
            "INSERT INTO boards (id, project_id, name, kind, filter, filter_oql, swimlanes,
                                 ordering, allow_parallel_sprints, hide_done_after_days,
                                 sprint_manager_role, sprint_seq, version, created_by,
                                 created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        )
        .bind(b.id)
        .bind(b.project_id)
        .bind(&b.name)
        .bind(b.kind)
        .bind(&b.filter)
        .bind(&oql)
        .bind(b.swimlanes)
        .bind(b.ordering)
        .bind(b.allow_parallel_sprints)
        .bind(b.hide_done_after_days)
        .bind(b.sprint_manager_role)
        .bind(b.sprint_seq)
        .bind(b.version)
        .bind(b.created_by)
        .bind(b.created_at)
        .bind(b.updated_at)
        .execute(&mut *conn)
        .await
        .map_err(exists(format!("board {}", b.id)))?;
    }
    insert_columns(conn, data).await?;
    let (rb, (ri, rr)): (Vec<Uuid>, (Vec<Uuid>, Vec<String>)) = data
        .board_ranks
        .iter()
        .map(|r| (r.board_id, (r.issue_id, r.rank.clone())))
        .unzip();
    sqlx::query(
        "INSERT INTO board_ranks (board_id, issue_id, rank)
         SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::text[])",
    )
    .bind(&rb)
    .bind(&ri)
    .bind(&rr)
    .execute(&mut *conn)
    .await?;
    for s in &data.sprints {
        let goal = pi::tokenise(
            conn,
            key,
            &Owner::new("sprints", s.id, "goal"),
            pi::Scope::Project(s.project_id),
            pi::Mode::New,
            &s.goal,
        )
        .await?;
        sqlx::query(
            "INSERT INTO sprints (id, board_id, project_id, number, name, goal, state, start_date,
                                  end_date, started_at, completed_at, committed_count,
                                  committed_points, completed_count, completed_points,
                                  incomplete_count, incomplete_points, snapshot, created_by,
                                  created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                     $18, $19, $20, $21)",
        )
        .bind(s.id)
        .bind(s.board_id)
        .bind(s.project_id)
        .bind(s.number)
        .bind(&s.name)
        .bind(&goal)
        .bind(s.state)
        .bind(s.start_date)
        .bind(s.end_date)
        .bind(s.started_at)
        .bind(s.completed_at)
        .bind(s.committed_count)
        .bind(s.committed_points)
        .bind(s.completed_count)
        .bind(s.completed_points)
        .bind(s.incomplete_count)
        .bind(s.incomplete_points)
        .bind(&s.snapshot)
        .bind(s.created_by)
        .bind(s.created_at)
        .bind(s.updated_at)
        .execute(&mut *conn)
        .await
        .map_err(exists(format!("sprint {}", s.id)))?;
    }
    for m in &data.sprint_issues {
        sqlx::query(
            "INSERT INTO sprint_issues (issue_id, sprint_id, project_id, added_at)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(m.issue_id)
        .bind(m.sprint_id)
        .bind(m.project_id)
        .bind(m.added_at)
        .execute(&mut *conn)
        .await
        .map_err(exists(format!("sprint membership of issue {}", m.issue_id)))?;
    }
    Ok(())
}

/// Rewrite the ids inside `sprint` and `status` history values of `issue_ids`
/// (after a copy regenerated sprint and status ids). Returns the number of
/// history rows changed.
pub async fn remap_history(
    conn: &mut PgConnection,
    issue_ids: &[Uuid],
    f: &(dyn Fn(Uuid) -> Uuid + Sync),
) -> ApiResult<u64> {
    let rows: Vec<(i64, Option<Value>, Option<Value>)> = sqlx::query_as(
        "SELECT id, old_value, new_value FROM issue_history
          WHERE issue_id = ANY($1) AND field IN ('sprint', 'status')",
    )
    .persistent(false)
    .bind(issue_ids)
    .fetch_all(&mut *conn)
    .await?;
    let id_of = |v: &Option<Value>| -> Option<Value> {
        let v = v.as_ref()?;
        let id = Uuid::try_parse(v.get("id")?.as_str()?).ok()?;
        let mapped = f(id);
        (mapped != id).then(|| {
            let mut v = v.clone();
            v["id"] = Value::String(mapped.to_string());
            v
        })
    };
    let mut changed = 0;
    for (id, old, new) in rows {
        let (o, n) = (id_of(&old), id_of(&new));
        if o.is_none() && n.is_none() {
            continue;
        }
        sqlx::query("UPDATE issue_history SET old_value = $2, new_value = $3 WHERE id = $1")
            .bind(id)
            .bind(o.or(old))
            .bind(n.or(new))
            .execute(&mut *conn)
            .await?;
        changed += 1;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rekeys_whole_words_only() {
        assert_eq!(
            replace_word("project = ABC AND key = abc-12 OR x ~ ABCD", "ABC", "XYZ"),
            "project = XYZ AND key = XYZ-12 OR x ~ ABCD"
        );
        assert_eq!(
            replace_word("summary ~ \"MYABC\"", "ABC", "XYZ"),
            "summary ~ \"MYABC\""
        );
        assert_eq!(replace_word("", "ABC", "XYZ"), "");
    }

    #[test]
    fn remaps_ids_inside_json() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let v =
            json!({ "completed": [a.to_string()], "moved_to": a.to_string(), "n": 3, "x": "text" });
        let out = remap_json(&v, &|id| if id == a { b } else { id });
        assert_eq!(out["completed"][0], b.to_string());
        assert_eq!(out["moved_to"], b.to_string());
        assert_eq!(out["n"], 3);
        assert_eq!(out["x"], "text");
    }
}
