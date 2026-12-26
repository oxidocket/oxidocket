// SPDX-License-Identifier: MPL-2.0

//! In-app notifications.
//!
//! **Producing.** Issue writes call [`queue`] (through [`issue_created`],
//! [`issue_changed`] and [`comment_written`]) inside their transaction. That
//! only enqueues a `notifications.fanout` job, so writes stay fast; the job
//! ([`run_job`]) works out who to tell, on commit, on any pod:
//!
//! | reason      | who                                                   |
//! |-------------|-------------------------------------------------------|
//! | `mentioned` | `@username` in a description, comment or page (new mentions) |
//! | `assigned`  | the new assignee                                      |
//! | `commented` | watchers, on a new comment                            |
//! | `updated`   | watchers, when issue fields change                    |
//! | `resolved`  | watchers, when the issue moves to a `done` status     |
//!
//! Reporters and assignees watch automatically; unwatching an issue stops
//! `commented`/`updated`/`resolved` for it (mentions and assignments still
//! arrive). Nobody is told about their own action, people who cannot see the
//! project are never told anything, and each person's [`Settings`] filter
//! the reasons. Every event by the same actor on the same issue or page folds into
//! one unread entry until it is read.
//!
//! **Pages** have mentions only, and no watchers. Their readers are often
//! many, and anybody can write in their own space, so a page cannot be used to
//! flood people. No mention is dropped for that:
//! * the same author mentioning the same person in the same page again within
//!   [`QUIET_HOURS`] is not news: that person has the first one, read or not;
//! * beyond [`MAX_UNREAD`] unread entries of one author in someone's inbox,
//!   the author's next mentions share one entry for each project. It counts
//!   them and names the newest [`MAX_PAGES`] of their pages. So nobody's inbox
//!   grows with how often one person mentions them, and nothing is lost
//!   without a trace. It names only pages that the reader can see, and says
//!   how many mentions there were beyond those that it could name;
//! * a job tells [`MAX_PEOPLE`] of those who can see the page and leaves the
//!   others to a next one.
//!
//! **Cost.** The deliveries of one person's activity are spread over time
//! ([`SHARE`]), so those of others need not wait for them. The badge counts the
//! newest [`MAX_COUNTED`] entries, and what is slow is given up ([`in_time`]).
//!
//! Three kinds are about no issue. `space_opened` tells the owner of a personal
//! space that an administrator opened it, `space_reassigned` a former owner that
//! one gave it to someone else, `space_imported` an owner that one imported their
//! space. They are what an owner can rely on, so nothing
//! an administrator does may remove or hide them: they are written at once,
//! also for a deactivated account, nobody can switch them off, they do not
//! depend on who owns the space now or on the setting for spaces, and no job
//! deletes them. Only their reader marks them read.
//!
//! **Reading.** Every query only returns notifications about issues and pages that the
//! user can still see (`visible!`), so losing access,
//! or switching the project's tickets off, hides them.
//! New and changed entries are pushed on the user's `user:<id>` SSE topic.

pub mod mentions;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    coord::{
        events::{Event, Events},
        jobs::{self, Job},
    },
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    pages::cards::{self, PageCard},
    search::guard::is_timeout,
    state::AppState,
    users::{UserRef, name},
    work::issues::Issue,
};

