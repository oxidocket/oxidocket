//! Searching and ordering personal data that is encrypted at rest.
//!
//! `ILIKE` and `ORDER BY` cannot see through ciphertext, so anything that
//! matches a fragment of a name or an address, or sorts by a name, works on a
//! [`Snapshot`]: every user's decrypted `(id, username, display name, email)`,
//! read once and kept in this pod's memory. A search yields user ids that the
//! caller feeds into its own SQL (`id = ANY($n)`, or a join on
//! `unnest($ids) WITH ORDINALITY` to order by them), so pagination, filters and
//! counts stay in the database and nothing decrypted is ever written back or
//! logged.
//!
//! **Who may search what.** A match is itself information. Usernames and
//! display names are visible to every signed-in user (they appear on every
//! issue), so anyone may match them. Email addresses are for administrators
//! only: callers must not ask [`Snapshot::ids_matching_email`] for anyone else.
//!
//! **Cost and staleness.** A full read decrypts three values per user (about
//! 0.2 s at 50,000 users), so [`UserDirectory`] keeps the snapshot for at most
//! [`MAX_AGE`] and drops it when a name or address changes anywhere in the
//! cluster: write paths call [`announce_change`] in their transaction, and
//! every pod's directory listens to those events. The hard bound holds
//! whatever happens to the events. The scan is single flight (searches that
//! arrive while it runs wait for it), so a stampede on a cold cache costs one
//! scan. Above [`LARGE`] users an event drops the snapshot only if it is at
//! least [`LARGE_MIN_AGE`] old, so a busy large instance rescans at most about
//! twice a minute however often people are renamed; its searches can be that
//! much staler than the usual bound.
//!
//! Orders: the users list is `(lower(username), id)`; sorting issues by an
//! assignee or reporter is the raw display name ([`Snapshot::display_ranks`]).
//! Both are byte order of the text, which is the order of a PostgreSQL `C`
//! collation and of the default collation on musl. A database with another
//! collation (`en_US.UTF-8` on glibc ignores case and punctuation at first
//! pass) used to sort differently; the order is now the same everywhere.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::TryStreamExt;
use sqlx::PgExecutor;
use tokio::sync::broadcast::error::TryRecvError;
use uuid::Uuid;

use super::{
    email::{self, Fragment},
    name,
};
use crate::{
    coord::events::{self, Event, Events},
    crypto::SecretKey,
    error::ApiResult,
};

/// Event topic and kinds that say "some user's name or address changed".
pub const TOPIC: &str = "directory";
pub const CHANGED: &str = "changed";
/// What releases before the names were encrypted published.
pub const EMAIL_CHANGED: &str = "email.changed";

/// The hard bound on how stale a cached directory may be, whatever happens to
/// the events (a missed notification, a restarted listener).
pub const MAX_AGE: Duration = Duration::from_secs(60);

/// Above this many users the directory counts as large: events drop it at
/// most every [`LARGE_MIN_AGE`].
pub const LARGE: usize = 250_000;
pub const LARGE_MIN_AGE: Duration = Duration::from_secs(30);

/// Changes announced by other pods always drop a small directory: keeping one
/// that predates the change could hide it for the whole [`MAX_AGE`]. (Large
/// directories are throttled by [`LARGE_MIN_AGE`].)
pub const EVENT_FLOOR: Duration = Duration::ZERO;

/// Tell every pod that a name or an address changed (or a user was created).
/// Call it in the transaction of the change: it is delivered on commit.
pub async fn announce_change<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<()> {
    events::notify(db, &[Event::new(TOPIC, CHANGED, serde_json::json!({}))]).await
}

/// [`announce_change`] under the name it had when only addresses were
/// searchable.
pub use announce_change as announce_email_change;

/// Sign-in sources, as a small number in [`Person`].
const SOURCES: [&str; 4] = ["local", "ldap", "saml", "oidc"];

