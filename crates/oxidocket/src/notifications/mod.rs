//! In-app notifications.
//!
//! **Producing.** Issue writes call [`queue`] (through [`issue_created`],
//! [`issue_changed`] and [`comment_written`]) inside their transaction. That
//! only enqueues a `notifications.fanout` job, so writes stay fast; the job
//! ([`run_job`]) works out who to tell, on commit, on any pod:
//!
//! | reason      | who                                                   |
//! |-------------|-------------------------------------------------------|
//! | `mentioned` | `@username` in a description or comment (new mentions) |
//! | `assigned`  | the new assignee                                      |
//! | `commented` | watchers, on a new comment                            |
//! | `updated`   | watchers, when issue fields change                    |
//! | `resolved`  | watchers, when the issue moves to a `done` status     |
//!
//! Reporters and assignees watch automatically; unwatching an issue stops
//! `commented`/`updated`/`resolved` for it (mentions and assignments still
//! arrive). Nobody is told about their own action, people who cannot see the
//! project are never told anything, and each person's [`Settings`] filter
//! the reasons. Every event by the same actor on the same issue folds into
//! one unread entry until it is read.
//!
//! **Reading.** Every query only returns notifications whose project the
//! user can still see (`project_role_of`), so losing access hides them.
//! New and changed entries are pushed on the user's `user:<id>` SSE topic.

pub mod mentions;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    coord::{
        events::{Event, Events},
        jobs::{self, Job},
    },
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    state::AppState,
    users::{UserRef, name},
    work::issues::Issue,
};

/// The background job kind that turns activity into notifications.
pub const JOB: &str = "notifications.fanout";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Mentioned,
    Assigned,
    Commented,
    Updated,
    Resolved,
}

