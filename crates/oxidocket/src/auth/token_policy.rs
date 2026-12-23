// SPDX-License-Identifier: MPL-2.0

//! The maximum lifetime of API tokens (the instance setting
//! `max_token_lifetime_days`).
//!
//! * **One truth.** `api_tokens.expires_at` alone says when a token ends. The
//!   maximum is applied when that value is written: on creation, on an update,
//!   and to existing tokens when an administrator says so ([`apply`]).
//!   Authentication never looks at the setting.
//! * **From the creation.** The limit is `created_at` plus the maximum, so a
//!   token cannot be renewed forever: rotation needs a new one.
//! * **Every token** counts, also those for `/mcp` only. The operator's master
//!   admin API key is not in the table and has no maximum.
//! * **A day is 24 hours**, here and in SQL, whatever the time zone.
//! * **Races.** Whoever writes an expiry holds the settings row
//!   ([`settings::Lock`]). To change an existing token they then read the
//!   [`clock`]: a transaction that waited for a lock has an old `now()`, for
//!   which a token that was just expired still works. A new token is measured
//!   from `now()` on purpose, since that is its `created_at`.
//!
//! [`settings::Lock`]: crate::admin::settings::Lock

use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{admin::settings::Errors, coord::events::Events, error::ApiResult, users};

/// The maximums an administrator can choose, in days.
pub const CHOICES: [u32; 3] = [30, 90, 365];
/// How far past the limit a requested expiry may be, for clients that compute
/// "now + 90 days" with their own clock. The limit itself is stored.
const TOLERANCE: TimeDelta = TimeDelta::minutes(5);
/// The longest grace period, in days.
const MAX_GRACE_DAYS: u32 = 365;

/// SQL: token `t` is neither revoked nor expired at this moment. The one
/// definition, for every query that asks (its owner is another matter).
macro_rules! active {
    () => {
        "t.revoked_at IS NULL AND (t.expires_at IS NULL OR t.expires_at > statement_timestamp())"
    };
}
pub(crate) use active;

/// SQL: token `t` works at this moment and may do so for longer than `$1` days after its
/// creation. The one definition of "over the limit".
macro_rules! over_limit {
    () => {
        concat!(
            active!(),
            " AND (t.expires_at IS NULL
                   OR t.expires_at > t.created_at + make_interval(hours => $1 * 24))"
        )
    };
}

/// Why `days` cannot be the maximum, if it cannot.
pub fn days_error(days: u32) -> Option<String> {
    (!CHOICES.contains(&days))
        .then(|| "must be 30, 90 or 365 (days), or null for no maximum".into())
}

/// The database's time at this moment, not at the start of the transaction.
pub async fn clock<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<DateTime<Utc>> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(db)
        .await
}