/// One user as the directory sees them, decrypted. Kept small (it is held for
/// every user): lower-cased text only, and the raw display name only where it
/// differs from its lower-cased form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: Uuid,
    /// The address, lower-cased. Only ever used for administrators.
    email: Option<Box<str>>,
    username_lower: Box<str>,
    display_lower: Box<str>,
    /// The display name as written, when it is not all lower case.
    display_raw: Option<Box<str>>,
    pub is_active: bool,
    pub is_admin: bool,
    source: u8,
}

impl Person {
    pub fn new(id: Uuid, username: &str, display_name: &str, email: Option<&str>) -> Self {
        let display_lower = display_name.to_lowercase();
        Self {
            id,
            email: email.map(|e| e.to_lowercase().into()),
            username_lower: username.to_lowercase().into(),
            display_raw: (display_lower != display_name).then(|| display_name.into()),
            display_lower: display_lower.into(),
            is_active: true,
            is_admin: false,
            source: 0,
        }
    }

    /// With the account's state (what the users list filters on).
    #[must_use]
    pub fn with_account(mut self, is_active: bool, is_admin: bool, auth_source: &str) -> Self {
        self.is_active = is_active;
        self.is_admin = is_admin;
        self.source = SOURCES
            .iter()
            .position(|s| *s == auth_source)
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or(0);
        self
    }

    pub fn auth_source(&self) -> &'static str {
        SOURCES
            .get(usize::from(self.source))
            .copied()
            .unwrap_or("local")
    }

    /// The display name as written.
    pub fn display_name(&self) -> &str {
        self.display_raw.as_deref().unwrap_or(&self.display_lower)
    }

    /// The sort key of a display name: simple lower case, then as written
    /// (the same on every database collation, unlike `ORDER BY display_name`).
    pub fn display_key(&self) -> String {
        display_key(&self.display_lower, self.display_name())
    }
}

/// `lower` then `raw`, in one string that compares the way the pair does.
fn display_key(lower: &str, raw: &str) -> String {
    format!("{lower}\u{1}{raw}")
}

/// Everyone, decrypted, in `(lower(username), id)` order.
#[derive(Debug)]
pub struct Snapshot {
    people: Vec<Person>,
    /// The ids of `people`, in the same order.
    ids: Vec<Uuid>,
    index: HashMap<Uuid, usize>,
    ranks: OnceLock<Ranks>,
    by_display: OnceLock<Vec<Uuid>>,
}

/// People ordered by display name: `(ids, ranks)` for a join, and the sorted
/// distinct sort keys the ranks stand for.
#[derive(Debug)]
pub struct Ranks {
    pub ids: Vec<Uuid>,
    pub ranks: Vec<i32>,
    keys: Vec<String>,
}

impl Ranks {
    /// The sort key of rank `rank` (what a cursor holds instead of the rank,
    /// which changes when people come and go).
    pub fn key_of(&self, rank: i64) -> Option<&str> {
        let at = usize::try_from(rank / 2 - 1).ok()?;
        self.keys.get(at).map(String::as_str)
    }

    /// The rank a cursor holding `key` stands at now: that of the key if it
    /// is still there, else the odd rank between its neighbours.
    pub fn rank_for(&self, key: &str) -> i64 {
        let before = self.keys.partition_point(|k| k.as_str() < key);
        let rank = i64::try_from(before).unwrap_or(i64::MAX) * 2;
        if self.keys.get(before).is_some_and(|k| k == key) {
            rank + 2
        } else {
            rank + 1
        }
    }
}

impl Snapshot {
    pub fn new(mut people: Vec<Person>) -> Self {
        people.sort_by(|a, b| (&a.username_lower, a.id).cmp(&(&b.username_lower, b.id)));
        let index = people.iter().enumerate().map(|(n, p)| (p.id, n)).collect();
        let ids = people.iter().map(|p| p.id).collect();
        Self {
            people,
            ids,
            index,
            ranks: OnceLock::new(),
            by_display: OnceLock::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.people.len()
    }

    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }

    /// Where `id` stands in `(lower(username), id)` order.
    pub fn position(&self, id: Uuid) -> Option<usize> {
        self.index.get(&id).copied()
    }

