// SPDX-License-Identifier: MPL-2.0

//! The names of personal spaces: one namespace with usernames, ignoring case.
//!
//! The table `space_names` has every name in use or held; the SQL function
//! `claim_name` (migration 1003) is the one way in, and a trigger on `users`
//! calls it for usernames, however an account is written. A name that is given
//! up is held for 90 days for whoever had it, so old links and mentions do not
//! lead to somebody else.
//!
//! What a name check reveals: that a name is taken, never by what. A username,
//! a space (private or not) and a held name get the same message.

use std::time::Duration;

use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    users::{self, name::username_index, sealed::Column},
};

/// The name of a space, sealed for the project's id.
const NAME: Column = Column {
    name: "space_names.name",
};

/// Names that would pass for the instance or its staff, or that mean everybody.
/// Only spaces are refused them: accounts called `admin` are common.
const RESERVED: [&str; 38] = [
    "about",
    "abuse",
    "admin",
    "administrator",
    "all",
    "anonymous",
    "api",
    "everyone",
    "help",
    "here",
    "home",
    "info",
    "instance",
    "login",
    "me",
    "mod",
    "moderator",
    "new",
    "nobody",
    "null",
    "official",
    "oxidocket",
    "postmaster",
    "privacy",
    "public",
    "root",
    "security",
    "service",
    "settings",
    "shared",
    "space",
    "spaces",
    "staff",
    "support",
    "sysadmin",
    "system",
    "undefined",
    "webmaster",
];

/// Names a person may have on hold. More would let one person block names for
/// everybody by renaming a space again and again.
const MAX_HELD: i64 = 5;

pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&users::name::normalize_username(name).as_str())
}

/// What is wrong with a name for a space, apart from being taken.
pub fn errors(name: &str) -> Vec<String> {
    let mut errors = users::username_errors(name);
    if is_reserved(name) {
        errors.push("is reserved; choose another name".to_owned());
    }
    errors
}

/// The name of a space, or its id if that does not open (a damaged row).
pub fn open_name(key: &SecretKey, space: Uuid, ct: Option<&[u8]>) -> String {
    match ct.map(|ct| NAME.open(key, space, ct)) {
        Some(Ok(name)) => name,
        failed => {
            let error = failed.and_then(Result::err).map(|e| e.to_string());
            tracing::warn!(%space, error, "the stored name of a space does not open");
            space.to_string()
        }
    }
}

/// Which of these blind indexes a new account cannot have as its username.
pub async fn unavailable<'e>(
    db: impl PgExecutor<'e>,
    indexes: &[Vec<u8>],
) -> sqlx::Result<Vec<Vec<u8>>> {
    sqlx::query_scalar(
        "SELECT name_bidx FROM space_names n WHERE name_bidx = ANY($1) AND NOT name_open_to(n, NULL)",
    )
    .persistent(false)
    .bind(indexes)
    .fetch_all(db)
    .await
}

/// How long to wait for a name that someone else is taking or giving up. Others
/// hold one for milliseconds, but an import holds those of its new accounts until
/// it ends, which can take minutes.
#[derive(Debug, Clone, Copy)]
pub(super) enum Wait {
    /// For requests: 409 after a moment.
    Briefly,
    /// For an import, which would have to start again.
    AsNeeded,
}

const BRIEFLY: Duration = Duration::from_millis(500);

/// Give the space of `owner` (`None`: of nobody) a name, and hold the one it had.
/// False if the name is not for them.
///
/// Names come before `notification_areas` in the lock order, so call it before
/// the space or its owner changes.
pub(super) async fn set(
    conn: &mut PgConnection,
    key: &SecretKey,
    space: Uuid,
    owner: Option<Uuid>,
    name: &str,
    wait: Wait,
) -> ApiResult<bool> {
    let claim = async |conn: &mut PgConnection| claim(conn, key, space, owner, name).await;
    let done = match wait {
        Wait::Briefly => crate::db::waiting_at_most(conn, BRIEFLY, claim).await,
        Wait::AsNeeded => return claim(conn).await,
    };
    match done {
        Err(ApiError::Overloaded) => Err(ApiError::ConflictOf(
            "name_busy",
            "this name is being taken or given up right now; try again in a few minutes".into(),
        )),
        done => done,
    }
}

/// Whether a space of `person` (`None`: of nobody) could have this name. Why not is not said.
pub async fn available(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    person: Option<Uuid>,
    name: &str,
) -> ApiResult<bool> {
    let open: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM space_names n WHERE name_bidx = $1 AND NOT name_open_to(n, $2))",
    )
    .bind(username_index(key, name).as_slice())
    .bind(person)
    .fetch_one(db)
    .await?;
    Ok(open && !is_reserved(name))
}

async fn claim(
    conn: &mut PgConnection,
    key: &SecretKey,
    space: Uuid,
    owner: Option<Uuid>,
    name: &str,
) -> ApiResult<bool> {
    let index = username_index(key, name);
    let claimed: bool = sqlx::query_scalar("SELECT claim_name($1, $2, $3, $4)")
        .bind(index.as_slice())
        .bind(owner)
        .bind(space)
        .bind(NAME.seal(key, space, name))
        .fetch_one(&mut *conn)
        .await?;
    if claimed {
        release(conn, space, owner, Some(&index)).await?;
    }
    Ok(claimed)
}

/// The space gives up its name (all but `keep`), which is held for `owner`.
async fn release(
    conn: &mut PgConnection,
    space: Uuid,
    owner: Option<Uuid>,
    keep: Option<&[u8]>,
) -> ApiResult<()> {
    sqlx::query("SELECT release_space_name($1, $2, $3)")
        .bind(space)
        .bind(owner)
        .bind(keep)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// 409 once a person has more names on hold than they may.
pub(super) async fn check_held(conn: &mut PgConnection, owner: Uuid) -> ApiResult<()> {
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM space_names
          WHERE user_id = $1 AND released_at > now() - name_hold()",
    )
    .bind(owner)
    .fetch_one(&mut *conn)
    .await?;
    if held > MAX_HELD {
        return Err(ApiError::ConflictOf(
            "too_many_names",
            format!(
                "you gave up {MAX_HELD} names in the last 90 days; go back to one of them, or wait"
            ),
        ));
    }
    Ok(())
}

/// Forget names whose time on hold is over, but for those that someone is taking.
pub(super) async fn prune<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM space_names WHERE name_bidx IN
            (SELECT name_bidx FROM space_names WHERE released_at <= now() - name_hold()
                FOR UPDATE SKIP LOCKED)",
    )
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names_are_refused_in_any_case() {
        assert!(RESERVED.is_sorted());
        for name in ["admin", "Support", "SYSTEM"] {
            assert_eq!(errors(name), ["is reserved; choose another name"]);
        }
        assert_eq!(errors("ada"), Vec::<String>::new());
        assert_eq!(errors("no spaces").len(), 1);
    }

    #[test]
    fn a_name_opens_for_its_space_only() {
        let key = SecretKey::from_bytes([1; 32]);
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let ct = NAME.seal(&key, a, "Ada");
        assert_eq!(open_name(&key, a, Some(&ct)), "Ada");
        assert_eq!(open_name(&key, b, Some(&ct)), b.to_string());
        assert_eq!(open_name(&key, a, None), a.to_string());
    }
}