impl Reason {
    pub const ALL: [Self; 5] = [
        Self::Mentioned,
        Self::Assigned,
        Self::Commented,
        Self::Updated,
        Self::Resolved,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mentioned => "mentioned",
            Self::Assigned => "assigned",
            Self::Commented => "commented",
            Self::Updated => "updated",
            Self::Resolved => "resolved",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

// ---------------------------------------------------------------- producing

/// What happened, as queued for the fan-out job.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub issue_id: Uuid,
    pub actor_id: Uuid,
    /// Users newly mentioned (by id: a name never goes into a job).
    #[serde(default)]
    pub mentioned: Vec<Uuid>,
    /// Usernames newly mentioned (lowercase), as queued by a release before
    /// names were encrypted. Still honoured when such a job runs; never written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    /// The new assignee, when the assignment changed.
    #[serde(default)]
    pub assigned_to: Option<Uuid>,
    /// Changed issue fields (watchers get `updated`).
    #[serde(default)]
    pub fields: Vec<String>,
    /// The issue entered a `done` status (watchers get `resolved`).
    #[serde(default)]
    pub resolved: bool,
    /// A new comment (watchers get `commented`).
    #[serde(default)]
    pub comment_id: Option<Uuid>,
    #[serde(default)]
    pub new_comment: bool,
    pub at: DateTime<Utc>,
}

impl Activity {
    fn is_empty(&self) -> bool {
        self.mentions.is_empty()
            && self.mentioned.is_empty()
            && self.assigned_to.is_none()
            && self.fields.is_empty()
            && !self.resolved
            && !self.new_comment
    }
}

/// Queue the fan-out for `activity` (atomic with the caller's transaction).
pub async fn queue(conn: &mut PgConnection, activity: &Activity) -> ApiResult<()> {
    if activity.is_empty() {
        return Ok(());
    }
    let payload = serde_json::to_value(activity).map_err(anyhow::Error::from)?;
    jobs::enqueue(&mut *conn, JOB, payload, Some(activity.actor_id)).await?;
    Ok(())
}

/// The users newly mentioned in `after` (compared with `before`), by id.
async fn new_mentions(
    conn: &mut PgConnection,
    key: &SecretKey,
    before: Option<&str>,
    after: &str,
) -> sqlx::Result<Vec<Uuid>> {
    let old = before.map(mentions::usernames).unwrap_or_default();
    let fresh: Vec<Vec<u8>> = mentions::usernames(after)
        .into_iter()
        .filter(|m| !old.contains(m))
        .map(|m| name::username_index(key, &m).to_vec())
        .collect();
    if fresh.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT id FROM users WHERE username_bidx = ANY($1) ORDER BY id")
        .bind(&fresh)
        .fetch_all(&mut *conn)
        .await
}

pub async fn issue_created(
    conn: &mut PgConnection,
    key: &SecretKey,
    actor: Uuid,
    issue: &Issue,
) -> ApiResult<()> {
    let mentioned = new_mentions(
        conn,
        key,
        None,
        issue.description.as_deref().unwrap_or_default(),
    )
    .await?;
    queue(
        conn,
        &Activity {
            issue_id: issue.id,
            actor_id: actor,
            mentioned,
            assigned_to: issue.assignee.as_ref().map(|a| a.id),
            at: issue.created_at,
            ..Activity::default()
        },
    )
    .await
}

/// After an issue change with the given changed `fields` (rank-only moves
/// notify nobody).
pub async fn issue_changed(
    conn: &mut PgConnection,
    key: &SecretKey,
    actor: Uuid,
    before: &Issue,
    after: &Issue,
    fields: &[&str],
) -> ApiResult<()> {
    let fields: Vec<String> = fields
        .iter()
        .filter(|f| **f != "rank")
        .map(|f| (*f).to_owned())
        .collect();
    if fields.is_empty() {
        return Ok(());
    }
    let resolved = fields.iter().any(|f| f == "status")
        && after.status.category == crate::work::statuses::StatusCategory::Done
        && before.status.category != crate::work::statuses::StatusCategory::Done;
    let assigned_to = after
        .assignee
        .as_ref()
        .map(|a| a.id)
        .filter(|_| fields.iter().any(|f| f == "assignee"));
    let mentioned = new_mentions(
        conn,
        key,
        before.description.as_deref(),
        after.description.as_deref().unwrap_or_default(),
    )
    .await?;
    queue(
        conn,
        &Activity {
            issue_id: after.id,
            actor_id: actor,
            mentioned,
            assigned_to,
            fields,
            resolved,
            at: after.updated_at,
            ..Activity::default()
        },
    )
    .await
}

/// After a comment is created (`before` is `None`) or edited.
#[allow(clippy::too_many_arguments)]
pub async fn comment_written(
    conn: &mut PgConnection,
    key: &SecretKey,
    actor: Uuid,
    issue_id: Uuid,
    comment_id: Uuid,
    before: Option<&str>,
    body: &str,
    at: DateTime<Utc>,
) -> ApiResult<()> {
    let mentioned = new_mentions(conn, key, before, body).await?;
    queue(
        conn,
        &Activity {
            issue_id,
            actor_id: actor,
            mentioned,
            comment_id: Some(comment_id),
            new_comment: before.is_none(),
            at,
            ..Activity::default()
        },
    )
    .await
}

/// The fan-out job: idempotent (keyed by the job id), one transaction.
pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let activity: Activity = serde_json::from_value(job.payload.clone())
        .map_err(|e| jobs::Permanent(format!("bad notification payload: {e}")))?;
    let mut tx = state.db.begin().await?;
    let fresh =
        sqlx::query("INSERT INTO notification_events (id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(job.id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
    let mut delivered = 0usize;
    if fresh {
        delivered = fan_out(&mut tx, &state.events, &state.config.secret_key, &activity).await?;
    }
    prune(&mut tx).await?;
    tx.commit().await?;
    Ok(json!({ "notified": delivered }))
}

/// Keep bookkeeping bounded: forget processed events and finished fan-out
/// jobs after a week (jobs are retried within hours, never weeks).
async fn prune(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM notification_events WHERE id IN (
             SELECT id FROM notification_events WHERE processed_at < now() - interval '7 days' LIMIT 500)",
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM jobs WHERE id IN (
             SELECT id FROM jobs WHERE kind = $1 AND status = 'succeeded'
                AND finished_at < now() - interval '7 days' LIMIT 500)",
    )
    .bind(JOB)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Who should hear about `a`, and why (before visibility and settings).
async fn audience(
    conn: &mut PgConnection,
    key: &SecretKey,
    a: &Activity,
) -> sqlx::Result<BTreeMap<Uuid, BTreeSet<Reason>>> {
    let mut who: BTreeMap<Uuid, BTreeSet<Reason>> = BTreeMap::new();
    // Jobs queued by an older release name the mentioned people by username.
    let legacy: Vec<Vec<u8>> = a
        .mentions
        .iter()
        .map(|m| name::username_index(key, m).to_vec())
        .collect();
    if !legacy.is_empty() {
        let ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE username_bidx = ANY($1)")
                .bind(&legacy)
                .fetch_all(&mut *conn)
                .await?;
        for id in ids {
            who.entry(id).or_default().insert(Reason::Mentioned);
        }
    }
    for id in &a.mentioned {
        who.entry(*id).or_default().insert(Reason::Mentioned);
    }
    if let Some(id) = a.assigned_to {
        who.entry(id).or_default().insert(Reason::Assigned);
    }
    let mut watcher_reasons = Vec::new();
    if a.new_comment {
        watcher_reasons.push(Reason::Commented);
    }
    if a.resolved {
        watcher_reasons.push(Reason::Resolved);
    } else if !a.fields.is_empty() {
        watcher_reasons.push(Reason::Updated);
    }
    if !watcher_reasons.is_empty() {
        let watchers: Vec<Uuid> =
            sqlx::query_scalar("SELECT user_id FROM issue_watchers WHERE issue_id = $1")
                .bind(a.issue_id)
                .fetch_all(&mut *conn)
                .await?;
        for id in watchers {
            who.entry(id)
                .or_default()
                .extend(watcher_reasons.iter().copied());
        }
    }
    // A new assignee hears `assigned`, not also that the assignee changed.
    if let Some(id) = a.assigned_to
        && a.fields.iter().all(|f| f == "assignee")
        && let Some(r) = who.get_mut(&id)
    {
        r.remove(&Reason::Updated);
    }
    who.remove(&a.actor_id);
    Ok(who)
}

async fn fan_out(
    conn: &mut PgConnection,
    events: &Events,
    key: &SecretKey,
    a: &Activity,
) -> ApiResult<usize> {
    let Some(project_id): Option<Uuid> =
        sqlx::query_scalar("SELECT project_id FROM issues WHERE id = $1")
            .bind(a.issue_id)
            .fetch_optional(&mut *conn)
            .await?
    else {
        return Ok(0); // deleted meanwhile
    };
    let who = audience(conn, key, a).await?;
    if who.is_empty() {
        return Ok(0);
    }
    let ids: Vec<Uuid> = who.keys().copied().collect();
    // Only active people who can see the project, with their settings.
    let allowed: Vec<(Uuid, bool, bool, bool, bool, bool)> = sqlx::query_as(
        "SELECT u.id, COALESCE(s.mentioned, true), COALESCE(s.assigned, true),
                COALESCE(s.commented, true), COALESCE(s.updated, true), COALESCE(s.resolved, true)
           FROM users u LEFT JOIN notification_settings s ON s.user_id = u.id
          WHERE u.id = ANY($1) AND u.is_active AND project_role_of(u.id, $2) IS NOT NULL
          ORDER BY u.id",
    )
    .bind(&ids)
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut users = Vec::new();
    let mut reasons = Vec::new();
    for (user_id, mentioned, assigned, commented, updated, resolved) in allowed {
        let settings = Settings {
            mentioned,
            assigned,
            commented,
            updated,
            resolved,
        };
        let wanted: Vec<&str> = who[&user_id]
            .iter()
            .filter(|r| settings.wants(**r))
            .map(|r| r.as_str())
            .collect();
        if !wanted.is_empty() {
            users.push(user_id);
            reasons.push(wanted.join(","));
        }
    }
    if users.is_empty() {
        return Ok(0);
    }
    // `users` is in id order (above), so concurrent jobs take the unread
    // rows' locks in the same order and cannot deadlock.
    let delivered = upsert_all(conn, project_id, a, &users, &reasons).await?;
    // One grouped count for the badges, then one round trip of events.
    let unread: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT n.user_id, count(*) FROM notifications n
          WHERE n.user_id = ANY($1) AND n.read_at IS NULL
            AND project_role_of(n.user_id, n.project_id) IS NOT NULL
          GROUP BY n.user_id",
    )
    .bind(&users)
    .fetch_all(&mut *conn)
    .await?;
    let unread: BTreeMap<Uuid, i64> = unread.into_iter().collect();
    let batch: Vec<Event> = delivered
        .iter()
        .map(|(id, user_id)| {
            Event::new(
                format!("user:{user_id}"),
                "notification.created",
                json!({ "id": id, "issue_id": a.issue_id, "unread": unread.get(user_id).copied().unwrap_or(0) }),
            )
        })
        .collect();
    events.publish_many(&mut *conn, &batch).await?;
    Ok(delivered.len())
}

