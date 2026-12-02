//! One personal-data column of `users`, stored as a sealed value plus a keyed
//! blind index (`<column>_ct`, `<column>_bidx`). [`email`](super::email) and
//! [`external`](super::external) are instances of it; names and other fields
//! can follow the same way.
//!
//! * The ciphertext's associated data names the table, the column and the
//!   user id, so a value copied to another row or column does not open.
//! * The blind index is an HMAC of the value under a key derived for this
//!   column (`bidx_context`): equal values have equal indexes, so unique
//!   indexes and exact lookups work, and without the instance key it reveals
//!   nothing.

use uuid::Uuid;

use crate::crypto::{SecretError, SecretKey};

/// What is stored for a value: both columns, always written together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub ct: Vec<u8>,
    pub bidx: Vec<u8>,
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
    fn aad(&self, user_id: Uuid) -> Vec<u8> {
        let mut aad = format!("{}:", self.name).into_bytes();
        aad.extend_from_slice(user_id.as_bytes());
        aad
    }

    /// The blind index of an already normalised value.
    pub fn blind_index(&self, key: &SecretKey, normalized: &str) -> [u8; 32] {
        key.mac(self.bidx_context, normalized.as_bytes())
    }

    /// Seal `plain` for the row of `user_id`, indexed under `normalized`.
    pub fn seal(&self, key: &SecretKey, user_id: Uuid, plain: &str, normalized: &str) -> Stored {
        Stored {
            ct: key.seal(&self.aad(user_id), plain.as_bytes()),
            bidx: self.blind_index(key, normalized).to_vec(),
        }
    }

    /// Open the ciphertext of `user_id`'s row.
    pub fn open(&self, key: &SecretKey, user_id: Uuid, ct: &[u8]) -> Result<String, SecretError> {
        let plain = key.open(&self.aad(user_id), ct)?;
        String::from_utf8(plain).map_err(|_| SecretError::Corrupt)
    }
}