/// SQL: the reader of the notification `$n` can still see what it is about.
macro_rules! visible {
    ($n:literal) => {
        concat!(
            "CASE WHEN ",
            $n,
            ".issue_id IS NOT NULL
                  THEN ticket_role_of(",
            $n,
            ".user_id, ",
            $n,
            ".project_id) IS NOT NULL
                  WHEN ",
            $n,
            ".page_id IS NOT NULL THEN EXISTS (
                       SELECT 1 FROM pages g WHERE g.id = ",
            $n,
            ".page_id AND g.deleted_at IS NULL
                                               AND page_role_of(",
            $n,
            ".user_id, g.project_id) IS NOT NULL)
                  WHEN ",
            $n,
            ".page_ids IS NOT NULL THEN (
                       ",
            $n,
            ".events > cardinality(",
            $n,
            ".page_ids) AND page_role_of(",
            $n,
            ".user_id, ",
            $n,
            ".project_id) IS NOT NULL)
                       OR EXISTS (
                       SELECT 1 FROM pages g WHERE g.id = ANY(",
            $n,
            ".page_ids) AND g.deleted_at IS NULL
                                               AND page_role_of(",
            $n,
            ".user_id, g.project_id) IS NOT NULL)
                  ELSE ",
            $n,
            ".reasons && ARRAY['space_opened', 'space_reassigned', 'space_imported'] END"
        )
    };
}

/// The most people one job tells of a page.
pub const MAX_PEOPLE: usize = 100;
/// How long a repeated mention in a page is not news.
pub const QUIET_HOURS: i32 = 24;
/// Unread mentions in pages by one author that are entries of their own.
/// Beyond, they share one.
pub const MAX_UNREAD: i64 = 20;
/// The most pages named in a shared entry.
pub const MAX_PAGES: i32 = 20;
/// The most unread entries that the badge counts.
pub const MAX_COUNTED: i64 = 1000;
/// The deliveries of one person's activity in each second. The others follow.
pub const SHARE: i64 = 50;
/// How long reading an inbox, or counting for its badge, may take.
const TIMEOUT: &str = "2s";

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
    /// An administrator opened your personal space.
    SpaceOpened,
    /// An administrator gave your personal space to someone else.
    SpaceReassigned,
    /// An administrator imported your personal space from an archive.
    SpaceImported,
}

impl Reason {
    pub const ALL: [Self; 8] = [
        Self::Mentioned,
        Self::Assigned,
        Self::Commented,
        Self::Updated,
        Self::Resolved,
        Self::SpaceOpened,
        Self::SpaceReassigned,
        Self::SpaceImported,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mentioned => "mentioned",
            Self::Assigned => "assigned",
            Self::Commented => "commented",
            Self::Updated => "updated",
            Self::Resolved => "resolved",
            Self::SpaceOpened => "space_opened",
            Self::SpaceReassigned => "space_reassigned",
            Self::SpaceImported => "space_imported",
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
    /// The issue it is about, or the page.
    #[serde(default)]
    pub issue_id: Option<Uuid>,
    #[serde(default)]
    pub page_id: Option<Uuid>,
    pub actor_id: Uuid,
    /// Users newly mentioned (by id: a name never goes into a job).
    #[serde(default)]
    pub mentioned: Vec<Uuid>,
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
        self.mentioned.is_empty()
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
    // A second after the one that is `SHARE` jobs back.
    let due: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT run_at + interval '1 second' FROM jobs
          WHERE status = 'queued' AND kind = 'notifications.fanout' AND payload ->> 'actor_id' = $1
          ORDER BY run_at DESC OFFSET $2 LIMIT 1",
    )
    .bind(activity.actor_id.to_string())
    .bind(SHARE - 1)
    .fetch_optional(&mut *conn)
    .await?;
    // Nobody's job: administrators read jobs, and who mentions someone, maybe
    // in a page that they cannot open, is not theirs to know.
    let now = Utc::now();
    jobs::enqueue_at(&mut *conn, JOB, payload, due.map_or(now, |d| d.max(now))).await?;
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
            issue_id: Some(issue.id),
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
            issue_id: Some(after.id),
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
            issue_id: Some(issue_id),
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

/// After a page is created (`before` is `None`) or edited by `actor`.
pub async fn page_written(
    conn: &mut PgConnection,
    key: &SecretKey,
    actor: Option<Uuid>,
    page_id: Uuid,
    before: Option<&str>,
    body: &str,
) -> ApiResult<()> {
    let Some(actor_id) = actor else {
        return Ok(());
    };
    let mentioned = new_mentions(conn, key, before, body).await?;
    let activity = Activity {
        page_id: Some(page_id),
        actor_id,
        mentioned,
        at: Utc::now(),
        ..Activity::default()
    };
    queue(conn, &activity).await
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
        delivered = fan_out(&mut tx, &state.events, &activity).await?;
    }
    prune(&mut tx).await?;
    tx.commit().await?;
    Ok(json!({ "notified": delivered }))
}

/// Keep bookkeeping bounded: forget processed events and finished fan-out
/// jobs after a week.
async fn prune(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM notification_events WHERE id IN (
             SELECT id FROM notification_events WHERE processed_at < now() - interval '7 days' LIMIT 500)",
    )
    .execute(&mut *conn)
    .await?;
    jobs::prune(&mut *conn, JOB, &["succeeded"]).await
}

/// Who should hear about `a`, and why (before visibility and settings).
async fn audience(
    conn: &mut PgConnection,
    a: &Activity,
) -> sqlx::Result<BTreeMap<Uuid, BTreeSet<Reason>>> {
    let mut who: BTreeMap<Uuid, BTreeSet<Reason>> = BTreeMap::new();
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

/// Of `people`, by id, those for whom a mention in the page is news, and
/// whether it goes into the entry that they share (see the module docs).
async fn page_news(
    conn: &mut PgConnection,
    page: Uuid,
    actor: Uuid,
    people: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, bool)>> {
    sqlx::query_as(
        "SELECT u.id, (SELECT count(*) FROM notifications n
                        WHERE n.user_id = u.id AND n.actor_id = $3 AND n.page_id <> $2
                          AND n.read_at IS NULL) >= $5
           FROM unnest($1::uuid[]) AS u(id)
          WHERE NOT EXISTS (SELECT 1 FROM notifications n
                             WHERE n.page_id = $2 AND n.user_id = u.id AND n.actor_id = $3
                               AND n.updated_at > now() - make_interval(hours => $4))
            AND NOT EXISTS (SELECT 1 FROM notifications n
                             WHERE $2 = ANY(n.page_ids) AND n.user_id = u.id AND n.actor_id = $3
                               AND n.updated_at > now() - make_interval(hours => $4))
          ORDER BY u.id",
    )
    .bind(people)
    .bind(page)
    .bind(actor)
    .bind(QUIET_HOURS)
    .bind(MAX_UNREAD)
    .fetch_all(conn)
    .await
}

/// The project of what `a` is about; `None` if it is gone meanwhile.
async fn project_of(conn: &mut PgConnection, a: &Activity) -> sqlx::Result<Option<Uuid>> {
    if let Some(page) = a.page_id {
        // Held, so that deleting the page for good waits for the entries
        // written here, and never the other way round.
        return sqlx::query_scalar(
            "SELECT project_id FROM pages WHERE id = $1 AND deleted_at IS NULL FOR KEY SHARE",
        )
        .bind(page)
        .fetch_optional(conn)
        .await;
    }
    sqlx::query_scalar("SELECT project_id FROM issues WHERE id = $1")
        .bind(a.issue_id)
        .fetch_optional(conn)
        .await
}

async fn fan_out(conn: &mut PgConnection, events: &Events, a: &Activity) -> ApiResult<usize> {
    let Some(project_id) = project_of(conn, a).await? else {
        return Ok(0);
    };
    let who = audience(conn, a).await?;
    if who.is_empty() {
        return Ok(0);
    }
    let ids: Vec<Uuid> = who.keys().copied().collect();
    // Only active people who can see the project, with their settings.
    let allowed: Vec<(Uuid, bool, bool, bool, bool, bool)> = sqlx::query_as(
        "SELECT u.id, COALESCE(s.mentioned, true), COALESCE(s.assigned, true),
                COALESCE(s.commented, true), COALESCE(s.updated, true), COALESCE(s.resolved, true)
           FROM users u LEFT JOIN notification_settings s ON s.user_id = u.id
          WHERE u.id = ANY($1) AND u.is_active
            AND CASE WHEN $3 THEN page_role_of(u.id, $2) ELSE ticket_role_of(u.id, $2) END IS NOT NULL
          ORDER BY u.id",
    )
    .bind(&ids)
    .bind(project_id)
    .bind(a.page_id.is_some())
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
    let mut delivered = Vec::new();
    if let Some(page) = a.page_id {
        let mut news = page_news(conn, page, a.actor_id, &users).await?;
        if news.len() > MAX_PEOPLE {
            let rest = Activity {
                mentioned: news.split_off(MAX_PEOPLE).iter().map(|n| n.0).collect(),
                ..a.clone()
            };
            queue(conn, &rest).await?;
        }
        let shared: Vec<Uuid> = news.iter().filter(|n| n.1).map(|n| n.0).collect();
        users = news.iter().filter(|n| !n.1).map(|n| n.0).collect();
        // The only reason is that they are mentioned.
        reasons.truncate(users.len());
        delivered = upsert_all(conn, project_id, a, &users, &reasons).await?;
        delivered.extend(upsert_shared(conn, project_id, page, a, &shared).await?);
        users.extend(shared);
    } else if !users.is_empty() {
        // `users` is in id order (above, and in `page_news`), so concurrent
        // jobs take the unread rows' locks in the same order and cannot deadlock.
        delivered = upsert_all(conn, project_id, a, &users, &reasons).await?;
    }
    if users.is_empty() {
        return Ok(0);
    }
    // One count for the badges, then one round trip of events.
    let unread = unread_counts(conn, &users).await?;
    let batch: Vec<Event> = delivered
        .iter()
        .map(|(id, user_id)| {
            // `null`: it took too long, and the reader's badge goes up by one.
            let unread = unread
                .as_ref()
                .map(|u| u.get(user_id).copied().unwrap_or(0));
            Event::new(
                format!("user:{user_id}"),
                "notification.created",
                json!({ "id": id, "issue_id": a.issue_id, "page_id": a.page_id, "unread": unread }),
            )
        })
        .collect();
    events.publish_many(&mut *conn, &batch).await?;
    Ok(delivered.len())
}

/// `$unread`: the unique index on unread entries of the kind.
macro_rules! upsert {
    ($unread:literal) => {
        concat!(
            "INSERT INTO notifications AS n (id, user_id, issue_id, page_id, project_id, actor_id, reasons,
                                              fields, comment_id, comments, created_at, updated_at)
             SELECT x.id, x.user_id, $4, $11, $5, $6,
                    ARRAY(SELECT r FROM unnest(string_to_array(x.reasons, ',')) r ORDER BY r),
                    $7, $8, $9, $10, $10
               FROM unnest($1::uuid[], $2::uuid[], $3::text[]) AS x(id, user_id, reasons)
             ON CONFLICT ",
            $unread,
            " DO UPDATE SET
                    reasons = ARRAY(SELECT DISTINCT unnest(n.reasons || EXCLUDED.reasons) ORDER BY 1),
                    fields = ARRAY(SELECT DISTINCT unnest(n.fields || EXCLUDED.fields) ORDER BY 1),
                    comment_id = COALESCE(EXCLUDED.comment_id, n.comment_id),
                    events = n.events + 1,
                    comments = n.comments + EXCLUDED.comments,
                    updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at)
             RETURNING n.id, n.user_id"
        )
    };
}

/// Add an unread entry for each user, or fold this event into the one they
/// already have for this issue or page and actor (one statement; the unique index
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
    sqlx::query_as(if a.page_id.is_some() {
        upsert!("(user_id, page_id, actor_id) WHERE read_at IS NULL AND page_id IS NOT NULL")
    } else {
        upsert!("(user_id, issue_id, actor_id) WHERE read_at IS NULL")
    })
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
    .bind(a.page_id)
    .fetch_all(&mut *conn)
    .await
}

