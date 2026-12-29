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
//!   the author's next mentions share one entry for each project. So nobody's
//!   inbox grows with how often one person mentions them. The entry knows all
//!   of its pages (`notification_pages`), counts those that its reader can
//!   see, and names the newest [`MAX_PAGES`] of them;
//! * a job tells [`MAX_PEOPLE`] of those who can see the page and leaves the
//!   others to a next one.
//!
//! **Cost.** A delivery does not count: its event says that something is new,
//! and the client asks for the badge when it likes. Jobs take turns by whose
//! they are ([`crate::coord::jobs`]), so what one person does cannot hold up the
//! news of others.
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
//! user can still see, so losing access, or switching the project's tickets
//! off, hides them. Access is asked for once for each area (tickets, pages) of a
//! project (the SQL function
//! `notification_area_open`), and only for as many of them as a page of the inbox,
//! or the badge, needs: `notification_areas` has them by their newest entry. For
//! this, an entry's `project_id` follows its page (a trigger on `pages`).
//!
//! An area in which nothing can be shown is found out once ([`settle`]) and
//! then left out, until something may have changed that (see the migration
//! 1005). So hidden entries take no time and no room, however many they are.
//! The badge counts to [`MAX_COUNTED`]. Everything here has a time limit
//! ([`Limit`]), and what was found out until then is kept: whoever tries again
//! gets further.
//! New and changed entries are pushed on the user's `user:<id>` SSE topic.

pub mod mentions;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgExecutor, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::{Reach, Viewer},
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

/// SQL: the page `$id` is in the project that the notification `n` says (only
/// for that one, access was checked), and not in the trash. A subquery by id,
/// so that nothing makes the planner go through the pages of the project.
macro_rules! page_there {
    ($id:literal) => {
        concat!(
            "(SELECT g.project_id = n.project_id AND g.deleted_at IS NULL FROM pages g WHERE g.id = ",
            $id,
            ") IS TRUE"
        )
    };
}

/// SQL: what the notification `n` is about is there.
macro_rules! there {
    () => {
        concat!(
            "CASE WHEN n.page_id IS NOT NULL THEN ",
            page_there!("n.page_id"),
            " WHEN n.bundle IS NOT NULL THEN EXISTS (
                   SELECT 1 FROM notification_pages m WHERE m.bundle = n.bundle AND ",
            page_there!("m.page_id"),
            ") ELSE true END"
        )
    };
}