/// Add an unread entry for each user, or fold this event into the one they
/// already have for this issue and actor (one statement; the unique index
/// on unread entries makes it safe under concurrent jobs). Returns
/// `(notification id, user id)` per user.
async fn upsert_all(
    conn: &mut PgConnection,
    project_id: Uuid,
    a: &Activity,
    users: &[Uuid],
    reasons: &[String],
) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    let new_ids: Vec<Uuid> = users.iter().map(|_| Uuid::now_v7()).collect();
    let mut fields = a.fields.clone();
    fields.sort();
    fields.dedup();
    sqlx::query_as(
        "INSERT INTO notifications AS n (id, user_id, issue_id, project_id, actor_id, reasons, fields,
                                          comment_id, comments, created_at, updated_at)
         SELECT x.id, x.user_id, $4, $5, $6,
                ARRAY(SELECT r FROM unnest(string_to_array(x.reasons, ',')) r ORDER BY r),
                $7, $8, $9, $10, $10
           FROM unnest($1::uuid[], $2::uuid[], $3::text[]) AS x(id, user_id, reasons)
         ON CONFLICT (user_id, issue_id, actor_id) WHERE read_at IS NULL DO UPDATE SET
                reasons = ARRAY(SELECT DISTINCT unnest(n.reasons || EXCLUDED.reasons) ORDER BY 1),
                fields = ARRAY(SELECT DISTINCT unnest(n.fields || EXCLUDED.fields) ORDER BY 1),
                comment_id = COALESCE(EXCLUDED.comment_id, n.comment_id),
                events = n.events + 1,
                comments = n.comments + EXCLUDED.comments,
                updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at)
         RETURNING n.id, n.user_id",
    )
    .bind(&new_ids)
    .bind(users)
    .bind(reasons)
    .bind(a.issue_id)
    .bind(project_id)
    .bind(a.actor_id)
    .bind(&fields)
    .bind(a.comment_id)
    .bind(i32::from(a.new_comment))
    .bind(a.at)
    .fetch_all(&mut *conn)
    .await
}

