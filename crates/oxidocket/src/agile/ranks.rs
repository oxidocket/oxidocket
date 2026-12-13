// SPDX-License-Identifier: MPL-2.0

//! Per-board card order (`board_ranks`), for boards with `ordering: board`.
//! Reuses `work::rank` (same format, same local respacing) through
//! [`BoardRanks`], a [`rank::RankStore`] over one board's rows.
//!
//! Issues created after a board opted in have no row yet: they sort after
//! every ranked card, in project order, and [`materialize`] appends rows for
//! them (in that same order) before any board reordering, so the visible
//! order never jumps.

use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::publish;
use crate::{coord::events::Events, error::ApiResult, work::rank};

/// One board's ranks. Use inside a transaction holding the project lock.
pub struct BoardRanks<'c> {
    pub conn: &'c mut PgConnection,
    pub board_id: Uuid,
}

fn limit(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

impl rank::RankStore for BoardRanks<'_> {
    type Id = Uuid;

    async fn rank_of(&mut self, id: Uuid) -> ApiResult<Option<String>> {
        Ok(
            sqlx::query_scalar(
                "SELECT rank FROM board_ranks WHERE board_id = $1 AND issue_id = $2",
            )
            .bind(self.board_id)
            .bind(id)
            .fetch_optional(&mut *self.conn)
            .await?,
        )
    }

    async fn below(
        &mut self,
        rank: &str,
        exclude: Uuid,
        n: usize,
    ) -> ApiResult<Vec<(Uuid, String)>> {
        Ok(sqlx::query_as(
            "SELECT issue_id, rank FROM board_ranks
              WHERE board_id = $1 AND rank < $2 AND issue_id <> $3
              ORDER BY rank DESC LIMIT $4",
        )
        .bind(self.board_id)
        .bind(rank)
        .bind(exclude)
        .bind(limit(n))
        .fetch_all(&mut *self.conn)
        .await?)
    }

    async fn above(
        &mut self,
        rank: &str,
        exclude: Uuid,
        n: usize,
    ) -> ApiResult<Vec<(Uuid, String)>> {
        Ok(sqlx::query_as(
            "SELECT issue_id, rank FROM board_ranks
              WHERE board_id = $1 AND rank > $2 AND issue_id <> $3
              ORDER BY rank LIMIT $4",
        )
        .bind(self.board_id)
        .bind(rank)
        .bind(exclude)
        .bind(limit(n))
        .fetch_all(&mut *self.conn)
        .await?)
    }

    async fn write(&mut self, ranks: &[(Uuid, String)]) -> ApiResult<()> {
        let (ids, values): (Vec<Uuid>, Vec<String>) = ranks.iter().cloned().unzip();
        if ranks.len() > 1 {
            sqlx::query("SET CONSTRAINTS board_ranks_rank_key DEFERRED")
                .execute(&mut *self.conn)
                .await?;
        }
        sqlx::query(
            "INSERT INTO board_ranks (board_id, issue_id, rank)
             SELECT $1, x.id, x.rank FROM unnest($2::uuid[], $3::text[]) AS x(id, rank)
             ON CONFLICT (board_id, issue_id) DO UPDATE SET rank = EXCLUDED.rank",
        )
        .bind(self.board_id)
        .bind(&ids)
        .bind(&values)
        .execute(&mut *self.conn)
        .await?;
        if ranks.len() > 1 {
            sqlx::query("SET CONSTRAINTS board_ranks_rank_key IMMEDIATE")
                .execute(&mut *self.conn)
                .await?;
        }
        Ok(())
    }
}

/// `n` ranks after `last`, appended one step apart when there is room, else
/// spread over the remaining space; `None` if even that is full.
fn append_ranks(last: Option<&str>, n: usize) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::with_capacity(n);
    for _ in 0..n {
        match rank::between(out.last().map(String::as_str).or(last), None) {
            Some(r) => out.push(r),
            None => return rank::spread_between(last, None, n),
        }
    }
    Some(out)
}