/// A token as far as its expiry goes.
#[derive(Debug, Clone, Copy)]
pub struct Lifetime {
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

fn days(max: u32) -> TimeDelta {
    TimeDelta::days(i64::from(max))
}

/// `requested` as the database stores it.
fn stored(requested: DateTime<Utc>) -> DateTime<Utc> {
    requested.trunc_subsecs(6)
}

const PAST: &str = "must be in the future";

/// The expiry to store for a token created at `created_at`, or what is wrong
/// with the one requested.
pub fn for_new(
    max: Option<u32>,
    created_at: DateTime<Utc>,
    requested: Option<DateTime<Utc>>,
) -> Result<Option<DateTime<Utc>>, String> {
    let requested = requested.map(stored);
    if requested.is_some_and(|r| r <= created_at) {
        return Err(PAST.into());
    }
    let Some(max) = max else {
        return Ok(requested);
    };
    let limit = created_at + days(max);
    match requested {
        None => Err(required(max)),
        Some(r) if r > limit + TOLERANCE => Err(format!(
            "must be at most {max} days from now, the maximum on this instance"
        )),
        Some(r) => Ok(Some(r.min(limit))),
    }
}

/// The expiry to store when the owner of `token` asks for another one at
/// `now`. One that was kept over the limit can be shortened, never extended.
pub fn for_existing(
    max: Option<u32>,
    token: Lifetime,
    now: DateTime<Utc>,
    requested: Option<DateTime<Utc>>,
) -> Result<Option<DateTime<Utc>>, String> {
    let requested = requested.map(stored);
    if requested.is_some_and(|r| r <= now) {
        return Err(PAST.into());
    }
    let Some(max) = max else {
        return Ok(requested);
    };
    let Some(r) = requested else {
        return Err(required(max));
    };
    let limit = token.created_at + days(max);
    // A limit that has passed is no expiry to store.
    if limit > now && r <= limit + TOLERANCE {
        return Ok(Some(r.min(limit)));
    }
    if token.expires_at.is_none_or(|current| r <= current) {
        return Ok(Some(r));
    }
    let latest = token.expires_at.map_or(limit, |current| current.max(limit));
    Err(format!(
        "must be no later than {}: API tokens can last at most {max} days from their creation \
         on this instance. Create a new token instead",
        latest.format("%Y-%m-%dT%H:%M:%SZ")
    ))
}

fn required(max: u32) -> String {
    format!("is required: API tokens can last at most {max} days on this instance")
}

/// What a change of the maximum does to the tokens over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
#[schema(as = ExistingTokens)]
pub enum Existing {
    /// They stop working at once.
    ExpireNow,
    /// They stop working after this many days, or at their own maximum if
    /// that is later. None gets more time than it had.
    Grace {
        #[schema(minimum = 1, maximum = 365)]
        days: u32,
    },
    /// They keep their expiry.
    Keep,
}

/// What to answer when a tighter maximum comes without an [`Existing`].
pub const CHOOSE: &str = "is required when the maximum gets shorter. Say what happens to \
    existing tokens over it: {\"action\": \"expire_now\"}, {\"action\": \"grace\", \"days\": 30} \
    or {\"action\": \"keep\"}";

impl Existing {
    /// Parse the request member `existing_tokens`.
    pub fn parse(value: &Value) -> Result<Self, Errors> {
        let one = |field: &str, message: String| {
            let path = format!("existing_tokens{field}");
            Err(Errors::from([(path, vec![message])]))
        };
        let Some(object) = value.as_object() else {
            return one("", "must be an object with an action".into());
        };
        let known = |k: &&String| matches!(k.as_str(), "action" | "days");
        if let Some(unknown) = object.keys().find(|k| !known(k)) {
            return one(&format!(".{unknown}"), "is not a known member".into());
        }
        let days = object.get("days").filter(|d| !d.is_null());
        let action = match object.get("action").and_then(Value::as_str) {
            Some("expire_now") => Self::ExpireNow,
            Some("keep") => Self::Keep,
            Some("grace") => {
                let days = days
                    .and_then(Value::as_u64)
                    .and_then(|d| u32::try_from(d).ok())
                    .filter(|d| (1..=MAX_GRACE_DAYS).contains(d));
                return days.map_or_else(
                    || one(".days", format!("must be between 1 and {MAX_GRACE_DAYS}")),
                    |days| Ok(Self::Grace { days }),
                );
            }
            _ => return one(".action", "must be expire_now, grace or keep".into()),
        };
        if days.is_some() {
            return one(".days", "is only for the action grace".into());
        }
        Ok(action)
    }

    /// For the audit log: the action, its days and how many tokens changed.
    pub fn audit_data(self, tokens_changed: i64) -> Value {
        let mut data = json!(self);
        data["tokens_changed"] = json!(tokens_changed);
        data
    }
}

/// How many tokens a maximum would affect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::FromRow)]
pub struct OverLimit {
    pub tokens: i64,
    /// The people they belong to.
    pub owners: i64,
}

/// Count the tokens over a maximum of `max` days.
pub async fn over_limit<'e>(db: impl PgExecutor<'e>, max: u32) -> sqlx::Result<OverLimit> {
    sqlx::query_as(concat!(
        "SELECT count(*) AS tokens, count(DISTINCT t.user_id) AS owners FROM api_tokens t WHERE ",
        over_limit!()
    ))
    .bind(sql_days(max))
    .fetch_one(db)
    .await
}

fn sql_days(days: u32) -> i32 {
    i32::try_from(days).unwrap_or(i32::MAX / 24)
}