// ------------------------------------------------------------------ reading

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotificationIssue {
    pub id: Uuid,
    pub key: String,
    pub summary: String,
    pub project_id: Uuid,
    pub project_key: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Notification {
    pub id: Uuid,
    pub issue: NotificationIssue,
    /// Who did it (`null` if their account was deleted).
    pub actor: Option<UserRef>,
    /// Why you are told, most important first.
    pub reasons: Vec<Reason>,
    /// Issue fields that changed (for `updated`).
    pub fields: Vec<String>,
    /// The latest comment involved (for `commented` and comment mentions).
    pub comment_id: Option<Uuid>,
    /// How many events were folded into this entry...
    pub events: i32,
    /// ...and how many of them were comments (the rest were edits).
    pub comments: i32,
    pub created_at: DateTime<Utc>,
    /// The latest event; the inbox is ordered by it, newest first.
    pub updated_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    issue_id: Uuid,
    number: i64,
    summary: String,
    project_id: Uuid,
    project_key: String,
    actor_id: Option<Uuid>,
    actor_username_ct: Option<Vec<u8>>,
    actor_display_name_ct: Option<Vec<u8>>,
    actor_avatar_url_ct: Option<Vec<u8>>,
    reasons: Vec<String>,
    fields: Vec<String>,
    comment_id: Option<Uuid>,
    events: i32,
    comments: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
}

impl Row {
    fn into_notification(self, key: &SecretKey) -> Notification {
        let r = self;
        let mut reasons: Vec<Reason> = r.reasons.iter().filter_map(|s| Reason::parse(s)).collect();
        reasons.sort();
        Notification {
            id: r.id,
            issue: NotificationIssue {
                id: r.issue_id,
                key: format!("{}-{}", r.project_key, r.number),
                summary: r.summary,
                project_id: r.project_id,
                project_key: r.project_key,
            },
            actor: crate::users::user_ref(
                key,
                r.actor_id,
                r.actor_username_ct,
                r.actor_display_name_ct,
                r.actor_avatar_url_ct,
            ),
            reasons,
            fields: r.fields,
            comment_id: r.comment_id,
            events: r.events,
            comments: r.comments,
            created_at: r.created_at,
            updated_at: r.updated_at,
            read_at: r.read_at,
        }
    }
}

/// Keyset cursor: `(updated_at, id)` of the last entry.
pub type Cursor = (DateTime<Utc>, Uuid);

/// `user_id`'s notifications, newest first, at most `limit + 1` rows.
pub async fn list<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    user_id: Uuid,
    unread_only: bool,
    after: Option<Cursor>,
    limit: u32,
) -> ApiResult<Vec<Notification>> {
    let (after_at, after_id) = after.unzip();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT n.id, i.id AS issue_id, i.number, i.summary, p.id AS project_id, p.key AS project_key,
                a.id AS actor_id, a.username_ct AS actor_username_ct,
                a.display_name_ct AS actor_display_name_ct,
                a.avatar_url_ct AS actor_avatar_url_ct, n.reasons, n.fields, n.comment_id, n.events, n.comments,
                n.created_at, n.updated_at, n.read_at
           FROM notifications n
           JOIN issues i ON i.id = n.issue_id
           JOIN projects p ON p.id = n.project_id
      LEFT JOIN users a ON a.id = n.actor_id
          WHERE n.user_id = $1
            AND project_role_of($1, n.project_id) IS NOT NULL
            AND (NOT $2 OR n.read_at IS NULL)
            AND ($3::timestamptz IS NULL OR (n.updated_at, n.id) < ($3, $4))
          ORDER BY n.updated_at DESC, n.id DESC
          LIMIT $5",
    )
    .bind(user_id)
    .bind(unread_only)
    .bind(after_at)
    .bind(after_id)
    .bind(i64::from(limit) + 1)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| r.into_notification(key)).collect())
}