    pub fn get(&self, id: Uuid) -> Option<&Person> {
        self.index.get(&id).map(|&n| &self.people[n])
    }

    /// Everyone, in `(lower(username), id)` order.
    pub fn people(&self) -> &[Person] {
        &self.people
    }

    /// Everyone's id, in `(lower(username), id)` order.
    pub fn ids_by_username(&self) -> &[Uuid] {
        &self.ids
    }

    /// How many people sort at or before `(lowered username, id)`: the
    /// position a keyset cursor `(lower(username), id)` stands at, whether or
    /// not that user still exists.
    pub fn position_after_username(&self, lowered_username: &str, id: Uuid) -> usize {
        self.people
            .partition_point(|p| (&*p.username_lower, p.id) <= (lowered_username, id))
    }

    /// Users whose username or display name contains `fragment`, ignoring
    /// case, in `(lower(username), id)` order. An empty fragment matches nobody.
    pub fn ids_matching_names(&self, fragment: &str) -> Vec<Uuid> {
        let wanted = fragment.trim().to_lowercase();
        if wanted.is_empty() {
            return Vec::new();
        }
        self.people
            .iter()
            .filter(|p| p.username_lower.contains(&wanted) || p.display_lower.contains(&wanted))
            .map(|p| p.id)
            .collect()
    }

    /// Users whose display name is exactly `name`, ignoring case.
    pub fn ids_with_display_name(&self, name: &str) -> Vec<Uuid> {
        let wanted = name.to_lowercase();
        self.people
            .iter()
            .filter(|p| *p.display_lower == *wanted)
            .map(|p| p.id)
            .collect()
    }

    /// Users whose display name or username is exactly `name`, ignoring case.
    pub fn ids_named(&self, name: &str) -> Vec<Uuid> {
        let wanted = name.to_lowercase();
        self.people
            .iter()
            .filter(|p| *p.display_lower == *wanted || *p.username_lower == *wanted)
            .map(|p| p.id)
            .collect()
    }

    /// Users whose email address contains `fragment` (case-insensitive, also
    /// through IDNA). **Administrators only**: see the module docs.
    pub fn ids_matching_email(&self, fragment: &str) -> Vec<Uuid> {
        let wanted = Fragment::new(fragment);
        self.people
            .iter()
            .filter(|p| {
                p.email
                    .as_deref()
                    .is_some_and(|e| wanted.matches_lowered(e))
            })
            .map(|p| p.id)
            .collect()
    }

    /// Everyone's id in `(lower(display name), id)` order: how people are
    /// listed where no name was typed (the `@` autocomplete, project members).
    pub fn ids_by_display_name(&self) -> &[Uuid] {
        self.by_display.get_or_init(|| {
            let mut order: Vec<&Person> = self.people.iter().collect();
            order.sort_by(|a, b| (&a.display_lower, a.id).cmp(&(&b.display_lower, b.id)));
            order.into_iter().map(|p| p.id).collect()
        })
    }

    /// People whose username or display name contains `fragment` (ignoring
    /// case), best first for an autocomplete: usernames that start with it,
    /// then by `(lower(display name), id)`. An empty fragment matches nobody.
    pub fn autocomplete(&self, fragment: &str) -> Vec<Uuid> {
        let wanted = fragment.trim().to_lowercase();
        if wanted.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<&Person> = self
            .people
            .iter()
            .filter(|p| p.username_lower.contains(&wanted) || p.display_lower.contains(&wanted))
            .collect();
        hits.sort_by(|a, b| {
            let key = |p: &Person| {
                (
                    !p.username_lower.starts_with(&wanted),
                    p.display_lower.clone(),
                    p.id,
                )
            };
            key(a).cmp(&key(b))
        });
        hits.into_iter().map(|p| p.id).collect()
    }

