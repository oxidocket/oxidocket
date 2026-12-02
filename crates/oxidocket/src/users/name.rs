//! A person's names at rest: username, display name and avatar URL, sealed with
//! the instance key (see [`sealed`](super::sealed)).
//!
//! * `users.username_ct` / `users.username_bidx`: the username as typed, and a
//!   blind index of its [`normalize_username`]d form. The index drives
//!   uniqueness (a unique index), login by username, `/users/{username}`,
//!   OQL `assignee = alice` and exact `@mentions`.
//! * `users.display_name_ct`, `users.avatar_url_ct`: sealed only. Anything that
//!   needs to match or order them uses the per-pod
//!   [`directory`](super::directory), which holds them decrypted.
//!
//! **The plaintext columns.** `users.username` and `users.display_name` are
//! `NOT NULL` and read by the previous release, which is still serving during a
//! rolling deploy. For the length of this release they hold *placeholders*
//! that identify nobody ([`placeholder_username`], [`PLACEHOLDER_DISPLAY_NAME`]),
//! so an older pod keeps working (it shows the placeholders) instead of failing
//! on a `NULL`. The next release drops both columns (and `users_username_key`).
//! What an older pod writes into them is sealed and replaced by housekeeping
//! (`users::backfill`).

use uuid::Uuid;

use super::sealed::{Column, Field, Stored};
use crate::crypto::{SecretError, SecretKey};

/// The username column: sealed, and indexed under [`normalize_username`].
pub const USERNAME: Field = Field {
    name: "users.username",
    bidx_context: "users.username.bidx.v1",
};
pub const DISPLAY_NAME: Column = Column {
    name: "users.display_name",
};
pub const AVATAR_URL: Column = Column {
    name: "users.avatar_url",
};

/// What the plaintext `display_name` column holds once the real value is
/// sealed.
pub const PLACEHOLDER_DISPLAY_NAME: &str = "(encrypted)";

/// What the plaintext `username` column holds once the real value is sealed:
/// the user's own id, which is unique and personal to nobody.
pub fn placeholder_username(id: Uuid) -> String {
    id.to_string()
}

/// The one normalisation for comparing usernames: surrounding whitespace
/// removed and ASCII lower-cased (usernames are ASCII: see
/// `users::username_errors`). Never compare usernames with SQL `lower()`.
pub fn normalize_username(username: &str) -> String {
    username.trim().to_ascii_lowercase()
}

/// Blind index of a username (normalised first).
pub fn username_index(key: &SecretKey, username: &str) -> [u8; 32] {
    USERNAME.blind_index(key, &normalize_username(username))
}

/// The sealed form of a user's names: what the `*_ct` and `username_bidx`
/// columns are set to.
#[derive(Debug, Clone)]
pub struct Sealed {
    pub username: Stored,
    pub display_name: Vec<u8>,
    pub avatar_url: Option<Vec<u8>>,
}

/// Seal a user's names for the row of `user_id`.
pub fn seal(
    key: &SecretKey,
    user_id: Uuid,
    username: &str,
    display_name: &str,
    avatar_url: Option<&str>,
) -> Sealed {
    Sealed {
        username: USERNAME.seal(key, user_id, username, &normalize_username(username)),
        display_name: DISPLAY_NAME.seal(key, user_id, display_name),
        avatar_url: avatar_url.map(|u| AVATAR_URL.seal(key, user_id, u)),
    }
}

/// The sealed columns of one user as a query returns them (id first, then the
/// three ciphertexts); [`open`](Self::open) turns them into a [`Names`].
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct SealedNames {
    pub id: Uuid,
    pub username_ct: Option<Vec<u8>>,
    pub display_name_ct: Option<Vec<u8>>,
    pub avatar_url_ct: Option<Vec<u8>>,
}

/// A user's names, decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
}

impl SealedNames {
    /// Decrypt. A user whose names are not sealed yet (created by an older
    /// pod and not yet picked up by housekeeping) or whose ciphertexts do not
    /// open (a damaged row) has no usable names: `Err`.
    pub fn open(&self, key: &SecretKey) -> Result<Names, SecretError> {
        let (Some(username), Some(display_name)) = (&self.username_ct, &self.display_name_ct)
        else {
            return Err(SecretError::Corrupt);
        };
        Ok(Names {
            id: self.id,
            username: USERNAME.open(key, self.id, username)?,
            display_name: DISPLAY_NAME.open(key, self.id, display_name)?,
            avatar_url: self
                .avatar_url_ct
                .as_deref()
                .map(|ct| AVATAR_URL.open(key, self.id, ct))
                .transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> SecretKey {
        SecretKey::from_bytes([b; 32])
    }

    #[test]
    fn case_variants_share_one_index_and_other_keys_differ() {
        let k = key(1);
        let a = username_index(&k, "Alice");
        assert_eq!(a, username_index(&k, "alice"));
        assert_eq!(a, username_index(&k, "  ALICE "));
        assert_ne!(a, username_index(&k, "alice2"));
        assert_ne!(a, username_index(&key(2), "alice"), "keyed");
        // Not the email column's index of the same text.
        assert_ne!(
            a.to_vec(),
            super::super::email::blind_index(&k, "alice").to_vec()
        );
    }

    #[test]
    fn names_open_only_for_their_own_row_and_column() {
        let k = key(1);
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let s = seal(
            &k,
            a,
            "Alice",
            "Alice Liddell",
            Some("https://x.test/a.png"),
        );
        let names = SealedNames {
            id: a,
            username_ct: Some(s.username.ct.clone()),
            display_name_ct: Some(s.display_name.clone()),
            avatar_url_ct: s.avatar_url.clone(),
        };
        let open = names.open(&k).unwrap();
        assert_eq!(open.username, "Alice", "case kept");
        assert_eq!(open.display_name, "Alice Liddell");
        assert_eq!(open.avatar_url.as_deref(), Some("https://x.test/a.png"));
        // Another row.
        assert!(USERNAME.open(&k, b, &s.username.ct).is_err());
        assert!(DISPLAY_NAME.open(&k, b, &s.display_name).is_err());
        assert!(
            AVATAR_URL
                .open(&k, b, s.avatar_url.as_ref().unwrap())
                .is_err()
        );
        // Another column of the same row.
        assert!(DISPLAY_NAME.open(&k, a, &s.username.ct).is_err());
        assert!(USERNAME.open(&k, a, &s.display_name).is_err());
        assert!(AVATAR_URL.open(&k, a, &s.display_name).is_err());
        // Another key, and a flipped bit.
        assert!(names.open(&key(2)).is_err());
        let mut bad = names.clone();
        *bad.display_name_ct.as_mut().unwrap().last_mut().unwrap() ^= 1;
        assert!(bad.open(&k).is_err());
        assert!(!s.username.ct.windows(5).any(|w| w == b"Alice"));
    }

    #[test]
    fn unsealed_names_do_not_open() {
        let none = SealedNames {
            id: Uuid::now_v7(),
            ..SealedNames::default()
        };
        assert!(none.open(&key(1)).is_err());
    }
}
