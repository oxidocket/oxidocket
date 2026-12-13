// SPDX-License-Identifier: MPL-2.0

//! Cluster-wide singletons via transaction-scoped advisory locks.

use sqlx::{PgPool, Postgres, Transaction};

/// Try to become the single runner of `name` across all pods. Hold the
/// returned transaction while working; dropping it releases the lock.
pub async fn try_singleton(
    db: &PgPool,
    name: &str,
) -> sqlx::Result<Option<Transaction<'static, Postgres>>> {
    let mut tx = db.begin().await?;
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
    Ok(got.then_some(tx))
}
