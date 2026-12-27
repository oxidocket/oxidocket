// SPDX-License-Identifier: MPL-2.0

//! Measures what the database does for thousands of rows at a time, when it
//! plans with statistics from before those rows (docs/ARCHITECTURE.md,
//! Database). The test needs `common` and `log_support` too.
#![allow(dead_code, clippy::unwrap_used)]

use std::{collections::BTreeSet, fmt};

use sqlx::{PgPool, postgres::PgConnectOptions};

use oxidocket::admin::settings::{Lock, load};

use crate::{
    common::{TestApp, blocks_touched, own_pool_with},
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
pub struct Work {
    pub statements: Vec<String>,
    pub blocks: i64,
    /// The most rows that a plan handled, and that of which statement.
    pub rows: f64,
    pub most: String,
}

impl fmt::Debug for Work {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            statements,
            blocks,
            rows,
            most,
        } = self;
        let n = statements.len();
        write!(
            f,
            "{n} statements, {blocks} blocks, {rows} rows for {most:?}"
        )
    }
}

impl Work {
    /// The statements that this has more often than `other`.
    fn beyond(&self, other: &Self) -> Vec<&str> {
        let mut left: Vec<&String> = other.statements.iter().collect();
        let mut more = Vec::new();
        for sql in &self.statements {
            match left.iter().position(|l| *l == sql) {
                Some(at) => drop(left.swap_remove(at)),
                None => more.push(sql.as_str()),
            }
        }
        more
    }
}

/// Measure what `app` does for `work`. It reads its settings again when they are
/// 30 seconds old. That is no part of the work, so they are read just before.
pub async fn measure<T>(app: &TestApp, work: impl Future<Output = T>) -> (Work, T) {
    let settings = load(app.db(), Lock::None).await.unwrap();
    app.state.instance.store(settings);
    let logs = Logs::default();
    let (blocks, out) = blocks_touched(app.db(), async {
        let _guard = logs.capture();
        work.await
    })
    .await;
    let (rows, most) = rows_handled(&logs.text());
    let work = Work {
        statements: logs.sql(),
        blocks,
        rows,
        most,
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
        assert!(
            one.statements.len() == work[0].statements.len(),
            "{what} of {n}, {statistics:?} statistics: {work:?}\nmore: {:#?}\nfewer: {:#?}",
            one.beyond(&work[0]),
            work[0].beyond(one)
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
    own_pool_with(explained(&pool)).await
}

fn explained(pool: &PgPool) -> PgConnectOptions {
    pool.connect_options().as_ref().clone().options([
        ("session_preload_libraries", "auto_explain"),
        ("auto_explain.log_min_duration", "5"),
        ("auto_explain.log_nested_statements", "on"),
        ("auto_explain.log_analyze", "on"),
        ("auto_explain.log_timing", "off"),
        ("auto_explain.log_level", "notice"),
    ])
}

/// [`explained_pool`] with every plan in the log, and no index. So each condition
/// on a list of ids is one that is checked for each row, as it can be whenever
/// PostgreSQL thinks that this is cheaper.
pub async fn unindexed_pool(pool: PgPool) -> PgPool {
    let settings = [
        ("auto_explain.log_min_duration", "0"),
        ("enable_indexscan", "off"),
        ("enable_indexonlyscan", "off"),
        ("enable_bitmapscan", "off"),
    ];
    own_pool_with(explained(&pool).options(settings)).await
}

/// How often something is done until PostgreSQL has a plan for any parameters,
/// if it keeps one for the statement: from the sixth time on.
pub const UNTIL_PLANS_ARE_KEPT: i32 = 7;

/// No condition in the logged plans looks for a value in a list from its start,
/// for each row. PostgreSQL does so if it does not know the list when it plans.
/// Then thousands of rows and ids take many seconds, which shows neither in
/// blocks nor in rows. One that it knows is in the plan, and is hashed.
/// Projects, states and a session's tokens are left out: there are few.
pub fn assert_no_list_is_searched(plans: &str) {
    let unknown = |condition: &str| {
        [" = ANY (", " <> ALL ("].iter().any(|op| {
            condition.match_indices(op).any(|(at, _)| {
                let list = condition[at + op.len()..].trim_start_matches('(');
                let few = ["project_id", "token_hash", "status"];
                (list.starts_with('$') || list.starts_with("InitPlan"))
                    && !few.iter().any(|c| condition[..at].ends_with(c))
            })
        }) || condition.contains("array_position(")
    };
    let (mut query, mut conditions, mut searched) = ("", 0, BTreeSet::new());
    for line in plans.lines().map(str::trim) {
        if line.starts_with("Query Text: ") {
            query = line;
        } else if ["Filter: ", "Join Filter: ", "Recheck Cond: "]
            .iter()
            .any(|c| line.starts_with(c))
        {
            conditions += 1;
            if unknown(line) {
                searched.insert((query, line));
            }
        }
    }
    assert!(conditions > 0, "plans are logged");
    assert!(searched.is_empty(), "{searched:#?}");
}

/// The most rows that the steps of one of the logged plans handled together,
/// those they threw away included, and the start of its statement.
pub fn rows_handled(plans: &str) -> (f64, String) {
    let after = |line: &str, what: &str| -> Option<f64> {
        let rest = line.split_once(what)?.1;
        let end = rest.find(|c: char| c != '.' && !c.is_ascii_digit());
        rest[..end.unwrap_or(rest.len())].parse().ok()
    };
    let (mut most, mut sum, mut loops) = ((0.0, ""), 0.0, 0.0);
    let mut query = "";
    for line in plans.lines() {
        if line.starts_with("Query Text: ") {
            sum = 0.0;
            query = line;
        } else if let Some(rows) = after(line, "(actual rows=") {
            loops = after(line, " loops=").unwrap();
            sum += rows * loops;
        } else if line.trim_start().starts_with("Rows Removed by") {
            sum += after(line, ": ").unwrap() * loops;
        }
        if sum > most.0 {
            most = (sum, query);
        }
    }
    (most.0, most.1.chars().take(200).collect())
}
