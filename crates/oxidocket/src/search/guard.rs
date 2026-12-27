// SPDX-License-Identifier: MPL-2.0

//! Protecting the server, and other users' data, from searches.
//!
//! **Load** (all limits are *per pod*; with N pods multiply by N):
//! * **Per-user slots**: each user may run `OXIDOCKET_SEARCH_CONCURRENCY`
//!   (default 2) full searches (issue search, filter runs) and, separately,
//!   as many interactive lookups (quick search, autocomplete) at once, so a
//!   UI firing both never trips over itself. A request waits briefly for a
//!   slot, then gets `429` with `Retry-After`.
//! * **Global cap**: at most `OXIDOCKET_SEARCH_GLOBAL_CONCURRENCY` searches
//!   (default half the connection pool, at least 2) run at once on the
//!   pod, so logins and every other endpoint always find a connection.
//!   Board scopes have a separate share of half that, so busy boards never
//!   make searches queue (together: three quarters of the pool). Bulk updates
//!   and changes of the order have as much, one for each project, and wait up
//!   to 5 seconds.
//! * **Slots last as long as the query**: the work runs in its own task that
//!   holds the slots, so a client that disconnects early does not free its
//!   slot while its statement is still running.
//! * **Statement timeout**: `OXIDOCKET_SEARCH_TIMEOUT_MS` (default 2000).
//! * The compiler's cost budget (`oql::compile::MAX_COST`) keeps the most
//!   expensive accepted query well inside the timeout.
//!
//! **Confidentiality** ([`scope`], [`visible_first`]): the caller's visible
//! projects are resolved first and every statement is restricted to them.
//! For a caller who cannot see every project:
//! * every content condition (text, labels, comments, names) is wrapped so
//!   it is evaluated only for rows of visible projects (a CASE, which
//!   Postgres does not reorder), so hidden text is never compared, not even
//!   on the way to being filtered out;
//! * bitmap scans are off, so the table-wide trigram and label indexes,
//!   whose posting lists include hidden projects, are not used;
//! * plans are generic, so table-wide statistics about the searched values
//!   cannot change the plan, and the statements are prepared apart from
//!   unrestricted callers' ([`SCOPED_MARKER`]), so no cached plan is shared.
//!
//! A project whose tickets are off is left out of the results like a hidden
//! one, but does not by itself make a caller restricted: its content is out
//! of the way, not secret from the people who can see the project.
//!
//! Personal spaces are not projects to a search of tickets: they have none, so
//! they are neither found nor counted, and a private one makes nobody
//! restricted. A search of pages counts them ([`page_scope`]), so one private
//! space makes everyone else restricted there.
//!
//! What remains observable is the number of issues in hidden projects
//! (rows are still visited and discarded by project), not their content.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use super::error::SearchResult;
use crate::{
    auth::Viewer,
    error::{ApiError, ApiResult},
};

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub timeout_ms: u64,
    pub per_user: usize,
    /// `None`: half the pool.
    pub global: Option<usize>,
}

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

static SETTINGS: LazyLock<Settings> = LazyLock::new(|| Settings {
    timeout_ms: env_or("OXIDOCKET_SEARCH_TIMEOUT_MS", 2_000u64).clamp(100, 60_000),
    per_user: env_or("OXIDOCKET_SEARCH_CONCURRENCY", 2usize).clamp(1, 64),
    global: std::env::var("OXIDOCKET_SEARCH_GLOBAL_CONCURRENCY")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, 1024)),
});

pub fn settings() -> Settings {
    *SETTINGS
}

/// How long a request waits for a per-user or global slot before 429.
const USER_WAIT: Duration = Duration::from_millis(250);
const GLOBAL_WAIT: Duration = Duration::from_millis(1_500);
/// The same for a change of many issues, which takes longer. Waiting holds no
/// connection.
const BULK_WAIT: Duration = Duration::from_secs(5);

/// Which allowance a request uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Issue search and saved-filter runs.
    Search,
    /// Quick search and autocomplete.
    Interactive,
    /// Evaluating a board's OQL scope (agile boards).
    Board,
    /// Changing many issues or their order ([`Turns::acquire_project`]).
    Bulk,
}

