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
//! same mechanism later by sealing them the way [`super::email`] does.
//!
//! A full scan costs about 46 ms at 50,000 users and more than 100 ms
//! end to end, so [`EmailDirectory`] keeps the decrypted, lower-cased
//! addresses in this pod's memory for a short, hard-bounded time. It is
//! dropped when an address changes anywhere in the cluster: write paths call
//! [`announce_email_change`] in their transaction, and every pod's
//! [`EmailDirectory`] listens to those events.

use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::TryStreamExt;
use sqlx::PgExecutor;
use tokio::sync::broadcast::error::TryRecvError;
use uuid::Uuid;

use super::email::{self, Fragment};
use crate::{
    coord::events::{self, Event, Events},
    crypto::SecretKey,
    error::ApiResult,
};

/// Event topic and kind that say "some email address changed".
pub const TOPIC: &str = "directory";
pub const EMAIL_CHANGED: &str = "email.changed";

/// The hard bound on how stale a cached directory may be, whatever happens to
/// the events (a missed notification, a restarted listener).
pub const MAX_AGE: Duration = Duration::from_secs(60);

/// Above this many users the directory is not cached (memory); every search
/// scans.
const MAX_CACHED: usize = 250_000;

/// Tell every pod that an email address changed (or a user with one was
/// created). Call it in the transaction of the change: it is delivered on
/// commit.
pub async fn announce_email_change<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<()> {
    events::notify(
        db,
        &[Event::new(TOPIC, EMAIL_CHANGED, serde_json::json!({}))],
    )
    .await
}

/// Ids of users whose email address contains `fragment`, ignoring case (and
/// IDNA spelling). An empty fragment matches nobody. Rows that fail to open
/// (wrong key, damaged data) are skipped. Always reads the database; see
/// [`EmailDirectory`] for the cached version the API uses.
pub async fn ids_matching_email<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    fragment: &str,
) -> ApiResult<Vec<Uuid>> {
    let wanted = Fragment::new(fragment);
    Ok(load(db, key)
        .await?
        .iter()
        .filter(|(_, address)| wanted.matches_lowered(address))
        .map(|(id, _)| *id)
        .collect())
}

/// Every user's decrypted address, lower-cased, streamed from the table.
/// Unreadable rows are skipped and reported once, by count and a few ids.
async fn load<'e>(db: impl PgExecutor<'e>, key: &SecretKey) -> ApiResult<Vec<(Uuid, String)>> {
    let mut rows = sqlx::query_as::<_, (Uuid, Vec<u8>)>(
        "SELECT id, email_ct FROM users WHERE email_ct IS NOT NULL",
    )
    .fetch(db);
    let mut out = Vec::new();
    let mut unreadable = Vec::new();
    while let Some((id, ct)) = rows.try_next().await? {
        match email::open(key, id, &ct) {
            Ok(address) => out.push((id, address.to_lowercase())),
            Err(_) => unreadable.push(id),
        }
    }
    if !unreadable.is_empty() {
        tracing::warn!(
            count = unreadable.len(),
            first = ?unreadable.iter().take(5).collect::<Vec<_>>(),
            "stored emails do not open; skipped in search"
        );
    }
    Ok(out)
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

struct Loaded {
    at: Instant,
    entries: Arc<Vec<(Uuid, String)>>,
}

/// The per-pod, hard-bounded cache behind the administrator's address search.
pub struct EmailDirectory {
    cached: RwLock<Option<Loaded>>,
    events: Mutex<tokio::sync::broadcast::Receiver<Event>>,
    /// Bumped whenever an invalidation is seen, so a scan that raced one is
    /// not stored.
    epoch: AtomicU64,
    max_age: Duration,
    /// One scan at a time: searches that arrive while it runs wait for it
    /// instead of each decrypting every address (a stampede on a cold cache).
    loading: tokio::sync::Mutex<()>,
}

impl EmailDirectory {
    /// Subscribes to `events` immediately, so no invalidation is missed.
    pub fn new(events: &Events) -> Self {
        Self::with_max_age(events, MAX_AGE)
    }

    pub fn with_max_age(events: &Events, max_age: Duration) -> Self {
        Self {
            cached: RwLock::new(None),
            events: Mutex::new(events.subscribe_topics([TOPIC])),
            epoch: AtomicU64::new(0),
            max_age,
            loading: tokio::sync::Mutex::new(()),
        }
    }

    /// Forget the cached directory now.
    pub fn invalidate(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut cached) = self.cached.write() {
            *cached = None;
        }
    }

    /// Whether a directory is currently held (for tests).
    pub fn is_loaded(&self) -> bool {
        self.cached.read().is_ok_and(|c| c.is_some())
    }

    /// Drain pending events; drop the cache if any says an address changed.
    fn apply_events(&self) {
        let Ok(mut rx) = self.events.lock() else {
            return self.invalidate();
        };
        let mut stale = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => stale |= ev.topic == TOPIC && ev.kind == EMAIL_CHANGED,
                Err(TryRecvError::Lagged(_)) => stale = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        drop(rx);
        if stale {
            self.invalidate();
        }
    }

    /// Store a scan that started when the epoch was `epoch`. An invalidation
    /// that arrived while scanning means the scan may be stale: it answers the
    /// search that made it, but is not kept. Neither is a directory too big to
    /// hold.
    fn keep(&self, epoch: u64, entries: &Arc<Vec<(Uuid, String)>>) {
        self.apply_events();
        if entries.len() <= MAX_CACHED
            && epoch == self.epoch.load(Ordering::SeqCst)
            && let Ok(mut cached) = self.cached.write()
        {
            *cached = Some(Loaded {
                at: Instant::now(),
                entries: Arc::clone(entries),
            });
        }
    }

    fn fresh(&self) -> Option<Arc<Vec<(Uuid, String)>>> {
        self.apply_events();
        let cached = self.cached.read().ok()?;
        let loaded = cached.as_ref()?;
        (loaded.at.elapsed() < self.max_age).then(|| Arc::clone(&loaded.entries))
    }

    /// [`ids_matching_email`] from the cache when it is fresh, else from a
    /// scan that refreshes it.
    pub async fn ids_matching<'e>(
        &self,
        db: impl PgExecutor<'e>,
        key: &SecretKey,
        fragment: &str,
    ) -> ApiResult<Vec<Uuid>> {
        let wanted = Fragment::new(fragment);
        let entries = if let Some(entries) = self.fresh() {
            entries
        } else {
            let _one_scan = self.loading.lock().await;
            if let Some(entries) = self.fresh() {
                return Ok(filter(&entries, &wanted));
            }
            let epoch = self.epoch.load(Ordering::SeqCst);
            let entries = Arc::new(load(db, key).await?);
            self.keep(epoch, &entries);
            entries
        };
        Ok(filter(&entries, &wanted))
    }
}

