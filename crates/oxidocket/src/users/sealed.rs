// SPDX-License-Identifier: MPL-2.0

//! Personal-data columns stored sealed, in two shapes:
//!
//! * [`Column`]: a sealed value only (`<column>_ct`), for what is displayed but
//!   never looked up exactly (display names, avatar URLs, a session's address
//!   and user agent).
//! * [`Field`]: a sealed value plus a keyed blind index (`<column>_ct`,
//!   `<column>_bidx`), for what is also found by exact value or must be unique
//!   (email addresses, usernames, SSO identities).
//!
//! [`email`](super::email), [`external`](super::external) and
//! [`name`](super::name) are instances of them.
//!
//! * The ciphertext's associated data names the table, the column and the id
//!   of the row (a user, a session), so a value copied to another row or
//!   column does not open.
//! * The blind index is an HMAC of the value under a key derived for this
//!   column (`bidx_context`): equal values have equal indexes, so unique
//!   indexes and exact lookups work, and without the instance key it reveals
//!   nothing.

use uuid::Uuid;

use crate::crypto::{SecretError, SecretKey};

/// What is stored for an indexed value: both columns, always written together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub ct: Vec<u8>,
    pub bidx: Vec<u8>,
}

/// A sealed column of a row identified by a UUID.
#[derive(Debug, Clone, Copy)]
pub struct Column {
    /// `table.column`, part of the associated data.
    pub name: &'static str,
}

impl Column {
    /// The associated data: `<table.column>:` followed by the row id.
    pub fn aad(&self, row_id: Uuid) -> Vec<u8> {
        let mut aad = format!("{}:", self.name).into_bytes();
        aad.extend_from_slice(row_id.as_bytes());
        aad
    }

    /// Seal `plain` for the row `row_id`.
    pub fn seal(&self, key: &SecretKey, row_id: Uuid, plain: &str) -> Vec<u8> {
        key.seal(&self.aad(row_id), plain.as_bytes())
    }

    /// Open the ciphertext of row `row_id`.
    pub fn open(&self, key: &SecretKey, row_id: Uuid, ct: &[u8]) -> Result<String, SecretError> {
        let plain = key.open(&self.aad(row_id), ct)?;
        String::from_utf8(plain).map_err(|_| SecretError::Corrupt)
    }
}

/// A sealed, indexed column.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    /// `table.column`, part of the associated data.
    pub name: &'static str,
    /// Domain separation for the blind index. Changing it (or the
    /// normalisation that feeds it) changes every stored index.
    pub bidx_context: &'static str,
}

impl Field {
    /// The sealed half of the field.
    pub const fn column(&self) -> Column {
        Column { name: self.name }
    }

    /// The blind index of an already normalised value.
    pub fn blind_index(&self, key: &SecretKey, normalized: &str) -> [u8; 32] {
        key.mac(self.bidx_context, normalized.as_bytes())
    }

    /// Seal `plain` for the row of `user_id`, indexed under `normalized`.
    pub fn seal(&self, key: &SecretKey, user_id: Uuid, plain: &str, normalized: &str) -> Stored {
        Stored {
            ct: self.column().seal(key, user_id, plain),
            bidx: self.blind_index(key, normalized).to_vec(),
        }
    }

    /// Open the ciphertext of `user_id`'s row.
    pub fn open(&self, key: &SecretKey, user_id: Uuid, ct: &[u8]) -> Result<String, SecretError> {
        self.column().open(key, user_id, ct)
    }
}