/// The global cap for a pool of `pool` connections: half of it by default.
/// Measured on 50,000 issues, 30 users x 2 threads, pool of 20: a third (6)
/// served 111 realistic searches/s, half (10) 132/s with another user's
/// `/me` at a 2-24 ms p50, and 14 served 145/s but `/me` rose to 25-52 ms.
pub fn global_cap(pool: u32, configured: Option<usize>) -> usize {
    configured.unwrap_or_else(|| usize::try_from(pool / 2).unwrap_or(2).max(2))
}

/// Who may search, or change many issues, now. Each pod has its own
/// ([`AppState::turns`](crate::state::AppState::turns)).
#[derive(Debug)]
pub struct Turns {
    global: Arc<Semaphore>,
    /// Board scopes have their own share (half the global cap, on top of it),
    /// so busy boards never make other people's searches queue.
    boards: Arc<Semaphore>,
    /// As have changes of many issues.
    pub bulk: Arc<Semaphore>,
    /// Those of each person, and of each project.
    each: Mutex<HashMap<(Uuid, Class), Arc<Semaphore>>>,
}

/// The slots a running search holds; released when dropped.
#[derive(Debug)]
pub struct Permit {
    _user: OwnedSemaphorePermit,
    _project: Option<OwnedSemaphorePermit>,
    _global: OwnedSemaphorePermit,
}

async fn wait(sem: Arc<Semaphore>, patience: Duration) -> ApiResult<OwnedSemaphorePermit> {
    match tokio::time::timeout(patience, sem.acquire_owned()).await {
        Ok(Ok(p)) => Ok(p),
        _ => Err(ApiError::RateLimited),
    }
}

impl Turns {
    /// For a pool of so many connections.
    pub fn new(pool: u32) -> Self {
        let cap = global_cap(pool, settings().global);
        let share = || Arc::new(Semaphore::new((cap / 2).max(1)));
        Self {
            global: Arc::new(Semaphore::new(cap)),
            boards: share(),
            bulk: share(),
            each: Mutex::default(),
        }
    }

    /// The slots of a person, or of a project.
    fn slots(&self, of: Uuid, class: Class, many: usize) -> Arc<Semaphore> {
        let mut map = self
            .each
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() > 10_000 {
            // Forget idle users (nobody else holds their semaphore).
            map.retain(|_, s| Arc::strong_count(s) > 1);
        }
        map.entry((of, class))
            .or_insert_with(|| Arc::new(Semaphore::new(many)))
            .clone()
    }

    /// Take a user slot of `class` and a global slot, waiting briefly.
    pub async fn acquire(&self, user: Uuid, class: Class) -> ApiResult<Permit> {
        let global = match class {
            Class::Board => &self.boards,
            Class::Search | Class::Interactive | Class::Bulk => &self.global,
        };
        let user = wait(self.slots(user, class, settings().per_user), USER_WAIT).await?;
        let global = wait(global.clone(), GLOBAL_WAIT).await?;
        Ok(Permit {
            _user: user,
            _project: None,
            _global: global,
        })
    }

    /// Before a change of many issues of a project, or of their order: these wait for
    /// each other, and this lets them do so without a connection. Take it before
    /// the transaction, through [`Slot::after`](crate::connections::Slot::after): those who
    /// wait do not keep others from changing something either.
    pub async fn acquire_project(&self, user: Uuid, project: Uuid) -> ApiResult<Permit> {
        let user = self.slots(user, Class::Bulk, settings().per_user);
        let user = wait(user, BULK_WAIT).await?;
        let project = wait(self.slots(project, Class::Bulk, 1), BULK_WAIT).await?;
        let global = wait(self.bulk.clone(), BULK_WAIT).await?;
        Ok(Permit {
            _user: user,
            _project: Some(project),
            _global: global,
        })
    }

    /// Run `work` holding the caller's slots until it has finished, even if the
    /// client goes away first (its statement keeps running until done or
    /// timed out, and must keep counting against the limits).
    pub async fn run<T, F>(&self, user: Uuid, class: Class, work: F) -> SearchResult<T>
    where
        T: Send + 'static,
        F: Future<Output = SearchResult<T>> + Send + 'static,
    {
        let permit = self.acquire(user, class).await?;
        let task = tokio::spawn(async move {
            let result = work.await;
            drop(permit);
            result
        });
        task.await
            .map_err(|e| ApiError::Internal(anyhow::anyhow!("search task failed: {e}")))?
    }
}

