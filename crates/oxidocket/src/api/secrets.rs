// SPDX-License-Identifier: MPL-2.0

//! Write-only secrets in admin requests: a string sets a secret, `null`
//! clears it, an absent name keeps it. Shared by the identity providers and
//! the email settings.

use std::collections::BTreeMap;

use crate::{
    error::{ApiError, ApiResult},
    sso::Secrets,
    work::FieldErrors,
};

/// The `secrets` member of a request.
pub type SecretChanges = BTreeMap<String, Option<String>>;

/// Combine two results, merging field errors when both are validation failures.
pub fn both<A, B>(a: ApiResult<A>, b: ApiResult<B>) -> ApiResult<(A, B)> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(ApiError::Validation(mut x)), Err(ApiError::Validation(y))) => {
            for (k, v) in y {
                x.entry(k).or_default().extend(v);
            }
            Err(ApiError::Validation(x))
        }
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

/// Only the secrets in `allowed` may be sent for a provider of this `kind`.
pub fn check_names(kind: &str, allowed: &[&str], changes: &SecretChanges) -> ApiResult<()> {
    let mut errors = FieldErrors::default();
    for name in changes.keys().filter(|n| !allowed.contains(&n.as_str())) {
        errors.add(
            &format!("secrets.{name}"),
            format!(
                "unknown secret for {kind} providers (allowed: {})",
                allowed.join(", ")
            ),
        );
    }
    errors.finish()
}

/// Apply `changes` to `current`.
pub fn apply(current: &mut Secrets, changes: SecretChanges, errors: &mut FieldErrors) {
    for (name, value) in changes {
        match value {
            Some(v) if v.is_empty() => errors.add(
                &format!("secrets.{name}"),
                "must not be empty (use null to clear)",
            ),
            Some(v) => {
                current.insert(name, v);
            }
            None => {
                current.remove(&name);
            }
        }
    }
}

/// Stored secrets the request must re-enter (a string) or clear (`null`):
/// * those in `rebound`, because the edited `settings` (labels) decide where or as
///   whom they are used;
/// * every stored one, when they can no longer be decrypted (`readable` is
///   false: a lost or rotated `OXIDOCKET_SECRET_KEY`).
pub fn require_resupplied(
    stored: &[String],
    changes: &SecretChanges,
    rebound: &[&str],
    settings: &[&str],
    readable: bool,
) -> ApiResult<()> {
    let mut errors = FieldErrors::default();
    for name in stored.iter().filter(|n| !changes.contains_key(*n)) {
        let field = format!("secrets.{name}");
        if rebound.contains(&name.as_str()) {
            errors.add(
                &field,
                format!("must be re-entered because {} changed", settings.join(", ")),
            );
        }
        if !readable {
            errors.add(
                &field,
                "the stored value cannot be decrypted (was OXIDOCKET_SECRET_KEY changed?); \
                 re-enter it, or send null to clear it",
            );
        }
    }
    errors.finish()
}
