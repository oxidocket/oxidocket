// SPDX-License-Identifier: MPL-2.0

//! Argon2id password hashing. Hashing is CPU-heavy, so it runs on the
//! blocking pool to keep the async runtime responsive.
//!
//! Each hash takes 19 MiB while it is made, so only a few are made at a time.
//! The others wait their turn. The turns are fair: in the queue for them stand at
//! most [`OF_ADDRESS`] hashes of an address, and one of them for the same account. The
//! rest of theirs wait behind those. So nobody can fill it alone, with right passwords
//! or wrong ones, but many addresses together can make it long. People who are not
//! signed on ([`By::Anyone`]) cannot take the turns of those who are. Whoever waits
//! too long gets [`ApiError::Overloaded`], whatever name or password they gave.
//!
//! The limits of sign-ons (`api::auth::limiter`) come before. An attempt that got no
//! turn does not count there: see `Attempt::counted`.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
    time::Duration,
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use crate::error::ApiError;

pub const MIN_LENGTH: usize = 10;

/// How long to wait for a turn.
const PATIENCE: Duration = Duration::from_secs(10);

/// Who needs the hash of a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By<'a> {
    /// Someone who signs on, signs up or accepts an invitation: see
    /// `Attempt::by`.
    Anyone {
        account: &'a str,
        address: Option<&'a str>,
    },
    /// This person, who is signed on.
    Person(Uuid),
}

impl By<'_> {
    /// The server itself, or whoever has its master key.
    pub const SERVER: Self = Self::Person(Uuid::nil());
}

/// What a request logs (`TRACE`) when it begins to wait for its turn, and when it has it.
pub const WAITS: &str = "waits for a turn to hash a password";
pub const HAS_TURN: &str = "has a turn to hash a password";

/// How many hashes of one address stand in the queue or are made. (Everyone in an office
/// can have the same one.)
const OF_ADDRESS: usize = 2;
/// How many hashes are made at a time for [`By::Anyone`]. For people who are signed on
/// it is one.
const AT_A_TIME: usize = 3;
static ANYONE: LazyLock<Turns> = LazyLock::new(|| Turns::new(AT_A_TIME));
static SIGNED_ON: LazyLock<Turns> = LazyLock::new(|| Turns::new(1));

struct Turns {
    all: Arc<Semaphore>,
    /// The places in the queue of those who have one or wait for one.
    each: Mutex<HashMap<String, Weak<Semaphore>>>,
}

impl Turns {
    fn new(at_a_time: usize) -> Self {
        Self {
            all: Arc::new(Semaphore::new(at_a_time)),
            each: Mutex::default(),
        }
    }

    fn places(&self, of: &str, many: usize) -> Arc<Semaphore> {
        let mut each = self.each.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(places) = each.get(of).and_then(Weak::upgrade) {
            return places;
        }
        // Forget those who wait for nothing any more.
        each.retain(|_, places| places.strong_count() > 0);
        let places = Arc::new(Semaphore::new(many));
        each.insert(of.to_owned(), Arc::downgrade(&places));
        places
    }

    /// Wait for a turn of `by`: who waits for a place of their own keeps nobody
    /// else waiting.
    async fn turn(&self, by: By<'_>) -> Vec<OwnedSemaphorePermit> {
        let own = match by {
            By::Anyone { account, address } => vec![
                // Of this address only: strangers elsewhere must not hold up the
                // person whose account it is.
                self.places(&format!("{address:?} {account}"), 1),
                self.places(&format!("{address:?}"), OF_ADDRESS),
            ],
            By::Person(id) => vec![self.places(&id.to_string(), 1)],
        };
        tracing::trace!("{WAITS}");
        let mut turn = Vec::new();
        for places in own.into_iter().chain([self.all.clone()]) {
            // (An error would mean that it was closed, which nobody does.)
            turn.extend(places.acquire_owned().await);
        }
        tracing::trace!("{HAS_TURN}");
        turn
    }

    /// Do `work`, which makes one hash, when it is the turn of `by`.
    async fn work<T: Send + 'static>(
        &self,
        by: By<'_>,
        patience: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let Ok(turn) = tokio::time::timeout(patience, self.turn(by)).await else {
            return Err(ApiError::Overloaded);
        };
        tokio::task::spawn_blocking(move || {
            // Until the memory is free, even if the client goes away before.
            let _turn = turn;
            work()
        })
        .await
        .map_err(|e| ApiError::Internal(e.into()))
    }
}

impl By<'_> {
    async fn in_turn<T: Send + 'static>(
        self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let turns = match self {
            Self::Anyone { .. } => &ANYONE,
            Self::Person(_) => &SIGNED_ON,
        };
        turns.work(self, PATIENCE, work).await
    }
}