/// Count a mention in `page` in the entry that `users` have for many of them
/// by this author. The entry gets a new id: marking it read by the one that
/// its reader saw must not hide what came later.
async fn upsert_shared(
    conn: &mut PgConnection,
    project_id: Uuid,
    page: Uuid,
    a: &Activity,
    users: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    let new_ids: Vec<Uuid> = users.iter().map(|_| Uuid::now_v7()).collect();
    sqlx::query_as(
        "INSERT INTO notifications AS n (id, user_id, page_ids, project_id, actor_id, reasons, created_at, updated_at)
         SELECT x.id, x.user_id, ARRAY[$3::uuid], $4, $5, ARRAY['mentioned'], $6, $6
           FROM unnest($1::uuid[], $2::uuid[]) AS x(id, user_id)
         ON CONFLICT (user_id, actor_id, project_id) WHERE read_at IS NULL AND page_ids IS NOT NULL
         DO UPDATE SET
                id = EXCLUDED.id,
                page_ids = ($3::uuid || array_remove(n.page_ids, $3::uuid))[1:$7],
                events = n.events + CASE WHEN $3 = ANY(n.page_ids) THEN 0 ELSE 1 END,
                updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at)
         RETURNING n.id, n.user_id",
    )
    .bind(&new_ids)
    .bind(users)
    .bind(page)
    .bind(project_id)
    .bind(a.actor_id)
    .bind(a.at)
    .bind(MAX_PAGES)
    .fetch_all(&mut *conn)
    .await
}

