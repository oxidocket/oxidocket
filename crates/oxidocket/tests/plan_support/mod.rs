// SPDX-License-Identifier: MPL-2.0

//! Measures what the database does for thousands of rows at a time, when it
//! plans with statistics from before those rows (docs/ARCHITECTURE.md,
//! Database). The test needs `common` and `log_support` too.
#![allow(dead_code, clippy::unwrap_used)]

use sqlx::PgPool;

use crate::{
    common::{blocks_touched, own_pool_with},
    log_support::Logs,
};

/// How many pages, or versions, there are at a time.
pub const SIZES: [i32; 3] = [2, 1000, 3000];

/// What PostgreSQL knows about the tables when many rows were just added.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Statistics {
    /// Nothing about them: they are from before, when the tables were almost
    /// empty. So it is right after an import, until the autovacuum comes by.
    Old,
    /// The same, but the tables were large before: they hardly had a row in many
    /// blocks. So it is after something else that is as large was deleted.
    Emptied,
    New,
}

impl Statistics {
    /// Call it before the rows are added, and again after.
    pub async fn gather(self, pool: &PgPool, are_added: bool) {
        // Only here, not whenever the autovacuum gets to it.
        let alone = "DO $$ DECLARE t regclass; BEGIN
            FOR t IN SELECT c.oid FROM pg_class c WHERE relkind = 'r' AND relnamespace = 'public'::regnamespace
            LOOP EXECUTE format('ALTER TABLE %s SET (autovacuum_enabled = off)', t); END LOOP; END $$";
        if !are_added {
            sqlx::raw_sql(alone).execute(pool).await.unwrap();
        }
        if !are_added || self == Self::New {
            let sql = match self {
                Self::Emptied => "VACUUM (ANALYZE, TRUNCATE off)",
                Self::Old | Self::New => "VACUUM (ANALYZE)",
            };
            sqlx::raw_sql(sql).execute(pool).await.unwrap();
        }
    }
}

/// What the database does for a request, in the triggers too. None of this
/// depends on what else the computer does.
#[derive(Debug)]
pub struct Work {
    pub statements: usize,
    pub blocks: i64,
    /// The most rows that a plan handled.
    pub rows: f64,
}

pub async fn measure<T>(pool: &PgPool, work: impl Future<Output = T>) -> (Work, T) {
    let logs = Logs::default();
    let (blocks, out) = blocks_touched(pool, async {
        let _guard = logs.capture();
        work.await
    })
    .await;
    let work = Work {
        statements: logs.statements(),
        blocks,
        rows: rows_handled(&logs.text()),
    };
    (work, out)
}

/// What was done for each of the [`SIZES`] took the same number of statements, and
/// not more than it may ([`assert_linear`]).
pub fn assert_in_line(
    what: &str,
    statistics: Statistics,
    work: &[Work],
    blocks: impl Fn(i64) -> i64,
) {
    assert_eq!(work.len(), SIZES.len());
    for (one, n) in work.iter().zip(SIZES) {
        assert_eq!(
            one.statements, work[0].statements,
            "{what} of {n}, {statistics:?} statistics: {work:?}"
        );
        assert_linear(what, statistics, n, one, blocks(n.into()));
    }
}

/// What was done with `n` pages or versions took fewer `blocks` than this, and
/// no comparison of every row with every other. Such a comparison in memory
/// touches no block, so both are looked at. Which plan is used differs from run
/// to run, and one that is fine can touch three times what another does: so the
/// limits are for each row, some times more than any of these takes, and far
/// less than the square of the rows does.
pub fn assert_linear(what: &str, statistics: Statistics, n: i32, work: &Work, blocks: i64) {
    let said = format!("{what} of {n}, {statistics:?} statistics: {work:?}");
    assert!(work.blocks < blocks, "{said}");
    assert!(work.rows < f64::from(n + 1000) * 100.0, "{said}");
}

/// The limit of blocks for something that is done with `n` pages or versions.
pub fn for_each(n: i64) -> i64 {
    (n + 100) * 1000
}

/// [`own_pool`](crate::common::own_pool), with the plans of all but the quickest
/// statements in the log, those of triggers and foreign keys too. One that compares thousands of rows
/// with each other takes far longer than this limit on any computer.
pub async fn explained_pool(pool: PgPool) -> PgPool {
    let options = pool.connect_options().as_ref().clone().options([
        ("session_preload_libraries", "auto_explain"),
        ("auto_explain.log_min_duration", "5"),
        ("auto_explain.log_nested_statements", "on"),
        ("auto_explain.log_analyze", "on"),
        ("auto_explain.log_timing", "off"),
        ("auto_explain.log_level", "notice"),
    ]);
    own_pool_with(options).await
}

/// The most rows that the steps of one of the logged plans handled together,
/// those they threw away included.
pub fn rows_handled(plans: &str) -> f64 {
    let after = |line: &str, what: &str| -> Option<f64> {
        let rest = line.split_once(what)?.1;
        let end = rest.find(|c: char| c != '.' && !c.is_ascii_digit());
        rest[..end.unwrap_or(rest.len())].parse().ok()
    };
    let (mut most, mut sum, mut loops) = (0.0_f64, 0.0, 0.0);
    for line in plans.lines() {
        if line.starts_with("Query Text: ") {
            sum = 0.0;
        } else if let Some(rows) = after(line, "(actual rows=") {
            loops = after(line, " loops=").unwrap();
            sum += rows * loops;
        } else if line.trim_start().starts_with("Rows Removed by") {
            sum += after(line, ": ").unwrap() * loops;
        }
        most = most.max(sum);
    }
    most
}