fn filter(entries: &[(Uuid, String)], wanted: &Fragment) -> Vec<Uuid> {
    entries
        .iter()
        .filter(|(_, address)| wanted.matches_lowered(address))
        .map(|(id, _)| *id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(n: usize) -> Arc<Vec<(Uuid, String)>> {
        Arc::new(
            (0..n)
                .map(|i| (Uuid::now_v7(), format!("user{i}@example.com")))
                .collect(),
        )
    }

    #[test]
    fn filtering_is_a_case_insensitive_substring_match_that_keeps_order() {
        let list = vec![
            (Uuid::from_u128(1), "ada@example.com".to_owned()),
            (Uuid::from_u128(2), "bob@xn--bcher-kva.example".to_owned()),
            (Uuid::from_u128(3), "carol@example.com".to_owned()),
        ];
        let ids = |q: &str| filter(&list, &Fragment::new(q));
        assert_eq!(ids("EXAMPLE.com"), [Uuid::from_u128(1), Uuid::from_u128(3)]);
        assert_eq!(ids("b\u{fc}cher"), [Uuid::from_u128(2)]);
        assert_eq!(ids("nobody"), Vec::<Uuid>::new());
        assert_eq!(ids("  "), Vec::<Uuid>::new());
    }

    #[test]
    fn a_scan_that_raced_an_invalidation_is_not_kept() {
        let dir = EmailDirectory::new(&Events::default());
        // No invalidation in between: kept.
        dir.keep(dir.epoch.load(Ordering::SeqCst), &entries(3));
        assert!(dir.is_loaded());
        // Invalidated while a scan was running: the cache is dropped and the
        // scan is not stored.
        let epoch = dir.epoch.load(Ordering::SeqCst);
        dir.invalidate();
        assert!(!dir.is_loaded());
        dir.keep(epoch, &entries(3));
        assert!(!dir.is_loaded());
    }

    #[test]
    fn events_drop_the_cache_and_the_age_bounds_it() {
        let events = Events::default();
        let dir = EmailDirectory::with_max_age(&events, Duration::from_millis(50));
        dir.keep(dir.epoch.load(Ordering::SeqCst), &entries(2));
        assert!(dir.fresh().is_some());
        events.deliver_local(Event::new("other", EMAIL_CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_some(), "other topics do not matter");
        events.deliver_local(Event::new(TOPIC, EMAIL_CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_none());
        dir.keep(dir.epoch.load(Ordering::SeqCst), &entries(2));
        assert!(dir.fresh().is_some());
        std::thread::sleep(Duration::from_millis(80));
        assert!(dir.fresh().is_none(), "the age bound");
    }

    #[test]
    fn a_directory_above_the_limit_is_not_kept() {
        let dir = EmailDirectory::new(&Events::default());
        dir.keep(dir.epoch.load(Ordering::SeqCst), &entries(MAX_CACHED + 1));
        assert!(!dir.is_loaded());
    }
}