/// Tell the owner of a personal space that an administrator opened it.
pub async fn space_opened(
    conn: &mut PgConnection,
    events: &Events,
    owner: Uuid,
    admin: Uuid,
    space: Uuid,
    access: Uuid,
) -> ApiResult<()> {
    let (reason, access) = (Reason::SpaceOpened, Some(access));
    about_space(conn, events, owner, Some(admin), space, reason, access).await
}

/// Tell the former owner of a personal space that an administrator (`None`: the
/// master key) gave it to someone else.
pub async fn space_reassigned(
    conn: &mut PgConnection,
    events: &Events,
    former_owner: Uuid,
    admin: Option<Uuid>,
    space: Uuid,
) -> ApiResult<()> {
    let reason = Reason::SpaceReassigned;
    about_space(conn, events, former_owner, admin, space, reason, None).await
}

/// Tell the owner of a personal space that an administrator imported it.
pub async fn space_imported(
    conn: &mut PgConnection,
    events: &Events,
    owner: Uuid,
    admin: Uuid,
    space: Uuid,
) -> ApiResult<()> {
    let reason = Reason::SpaceImported;
    about_space(conn, events, owner, Some(admin), space, reason, None).await
}

async fn about_space(
    conn: &mut PgConnection,
    events: &Events,
    person: Uuid,
    admin: Option<Uuid>,
    space: Uuid,
    reason: Reason,
    access: Option<Uuid>,
) -> ApiResult<()> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO notifications (id, user_id, project_id, space_access_id, actor_id, reasons)
         VALUES ($1, $2, $3, $4, $5, ARRAY[$6])",
    )
    .bind(id)
    .bind(person)
    .bind(space)
    .bind(access)
    .bind(admin)
    .bind(reason.as_str())
    .execute(&mut *conn)
    .await?;
    // Told in any case, with or without a number for the badge.
    let unread = unread_counts(conn, &[person]).await?;
    let unread = unread.map(|u| u.get(&person).copied().unwrap_or(0));
    let data = json!({ "id": id, "space_id": space, "unread": unread });
    let event = Event::new(format!("user:{person}"), "notification.created", data);
    events.publish(&mut *conn, &event).await?;
    Ok(())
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