/// Give every project issue without a rank on this board one, after all
/// ranked cards, in project order. A board with no rows starts from a copy
/// of the project order. Returns the number of rows added.
pub async fn materialize(
    conn: &mut PgConnection,
    board_id: Uuid,
    project_id: Uuid,
) -> ApiResult<usize> {
    let missing: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT i.id, i.rank FROM issues i
          WHERE i.project_id = $1
            AND NOT EXISTS (SELECT 1 FROM board_ranks br
                             WHERE br.board_id = $2 AND br.issue_id = i.id)
          ORDER BY i.rank, i.id",
    )
    .bind(project_id)
    .bind(board_id)
    .fetch_all(&mut *conn)
    .await?;
    if missing.is_empty() {
        return Ok(0);
    }
    let last: Option<String> =
        sqlx::query_scalar("SELECT max(rank) FROM board_ranks WHERE board_id = $1")
            .bind(board_id)
            .fetch_one(&mut *conn)
            .await?;
    let rows: Vec<(Uuid, String)> = if last.is_none() {
        missing // project ranks are unique within the project
    } else if let Some(ranks) = append_ranks(last.as_deref(), missing.len()) {
        missing.into_iter().map(|(id, _)| id).zip(ranks).collect()
    } else {
        // The end of the rank space is full: renumber the whole board.
        let mut ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT issue_id FROM board_ranks WHERE board_id = $1 ORDER BY rank",
        )
        .bind(board_id)
        .fetch_all(&mut *conn)
        .await?;
        ids.extend(missing.into_iter().map(|(id, _)| id));
        let ranks = rank::spread(ids.len());
        ids.into_iter().zip(ranks).collect()
    };
    let n = rows.len();
    let mut store = BoardRanks {
        conn: &mut *conn,
        board_id,
    };
    // Always deferred: the renumbering branch may swap values.
    sqlx::query("SET CONSTRAINTS board_ranks_rank_key DEFERRED")
        .execute(&mut *store.conn)
        .await?;
    rank::RankStore::write(&mut store, &rows).await?;
    sqlx::query("SET CONSTRAINTS board_ranks_rank_key IMMEDIATE")
        .execute(&mut *conn)
        .await?;
    if n >= ANALYZE_AFTER_ROWS {
        // Don't leave the planner guessing until autovacuum gets round to it.
        sqlx::query("ANALYZE board_ranks")
            .execute(&mut *conn)
            .await?;
    }
    Ok(n)
}

/// Refresh `board_ranks` statistics after adding at least this many rows.
const ANALYZE_AFTER_ROWS: usize = 500;

/// `[{id, rank}]` for events.
pub fn rank_list(changes: &[(Uuid, String)], skip: Option<Uuid>) -> Vec<Value> {
    changes
        .iter()
        .filter(|(id, _)| Some(*id) != skip)
        .map(|(id, rank)| json!({ "id": id, "rank": rank }))
        .collect()
}

/// Announce board ranks that changed besides the moved card (a respaced
/// window). Large lists arrive with `data: null`: clients refetch the view.
pub async fn publish_reranked(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    board_id: Uuid,
    changes: &[(Uuid, String)],
    moved: Option<Uuid>,
) -> ApiResult<()> {
    let ranks = rank_list(changes, moved);
    if ranks.is_empty() {
        return Ok(());
    }
    publish(
        conn,
        events,
        project_id,
        "board.reranked",
        json!({ "board_id": board_id, "ranks": ranks }),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_in_order_or_spreads() {
        let r = append_ranks(Some(&rank::encode(10)), 3).unwrap();
        assert!(r.windows(2).all(|w| w[0] < w[1]));
        assert!(r[0] > rank::encode(10));
        let near_end = rank::encode(rank::SPACE - 5);
        let r = append_ranks(Some(&near_end), 3).unwrap();
        assert_eq!(r.len(), 3);
        assert!(r.iter().all(|x| *x > near_end));
        assert!(append_ranks(Some(&rank::encode(rank::SPACE - 2)), 3).is_none());
    }
}
