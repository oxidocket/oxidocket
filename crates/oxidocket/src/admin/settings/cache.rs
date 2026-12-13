// SPDX-License-Identifier: MPL-2.0

//! Per-pod runtime state: the settings cache, the pod's start time, and what
//! the doctor has learned about incoming requests.

use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicI64, Ordering},
    },
    time::Instant,
};

use chrono::{DateTime, Utc};
use tokio::sync::broadcast::{self, error::TryRecvError};

use super::{MAX_AGE, Stored, TOPIC, UPDATED};
use crate::coord::events::{Event, Events};

struct Entry {
    /// When it was loaded; `None` once invalidated (kept for stale-if-error).
    loaded: Option<Instant>,
    stored: Arc<Stored>,
}

pub struct Instance {
    cached: RwLock<Option<Entry>>,
    events: Mutex<broadcast::Receiver<Event>>,
    pub started_at: DateTime<Utc>,
    /// Unix seconds of the last request that carried `X-Forwarded-For` (0: never).
    last_forwarded_for: AtomicI64,
    /// The bootstrap-password verdict for a given stored hash (Argon2 is
    /// deliberately slow; the doctor should not pay for it on every call).
    bootstrap_verdict: Mutex<Option<(String, bool)>>,
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("started_at", &self.started_at)
            .finish_non_exhaustive()
    }
}

impl Instance {
    /// Subscribes to `events` immediately, so no invalidation is missed.
    pub fn new(events: &Events) -> Self {
        Self {
            cached: RwLock::new(None),
            events: Mutex::new(events.subscribe_topics([TOPIC])),
            started_at: Utc::now(),
            last_forwarded_for: AtomicI64::new(0),
            bootstrap_verdict: Mutex::new(None),
        }
    }

    /// Drain pending events; true if any of them invalidates the cache.
    fn invalidated(&self) -> bool {
        let Ok(mut rx) = self.events.lock() else {
            return true;
        };
        let mut stale = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => stale |= ev.topic == TOPIC && ev.kind == UPDATED,
                Err(TryRecvError::Lagged(_)) => stale = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => return stale,
            }
        }
    }

    /// The cached settings if fresh. Drains invalidation events first.
    pub(super) fn fresh(&self) -> Option<Arc<Stored>> {
        if self.invalidated()
            && let Ok(mut guard) = self.cached.write()
            && let Some(entry) = guard.as_mut()
        {
            entry.loaded = None;
        }
        let guard = self.cached.read().ok()?;
        let entry = guard.as_ref()?;
        entry
            .loaded
            .is_some_and(|at| at.elapsed() < MAX_AGE)
            .then(|| Arc::clone(&entry.stored))
    }

    /// Whatever is cached, however old: served when the database fails.
    pub(super) fn last_known(&self) -> Option<Arc<Stored>> {
        let guard = self.cached.read().ok()?;
        guard.as_ref().map(|e| Arc::clone(&e.stored))
    }

    /// Cache `stored` unless a newer, still-fresh version is cached.
    pub fn store(&self, stored: Stored) -> Arc<Stored> {
        let stored = Arc::new(stored);
        if let Ok(mut guard) = self.cached.write() {
            let keep_newer = guard.as_ref().is_some_and(|e| {
                e.stored.version > stored.version
                    && e.loaded.is_some_and(|at| at.elapsed() < MAX_AGE)
            });
            if !keep_newer {
                *guard = Some(Entry {
                    loaded: Some(Instant::now()),
                    stored: Arc::clone(&stored),
                });
            }
        }
        stored
    }

    pub fn note_forwarded_for(&self) {
        self.last_forwarded_for
            .store(Utc::now().timestamp(), Ordering::Relaxed);
    }

    /// When a request last arrived with `X-Forwarded-For` on this pod.
    pub fn last_forwarded_for(&self) -> Option<DateTime<Utc>> {
        match self.last_forwarded_for.load(Ordering::Relaxed) {
            0 => None,
            t => DateTime::from_timestamp(t, 0),
        }
    }

    /// The memoised verdict for `hash`, if computed before.
    pub fn bootstrap_verdict(&self, hash: &str) -> Option<bool> {
        let guard = self.bootstrap_verdict.lock().ok()?;
        guard
            .as_ref()
            .filter(|(h, _)| h == hash)
            .map(|(_, verdict)| *verdict)
    }

    pub fn remember_bootstrap_verdict(&self, hash: String, verdict: bool) {
        if let Ok(mut guard) = self.bootstrap_verdict.lock() {
            *guard = Some((hash, verdict));
        }
    }
}
