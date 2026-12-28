// SPDX-License-Identifier: MPL-2.0

//! Ranks for drag-and-drop ordering: fixed-width (12 characters), lowercase
//! base-36 strings. Because every rank has the same width and the digits are
//! in ASCII order, plain string comparison orders them (`COLLATE "C"` in
//! Postgres, `<` in JavaScript). Clients should treat ranks as opaque.
//!
//! * [`between`] picks a rank strictly between two neighbours. Appends
//!   advance by a fixed [`STEP`], so a list grows by about a billion appends
//!   before it runs out of room at the end.
//! * When a gap is exhausted, [`place`] respaces a small window around it
//!   (doubling the window until it has room), so a hot spot touches tens of
//!   rows rather than the whole list. In the worst case the window grows to
//!   the whole list, which is a full rebalance.
//!
//! Storage is abstracted by [`RankStore`], so other orderings (e.g. per-board
//! ranks) reuse the same algorithm with their own table.

use sqlx::{AssertSqlSafe, PgConnection};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};

/// Characters per rank.
pub const WIDTH: usize = 12;
/// Number of distinct ranks: 36^12.
pub const SPACE: u64 = 36u64.pow(12);
/// Gap left after the last rank when appending (and before the first when prepending).
pub const STEP: u64 = 1 << 32;
const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

pub fn encode(mut n: u64) -> String {
    debug_assert!(n < SPACE);
    let mut out = [b'0'; WIDTH];
    for slot in out.iter_mut().rev() {
        *slot = DIGITS[usize::try_from(n % 36).unwrap_or(0)];
        n /= 36;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn decode(s: &str) -> Option<u64> {
    if s.len() != WIDTH {
        return None;
    }
    s.bytes().try_fold(0u64, |acc, b| {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'z' => b - b'a' + 10,
            _ => return None,
        };
        Some(acc * 36 + u64::from(d))
    })
}

pub fn is_valid(s: &str) -> bool {
    decode(s).is_some()
}

/// A rank strictly between `lo` and `hi` (`None` = open end), or `None` when
/// they are adjacent and the list needs rebalancing. Invalid ranks count as
/// "no room" too, which also triggers a rebalance.
pub fn between(lo: Option<&str>, hi: Option<&str>) -> Option<String> {
    let lo: i128 = match lo {
        Some(s) => i128::from(decode(s)?),
        None => -1,
    };
    let hi: i128 = match hi {
        Some(s) => i128::from(decode(s)?),
        None => i128::from(SPACE),
    };
    let step = i128::from(STEP);
    let n = if lo < 0 && hi == i128::from(SPACE) {
        i128::from(SPACE / 2)
    } else if hi == i128::from(SPACE) && lo + step < hi {
        lo + step
    } else if lo < 0 && hi - step > lo {
        hi - step
    } else if hi - lo >= 2 {
        lo + (hi - lo) / 2
    } else {
        return None;
    };
    u64::try_from(n).ok().map(encode)
}

/// `n` evenly spaced ranks, in order.
pub fn spread(n: usize) -> Vec<String> {
    let count = u64::try_from(n).unwrap_or(u64::MAX - 1);
    let step = SPACE / (count + 1);
    (1..=count).map(|i| encode(i * step)).collect()
}

/// Ranks for `n` items after `last`, in order, or `None` if there is no room.
pub fn append(last: Option<&str>, n: usize) -> Option<Vec<String>> {
    let mut ranks: Vec<String> = Vec::with_capacity(n);
    for _ in 0..n {
        let rank = between(ranks.last().map(String::as_str).or(last), None)?;
        ranks.push(rank);
    }
    Some(ranks)
}

/// `n` evenly spaced ranks strictly between `lo` and `hi` (`None` = open
/// end), or `None` if there are not enough free ranks.
pub fn spread_between(lo: Option<&str>, hi: Option<&str>, n: usize) -> Option<Vec<String>> {
    let lo: i128 = match lo {
        Some(s) => i128::from(decode(s)?),
        None => -1,
    };
    let hi: i128 = match hi {
        Some(s) => i128::from(decode(s)?),
        None => i128::from(SPACE),
    };
    let n = i128::try_from(n).ok()?;
    if hi - lo - 1 < n {
        return None;
    }
    let step = (hi - lo) / (n + 1);
    (1..=n)
        .map(|i| u64::try_from(lo + i * step).ok().map(encode))
        .collect()
}

/// Where to put an item relative to another item of the same list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement<Id> {
    Before(Id),
    After(Id),
}

