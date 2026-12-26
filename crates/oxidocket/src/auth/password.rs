// SPDX-License-Identifier: MPL-2.0

//! Argon2id password hashing. Hashing is CPU-heavy, so it runs on the
//! blocking pool to keep the async runtime responsive.
//!
//! Each hash takes 19 MiB while it is made, so only a few are made at a time.
//! The others wait their turn, first come, first served. People who are not signed
//! on ([`By::Anyone`]) cannot take the turns of those who are. Whoever waits too
//! long gets [`ApiError::Overloaded`], whatever name or password they gave.
//!
//! The limits of failed sign-ons (`api::auth::limiter`) come first, so the hashes of one
//! address that wait are at most as many as its failures may be. An attempt that
//! got no turn does not count there: see `Attempt::counted`.

use std::time::Duration;

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};

use tokio::sync::Semaphore;

use crate::error::ApiError;

pub const MIN_LENGTH: usize = 10;

/// How long to wait for a turn.
const PATIENCE: Duration = Duration::from_secs(10);

/// Who needs the hash of a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// Someone who signs on, signs up or accepts an invitation.
    Anyone,
    /// Someone who is signed on, or the server itself.
    SignedOn,
}

/// How many hashes are made at a time for [`By::Anyone`].
const FOR_ANYONE: u32 = 3;
static ANYONE: Semaphore = Semaphore::const_new(FOR_ANYONE as usize);
static SIGNED_ON: Semaphore = Semaphore::const_new(1);

/// Do `work`, which makes one hash, when it is its turn.
async fn in_turn<T: Send + 'static>(
    turns: &'static Semaphore,
    patience: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    let Ok(Ok(turn)) = tokio::time::timeout(patience, turns.acquire()).await else {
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

impl By {
    async fn in_turn<T: Send + 'static>(
        self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let turns = match self {
            Self::Anyone => &ANYONE,
            Self::SignedOn => &SIGNED_ON,
        };
        in_turn(turns, PATIENCE, work).await
    }
}

pub async fn hash(by: By, password: String) -> Result<String, ApiError> {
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
pub async fn verify(by: By, password: String, stored: String) -> Result<bool, ApiError> {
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

    #[tokio::test]
    async fn hash_then_verify() {
        let by = By::SignedOn;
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
        static TURNS: Semaphore = Semaphore::const_new(1);
        const LONG: Duration = Duration::from_secs(20);
        let refused = async || {
            let tried = in_turn(&TURNS, Duration::from_millis(20), || ()).await;
            matches!(tried, Err(ApiError::Overloaded))
        };
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let (start, started) = tokio::sync::oneshot::channel();
        let first = tokio::spawn(in_turn(&TURNS, LONG, move || {
            start.send(()).unwrap();
            finished.recv()
        }));
        started.await.unwrap();
        assert!(refused().await);
        // Whoever goes away does not end the work, and so not the turn.
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        assert!(refused().await);
        let waiting = tokio::spawn(in_turn(&TURNS, LONG, || 7));
        finish.send(()).unwrap();
        assert_eq!(waiting.await.unwrap().unwrap(), 7);
    }

    #[tokio::test]
    async fn people_who_are_signed_on_have_turns_of_their_own() {
        let _all = ANYONE.acquire_many(FOR_ANYONE).await.unwrap();
        assert_eq!(By::SignedOn.in_turn(|| 7).await.unwrap(), 7);
    }

    #[test]
    fn policy() {
        assert_eq!(policy_violations("short").len(), 1);
        assert_eq!(policy_violations("long enough pass"), Vec::<String>::new());
    }
}
