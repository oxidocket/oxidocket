// SPDX-License-Identifier: MPL-2.0

//! The master admin API key: one key, belonging to no user, that an operator
//! sets through the environment (`OXIDOCKET_ADMIN_API_KEY_HASH`) to call the
//! administrator API, even before the first account exists.
//!
//! The server only ever holds the SHA-256 digest. A plain digest is enough
//! because the key is 256 random bits, not a password someone chose: there is
//! nothing to guess, so a slow hash would add cost and no security.
//!
//! Only the [`super::AdminUser`] extractor accepts the key. Every other way of
//! authenticating refuses it through [`refuse`].

use std::fmt;

use subtle::ConstantTimeEq;

use super::token;
use crate::{error::ApiError, state::AppState};

/// SHA-256 of the master admin API key. `Debug` never shows it.
#[derive(Clone)]
pub struct MasterKeyHash([u8; 32]);

impl fmt::Debug for MasterKeyHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl MasterKeyHash {
    /// Read a digest written as 64 lowercase hexadecimal characters.
    pub fn parse(text: &str) -> Option<Self> {
        if text.bytes().any(|b| b.is_ascii_uppercase()) {
            return None;
        }
        let mut digest = [0; 32];
        hex::decode_to_slice(text, &mut digest).ok()?;
        Some(Self(digest))
    }

    /// Is `presented` the key? The comparison takes constant time.
    fn matches(&self, presented: &str) -> bool {
        token::is_well_formed(presented) && token::hash(presented).ct_eq(&self.0).into()
    }
}

/// Is `presented` this instance's master admin API key? Never reads the database.
pub fn is_master_key(state: &AppState, presented: &str) -> bool {
    state
        .config
        .admin_api_key_hash
        .as_ref()
        .is_some_and(|hash| hash.matches(presented))
}

/// 403 if `presented` is the master admin API key: called wherever a request
/// has to come from a user.
pub fn refuse(state: &AppState, presented: &str) -> Result<(), ApiError> {
    if is_master_key(state, presented) {
        return Err(ApiError::forbidden(
            "the master admin API key works only on administrator endpoints \
             that need no user account; use a user's own API key here",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hash an operator would configure for `key`.
    fn hash_of(key: &str) -> MasterKeyHash {
        MasterKeyHash::parse(&hex::encode(token::hash(key))).unwrap()
    }

    #[test]
    fn only_the_key_with_the_configured_hash_matches() {
        let key = token::generate(token::API_TOKEN_PREFIX);
        let other = token::generate(token::API_TOKEN_PREFIX);
        assert!(hash_of(&key).matches(&key));
        assert!(!hash_of(&key).matches(&other));
    }

    #[test]
    fn only_64_lowercase_hex_characters_are_a_hash() {
        let good = "ab".repeat(32);
        assert!(MasterKeyHash::parse(&good).is_some());
        for bad in [
            "",
            "abababab",
            &good.to_uppercase(),
            &good[1..],
            &format!("{good}0"),
            &format!("g{}", &good[1..]),
            &format!("odk_{}", "A".repeat(43)),
        ] {
            assert!(MasterKeyHash::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_key_in_another_format_never_matches_even_with_the_right_hash() {
        let a = |n| "A".repeat(n);
        for odd in [
            "hunter2",
            "",
            "odk_",
            &a(43),
            &format!("ODK_{}", a(43)),
            &format!("odk_{}", a(42)),
            &format!("odk_{}", a(44)),
            &format!("odk_{}=", a(43)),
            &format!("odk_{}+", a(42)),
            &format!("odk_{} ", a(43)),
            // The spare bits of the last character are not zero, so these are
            // not how any 32 bytes are written. The script refuses them too.
            &format!("odk_{}B", a(42)),
        ] {
            assert!(!hash_of(odd).matches(odd), "{odd:?}");
        }
    }

    #[test]
    fn debug_output_is_redacted() {
        assert_eq!(format!("{:?}", hash_of("x")), "<redacted>");
    }
}