/// Your personal space, which `actor` opened as an administrator, gave to
/// someone else, or imported from an archive.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotificationSpace {
    pub id: Uuid,
    /// For `space_opened`: why, in their words.
    pub reason: Option<String>,
    /// For `space_opened`: they can read it until then.
    pub access_expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Notification {
    pub id: Uuid,
    /// The issue it is about, if any. One of `issue`, `page` and `space` is set,
    /// or `more_pages_count` is not 0.
    pub issue: Option<NotificationIssue>,
    /// The page you are mentioned in.
    pub page: Option<PageCard>,
    /// When someone mentions you in many pages of a project, one entry stands
    /// for all of them: `page` is the newest that you can open, and these are
    /// the next, newest first.
    pub more_pages: Vec<PageCard>,
    /// How many mentions there are besides `page`. More than `more_pages` if
    /// there were too many to name them all. Then `page` can also be `null`,
    /// when you can open none of those that are named.
    pub more_pages_count: i64,
    /// For `space_opened`, `space_reassigned` and `space_imported`: the space, which may not be
    /// yours any more.
    pub space: Option<NotificationSpace>,
    /// Who did it (`null` if their account was deleted, or for the master
    /// admin API key).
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
struct IssueRow {
    issue_id: Option<Uuid>,
    number: Option<i64>,
    summary: Option<String>,
    project_key: Option<String>,
}

impl IssueRow {
    fn into_issue(self, project_id: Uuid) -> Option<NotificationIssue> {
        let project_key = self.project_key?;
        Some(NotificationIssue {
            id: self.issue_id?,
            key: format!("{project_key}-{}", self.number?),
            summary: self.summary?,
            project_id,
            project_key,
        })
    }
}

#[derive(sqlx::FromRow)]
struct AccessRow {
    #[sqlx(rename = "access_id")]
    id: Option<Uuid>,
    #[sqlx(rename = "access_reason")]
    reason: Option<String>,
    #[sqlx(rename = "access_expires_at")]
    expires_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    project_id: Uuid,
    page_id: Option<Uuid>,
    /// How many mentions a shared entry has beyond the pages that it names.
    unnamed: Option<i32>,
    #[sqlx(flatten)]
    issue: IssueRow,
    #[sqlx(flatten)]
    access: AccessRow,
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
    /// With the id of the access that its reason belongs to. `pages`: the
    /// page of each notification about one.
    fn into_notification(
        self,
        key: &SecretKey,
        pages: &HashMap<Uuid, PageCard>,
    ) -> (Option<Uuid>, Notification) {
        let r = self;
        let mut reasons: Vec<Reason> = r.reasons.iter().filter_map(|s| Reason::parse(s)).collect();
        reasons.sort();
        let about_space = reasons.iter().any(|r| {
            matches!(
                r,
                Reason::SpaceOpened | Reason::SpaceReassigned | Reason::SpaceImported
            )
        });
        let notification = Notification {
            id: r.id,
            issue: r.issue.into_issue(r.project_id),
            page: r.page_id.and_then(|id| pages.get(&id).cloned()),
            more_pages: Vec::new(),
            more_pages_count: r.unnamed.map_or(0, i64::from),
            space: about_space.then_some(NotificationSpace {
                id: r.project_id,
                reason: r.access.reason,
                access_expires_at: r.access.expires_at,
            }),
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
        };
        (r.access.id, notification)
    }
}

/// Keyset cursor: `(updated_at, id)` of the last entry.
pub type Cursor = (DateTime<Utc>, Uuid);

/// `work`, or `None` if it took too long. It only reads.
async fn in_time<T>(
    conn: &mut PgConnection,
    work: impl AsyncFnOnce(&mut PgConnection) -> ApiResult<T>,
) -> ApiResult<Option<T>> {
    let mut attempt = conn.begin().await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(TIMEOUT)
        .execute(&mut *attempt)
        .await?;
    let done = work(&mut attempt).await;
    // Rolled back in any case: in a transaction, this is a savepoint, and what
    // follows has all the time again.
    attempt.rollback().await?;
    match done {
        Ok(done) => Ok(Some(done)),
        Err(ApiError::Internal(e)) if e.downcast_ref().is_some_and(is_timeout) => {
            tracing::warn!("reading notifications took too long");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// `user_id`'s notifications, newest first, at most `limit + 1` rows.
pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    user_id: Uuid,
    unread_only: bool,
    after: Option<Cursor>,
    limit: u32,
) -> ApiResult<Vec<Notification>> {
    in_time(conn, async |conn| {
        read_list(conn, key, user_id, unread_only, after, limit).await
    })
    .await?
    .ok_or(ApiError::Overloaded)
}

async fn read_list(
    conn: &mut PgConnection,
    key: &SecretKey,
    user_id: Uuid,
    unread_only: bool,
    after: Option<Cursor>,
    limit: u32,
) -> ApiResult<Vec<Notification>> {
    let (after_at, after_id) = after.unzip();
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT n.id, n.project_id, n.page_id, n.events - cardinality(n.page_ids) AS unnamed, i.id AS issue_id, i.number, i.summary,
                CASE WHEN i.id IS NOT NULL THEN p.key END AS project_key,
                sa.id AS access_id, sa.reason AS access_reason, sa.expires_at AS access_expires_at,
                a.id AS actor_id, a.username_ct AS actor_username_ct,
                a.display_name_ct AS actor_display_name_ct,
                a.avatar_url_ct AS actor_avatar_url_ct, n.reasons, n.fields, n.comment_id, n.events, n.comments,
                n.created_at, n.updated_at, n.read_at
           FROM notifications n
           JOIN projects p ON p.id = n.project_id
      LEFT JOIN issues i ON i.id = n.issue_id
      LEFT JOIN space_access sa ON sa.id = n.space_access_id
      LEFT JOIN users a ON a.id = n.actor_id
          WHERE n.user_id = $1
            AND ",
        visible!("n"),
        " AND (NOT $2 OR n.read_at IS NULL)
            AND ($3::timestamptz IS NULL OR (n.updated_at, n.id) < ($3, $4))
          ORDER BY n.updated_at DESC, n.id DESC
          LIMIT $5"
    ))
    .bind(user_id)
    .bind(unread_only)
    .bind(after_at)
    .bind(after_id)
    .bind(i64::from(limit) + 1)
    .fetch_all(&mut *conn)
    .await?;
    let shared: Vec<Uuid> = rows
        .iter()
        .filter(|r| r.unnamed.is_some())
        .map(|r| r.id)
        .collect();
    let named = named_pages(conn, &shared).await?;
    let pages = rows.iter().filter_map(|r| r.page_id);
    let pages: Vec<Uuid> = pages.chain(named.iter().map(|m| m.1)).collect();
    let pages = cards::of(conn, key, &pages).await?;
    let mut inbox: Vec<_> = rows
        .into_iter()
        .map(|r| r.into_notification(key, &pages))
        .collect();
    for (id, page) in named {
        if let Some((_, n)) = inbox.iter_mut().find(|(_, n)| n.id == id)
            && let Some(card) = pages.get(&page).cloned()
        {
            if n.page.is_none() {
                n.page = Some(card);
            } else {
                n.more_pages.push(card);
                n.more_pages_count += 1;
            }
        }
    }
    let mut batch = crate::pi::Batch::new();
    for (access, n) in &mut inbox {
        if let Some(issue) = &mut n.issue {
            let owner = crate::work::issues::text_owner(issue.id, "summary");
            batch.text(owner, &mut issue.summary);
        }
        let reason = n.space.as_mut().and_then(|s| s.reason.as_mut());
        if let Some((access, reason)) = access.zip(reason) {
            batch.text(crate::spaces::admin::reason_owner(access), reason);
        }
    }
    batch.resolve(conn, key).await?;
    Ok(inbox.into_iter().map(|(_, n)| n).collect())
}

/// The pages that shared entries name, as far as their reader can see them:
/// `(entry, page)`, newest first.
async fn named_pages(conn: &mut PgConnection, entries: &[Uuid]) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT n.id, g.id
           FROM notifications n, unnest(n.page_ids) WITH ORDINALITY AS x(page_id, nr), pages g
          WHERE n.id = ANY($1) AND g.id = x.page_id AND g.deleted_at IS NULL
            AND page_role_of(n.user_id, g.project_id) IS NOT NULL
          ORDER BY n.id, x.nr",
    )
    .bind(entries)
    .fetch_all(conn)
    .await
}