    /// Users whose username or display name contains `fragment`, those that
    /// start with it first, then by `(lower(username), id)`: what the OQL
    /// editor suggests. An empty fragment matches everyone.
    pub fn suggest_users(&self, fragment: &str) -> Vec<Uuid> {
        let wanted = fragment.trim().to_lowercase();
        let (mut starting, mut containing) = (Vec::new(), Vec::new());
        for p in &self.people {
            if p.username_lower.starts_with(&wanted) || p.display_lower.starts_with(&wanted) {
                starting.push(p.id);
            } else if p.username_lower.contains(&wanted) || p.display_lower.contains(&wanted) {
                containing.push(p.id);
            }
        }
        starting.extend(containing);
        starting
    }

    /// Everyone's rank by display name, for `ORDER BY assignee`: ranks are even
    /// numbers (2, 4, ...), equal names share one, and the order is the
    /// simple lower-cased name, then the name as written (see
    /// [`Person::display_key`]). Joined as `unnest(ids, ranks)`.
    pub fn display_ranks(&self) -> &Ranks {
        self.ranks.get_or_init(|| {
            let mut order: Vec<(String, Uuid)> = self
                .people
                .iter()
                .map(|p| (p.display_key(), p.id))
                .collect();
            order.sort();
            let mut keys: Vec<String> = Vec::new();
            let (mut ids, mut ranks) = (
                Vec::with_capacity(order.len()),
                Vec::with_capacity(order.len()),
            );
            for (key, id) in order {
                if keys.last() != Some(&key) {
                    keys.push(key);
                }
                ids.push(id);
                ranks.push(i32::try_from(keys.len() * 2).unwrap_or(i32::MAX));
            }
            Ranks { ids, ranks, keys }
        })
    }
}

/// Read everyone, decrypted. Rows that do not open are skipped and reported
/// once, by count and a few ids; users whose names are not sealed yet (an older
/// pod created them, housekeeping has not caught up) are not listed.
async fn load<'e>(db: impl PgExecutor<'e>, key: &SecretKey) -> ApiResult<Snapshot> {
    let mut rows =
        sqlx::query_as::<_, (Uuid, Vec<u8>, Vec<u8>, Option<Vec<u8>>, bool, bool, String)>(
            "SELECT id, username_ct, display_name_ct, email_ct, is_active, is_admin, auth_source
           FROM users WHERE username_ct IS NOT NULL",
        )
        .fetch(db);
    let mut people = Vec::new();
    let mut unreadable = Vec::new();
    while let Some((id, username, display_name, email_ct, is_active, is_admin, source)) =
        rows.try_next().await?
    {
        // A damaged address only costs the address: the person stays listed.
        let names = (
            name::USERNAME.open(key, id, &username),
            name::DISPLAY_NAME.open(key, id, &display_name),
        );
        match names {
            (Ok(username), Ok(display_name)) => {
                let address = email_ct.and_then(|ct| email::open(key, id, &ct).ok());
                people.push(
                    Person::new(id, &username, &display_name, address.as_deref())
                        .with_account(is_active, is_admin, &source),
                );
            }
            _ => unreadable.push(id),
        }
    }
    if !unreadable.is_empty() {
        tracing::warn!(
            count = unreadable.len(),
            first = ?unreadable.iter().take(5).collect::<Vec<_>>(),
            "stored user names or emails do not open; skipped in search and sorting"
        );
    }
    Ok(Snapshot::new(people))
}

/// Read everyone, decrypted, through `db` (no cache: see [`UserDirectory`]).
pub async fn load_snapshot<'e>(db: impl PgExecutor<'e>, key: &SecretKey) -> ApiResult<Snapshot> {
    load(db, key).await
}

/// Ids of users whose email address contains `fragment`, ignoring case (and
/// IDNA spelling). An empty fragment matches nobody. Always reads the
/// database; see [`UserDirectory`] for the cached version the API uses.
pub async fn ids_matching_email<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    fragment: &str,
) -> ApiResult<Vec<Uuid>> {
    Ok(load(db, key).await?.ids_matching_email(fragment))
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

/// What a feature that matches or sorts people by name needs: the instance key
/// and this pod's directory. Cheap to copy.
#[derive(Clone, Copy)]
pub struct People<'a> {
    pub key: &'a SecretKey,
    pub directory: &'a UserDirectory,
}