/// One ordered list of ranked items (a project's issues, a board column...).
/// Implementations run inside the caller's transaction and hold whatever lock
/// serialises rank changes in the list.
pub trait RankStore {
    type Id: Copy + PartialEq + Send;
    /// The item's current rank, or `None` if it is not in this list.
    fn rank_of(&mut self, id: Self::Id) -> impl Future<Output = ApiResult<Option<String>>> + Send;
    /// Up to `limit` items ranked below `rank`, nearest first, without `exclude`.
    fn below(
        &mut self,
        rank: &str,
        exclude: Self::Id,
        limit: usize,
    ) -> impl Future<Output = ApiResult<Vec<(Self::Id, String)>>> + Send;
    /// Up to `limit` items ranked above `rank`, nearest first, without `exclude`.
    fn above(
        &mut self,
        rank: &str,
        exclude: Self::Id,
        limit: usize,
    ) -> impl Future<Output = ApiResult<Vec<(Self::Id, String)>>> + Send;
    /// Store new ranks (all in one go: values may swap between items).
    fn write(&mut self, ranks: &[(Self::Id, String)])
    -> impl Future<Output = ApiResult<()>> + Send;
}

/// A table whose rows carry their own rank: in which column a row names its
/// list, and the deferrable unique constraint over the list and the rank.
pub struct Ranked {
    pub table: &'static str,
    pub list: &'static str,
    pub constraint: &'static str,
}

/// One list of a [`Ranked`] table. Use inside a transaction that holds the
/// lock of the list.
pub struct RankedRows<'c> {
    pub conn: &'c mut PgConnection,
    pub of: &'static Ranked,
    pub list: Uuid,
}

impl RankedRows<'_> {
    /// Rows next to `rank`, nearest first.
    async fn beside(
        &mut self,
        compare: &str,
        order: &str,
        rank: &str,
        exclude: Uuid,
        limit: usize,
    ) -> ApiResult<Vec<(Uuid, String)>> {
        let Ranked { table, list, .. } = self.of;
        Ok(sqlx::query_as(AssertSqlSafe(format!(
            "SELECT id, rank FROM {table} WHERE {list} = $1 AND rank {compare} $2 AND id <> $3
              ORDER BY rank {order} LIMIT $4"
        )))
        .bind(self.list)
        .bind(rank)
        .bind(exclude)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&mut *self.conn)
        .await?)
    }

    async fn constraint(&mut self, mode: &str) -> ApiResult<()> {
        let sql = format!("SET CONSTRAINTS {} {mode}", self.of.constraint);
        sqlx::query(AssertSqlSafe(sql))
            .execute(&mut *self.conn)
            .await?;
        Ok(())
    }
}

impl RankStore for RankedRows<'_> {
    type Id = Uuid;

    async fn rank_of(&mut self, id: Uuid) -> ApiResult<Option<String>> {
        let Ranked { table, list, .. } = self.of;
        let sql = format!("SELECT rank FROM {table} WHERE id = $1 AND {list} = $2");
        Ok(sqlx::query_scalar(AssertSqlSafe(sql))
            .bind(id)
            .bind(self.list)
            .fetch_optional(&mut *self.conn)
            .await?)
    }

    async fn below(
        &mut self,
        rank: &str,
        exclude: Uuid,
        limit: usize,
    ) -> ApiResult<Vec<(Uuid, String)>> {
        self.beside("<", "DESC", rank, exclude, limit).await
    }

    async fn above(
        &mut self,
        rank: &str,
        exclude: Uuid,
        limit: usize,
    ) -> ApiResult<Vec<(Uuid, String)>> {
        self.beside(">", "ASC", rank, exclude, limit).await
    }

    async fn write(&mut self, ranks: &[(Uuid, String)]) -> ApiResult<()> {
        let (ids, values): (Vec<Uuid>, Vec<String>) = ranks.iter().cloned().unzip();
        // Respacing may move a value from one row to its neighbour.
        if ranks.len() > 1 {
            self.constraint("DEFERRED").await?;
        }
        let Ranked { table, list, .. } = self.of;
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} t SET rank = x.rank
               FROM unnest($1::uuid[], $2::text[]) AS x(id, rank)
              WHERE t.id = x.id AND t.{list} = $3"
        )))
        .bind(&ids)
        .bind(&values)
        .bind(self.list)
        .execute(&mut *self.conn)
        .await?;
        if ranks.len() > 1 {
            self.constraint("IMMEDIATE").await?;
        }
        Ok(())
    }
}