/// Unread notifications `user_id` can still see.
pub async fn unread_count<'e>(db: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM notifications n
          WHERE n.user_id = $1 AND n.read_at IS NULL
            AND project_role_of($1, n.project_id) IS NOT NULL",
    )
    .bind(user_id)
    .fetch_one(db)
    .await
}

/// Mark some (`Some(ids)`) or all of `user_id`'s visible notifications read,
/// and tell their other tabs. Returns how many changed.
pub async fn mark_read(
    conn: &mut PgConnection,
    events: &Events,
    user_id: Uuid,
    ids: Option<&[Uuid]>,
) -> ApiResult<u64> {
    let marked = sqlx::query(
        "UPDATE notifications n SET read_at = now()
          WHERE n.user_id = $1 AND n.read_at IS NULL
            AND ($2::uuid[] IS NULL OR n.id = ANY($2))
            AND project_role_of($1, n.project_id) IS NOT NULL",
    )
    .bind(user_id)
    .bind(ids)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if marked > 0 {
        let unread = unread_count(&mut *conn, user_id).await?;
        let event = Event::new(
            format!("user:{user_id}"),
            "notifications.read",
            json!({ "ids": ids, "unread": unread }),
        );
        events.publish(&mut *conn, &event).await?;
    }
    Ok(marked)
}