/// SQL, the start of a query: `seen`, those of the areas `$2` of the projects
/// `$3` that `$1`, who reaches `$reach` (see [`Reach`](crate::auth::Reach)), can open,
/// with their place `n` in these lists. They are asked for one by one, as far as the
/// rest of the query needs them.
macro_rules! seen {
    ($reach:literal) => {
        concat!(
            "WITH seen AS MATERIALIZED (
                 SELECT a.n, a.area, a.project_id
                   FROM unnest($2::text[], $3::uuid[]) WITH ORDINALITY AS a(area, project_id, n)
                  WHERE ",
            "notification_area_open($1, a.area, a.project_id, ",
            $reach,
            ")",
            ") "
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
pub const MAX_PAGES: usize = 20;
/// The most unread entries that the badge counts.
pub const MAX_COUNTED: i64 = 1000;
/// How many entries "mark all read" changes at once,
const PORTION: usize = 1000;
/// and how long it may take. What is left then stays unread.
const CLEARING: Duration = Duration::from_secs(3);
/// How long reading an inbox, or counting for its badge, may take.
const READING: Duration = Duration::from_secs(2);
/// How many areas are looked at first, and at most at once.
const FEW_AREAS: usize = 16;
const MANY_AREAS: usize = 512;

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
    /// An administrator opened your personal project.
    SpaceOpened,
    /// An administrator gave your personal project to someone else.
    SpaceReassigned,
    /// An administrator imported your personal project from an archive.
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
    // Nobody's job: administrators read jobs, and who mentions someone, maybe
    // in a page that they cannot open, is not theirs to know.
    jobs::enqueue_unnamed(&mut *conn, JOB, payload, activity.actor_id).await?;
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

/// The fan-out job: idempotent (keyed by the job id), one transaction. It does
/// not wait for long ([`jobs::Busy`]).
pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let activity: Activity = serde_json::from_value(job.payload.clone())
        .map_err(|e| jobs::Permanent(format!("bad notification payload: {e}")))?;
    let mut tx = state.db.begin().await?;
    let wait = format!("{}ms", state.config.notify_wait.as_millis());
    crate::db::wait_for_locks(&mut tx, &wait).await?;
    match tell(&mut tx, &state.events, job.id, activity).await {
        Ok(delivered) => {
            tx.commit().await?;
            Ok(json!({ "notified": delivered }))
        }
        Err(ApiError::Overloaded) => Err(jobs::Busy.into()),
        Err(e) => Err(e.into()),
    }
}

/// Tell people of `activity`, unless `job` did so already.
async fn tell(
    conn: &mut PgConnection,
    events: &Events,
    job: Uuid,
    activity: Activity,
) -> ApiResult<usize> {
    let fresh =
        sqlx::query("INSERT INTO notification_events (id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(job)
            .execute(&mut *conn)
            .await?
            .rows_affected()
            > 0;
    let mut delivered = 0usize;
    if fresh {
        delivered = fan_out(conn, events, activity).await?;
    }
    prune(conn).await?;
    Ok(delivered)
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
            AND NOT EXISTS (SELECT 1 FROM notification_pages m JOIN notifications n ON n.bundle = m.bundle
                             WHERE m.page_id = $2 AND n.user_id = u.id AND n.actor_id = $3
                               AND m.mentioned_at > now() - make_interval(hours => $4))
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

/// Hold what `a` is about, first its project, and return the project. `None`
/// if it is gone meanwhile. Whoever deletes it for good, or moves a page to
/// another project, waits for the entries written here, and never the other
/// way round.
async fn hold(conn: &mut PgConnection, a: &mut Activity) -> ApiResult<Option<Uuid>> {
    let (find, lock, id) = if a.page_id.is_some() {
        (
            "SELECT project_id FROM pages WHERE id = $1 AND deleted_at IS NULL",
            "SELECT project_id FROM pages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
            a.page_id,
        )
    } else {
        (
            "SELECT project_id FROM issues WHERE id = $1",
            "SELECT project_id FROM issues WHERE id = $1 FOR KEY SHARE",
            a.issue_id,
        )
    };
    let found: Option<Uuid> = sqlx::query_scalar(find)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(project_id) = found else {
        return Ok(None);
    };
    let personal: Option<bool> =
        sqlx::query_scalar("SELECT kind = 'personal' FROM projects WHERE id = $1 FOR KEY SHARE")
            .bind(project_id)
            .fetch_optional(&mut *conn)
            .await?;
    if personal == Some(true) {
        // Some changes of a space mark areas more than once. None may be new in
        // between, or they would not be locked in the order of the persons.
        sqlx::query("SELECT 1 FROM projects WHERE id = $1 FOR SHARE")
            .bind(project_id)
            .execute(&mut *conn)
            .await?;
    }
    let there: Option<Uuid> = sqlx::query_scalar(lock)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    if there.is_some_and(|now| now != project_id) {
        // Moved just now. Another job finds it there, and holds that project first.
        queue(conn, a).await?;
        return Ok(None);
    }
    if there.is_some() && a.comment_id.is_some() {
        // If it is gone, the entry is as if it had been deleted afterwards.
        a.comment_id = sqlx::query_scalar("SELECT id FROM comments WHERE id = $1 FOR KEY SHARE")
            .bind(a.comment_id)
            .fetch_optional(&mut *conn)
            .await?;
    }
    Ok(there)
}

/// What takes notifications with it when it is deleted for good.
#[derive(Debug, Clone, Copy)]
pub enum Subject {
    Pages,
    Issue,
    /// Entries about it stay, but refer to it no more.
    Comment,
}

/// Before `ids` are deleted: lock them, then the files that they and what goes
/// with them refer to, and then all notifications that a foreign key deletes or
/// changes with them. Without this, triggers and foreign keys would take the files
/// in several rounds and the notifications in any order, and everyone else takes
/// both by id.
pub async fn before_delete(
    conn: &mut PgConnection,
    what: Subject,
    ids: &[Uuid],
) -> sqlx::Result<()> {
    match what {
        Subject::Pages => {
            ids_of(
                conn,
                "SELECT id FROM pages WHERE id = ANY($1) ORDER BY id FOR UPDATE",
                ids,
            )
            .await?;
            let versions = "SELECT id FROM page_versions WHERE page_id = ANY($1)";
            let versions = ids_of(conn, versions, ids).await?;
            lock_files_of(conn, &[("pages", ids), ("page_versions", &versions)]).await?;
            let entries =
                "SELECT id FROM notifications WHERE page_id = ANY($1) ORDER BY id FOR UPDATE";
            ids_of(conn, entries, ids).await?;
        }
        Subject::Issue => {
            ids_of(
                conn,
                "SELECT id FROM issues WHERE id = ANY($1) ORDER BY id FOR UPDATE",
                ids,
            )
            .await?;
            // They go with it, and may be being deleted on their own.
            // And locked before the files, so that none gets another one meanwhile.
            let comments =
                "SELECT id FROM comments WHERE issue_id = ANY($1) ORDER BY id FOR UPDATE";
            let comments = ids_of(conn, comments, ids).await?;
            lock_files_of(conn, &[("issues", ids), ("comments", &comments)]).await?;
            let entries =
                "SELECT id FROM notifications WHERE issue_id = ANY($1) ORDER BY id FOR UPDATE";
            ids_of(conn, entries, ids).await?;
        }
        Subject::Comment => {
            let issues = "SELECT issue_id FROM comments WHERE id = ANY($1) ORDER BY id FOR UPDATE";
            let issues = ids_of(conn, issues, ids).await?;
            lock_files_of(conn, &[("comments", ids)]).await?;
            // By the ticket, for which there is an index.
            sqlx::query(
                "SELECT 1 FROM notifications WHERE issue_id = ANY($1) AND comment_id = ANY($2)
                  ORDER BY id FOR UPDATE",
            )
            .persistent(false)
            .bind(issues)
            .bind(ids)
            .execute(conn)
            .await?;
        }
    }
    Ok(())
}

/// What `sql` finds for the list `ids`. A list for the next statement goes through
/// here and not into a subquery: docs/ARCHITECTURE.md, Database.
async fn ids_of(
    conn: &mut PgConnection,
    sql: &'static str,
    ids: &[Uuid],
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(sql)
        .persistent(false)
        .bind(ids)
        .fetch_all(conn)
        .await
}

/// Lock the files that these rows of tables refer to, all at once and by id.
async fn lock_files_of(conn: &mut PgConnection, owners: &[(&str, &[Uuid])]) -> sqlx::Result<()> {
    let mut files: Vec<Uuid> = Vec::new();
    for (table, ids) in owners {
        let found: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT attachment_id FROM attachment_refs
              WHERE owner_table = $1 AND owner_id = ANY($2)",
        )
        .persistent(false)
        .bind(table)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await?;
        files.extend(found);
    }
    let lock = "SELECT id FROM attachments WHERE id = ANY($1) ORDER BY id FOR KEY SHARE";
    ids_of(conn, lock, &files).await?;
    Ok(())
}

async fn fan_out(conn: &mut PgConnection, events: &Events, mut a: Activity) -> ApiResult<usize> {
    let Some(project_id) = hold(conn, &mut a).await? else {
        return Ok(0);
    };
    let a = &a;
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
            AND CASE WHEN $3 THEN page_role_of(u.id, $2, 'in_person') ELSE ticket_role_of(u.id, $2) END IS NOT NULL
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
        let told: Vec<Uuid> = news.iter().map(|n| n.0).collect();
        expect(conn, &told, project_id, "pages", a).await?;
        let shared: Vec<Uuid> = news.iter().filter(|n| n.1).map(|n| n.0).collect();
        users = news.iter().filter(|n| !n.1).map(|n| n.0).collect();
        // The only reason is that they are mentioned.
        reasons.truncate(users.len());
        delivered = upsert_all(conn, project_id, a, &users, &reasons).await?;
        delivered.extend(upsert_shared(conn, project_id, page, a, &shared).await?);
        users.extend(shared);
    } else if !users.is_empty() {
        expect(conn, &users, project_id, "tickets", a).await?;
        delivered = upsert_all(conn, project_id, a, &users, &reasons).await?;
    }
    if users.is_empty() {
        return Ok(0);
    }
    let batch: Vec<Event> = delivered
        .iter()
        .map(|(id, person)| news(*person, *id, a.issue_id, a.page_id, None))
        .collect();
    events.publish_many(&mut *conn, &batch).await?;
    Ok(delivered.len())
}

/// Tells `person` that there is something new for them. No number: counting
/// takes time, and the client asks for the badge when it wants to show it.
fn news(
    person: Uuid,
    id: Uuid,
    issue_id: Option<Uuid>,
    page_id: Option<Uuid>,
    space_id: Option<Uuid>,
) -> Event {
    Event::new(
        format!("user:{person}"),
        "notification.created",
        json!({ "id": id, "issue_id": issue_id, "page_id": page_id, "space_id": space_id }),
    )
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
                    updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at), arrived_at = now()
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

/// Add `page` to the entry that `users` have for many mentions by this author.
/// The entry gets a new id: marking it read by the one that its reader saw
/// must not hide what came later.
async fn upsert_shared(
    conn: &mut PgConnection,
    project_id: Uuid,
    page: Uuid,
    a: &Activity,
    users: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    let new_ids = || -> Vec<Uuid> { users.iter().map(|_| Uuid::now_v7()).collect() };
    let entries: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "INSERT INTO notifications AS n (id, user_id, bundle, project_id, actor_id, reasons, created_at, updated_at)
         SELECT x.id, x.user_id, x.bundle, $4, $5, ARRAY['mentioned'], $6, $6
           FROM unnest($1::uuid[], $2::uuid[], $3::uuid[]) AS x(id, user_id, bundle)
         ON CONFLICT (user_id, actor_id, project_id) WHERE read_at IS NULL AND bundle IS NOT NULL
         DO UPDATE SET id = EXCLUDED.id, updated_at = GREATEST(n.updated_at, EXCLUDED.updated_at),
                       arrived_at = now()
         RETURNING n.id, n.user_id, n.bundle",
    )
    .bind(new_ids())
    .bind(users)
    .bind(new_ids())
    .bind(project_id)
    .bind(a.actor_id)
    .bind(a.at)
    .fetch_all(&mut *conn)
    .await?;
    let bundles: Vec<Uuid> = entries.iter().map(|e| e.2).collect();
    sqlx::query(
        "INSERT INTO notification_pages AS m (bundle, page_id, mentioned_at)
         SELECT unnest($1::uuid[]), $2, $3
         ON CONFLICT (bundle, page_id)
         DO UPDATE SET mentioned_at = GREATEST(m.mentioned_at, EXCLUDED.mentioned_at)",
    )
    .bind(&bundles)
    .bind(page)
    .bind(a.at)
    .execute(&mut *conn)
    .await?;
    Ok(entries.into_iter().map(|e| (e.0, e.1)).collect())
}

/// `users` may have something new to see in this area of the project, about
/// `a`. Before any entry is written: everything takes these locks first, and
/// then those of the entries that change, by id.
async fn expect(
    conn: &mut PgConnection,
    users: &[Uuid],
    project_id: Uuid,
    area: &str,
    a: &Activity,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO notification_areas AS a (user_id, project_id, area, updated_at)
         SELECT DISTINCT u.id, $2, $3, $4 FROM unnest($1::uuid[]) AS u(id) ORDER BY u.id
         ON CONFLICT (user_id, project_id, area)
         DO UPDATE SET shown = true, unread = true, updated_at = GREATEST(a.updated_at, EXCLUDED.updated_at)",
    )
    .bind(users)
    .bind(project_id)
    .bind(area)
    .bind(a.at)
    .execute(&mut *conn)
    .await?;
    // Nobody else adds one for them now: they would need the areas.
    let entries = if a.page_id.is_some() {
        "SELECT 1 FROM notifications
          WHERE user_id = ANY($1) AND actor_id = $2 AND read_at IS NULL
            AND (page_id = $3 OR (bundle IS NOT NULL AND project_id = $4))
          ORDER BY id FOR UPDATE"
    } else {
        "SELECT 1 FROM notifications
          WHERE user_id = ANY($1) AND actor_id = $2 AND read_at IS NULL
            AND issue_id = $3 AND project_id = $4
          ORDER BY id FOR UPDATE"
    };
    sqlx::query(entries)
        .bind(users)
        .bind(a.actor_id)
        .bind(a.page_id.or(a.issue_id))
        .bind(project_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Tell the owner of a personal project that an administrator opened it.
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

/// Tell the former owner of a personal project that an administrator (`None`: the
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

/// Tell the owner of a personal project that an administrator imported it.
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
    events
        .publish(&mut *conn, &news(person, id, None, None, Some(space)))
        .await?;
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

/// Your personal project, which `actor` opened as an administrator, gave to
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
    /// The issue it is about, if any. One of `issue`, `page` and `space` is set.
    pub issue: Option<NotificationIssue>,
    /// The page you are mentioned in.
    pub page: Option<PageCard>,
    /// When someone mentions you in many pages of a project, one entry stands
    /// for all of them: `page` is the newest that you can open, and these are
    /// the next (at most 19), newest first.
    pub more_pages: Vec<PageCard>,
    /// How many of those pages you can open, besides `page`. At most 999.
    pub more_pages_count: usize,
    /// For `space_opened`, `space_reassigned` and `space_imported`: the personal project, which may not be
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
    /// How many events were folded into this entry (for many pages: how many
    /// pages)...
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
    bundle: Option<Uuid>,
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
    /// cards of those that notifications name; `of_many`: the pages of each
    /// entry for many, newest first.
    fn into_notification(
        self,
        key: &SecretKey,
        pages: &HashMap<Uuid, PageCard>,
        of_many: &HashMap<Uuid, Vec<Uuid>>,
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
        let of_many = r.bundle.and_then(|b| of_many.get(&b));
        let mut named = r
            .page_id
            .as_slice()
            .iter()
            .chain(of_many.into_iter().flatten().take(MAX_PAGES))
            .filter_map(|id| pages.get(id).cloned());
        let notification = Notification {
            id: r.id,
            issue: r.issue.into_issue(r.project_id),
            page: named.next(),
            more_pages: named.collect(),
            more_pages_count: of_many.map_or(0, |p| p.len().saturating_sub(1)),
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
            events: of_many.map_or(r.events, |p| i32::try_from(p.len()).unwrap_or(i32::MAX)),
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

/// The time that something may take, over all of its steps.
struct Limit(Instant);

impl Limit {
    fn of(time: Duration) -> Self {
        Self(Instant::now() + time)
    }

    /// `work` in a transaction of its own (a savepoint in another one), so that
    /// what it changes is kept if a later step takes too long. `None` if this one
    /// does.
    async fn step<T>(
        &self,
        conn: &mut PgConnection,
        work: impl AsyncFnOnce(&mut PgConnection) -> ApiResult<T>,
    ) -> ApiResult<Option<T>> {
        let left = self.0.saturating_duration_since(Instant::now()).as_millis();
        if left == 0 {
            return Ok(None);
        }
        let mut step = conn.begin().await?;
        let before: String = sqlx::query_scalar("SELECT current_setting('statement_timeout')")
            .fetch_one(&mut *step)
            .await?;
        limit_statements(&mut step, &left.to_string()).await?;
        match work(&mut step).await {
            Ok(done) => {
                // In a savepoint, what follows has all the time again.
                limit_statements(&mut step, &before).await?;
                step.commit().await?;
                Ok(Some(done))
            }
            Err(ApiError::Internal(e)) if e.downcast_ref().is_some_and(is_timeout) => {
                step.rollback().await?;
                tracing::warn!("notifications took too long");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

async fn limit_statements(conn: &mut PgConnection, limit: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(limit)
        .execute(conn)
        .await?;
    Ok(())
}

/// The tickets, or the pages, of a project that someone has entries about.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Area {
    /// `tickets`, `pages` or `notices`.
    #[sqlx(rename = "area")]
    kind: String,
    project_id: Uuid,
    /// No entry in it is newer.
    updated_at: DateTime<Utc>,
}

/// Goes through the areas of a person that may have something to show, those
/// with the newest entries first.
struct Areas {
    user_id: Uuid,
    unread_only: bool,
    last: Option<Area>,
    size: usize,
    done: bool,
}

impl Areas {
    fn of(user_id: Uuid, unread_only: bool) -> Self {
        Self {
            user_id,
            unread_only,
            last: None,
            size: FEW_AREAS,
            done: false,
        }
    }

    /// The next ones, without those that have nothing since `floor`. None: that
    /// was all.
    async fn next(
        &mut self,
        conn: &mut PgConnection,
        floor: Option<DateTime<Utc>>,
    ) -> sqlx::Result<Vec<Area>> {
        macro_rules! next {
            ($which:literal) => {
                concat!(
                    "SELECT area, project_id, updated_at FROM notification_areas
                      WHERE user_id = $1 AND ",
                    $which,
                    "   AND updated_at >= COALESCE($2, '-infinity')
                        AND (updated_at, project_id, area) < (COALESCE($3, 'infinity'), $4, $5)
                      ORDER BY user_id DESC, updated_at DESC, project_id DESC, area DESC LIMIT $6"
                )
            };
        }
        if self.done {
            return Ok(Vec::new());
        }
        let areas: Vec<Area> = sqlx::query_as(if self.unread_only {
            next!("unread")
        } else {
            next!("shown")
        })
        .bind(self.user_id)
        .bind(floor)
        .bind(self.last.as_ref().map(|a| a.updated_at))
        .bind(self.last.as_ref().map_or(Uuid::max(), |a| a.project_id))
        .bind(self.last.as_ref().map_or("", |a| a.kind.as_str()))
        .bind(to_i64(self.size))
        .fetch_all(conn)
        .await?;
        self.done = areas.len() < self.size;
        self.size = (self.size * 2).min(MANY_AREAS);
        self.last = areas.last().cloned();
        Ok(areas)
    }
}

fn to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn columns(areas: &[Area]) -> (Vec<&str>, Vec<Uuid>) {
    (areas.iter().map(|a| (a.kind.as_str(), a.project_id))).unzip()
}

/// Which entries to look for.
struct Wanted {
    unread_only: bool,
    before: Option<Cursor>,
    since: Option<DateTime<Utc>>,
    /// In each area, the newest first, and in all together, in any order.
    each: usize,
    total: usize,
}

/// An entry, and which of the `areas` it is in (from 1).
type Found = (i64, DateTime<Utc>, Uuid);

/// The entries in `areas` that `viewer` can see now.
async fn look(
    conn: &mut PgConnection,
    viewer: Viewer,
    areas: &[Area],
    wanted: &Wanted,
) -> sqlx::Result<Vec<Found>> {
    macro_rules! look {
        ($unread:literal) => {
            concat!(
                seen!("$9"),
                "SELECT s.n, e.updated_at, e.id FROM seen s CROSS JOIN LATERAL (
                     SELECT n.updated_at, n.id FROM notifications n
                      WHERE n.user_id = $1 AND n.area = s.area AND n.project_id = s.project_id ",
                $unread,
                "       AND (n.updated_at, n.id) < (COALESCE($4::timestamptz, 'infinity'),
                                                    COALESCE($5::uuid, 'ffffffff-ffff-ffff-ffff-ffffffffffff'))
                        AND n.updated_at >= COALESCE($6::timestamptz, '-infinity')
                        AND ",
                there!(),
                "     ORDER BY n.updated_at DESC, n.id DESC LIMIT $7) e LIMIT $8"
            )
        };
    }
    let (names, projects) = columns(areas);
    let (before_at, before_id) = wanted.before.unzip();
    sqlx::query_as(if wanted.unread_only {
        look!("AND n.read_at IS NULL")
    } else {
        look!("")
    })
    .bind(viewer.user_id)
    .bind(names)
    .bind(projects)
    .bind(before_at)
    .bind(before_id)
    .bind(wanted.since)
    .bind(to_i64(wanted.each))
    .bind(to_i64(wanted.total))
    .bind(viewer.reach)
    .fetch_all(conn)
    .await
}

/// Leave out those of `areas` that have nothing to show, and nothing unread,
/// from now on. Always by all that the person can see, however little this
/// request may read.
///
/// A token that reaches less than its person must not decide this, or it would
/// hide entries from them.
///
/// First it holds them, and then it looks: see the migration 1005 for the locks
/// that keep this right while access changes. What someone else has locked stays
/// as it is.
async fn settle(conn: &mut PgConnection, user_id: Uuid, areas: &[Area]) -> sqlx::Result<()> {
    if areas.is_empty() {
        return Ok(());
    }
    let (names, projects) = columns(areas);
    let locked: Vec<Area> = sqlx::query_as(
        "SELECT h.area, h.project_id, a.updated_at
           FROM notification_areas_hold(array_fill($1::uuid, ARRAY[cardinality($2::text[])]), $2, $3::uuid[]) h
           JOIN notification_areas a USING (user_id, project_id, area)",
    )
    .bind(user_id)
    .bind(names)
    .bind(projects)
    .fetch_all(&mut *conn)
    .await?;
    let has = async |conn: &mut PgConnection, unread_only: bool| -> sqlx::Result<Vec<bool>> {
        let wanted = Wanted {
            unread_only,
            before: None,
            since: None,
            each: 1,
            total: locked.len(),
        };
        let mut has = vec![false; locked.len()];
        for (n, ..) in look(conn, Viewer::in_person(user_id), &locked, &wanted).await? {
            has[place(n)] = true;
        }
        Ok(has)
    };
    let shown = has(conn, false).await?;
    let unread = if shown.contains(&true) {
        has(conn, true).await?
    } else {
        shown.clone()
    };
    let (names, projects) = columns(&locked);
    sqlx::query(
        "UPDATE notification_areas a SET shown = x.shown, unread = x.unread
           FROM unnest($2::text[], $3::uuid[], $4::bool[], $5::bool[]) AS x(area, project_id, shown, unread)
          WHERE a.user_id = $1 AND a.project_id = x.project_id AND a.area = x.area
            AND (a.shown, a.unread) IS DISTINCT FROM (x.shown, x.unread)",
    )
    .bind(user_id)
    .bind(names)
    .bind(projects)
    .bind(shown)
    .bind(unread)
    .execute(conn)
    .await?;
    Ok(())
}

/// The place in a list of what SQL counted from 1.
fn place(n: i64) -> usize {
    usize::try_from(n - 1).unwrap_or_default()
}

/// Those of `areas` that nothing was `found` in.
fn without(areas: Vec<Area>, found: &[Found]) -> Vec<Area> {
    let has: BTreeSet<usize> = found.iter().map(|f| place(f.0)).collect();
    (areas.into_iter().enumerate())
        .filter(|(n, _)| !has.contains(n))
        .map(|(_, area)| area)
        .collect()
}

/// `viewer`'s notifications, newest first, at most `limit + 1` rows.
pub async fn list(
    conn: &mut PgConnection,
    key: &SecretKey,
    viewer: Viewer,
    unread_only: bool,
    after: Option<Cursor>,
    limit: u32,
) -> ApiResult<Vec<Notification>> {
    let time = Limit::of(READING);
    let want = usize::try_from(limit)
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let mut areas = Areas::of(viewer.user_id, unread_only);
    let mut newest: Vec<Cursor> = Vec::new();
    loop {
        // What is older than all that is found already is of no use.
        let since = newest.get(want - 1).map(|n| n.0);
        let step = time.step(conn, async |conn| {
            let some = areas.next(conn, since).await?;
            let wanted = Wanted {
                unread_only,
                before: after,
                since,
                each: want,
                total: usize::MAX,
            };
            let found = look(conn, viewer, &some, &wanted).await?;
            Ok((some, found))
        });
        let (some, found) = step.await?.ok_or(ApiError::Overloaded)?;
        if some.is_empty() {
            break;
        }
        newest.extend(found.iter().map(|f| (f.1, f.2)));
        newest.sort_unstable_by(|a, b| b.cmp(a));
        newest.truncate(want);
        let empty = without(some, &found);
        let step = time.step(conn, async |conn| {
            Ok(settle(conn, viewer.user_id, &empty).await?)
        });
        step.await?.ok_or(ApiError::Overloaded)?;
    }
    let ids: Vec<Uuid> = newest.into_iter().map(|n| n.1).collect();
    let step = time.step(conn, async |conn| details(conn, key, &ids).await);
    step.await?.ok_or(ApiError::Overloaded)
}

/// These entries, newest first. Their reader can see them.
async fn details(
    conn: &mut PgConnection,
    key: &SecretKey,
    ids: &[Uuid],
) -> ApiResult<Vec<Notification>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT n.id, n.project_id, n.page_id, n.bundle, i.id AS issue_id, i.number, i.summary,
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
          WHERE n.id = ANY($1)
          ORDER BY n.updated_at DESC, n.id DESC",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let bundles: Vec<Uuid> = rows.iter().filter_map(|r| r.bundle).collect();
    let of_many = pages_of_many(conn, &bundles).await?;
    let mut named: Vec<Uuid> = rows.iter().filter_map(|r| r.page_id).collect();
    named.extend(of_many.values().flat_map(|p| p.iter().take(MAX_PAGES)));
    let pages = cards::of(conn, key, &named).await?;
    let mut inbox: Vec<_> = rows
        .into_iter()
        .map(|r| r.into_notification(key, &pages, &of_many))
        .collect();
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

/// The pages of entries for many, newest first: the first [`MAX_COUNTED`] that
/// are there. Whoever can see such an entry can open them.
async fn pages_of_many(
    conn: &mut PgConnection,
    bundles: &[Uuid],
) -> sqlx::Result<HashMap<Uuid, Vec<Uuid>>> {
    if bundles.is_empty() {
        return Ok(HashMap::new());
    }
    let pages: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(concat!(
        "SELECT n.bundle, ARRAY(
                SELECT m.page_id FROM notification_pages m
                 WHERE m.bundle = n.bundle AND ",
        page_there!("m.page_id"),
        "
                 ORDER BY m.mentioned_at DESC, m.page_id DESC LIMIT $2)
           FROM notifications n WHERE n.bundle = ANY($1)"
    ))
    .bind(bundles)
    .bind(MAX_COUNTED)
    .fetch_all(conn)
    .await?;
    Ok(pages.into_iter().collect())
}

/// Unread notifications `viewer` can still see, at most [`MAX_COUNTED`].
pub async fn unread_count(conn: &mut PgConnection, viewer: Viewer) -> ApiResult<i64> {
    let time = Limit::of(READING);
    let most = usize::try_from(MAX_COUNTED).unwrap_or(usize::MAX);
    let mut areas = Areas::of(viewer.user_id, true);
    let mut count = 0;
    loop {
        let step = time.step(conn, async |conn| {
            let some = areas.next(conn, None).await?;
            let left = most - count;
            let wanted = Wanted {
                unread_only: true,
                before: None,
                since: None,
                each: left,
                total: left,
            };
            let found = look(conn, viewer, &some, &wanted).await?;
            Ok((some, found))
        });
        let (some, found) = step.await?.ok_or(ApiError::Overloaded)?;
        count += found.len();
        if some.is_empty() || count >= most {
            return Ok(to_i64(count));
        }
        let empty = without(some, &found);
        let step = time.step(conn, async |conn| {
            Ok(settle(conn, viewer.user_id, &empty).await?)
        });
        step.await?.ok_or(ApiError::Overloaded)?;
    }
}

/// Mark these of `viewer`'s visible notifications read, and tell their other
/// tabs. Returns how many changed.
pub async fn mark_read(
    conn: &mut PgConnection,
    events: &Events,
    viewer: Viewer,
    ids: &[Uuid],
) -> ApiResult<u64> {
    let time = Limit::of(READING);
    let step = time.step(conn, async |conn| {
        // In this order, as when pages move with their entries.
        sqlx::query(
            "SELECT 1 FROM notifications WHERE user_id = $1 AND id = ANY($2) ORDER BY id FOR UPDATE",
        )
        .bind(viewer.user_id)
        .bind(ids)
        .execute(&mut *conn)
        .await?;
        let done = sqlx::query(concat!(
            "UPDATE notifications n SET read_at = now()
              WHERE n.user_id = $1 AND n.read_at IS NULL AND n.id = ANY($2) AND ",
            "notification_area_open(n.user_id, n.area, n.project_id, $3)",
            " AND ",
            there!()
        ))
        .bind(viewer.user_id)
        .bind(ids)
        .bind(viewer.reach)
        .execute(conn)
        .await?;
        Ok(done.rows_affected())
    });
    let marked = step.await?.ok_or(ApiError::Overloaded)?;
    if marked > 0 {
        events
            .publish(&mut *conn, &were_read(viewer.user_id, Some(ids)))
            .await?;
    }
    Ok(marked)
}

/// `None`: all of them. No number, as in [`news`].
fn were_read(user_id: Uuid, ids: Option<&[Uuid]>) -> Event {
    Event::new(
        format!("user:{user_id}"),
        "notifications.read",
        json!({ "ids": ids }),
    )
}

/// Mark all of `viewer`'s visible notifications read, a portion at a time.
/// Those that arrive meanwhile stay unread, and so do hidden ones: nobody saw
/// them, and they may come back. Returns how many changed.
pub async fn mark_all_read(db: &PgPool, events: &Events, viewer: Viewer) -> ApiResult<u64> {
    let mut conn = db.acquire().await?;
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *conn)
        .await?;
    let time = Limit::of(CLEARING);
    let mut areas = Areas::of(viewer.user_id, true);
    let mut marked = 0;
    'all: loop {
        let step = time.step(&mut conn, async |conn| Ok(areas.next(conn, None).await?));
        let Some(some) = step.await?.filter(|some| !some.is_empty()) else {
            break;
        };
        loop {
            let step = time.step(&mut conn, async |conn| {
                Ok(mark_portion(conn, viewer, &some, now).await?)
            });
            let Some(portion) = step.await? else {
                break 'all;
            };
            marked += portion;
            if portion < PORTION {
                break;
            }
        }
        let step = time.step(&mut conn, async |conn| {
            Ok(settle(conn, viewer.user_id, &some).await?)
        });
        if step.await?.is_none() {
            break;
        }
    }
    let marked = u64::try_from(marked).unwrap_or(u64::MAX);
    if marked > 0 {
        events
            .publish(&mut *conn, &were_read(viewer.user_id, None))
            .await?;
    }
    Ok(marked)
}

/// Mark at most [`PORTION`] entries in `areas` read that had arrived by `now`,
/// but not those that something is just being added to: that is news.
async fn mark_portion(
    conn: &mut PgConnection,
    viewer: Viewer,
    areas: &[Area],
    now: DateTime<Utc>,
) -> sqlx::Result<usize> {
    let (names, projects) = columns(areas);
    let done = sqlx::query(concat!(
        seen!("$6"),
        ", portion AS MATERIALIZED (
             SELECT e.id FROM seen s CROSS JOIN LATERAL (
                 SELECT n.id FROM notifications n
                  WHERE n.user_id = $1 AND n.read_at IS NULL AND n.area = s.area AND n.project_id = s.project_id
                    AND n.arrived_at <= $4 AND ",
        there!(),
        "         ORDER BY n.updated_at, n.id LIMIT $5 FOR UPDATE SKIP LOCKED) e LIMIT $5)
         UPDATE notifications n SET read_at = now() FROM portion WHERE n.id = portion.id"
    ))
    .bind(viewer.user_id)
    .bind(names)
    .bind(projects)
    .bind(now)
    .bind(to_i64(PORTION))
    .bind(viewer.reach)
    .execute(conn)
    .await?;
    Ok(usize::try_from(done.rows_affected()).unwrap_or(usize::MAX))
}

/// An event of someone's own topic as `viewer` may learn of it: `None` if it
/// is about what a token does not reach. Events are written for the person.
pub async fn event_for(
    conn: &mut PgConnection,
    viewer: Viewer,
    mut event: Event,
) -> sqlx::Result<Option<Event>> {
    let name = match (event.kind.as_str(), viewer.reach) {
        (_, Reach::InPerson) => return Ok(Some(event)),
        ("space.updated", Reach::None) => return Ok(None),
        ("notification.created", _) => "id",
        ("notifications.read", _) => "ids",
        _ => return Ok(Some(event)),
    };
    let (one, many) = (event.data[name].as_str(), event.data[name].as_array());
    // `null`: all that they can see.
    if one.is_none() && many.is_none() {
        return Ok(Some(event));
    }
    let ids = (many.into_iter().flatten().filter_map(Value::as_str)).chain(one);
    let ids: Vec<Uuid> = ids.filter_map(|id| id.parse().ok()).collect();
    let seen: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT n.id FROM notifications n WHERE n.user_id = $1 AND n.id = ANY($2)
            AND notification_area_open(n.user_id, n.area, n.project_id, $3) AND ",
        there!(),
        " ORDER BY n.id"
    ))
    .bind(viewer.user_id)
    .bind(ids)
    .bind(viewer.reach)
    .fetch_all(conn)
    .await?;
    if seen.is_empty() {
        return Ok(None);
    }
    if many.is_some() {
        event.data[name] = json!(seen);
    }
    Ok(Some(event))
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
/// In a private personal project, `reader` finds only its owner and themselves,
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
            AND CASE WHEN p.kind = 'team' OR p.visibility = 'internal' OR p.owner_id IN ($5, u.id) OR u.id = $5
                     THEN project_role_of(u.id, $1, 'in_person') IS NOT NULL ELSE false END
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