/// How many of the newest [`MAX_COUNTED`] unread notifications of each of
/// `users` they can still see (nobody: 0). `None` if it took too long.
async fn unread_counts(
    conn: &mut PgConnection,
    users: &[Uuid],
) -> ApiResult<Option<BTreeMap<Uuid, i64>>> {
    in_time(conn, async |conn| {
        let counts: Vec<(Uuid, i64)> = sqlx::query_as(concat!(
            "SELECT n.user_id, count(*)
               FROM unnest($1::uuid[]) AS u(id), LATERAL (
                    SELECT * FROM notifications WHERE user_id = u.id AND read_at IS NULL
                     ORDER BY updated_at DESC, id DESC LIMIT $2) n
              WHERE ",
            visible!("n"),
            " GROUP BY n.user_id"
        ))
        .bind(users)
        .bind(MAX_COUNTED)
        .fetch_all(conn)
        .await?;
        Ok(counts.into_iter().collect())
    })
    .await
}

/// Unread notifications `user_id` can still see, at most [`MAX_COUNTED`].
pub async fn unread_count(conn: &mut PgConnection, user_id: Uuid) -> ApiResult<i64> {
    let counts = unread_counts(conn, &[user_id]).await?;
    let counts = counts.ok_or(ApiError::Overloaded)?;
    Ok(counts.get(&user_id).copied().unwrap_or(0))
}