/// Move `item` next to its anchor. Returns every `(id, rank)` that changed:
/// just the item normally, or the respaced window when the gap was full.
pub async fn place<S: RankStore>(
    store: &mut S,
    item: S::Id,
    placement: Placement<S::Id>,
) -> ApiResult<Vec<(S::Id, String)>> {
    let anchor = match placement {
        Placement::Before(a) | Placement::After(a) => a,
    };
    if anchor == item {
        return Err(ApiError::bad_request(
            "cannot rank an item relative to itself",
        ));
    }
    let anchor_rank = store
        .rank_of(anchor)
        .await?
        .ok_or_else(|| ApiError::not_found("anchor"))?;
    let mut k = 0usize; // window items on each side of the gap
    loop {
        // `left`: items before the gap, nearest first; `right`: after it.
        let mut left = Vec::new();
        let mut right = Vec::new();
        match placement {
            Placement::Before(_) => {
                left = store.below(&anchor_rank, item, k + 1).await?;
                right.push((anchor, anchor_rank.clone()));
                if k > 0 {
                    right.extend(store.above(&anchor_rank, item, k).await?);
                }
            }
            Placement::After(_) => {
                left.push((anchor, anchor_rank.clone()));
                if k > 0 {
                    left.extend(store.below(&anchor_rank, item, k).await?);
                }
                right = store.above(&anchor_rank, item, k + 1).await?;
            }
        }
        let (lw, rw) = (left.len().min(k), right.len().min(k));
        let (outer_lo, outer_hi) = (left.get(k), right.get(k));
        let ranks = if k == 0 {
            between(
                outer_lo.map(|x| x.1.as_str()),
                outer_hi.map(|x| x.1.as_str()),
            )
            .map(|r| vec![r])
        } else {
            spread_between(
                outer_lo.map(|x| x.1.as_str()),
                outer_hi.map(|x| x.1.as_str()),
                lw + 1 + rw,
            )
        };
        if let Some(ranks) = ranks {
            let ids = left[..lw]
                .iter()
                .rev()
                .map(|x| x.0)
                .chain(std::iter::once(item))
                .chain(right[..rw].iter().map(|x| x.0));
            let changes: Vec<(S::Id, String)> = ids.zip(ranks).collect();
            store.write(&changes).await?;
            return Ok(changes);
        }
        if outer_lo.is_none() && outer_hi.is_none() {
            // The window already spans the whole list: no room at all.
            return Err(anyhow::anyhow!("rank space exhausted").into());
        }
        k = if k == 0 { 1 } else { k * 2 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_round_trips_and_sorts_as_strings() {
        for n in [0, 1, 35, 36, STEP, SPACE / 2, SPACE - 1] {
            let s = encode(n);
            assert_eq!(s.len(), WIDTH);
            assert_eq!(decode(&s), Some(n));
        }
        assert!(encode(9) < encode(10));
        assert!(encode(35) < encode(36));
        assert_eq!(decode("short"), None);
        assert_eq!(decode("ZZZZZZZZZZZZ"), None);
    }

    #[test]
    fn between_orders_and_reports_no_room() {
        let first = between(None, None).unwrap();
        let next = between(Some(&first), None).unwrap();
        let prev = between(None, Some(&first)).unwrap();
        assert!(prev < first && first < next);
        let mid = between(Some(&first), Some(&next)).unwrap();
        assert!(first < mid && mid < next);
        assert_eq!(between(Some(&encode(5)), Some(&encode(6))), None);
        assert_eq!(between(Some(&encode(SPACE - 1)), None), None);
        assert_eq!(between(None, Some(&encode(0))), None);
        assert_eq!(between(Some("bad"), None), None);
    }

    #[test]
    fn repeated_bisection_eventually_needs_a_rebalance() {
        let (lo, mut hi) = (encode(0), encode(STEP));
        let mut moves = 0;
        while let Some(r) = between(Some(&lo), Some(&hi)) {
            hi = r;
            moves += 1;
        }
        assert_eq!(moves, 32);
    }

    #[test]
    fn spread_is_ordered_and_leaves_gaps() {
        let ranks = spread(1000);
        assert!(ranks.windows(2).all(|w| w[0] < w[1]));
        assert!(between(None, Some(&ranks[0])).is_some());
        assert!(between(Some(&ranks[999]), None).is_some());
        assert_eq!(spread(0), Vec::<String>::new());
    }

    #[test]
    fn spread_between_needs_room() {
        let r = spread_between(Some(&encode(10)), Some(&encode(14)), 3).unwrap();
        assert_eq!(r, [encode(11), encode(12), encode(13)]);
        assert_eq!(
            spread_between(Some(&encode(10)), Some(&encode(14)), 4),
            None
        );
    }

    /// A list kept in memory, to show `place` works with any storage.
    struct Mem(Vec<(u32, String)>, usize);

    impl Mem {
        fn sorted(&self) -> Vec<(u32, String)> {
            let mut v = self.0.clone();
            v.sort_by(|a, b| a.1.cmp(&b.1));
            v
        }
    }

    #[allow(clippy::unused_async_trait_impl)] // in-memory: nothing to await
    impl RankStore for Mem {
        type Id = u32;
        async fn rank_of(&mut self, id: u32) -> ApiResult<Option<String>> {
            Ok(self.0.iter().find(|x| x.0 == id).map(|x| x.1.clone()))
        }
        async fn below(
            &mut self,
            rank: &str,
            exclude: u32,
            limit: usize,
        ) -> ApiResult<Vec<(u32, String)>> {
            let mut v: Vec<_> = self
                .sorted()
                .into_iter()
                .filter(|x| x.1.as_str() < rank && x.0 != exclude)
                .collect();
            v.reverse();
            v.truncate(limit);
            Ok(v)
        }
        async fn above(
            &mut self,
            rank: &str,
            exclude: u32,
            limit: usize,
        ) -> ApiResult<Vec<(u32, String)>> {
            let mut v: Vec<_> = self
                .sorted()
                .into_iter()
                .filter(|x| x.1.as_str() > rank && x.0 != exclude)
                .collect();
            v.truncate(limit);
            Ok(v)
        }
        async fn write(&mut self, ranks: &[(u32, String)]) -> ApiResult<()> {
            self.1 += ranks.len();
            for (id, r) in ranks {
                if let Some(x) = self.0.iter_mut().find(|x| x.0 == *id) {
                    x.1.clone_from(r);
                }
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn hot_spot_moves_respace_locally() {
        // 1000 items packed one rank apart: every gap is full.
        let mut mem = Mem(
            (0..1000)
                .map(|i| (i, encode(u64::from(i) * 2 + 1_000_000)))
                .collect(),
            0,
        );
        for n in 0..200 {
            let mover = 2000 + (n % 2);
            if mem.0.iter().all(|x| x.0 != mover) {
                mem.0.push((mover, encode(SPACE - 1 - u64::from(n))));
            }
            let changes = place(&mut mem, mover, Placement::After(500)).await.unwrap();
            assert!(changes.len() < 100, "window of {} rows", changes.len());
        }
        let order: Vec<u32> = mem.sorted().iter().map(|x| x.0).collect();
        let at = order.iter().position(|x| *x == 500).unwrap();
        assert_eq!(
            order[at + 1],
            2001,
            "the last mover sits right after the anchor"
        );
        assert_eq!(order.len(), 1002);
        assert!(order.windows(2).all(|w| w[0] != w[1]));
        // Far fewer writes than rebalancing 1000 rows even once per move.
        assert!(mem.1 < 200 * 20, "{} rows written", mem.1);
        assert!(place(&mut mem, 1, Placement::Before(1)).await.is_err());
        assert!(place(&mut mem, 1, Placement::Before(9999)).await.is_err());
    }
}