pub async fn hash(by: By<'_>, password: String) -> Result<String, ApiError> {
    by.in_turn(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| anyhow::anyhow!("argon2 hash failed: {e}"))
    })
    .await?
    .map_err(ApiError::Internal)
}

/// Constant-time verification. Malformed stored hashes verify as `false`.
pub async fn verify(by: By<'_>, password: String, stored: String) -> Result<bool, ApiError> {
    by.in_turn(move || {
        PasswordHash::new(&stored).is_ok_and(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
    })
    .await
}

/// Basic strength policy, returned as user-facing messages.
pub fn policy_violations(password: &str) -> Vec<String> {
    let mut out = Vec::new();
    if password.chars().count() < MIN_LENGTH {
        out.push(format!("must be at least {MIN_LENGTH} characters"));
    }
    if password.trim().is_empty() {
        out.push("must not be blank".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn person(n: u128) -> By<'static> {
        By::Person(Uuid::from_u128(n))
    }

    #[tokio::test]
    async fn hash_then_verify() {
        let by = By::SERVER;
        let h = hash(by, "correct horse battery".into()).await.unwrap();
        assert!(h.starts_with("$argon2id$"));
        let right = verify(by, "correct horse battery".into(), h.clone());
        assert!(right.await.unwrap());
        assert!(!verify(by, "wrong".into(), h).await.unwrap());
        assert!(!verify(by, "x".into(), "not-a-hash".into()).await.unwrap());
    }

    /// Only so many at a time. The others wait, and are told if it takes too long.
    #[tokio::test]
    async fn few_at_a_time() {
        static TURNS: LazyLock<Turns> = LazyLock::new(|| Turns::new(1));
        let refused = async || {
            let tried = TURNS.work(person(2), Duration::from_millis(20), || ());
            matches!(tried.await, Err(ApiError::Overloaded))
        };
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let (start, started) = tokio::sync::oneshot::channel();
        let first = tokio::spawn(TURNS.work(person(1), LONG, move || {
            start.send(()).unwrap();
            finished.recv()
        }));
        started.await.unwrap();
        assert!(refused().await);
        // Whoever goes away does not end the work, and so not the turn.
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        assert!(refused().await);
        let waiting = tokio::spawn(TURNS.work(person(2), LONG, || 7));
        finish.send(()).unwrap();
        assert_eq!(waiting.await.unwrap().unwrap(), 7);
        // Nothing is left of those who wait for nothing.
        drop(TURNS.turn(person(3)).await);
        assert_eq!(TURNS.each.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn people_who_are_signed_on_have_turns_of_their_own() {
        let _all = ANYONE.all.acquire_many(3).await.unwrap();
        assert_eq!(person(1).in_turn(|| 7).await.unwrap(), 7);
    }

    /// However many hashes one account, address or person asks for, the next of
    /// someone else comes soon.
    #[tokio::test]
    async fn nobody_fills_the_queue_alone() {
        let account = |account| By::Anyone {
            account,
            address: Some("home"),
        };
        let names = (0..30).map(|n| n.to_string()).chain(["bob".into()]);
        let names: &'static [String] = names.collect::<Vec<_>>().leak();
        let one_account = (0..30).map(|_| account("ada")).collect::<Vec<_>>();
        let one_address = names.iter().map(|name| account(name)).collect();
        let one_person = (0..30).map(|_| person(1)).collect();
        let bob = By::Anyone {
            account: "bob",
            address: Some("elsewhere"),
        };
        for (many, other, most) in [
            // Someone else at the same address waits behind one, too.
            (one_account.clone(), account("bob"), 1),
            (one_account, bob, 1),
            (one_address, bob, OF_ADDRESS),
            (one_person, person(2), 1),
        ] {
            let turns: &'static Turns = Box::leak(Box::new(Turns::new(1)));
            let running = turns.all.clone().acquire_owned().await.unwrap();
            let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
            for (by, name) in many
                .iter()
                .map(|by| (*by, "many"))
                .chain([(other, "other")])
            {
                let tell = tell.clone();
                tokio::spawn(async move {
                    let turn = turns.turn(by).await;
                    tell.send(name).unwrap();
                    drop(turn);
                });
                tokio::task::yield_now().await;
            }
            drop(running);
            let mut before = 0;
            while told.recv().await.unwrap() == "many" {
                before += 1;
            }
            assert_eq!(before, most, "{:?}", many[0]);
        }
    }

    #[test]
    fn policy() {
        assert_eq!(policy_violations("short").len(), 1);
        assert_eq!(policy_violations("long enough pass"), Vec::<String>::new());
    }
}