impl People<'_> {
    /// The decrypted directory (cached, see [`UserDirectory`]).
    pub async fn snapshot<'e>(&self, db: impl PgExecutor<'e>) -> ApiResult<Arc<Snapshot>> {
        self.directory.snapshot(db, self.key).await
    }
}

/// Ids of users whose stored names do not open (wrong or changed
/// `OXIDOCKET_SECRET_KEY`, damaged row). Users whose names are not sealed yet
/// are not counted: the doctor reports those as plaintext.
pub async fn unreadable_name_ids<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
) -> ApiResult<Vec<Uuid>> {
    let mut rows = sqlx::query_as::<_, name::SealedNames>(
        "SELECT id, username_ct, display_name_ct, avatar_url_ct FROM users
          WHERE username_ct IS NOT NULL AND display_name_ct IS NOT NULL",
    )
    .fetch(db);
    let mut bad = Vec::new();
    while let Some(row) = rows.try_next().await? {
        if row.open(key).is_err() {
            bad.push(row.id);
        }
    }
    Ok(bad)
}

struct Loaded {
    at: Instant,
    snapshot: Arc<Snapshot>,
}

/// The per-pod, hard-bounded cache of the [`Snapshot`].
pub struct UserDirectory {
    cached: RwLock<Option<Loaded>>,
    events: Mutex<tokio::sync::broadcast::Receiver<Event>>,
    /// Bumped whenever an invalidation is seen, so a scan that raced one is
    /// not stored.
    epoch: AtomicU64,
    max_age: Duration,
    /// One scan at a time: searches that arrive while it runs wait for it
    /// instead of each decrypting every user (a stampede on a cold cache).
    loading: tokio::sync::Mutex<()>,
}

/// The name the directory had when it only held addresses.
pub type EmailDirectory = UserDirectory;

impl UserDirectory {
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

    /// A name or an address changed through this pod and was committed: drop
    /// the cached directory now, so the next search or list sees it (other
    /// pods hear the announcement; see [`announce_change`]).
    pub fn changed(&self) {
        self.invalidate_for_event(Duration::ZERO);
    }

    /// Whether a directory is currently held (for tests).
    pub fn is_loaded(&self) -> bool {
        self.cached.read().is_ok_and(|c| c.is_some())
    }

    /// An event said something changed. A large directory held for less than
    /// [`LARGE_MIN_AGE`] is kept (and its scan epoch not bumped, so the scan
    /// that built it stays valid).
    fn invalidate_for_event(&self, floor: Duration) {
        let keep = self.cached.read().is_ok_and(|c| {
            c.as_ref().is_some_and(|l| {
                let floor = if l.snapshot.len() > LARGE {
                    LARGE_MIN_AGE
                } else {
                    floor
                };
                l.at.elapsed() < floor
            })
        });
        if !keep {
            self.invalidate();
        }
    }