/// Mark some (`Some(ids)`) or all of `user_id`'s visible notifications read, and tell their other tabs. Returns how many changed.
pub async fn mark_read(
    conn: &mut PgConnection,
    events: &Events,
    user_id: Uuid,
    ids: Option<&[Uuid]>,
) -> ApiResult<u64> {
    let marked = sqlx::query(concat!(
        "UPDATE notifications n SET read_at = now()
          WHERE n.user_id = $1 AND n.read_at IS NULL
            AND ($2::uuid[] IS NULL OR n.id = ANY($2)) AND ",
        visible!("n")
    ))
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
    /// Someone `@mentions` you in a description, a comment or a page.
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
            Reason::SpaceOpened | Reason::SpaceReassigned | Reason::SpaceImported => true,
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
///
/// In a private personal space, `reader` finds only its owner and themselves,
/// unless it is theirs: who else can see it is for its owner to know.
pub async fn mentionable(
    state: &AppState,
    reader: Uuid,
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
           JOIN projects p ON p.id = $1
          WHERE u.is_active
            AND (p.kind = 'team' OR p.visibility = 'internal' OR p.owner_id IN ($5, u.id) OR u.id = $5)
            AND project_role_of(u.id, $1) IS NOT NULL
            AND ($3::bytea[] IS NULL OR u.username_bidx = ANY($3))
          ORDER BY o.ord
          LIMIT $4",
    )
    .bind(project_id)
    .bind(&ordered)
    .bind(&bidx)
    .bind(i64::from(limit))
    .bind(reader)
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| crate::users::open_names(key, r).into())
        .collect())
}
