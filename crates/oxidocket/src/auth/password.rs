// SPDX-License-Identifier: MPL-2.0

//! Argon2id password hashing. Hashing is CPU-heavy, so it runs on the
//! blocking pool to keep the async runtime responsive.

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};

use crate::error::ApiError;

pub const MIN_LENGTH: usize = 10;

pub async fn hash(password: String) -> Result<String, ApiError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| anyhow::anyhow!("argon2 hash failed: {e}"))
    })
    .await
    .map_err(|e| anyhow::anyhow!(e))?
    .map_err(ApiError::Internal)
}

/// Constant-time verification. Malformed stored hashes verify as `false`.
pub async fn verify(password: String, stored: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&stored).is_ok_and(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
    })
    .await
    .unwrap_or(false)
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
        let h = hash("correct horse battery".into()).await.unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify("correct horse battery".into(), h.clone()).await);
        assert!(!verify("wrong".into(), h).await);
        assert!(!verify("x".into(), "not-a-hash".into()).await);
    }

    #[test]
    fn policy() {
        assert_eq!(policy_violations("short").len(), 1);
        assert_eq!(policy_violations("long enough pass"), Vec::<String>::new());
    }
}