/// A transaction whose statements are cancelled after the search timeout.
pub async fn timed(db: &PgPool) -> ApiResult<Transaction<'static, Postgres>> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(settings().timeout_ms.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// `visible AND predicate`, where for a restricted caller the predicate is
/// only ever evaluated on rows of visible projects. Postgres orders the
/// conditions of a WHERE clause as it likes (it evaluated `ILIKE` before
/// `project_id = ANY(...)`, so matching ran on hidden rows and a common
/// hidden word changed the timing through OR short-circuiting); it does not
/// reorder the branches of a CASE. Unrestricted callers keep the plain form,
/// which the trigram indexes can serve.
pub fn visible_first(visible: &str, predicate: &str, restricted: bool) -> String {
    if restricted {
        format!("{visible} AND CASE WHEN {visible} THEN ({predicate}) ELSE false END")
    } else {
        format!("{visible} AND ({predicate})")
    }
}

/// Marks statements run for a restricted caller. sqlx prepares and caches
/// statements per connection by their text, and Postgres reuses a cached
/// generic plan whatever the planner settings of the current transaction.
/// Distinct text gives restricted callers their own prepared statements,
/// whose plans are only ever built with the restricted settings, so a plan
/// cached for an administrator (trigram bitmap scans) is never reused.
pub const SCOPED_MARKER: &str = "/* oxidocket:scoped */ ";

/// The caller's visible projects and how their statements must run.
#[derive(Debug, Clone)]
pub struct Scope {
    /// Projects whose tickets ([`page_scope`]: whose pages) the caller can
    /// see: all that the search may read.
    pub projects: Vec<Uuid>,
    /// Every project the caller can see, also those without tickets: for
    /// finding projects themselves.
    pub all_projects: Vec<Uuid>,
    /// The caller cannot see every project.
    pub restricted: bool,
}

impl Scope {
    /// The statement text to run for this caller (see [`SCOPED_MARKER`]).
    pub fn sql(&self, text: &str) -> String {
        if self.restricted {
            format!("{SCOPED_MARKER}{text}")
        } else {
            text.to_owned()
        }
    }

    /// Nothing to search.
    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
    }
}

/// The caller's visible projects, with the transaction set up so that
/// nothing about hidden projects' content can influence the work (see the
/// module docs). Run every later statement through [`Scope::sql`].
pub async fn scope(conn: &mut PgConnection, user: Uuid) -> ApiResult<Scope> {
    let (projects, all_projects, all): (Vec<Uuid>, Vec<Uuid>, i64) = sqlx::query_as(
        "SELECT COALESCE(array_agg(p.id) FILTER (WHERE ticket_role_of($1, p.id) IS NOT NULL), '{}'),
                COALESCE(array_agg(p.id) FILTER (WHERE project_role_of($1, p.id, 'none') IS NOT NULL), '{}'),
                count(*)
           FROM projects p WHERE p.kind = 'team'",
    )
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    let restricted = i64::try_from(all_projects.len()).unwrap_or(i64::MAX) < all;
    if restricted {
        restrict(conn).await?;
    }
    Ok(Scope {
        projects,
        all_projects,
        restricted,
    })
}