// ----------------------------------------------------------------- settings

/// Which notifications a person wants. All on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // one switch per reason: the API shape
#[schema(as = NotificationSettings)]
pub struct Settings {
    /// Someone `@mentions` you in a description or comment.
    pub mentioned: bool,
    /// Someone assigns an issue to you.
    pub assigned: bool,
    /// Someone comments on an issue you watch.
    pub commented: bool,
    /// Someone changes an issue you watch.
    pub updated: bool,
    /// An issue you watch is moved to done.
    pub resolved: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mentioned: true,
            assigned: true,
            commented: true,
            updated: true,
            resolved: true,
        }
    }
}

impl Settings {
    pub fn wants(&self, r: Reason) -> bool {
        match r {
            Reason::Mentioned => self.mentioned,
            Reason::Assigned => self.assigned,
            Reason::Commented => self.commented,
            Reason::Updated => self.updated,
            Reason::Resolved => self.resolved,
        }
    }
}

pub async fn settings<'e>(db: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<Settings> {
    Ok(sqlx::query_as(
        "SELECT mentioned, assigned, commented, updated, resolved
           FROM notification_settings WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(db)
    .await?
    .unwrap_or_default())
}

pub async fn save_settings<'e>(
    db: impl PgExecutor<'e>,
    user_id: Uuid,
    s: Settings,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO notification_settings (user_id, mentioned, assigned, commented, updated, resolved)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (user_id) DO UPDATE SET
            mentioned = EXCLUDED.mentioned, assigned = EXCLUDED.assigned,
            commented = EXCLUDED.commented, updated = EXCLUDED.updated,
            resolved = EXCLUDED.resolved, updated_at = now()",
    )
    .bind(user_id)
    .bind(s.mentioned)
    .bind(s.assigned)
    .bind(s.commented)
    .bind(s.updated)
    .bind(s.resolved)
    .execute(db)
    .await?;
    Ok(())
}

// ----------------------------------------------------------------- mentions

/// People who can see `project_id` and so can be mentioned there: matching
/// `q` (username or display name fragment), or exactly `usernames`.
///
/// Names are encrypted, so a fragment is matched against the per-pod
/// [`directory`](crate::users::directory) (cached, in memory: a keystroke
/// never reads or decrypts the table) and the database only checks who can
/// see the project and returns the first `limit` in the directory's order:
/// usernames that start with `q` first, then by display name.
pub async fn mentionable(
    state: &AppState,
    project_id: Uuid,
    q: Option<&str>,
    usernames: Option<&[String]>,
    limit: u32,
) -> ApiResult<Vec<UserRef>> {
    let key = &state.config.secret_key;
    let q = q.map(str::trim).filter(|q| !q.is_empty());
    if usernames.is_some_and(|n| n.len() > 100) {
        return Err(ApiError::invalid("usernames", "at most 100 usernames"));
    }
    let bidx: Option<Vec<Vec<u8>>> = usernames.map(|u| {
        u.iter()
            .map(|n| name::username_index(key, n).to_vec())
            .collect()
    });
    let snapshot = state.directory.snapshot(&state.db, key).await?;
    let ordered: Vec<Uuid> = match q {
        Some(q) => snapshot.autocomplete(q),
        None => snapshot.ids_by_display_name().to_vec(),
    };
    let rows: Vec<name::SealedNames> = sqlx::query_as(
        "SELECT u.id, u.username_ct, u.display_name_ct, u.avatar_url_ct
           FROM users u JOIN unnest($2::uuid[]) WITH ORDINALITY AS o(oid, ord) ON o.oid = u.id
          WHERE u.is_active AND project_role_of(u.id, $1) IS NOT NULL
            AND ($3::bytea[] IS NULL OR u.username_bidx = ANY($3))
          ORDER BY o.ord
          LIMIT $4",
    )
    .bind(project_id)
    .bind(&ordered)
    .bind(&bidx)
    .bind(i64::from(limit))
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| crate::users::open_names(key, r).into())
        .collect())
}