    /// Drain pending events; drop the cache if any says a name or address changed.
    fn apply_events(&self) {
        let Ok(mut rx) = self.events.lock() else {
            return self.invalidate();
        };
        let mut stale = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    stale |= ev.topic == TOPIC && (ev.kind == CHANGED || ev.kind == EMAIL_CHANGED);
                }
                Err(TryRecvError::Lagged(_)) => stale = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        drop(rx);
        if stale {
            // Another pod's change.
            self.invalidate_for_event(EVENT_FLOOR);
        }
    }

    /// Store a scan that started when the epoch was `epoch`. An invalidation
    /// that arrived while scanning means the scan may be stale: it answers the
    /// search that made it, but is not kept.
    fn keep(&self, epoch: u64, snapshot: &Arc<Snapshot>) {
        self.apply_events();
        if epoch == self.epoch.load(Ordering::SeqCst)
            && let Ok(mut cached) = self.cached.write()
        {
            *cached = Some(Loaded {
                at: Instant::now(),
                snapshot: Arc::clone(snapshot),
            });
        }
    }

    fn fresh(&self) -> Option<Arc<Snapshot>> {
        self.apply_events();
        let cached = self.cached.read().ok()?;
        let loaded = cached.as_ref()?;
        (loaded.at.elapsed() < self.max_age).then(|| Arc::clone(&loaded.snapshot))
    }

    /// The directory: from the cache when it is fresh, else from a scan that
    /// refreshes it.
    pub async fn snapshot<'e>(
        &self,
        db: impl PgExecutor<'e>,
        key: &SecretKey,
    ) -> ApiResult<Arc<Snapshot>> {
        if let Some(snapshot) = self.fresh() {
            return Ok(snapshot);
        }
        let _one_scan = self.loading.lock().await;
        if let Some(snapshot) = self.fresh() {
            return Ok(snapshot);
        }
        let epoch = self.epoch.load(Ordering::SeqCst);
        let snapshot = Arc::new(load(db, key).await?);
        self.keep(epoch, &snapshot);
        Ok(snapshot)
    }

    /// [`ids_matching_email`] from the cache when it is fresh, else from a
    /// scan that refreshes it. **Administrators only.**
    pub async fn ids_matching<'e>(
        &self,
        db: impl PgExecutor<'e>,
        key: &SecretKey,
        fragment: &str,
    ) -> ApiResult<Vec<Uuid>> {
        Ok(self.snapshot(db, key).await?.ids_matching_email(fragment))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(n: usize) -> Arc<Snapshot> {
        Arc::new(Snapshot::new(
            (0..n)
                .map(|i| {
                    Person::new(
                        Uuid::now_v7(),
                        &format!("user{i}"),
                        &format!("User {i}"),
                        Some(&format!("user{i}@example.com")),
                    )
                })
                .collect(),
        ))
    }

    fn mixed() -> Snapshot {
        Snapshot::new(vec![
            Person::new(
                Uuid::from_u128(3),
                "carol",
                "carol smith",
                Some("carol@example.com"),
            ),
            Person::new(
                Uuid::from_u128(1),
                "Ada",
                "Ada Lovelace",
                Some("ada@example.com"),
            ),
            Person::new(
                Uuid::from_u128(2),
                "bob",
                "Bob Büchner",
                Some("bob@xn--bcher-kva.example"),
            ),
            Person::new(Uuid::from_u128(4), "dave", "Ada Lovelace", None),
        ])
    }

    #[test]
    fn ordering_is_lowered_username_then_id() {
        let s = mixed();
        assert_eq!(
            s.ids_by_username(),
            [1, 2, 3, 4].map(Uuid::from_u128),
            "Ada sorts with the a's"
        );
        assert_eq!(s.position_after_username("ada", Uuid::from_u128(1)), 1);
        assert_eq!(s.position_after_username("b", Uuid::nil()), 1);
        assert_eq!(s.position_after_username("zzz", Uuid::nil()), 4);
        assert_eq!(s.position_after_username("", Uuid::nil()), 0);
    }

    #[test]
    fn names_match_case_insensitively_and_email_through_idna() {
        let s = mixed();
        assert_eq!(
            s.ids_matching_names("LOVELACE"),
            [1, 4].map(Uuid::from_u128)
        );
        assert_eq!(s.ids_matching_names("b\u{fc}chner"), [Uuid::from_u128(2)]);
        assert_eq!(s.ids_matching_names("  "), Vec::<Uuid>::new());
        assert_eq!(
            s.ids_matching_email("EXAMPLE.com"),
            [1, 3].map(Uuid::from_u128)
        );
        assert_eq!(s.ids_matching_email("b\u{fc}cher"), [Uuid::from_u128(2)]);
        assert_eq!(s.ids_matching_email("  "), Vec::<Uuid>::new());
        assert_eq!(
            s.ids_with_display_name("ada LOVELACE"),
            [1, 4].map(Uuid::from_u128)
        );
        assert_eq!(s.ids_named("DAVE"), [Uuid::from_u128(4)]);
    }

    #[test]
    fn display_ranks_ignore_case_first_and_share_a_rank_for_equal_names() {
        let s = mixed();
        let r = s.display_ranks();
        let rank = |id: u128| {
            r.ranks[r
                .ids
                .iter()
                .position(|i| *i == Uuid::from_u128(id))
                .unwrap()]
        };
        // "Ada Lovelace" < "Bob Büchner" < "carol smith", whatever the case.
        assert_eq!((rank(1), rank(4)), (2, 2), "equal names, equal rank");
        assert_eq!((rank(2), rank(3)), (4, 6));
        // A key finds its place again after people come and go.
        assert_eq!(r.key_of(4).unwrap(), "bob büchner\u{1}Bob Büchner");
        assert_eq!(r.rank_for("bob büchner\u{1}Bob Büchner"), 4);
        assert_eq!(r.rank_for("bz"), 5, "between two names: an odd rank");
        assert_eq!(r.rank_for("a"), 1);
        assert_eq!(r.rank_for("zzz"), 7);
        // Capitals do not sort first.
        let caps = Snapshot::new(vec![
            Person::new(Uuid::from_u128(1), "x", "bob", None),
            Person::new(Uuid::from_u128(2), "y", "Alice", None),
            Person::new(Uuid::from_u128(3), "z", "Zed", None),
            Person::new(Uuid::from_u128(4), "w", "carol", None),
        ]);
        let c = caps.display_ranks();
        let order: Vec<u128> = {
            let mut pairs: Vec<_> = c.ids.iter().zip(&c.ranks).collect();
            pairs.sort_by_key(|(_, r)| **r);
            pairs.iter().map(|(i, _)| i.as_u128()).collect()
        };
        assert_eq!(order, [2, 1, 4, 3]);
    }

    #[test]
    fn a_scan_that_raced_an_invalidation_is_not_kept() {
        let dir = UserDirectory::new(&Events::default());
        dir.keep(dir.epoch.load(Ordering::SeqCst), &snapshot(3));
        assert!(dir.is_loaded());
        let epoch = dir.epoch.load(Ordering::SeqCst);
        dir.invalidate();
        assert!(!dir.is_loaded());
        dir.keep(epoch, &snapshot(3));
        assert!(!dir.is_loaded());
    }

    #[test]
    fn events_drop_the_cache_and_the_age_bounds_it() {
        let events = Events::default();
        let dir = UserDirectory::with_max_age(&events, Duration::from_millis(50));
        dir.keep(dir.epoch.load(Ordering::SeqCst), &snapshot(2));
        assert!(dir.fresh().is_some());
        events.deliver_local(Event::new("other", CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_some(), "other topics do not matter");
        dir.cached.write().unwrap().as_mut().unwrap().at = Instant::now()
            .checked_sub(EVENT_FLOOR + Duration::from_millis(1))
            .unwrap();
        events.deliver_local(Event::new(TOPIC, CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_none());
        dir.keep(dir.epoch.load(Ordering::SeqCst), &snapshot(2));
        // The kind the previous release published.
        dir.cached.write().unwrap().as_mut().unwrap().at = Instant::now()
            .checked_sub(EVENT_FLOOR + Duration::from_millis(1))
            .unwrap();
        events.deliver_local(Event::new(TOPIC, EMAIL_CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_none());
        dir.keep(dir.epoch.load(Ordering::SeqCst), &snapshot(2));
        assert!(dir.fresh().is_some());
        std::thread::sleep(Duration::from_millis(80));
        assert!(dir.fresh().is_none(), "the age bound");
    }

    #[test]
    fn a_large_directory_ignores_events_until_it_is_old_enough() {
        let events = Events::default();
        let dir = UserDirectory::new(&events);
        let big = snapshot(LARGE + 1);
        dir.keep(dir.epoch.load(Ordering::SeqCst), &big);
        events.deliver_local(Event::new(TOPIC, CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_some(), "held: loaded less than 30 s ago");
        // Make it look old.
        dir.cached.write().unwrap().as_mut().unwrap().at = Instant::now()
            .checked_sub(LARGE_MIN_AGE + Duration::from_secs(1))
            .unwrap();
        events.deliver_local(Event::new(TOPIC, CHANGED, serde_json::json!({})));
        assert!(dir.fresh().is_none());
    }
}
