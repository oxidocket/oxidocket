//! Protecting the server from expensive searches.
//!
//! * **Per-user concurrency**: at most `OXIDOCKET_SEARCH_CONCURRENCY` (default
//!   2) database-backed search requests per user run at once *on each pod*;
//!   more get `429` with `Retry-After`. With N pods a user can run up to 2N.
//! * **Statement timeout**: every search statement runs in a transaction with
//!   `statement_timeout = OXIDOCKET_SEARCH_TIMEOUT_MS` (default 2000).
//! * **Visibility first**: the caller's visible project ids are resolved
//!   before the query, so matching never touches issues of other projects
//!   (no work, and no timing, depends on what the caller cannot see).
//!
//! The compiler adds a cost budget per query (see `oql::compile::MAX_COST`).

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub timeout_ms: u64,
    pub per_user: usize,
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
});

pub fn settings() -> Settings {
    *SETTINGS
}

static IN_FLIGHT: LazyLock<Mutex<HashMap<Uuid, usize>>> = LazyLock::new(Mutex::default);

/// A search slot of one user; released when dropped.
#[derive(Debug)]
pub struct Permit {
    user: Uuid,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut map = IN_FLIGHT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = map.get_mut(&self.user) {
            *n -= 1;
            if *n == 0 {
                map.remove(&self.user);
            }
        }
    }
}

/// Take one of the user's search slots, or 429 if they are all busy.
pub fn acquire(user: Uuid) -> ApiResult<Permit> {
    acquire_with(user, settings().per_user)
}

fn acquire_with(user: Uuid, limit: usize) -> ApiResult<Permit> {
    let mut map = IN_FLIGHT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let n = map.entry(user).or_insert(0);
    if *n >= limit {
        return Err(ApiError::RateLimited);
    }
    *n += 1;
    Ok(Permit { user })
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

/// Ids of the projects `user` can see (the shared `project_role_of` rule).
pub async fn visible_projects(conn: &mut PgConnection, user: Uuid) -> ApiResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT p.id FROM projects p WHERE project_role_of($1, p.id) IS NOT NULL",
    )
    .bind(user)
    .fetch_all(conn)
    .await?)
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

    #[test]
    fn limits_concurrent_searches_per_user() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let first = acquire_with(a, 2).expect("1");
        let second = acquire_with(a, 2).expect("2");
        assert!(matches!(acquire_with(a, 2), Err(ApiError::RateLimited)));
        let other = acquire_with(b, 2).expect("other users are unaffected");
        drop(first);
        let third = acquire_with(a, 2).expect("a slot was released");
        drop((second, third, other));
        assert!(!IN_FLIGHT.lock().expect("lock").contains_key(&a));
    }
}
