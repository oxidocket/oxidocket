//! Searching personal data that is encrypted at rest.
//!
//! `ILIKE` cannot see through ciphertext, so a fragment search reads every
//! sealed value, decrypts it in the application and filters there. The result
//! is a list of user ids that the caller feeds into its own SQL
//! (`OR id = ANY($n)`), so pagination, filters and counts stay in the
//! database and nothing decrypted is ever written back or logged.
//!
//! Call this only where the caller may see the value (administrators, for
//! email addresses): a match is itself information. Names can move onto the
//! same mechanism later by sealing them the way [`super::email`] does and
//! passing a predicate to [`ids_where_email`]-style scans.

use futures_util::TryStreamExt;
use sqlx::PgExecutor;
use uuid::Uuid;

use super::email;
use crate::{crypto::SecretKey, error::ApiResult};

/// Ids of users whose email address contains `fragment`, ignoring case (and
/// IDNA spelling). An empty fragment matches nobody. Rows that fail to open
/// (wrong key, damaged data) are skipped and reported by user id only.
pub async fn ids_matching_email<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    fragment: &str,
) -> ApiResult<Vec<Uuid>> {
    ids_where_email(db, key, |address| {
        email::contains_fragment(address, fragment)
    })
    .await
}

/// Ids of users whose decrypted email address satisfies `matches`. Streams the
/// rows, so memory stays flat however many users there are.
pub async fn ids_where_email<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    matches: impl Fn(&str) -> bool,
) -> ApiResult<Vec<Uuid>> {
    let mut rows = sqlx::query_as::<_, (Uuid, Vec<u8>)>(
        "SELECT id, email_ct FROM users WHERE email_ct IS NOT NULL",
    )
    .fetch(db);
    let mut ids = Vec::new();
    while let Some((id, ct)) = rows.try_next().await? {
        match email::open(key, id, &ct) {
            Ok(address) => {
                if matches(&address) {
                    ids.push(id);
                }
            }
            Err(e) => {
                tracing::warn!(user_id = %id, error = %e, "stored email does not open; skipped in search");
            }
        }
    }
    Ok(ids)
}

/// Ids of users whose stored address does not open (wrong or changed
/// `OXIDOCKET_SECRET_KEY`, damaged row): what the health check reports.
pub async fn unreadable_email_ids<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
) -> ApiResult<Vec<Uuid>> {
    let mut rows = sqlx::query_as::<_, (Uuid, Vec<u8>)>(
        "SELECT id, email_ct FROM users WHERE email_ct IS NOT NULL",
    )
    .fetch(db);
    let mut bad = Vec::new();
    while let Some((id, ct)) = rows.try_next().await? {
        if email::open(key, id, &ct).is_err() {
            bad.push(id);
        }
    }
    Ok(bad)
}