/// From here on in this transaction, hidden content cannot influence the plans
/// (see the module docs).
async fn restrict(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query(
        "SELECT set_config('enable_bitmapscan', 'off', true),
                set_config('plan_cache_mode', 'force_generic_plan', true)",
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// What a person can read, by area.
#[derive(Debug, Clone)]
pub struct Readable {
    /// Projects whose tickets they can see.
    pub tickets: Vec<Uuid>,
    /// Projects and personal spaces whose pages they can see.
    pub pages: Vec<Uuid>,
    /// Some project or space is hidden from them.
    pub restricted: bool,
}

/// The projects and personal spaces whose content `viewer` can read.
pub async fn readable(conn: &mut PgConnection, viewer: Viewer) -> sqlx::Result<Readable> {
    let (tickets, pages, restricted) = sqlx::query_as(
        "WITH team AS (
             SELECT id, tickets_enabled, pages_enabled, project_role_of($1, id, $2) IS NOT NULL AS seen
               FROM projects WHERE kind = 'team'),
              spaces AS MATERIALIZED (SELECT id FROM spaces_seen_by($1, $2) AS id)
         SELECT ARRAY(SELECT id FROM team WHERE seen AND tickets_enabled),
                ARRAY(SELECT id FROM team WHERE seen AND pages_enabled UNION ALL SELECT id FROM spaces),
                EXISTS (SELECT 1 FROM team WHERE NOT seen)
                OR (SELECT count(*) FROM spaces) < (SELECT count(*) FROM projects WHERE kind = 'personal')",
    )
    .bind(viewer.user_id)
    .bind(viewer.reach)
    .fetch_one(conn)
    .await?;
    Ok(Readable {
        tickets,
        pages,
        restricted,
    })
}

/// As [`scope`], for a search of pages: `projects` are those whose pages the
/// caller can see, personal spaces included. `only` narrows it to one of them.
/// After the tickets, if both are searched: it can only add restrictions.
pub async fn page_scope(
    conn: &mut PgConnection,
    viewer: Viewer,
    only: Option<Uuid>,
) -> ApiResult<Scope> {
    let mut readable = readable(conn, viewer).await?;
    if readable.restricted {
        restrict(conn).await?;
    }
    if let Some(only) = only {
        readable.pages.retain(|id| *id == only);
    }
    Ok(Scope {
        all_projects: Vec::new(),
        projects: readable.pages,
        restricted: readable.restricted,
    })
}

/// Whether a statement was cancelled because it took too long.
pub fn is_timeout(e: &sqlx::Error) -> bool {
    let code = e
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code);
    code.as_deref() == Some("57014")
}

/// Database errors of a search: a cancelled (too slow) statement or a value
/// out of range is the query's problem (422), not the server's.
pub fn db_error(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(db) = &e {
        match db.code().as_deref() {
            Some("57014") => {
                return ApiError::invalid(
                    "oql",
                    "the query took too long; narrow it down (e.g. by project) and try again",
                );
            }
            Some(c) if c.starts_with("22") => {
                return ApiError::invalid("oql", "a value in the query is out of range");
            }
            _ => {}
        }
    }
    e.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn per_user_slots_are_per_class_and_wait_briefly() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let turns = Turns::new(20);
        let sem = |u, c| turns.slots(u, c, 2);
        let first = wait(sem(a, Class::Search), USER_WAIT).await.expect("1");
        let _second = wait(sem(a, Class::Search), USER_WAIT).await.expect("2");
        assert!(matches!(
            wait(sem(a, Class::Search), USER_WAIT).await,
            Err(ApiError::RateLimited)
        ));
        // Interactive lookups and other users have their own allowance.
        let _quick = wait(sem(a, Class::Interactive), USER_WAIT)
            .await
            .expect("q");
        let _other = wait(sem(b, Class::Search), USER_WAIT).await.expect("b");
        // A slot freed while waiting is taken.
        let waiter = tokio::spawn(wait(sem(a, Class::Search), USER_WAIT));
        tokio::task::yield_now().await;
        drop(first);
        assert!(waiter.await.expect("join").is_ok());
    }

    #[tokio::test]
    async fn slots_are_held_until_the_work_ends_even_if_the_caller_goes_away() {
        let turns = Arc::new(Turns::new(20));
        let user = Uuid::now_v7();
        let (started, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (finish, finish_rx) = tokio::sync::oneshot::channel::<()>();
        let of_pod = turns.clone();
        let request = tokio::spawn(async move {
            of_pod
                .run(user, Class::Search, async move {
                    let _ = started.send(());
                    let _ = finish_rx.await;
                    Ok(())
                })
                .await
        });
        started_rx.await.expect("work started");
        request.abort(); // the client disconnects
        tokio::time::sleep(Duration::from_millis(20)).await;
        let sem = turns.slots(user, Class::Search, settings().per_user);
        assert_eq!(
            sem.available_permits(),
            settings().per_user - 1,
            "still held"
        );
        let _ = finish.send(());
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(sem.available_permits(), settings().per_user, "released");
    }

    #[test]
    fn the_global_cap_leaves_most_of_the_pool_free() {
        assert_eq!(global_cap(20, None), 10);
        assert_eq!(global_cap(3, None), 2);
        assert_eq!(global_cap(20, Some(9)), 9);
    }
}