/// Do `action` to every token over a maximum of `max` days; returns how many
/// changed. Their owners' open tabs are told on commit, and event streams of
/// tokens that expired end. The
/// caller holds the settings row for update and audits.
pub async fn apply(
    conn: &mut PgConnection,
    events: &Events,
    max: u32,
    action: Existing,
) -> ApiResult<i64> {
    let grace = match action {
        Existing::Keep => return Ok(0),
        Existing::ExpireNow => None,
        Existing::Grace { days } => Some(sql_days(days)),
    };
    // By id, like everyone who locks several tokens.
    let over: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT t.id FROM api_tokens t WHERE ",
        over_limit!(),
        " ORDER BY t.id FOR UPDATE"
    ))
    .bind(sql_days(max))
    .fetch_all(&mut *conn)
    .await?;
    let now = clock(&mut *conn).await?;
    // LEAST ignores NULL: a token that never expires gets the new end. For
    // `expire_now` too: one may have run out since it was selected.
    let owners: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE api_tokens t SET expires_at = new.expires_at
           FROM (SELECT id, CASE WHEN $3::int IS NULL THEN LEAST(expires_at, $2)
                        ELSE LEAST(expires_at, GREATEST(created_at + make_interval(hours => $4 * 24),
                                                        $2 + make_interval(hours => $3 * 24)))
                        END AS expires_at
                   FROM api_tokens WHERE id = ANY($1)) new
          WHERE t.id = new.id AND t.expires_at IS DISTINCT FROM new.expires_at
      RETURNING t.user_id",
    )
    .bind(&over)
    .bind(now)
    .bind(grace)
    .bind(sql_days(max))
    .fetch_all(&mut *conn)
    .await?;
    let changed = i64::try_from(owners.len()).unwrap_or(i64::MAX);
    if action == Existing::ExpireNow {
        users::announce_revocations(conn, events, owners, "token.revoked").await?;
    } else {
        users::announce_token_updates(conn, events, owners).await?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    const US: TimeDelta = TimeDelta::microseconds(1);

    #[test]
    fn a_new_token_gets_at_most_the_maximum() {
        let now = at("2026-01-10T12:00:00.123456Z");
        let limit = now + TimeDelta::days(90);
        let new = |r| for_new(Some(90), now, Some(r));
        assert_eq!(new(now + US), Ok(Some(now + US)));
        assert_eq!(new(limit - US), Ok(Some(limit - US)));
        for r in [limit, limit + US, limit + TOLERANCE] {
            assert_eq!(new(r), Ok(Some(limit)), "{r}");
        }
        assert!(new(limit + TOLERANCE + US).unwrap_err().contains("90 days"));
        assert_eq!(new(now), Err(PAST.into()));
        assert!(
            for_new(Some(90), now, None)
                .unwrap_err()
                .contains("90 days")
        );

        assert_eq!(for_new(None, now, None), Ok(None));
        let far = at("2999-01-01T00:00:00Z");
        assert_eq!(for_new(None, now, Some(far)), Ok(Some(far)));
        assert_eq!(for_new(None, now, Some(now)), Err(PAST.into()));
    }

    #[test]
    fn a_kept_token_is_shortened_but_not_extended() {
        let created_at = at("2026-01-01T00:00:00Z");
        let now = at("2026-06-01T00:00:00Z");
        let current = at("2026-12-01T00:00:00Z");
        let token = Lifetime {
            created_at,
            expires_at: Some(current),
        };
        let ask = |r| for_existing(Some(90), token, now, Some(r));
        assert_eq!(ask(current), Ok(Some(current)));
        assert_eq!(ask(now + US), Ok(Some(now + US)));
        let refused = ask(current + US).unwrap_err();
        assert!(refused.contains("2026-12-01T00:00:00Z"), "{refused}");
        assert_eq!(ask(now), Err(PAST.into()));
        assert!(for_existing(Some(90), token, now, None).is_err());
        assert_eq!(for_existing(None, token, now, None), Ok(None));
    }

    #[test]
    fn what_was_done_is_recorded_without_empty_members() {
        assert_eq!(
            Existing::Grace { days: 7 }.audit_data(2),
            json!({ "action": "grace", "days": 7, "tokens_changed": 2 })
        );
        assert_eq!(
            Existing::Keep.audit_data(0),
            json!({ "action": "keep", "tokens_changed": 0 })
        );
    }
}
