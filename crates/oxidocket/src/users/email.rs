// SPDX-License-Identifier: MPL-2.0

//! Email addresses at rest: sealed with the instance key, found through a
//! keyed blind index.
//!
//! * `users.email_ct`: the address as the user wrote it (domain in IDNA ASCII
//!   form), sealed with associated data naming the table, the column and the
//!   user id, so a ciphertext copied to another row or column does not open.
//! * `users.email_bidx`: HMAC-SHA-256 of the [`normalize`]d address under a key
//!   derived for this purpose. Equal addresses give equal indexes, so a unique
//!   index and exact lookups work; without the key the index reveals nothing.
//!
//! [`normalize`] is the only place an address is folded for comparison. Never
//! compare addresses with SQL `lower()`: it differs from Rust's lower-casing
//! on non-ASCII text, so the two would disagree about who owns an address.

use uuid::Uuid;

use super::sealed::Field;
pub use super::sealed::Stored;
use crate::crypto::{SecretError, SecretKey};

/// Domain separation for the blind index (a different context gives an
/// unrelated MAC from the same instance key). Changing the context or the
/// normalisation changes every index: they would all need recomputing.
pub const BIDX_CONTEXT: &str = "users.email.bidx.v1";

const FIELD: Field = Field {
    name: "users.email",
    bidx_context: BIDX_CONTEXT,
};

/// The one normalisation for comparing addresses: surrounding whitespace
/// removed, the domain in IDNA ASCII form (`users::canonical_email`) and the
/// whole address lower-cased. That is Unicode lower-casing, not full case
/// folding: `ας`, `ασ` and `ΑΣ` (final sigma) stay different addresses. A
/// full fold would need a case-folding crate and a recomputation of every
/// stored index.
pub fn normalize(email: &str) -> String {
    super::canonical_email(email.trim()).to_lowercase()
}

/// Blind index of an address (normalised first).
pub fn blind_index(key: &SecretKey, email: &str) -> [u8; 32] {
    FIELD.blind_index(key, &normalize(email))
}

/// Seal `email` for the row of `user_id`.
pub fn seal(key: &SecretKey, user_id: Uuid, email: &str) -> Stored {
    FIELD.seal(key, user_id, email, &normalize(email))
}

/// Open the ciphertext of `user_id`'s row.
pub fn open(key: &SecretKey, user_id: Uuid, ct: &[u8]) -> Result<String, SecretError> {
    FIELD.open(key, user_id, ct)
}

/// A search fragment prepared once for many addresses: case-insensitive
/// substring match, also through IDNA (so `Bücher` finds
/// `x@xn--bcher-kva.example`). An empty fragment matches nothing.
#[derive(Debug, Clone)]
pub struct Fragment(Vec<String>);

impl Fragment {
    pub fn new(fragment: &str) -> Self {
        let fragment = fragment.trim().to_lowercase();
        if fragment.is_empty() {
            return Self(Vec::new());
        }
        let ascii = if fragment.contains('@') {
            normalize(&fragment)
        } else {
            idna::domain_to_ascii(&fragment).unwrap_or_default()
        };
        let mut forms = vec![fragment.clone()];
        if !ascii.is_empty() && ascii != fragment {
            forms.push(ascii);
        }
        Self(forms)
    }

    /// Whether the (already lower-cased) address contains the fragment.
    pub fn matches_lowered(&self, lowered_email: &str) -> bool {
        self.0.iter().any(|f| lowered_email.contains(f.as_str()))
    }
}

/// [`Fragment::matches_lowered`] for a single address as stored.
pub fn contains_fragment(email: &str, fragment: &str) -> bool {
    Fragment::new(fragment).matches_lowered(&email.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> SecretKey {
        SecretKey::from_bytes([b; 32])
    }

    #[test]
    fn case_and_idna_variants_share_one_index() {
        let k = key(1);
        let a = blind_index(&k, "Ada@Example.COM");
        assert_eq!(a, blind_index(&k, "ada@example.com"));
        assert_eq!(a, blind_index(&k, "  ada@example.com "));
        assert_eq!(
            blind_index(&k, "x@bücher.example"),
            blind_index(&k, "X@xn--bcher-kva.example")
        );
        assert_ne!(a, blind_index(&k, "ada@example.org"));
        assert_ne!(a, blind_index(&key(2), "ada@example.com"), "keyed");
        // Not the same MAC as anything else derived from the key.
        assert_ne!(a, k.mac("other", b"ada@example.com"));
    }

    #[test]
    fn non_ascii_local_parts_fold_in_rust_not_sql() {
        let k = key(1);
        assert_eq!(
            blind_index(&k, "ÉMILE@example.com"),
            blind_index(&k, "émile@example.com")
        );
    }

    #[test]
    fn a_sealed_address_opens_only_for_its_own_row() {
        let k = key(1);
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let s = seal(&k, a, "Ada@example.com");
        assert_eq!(open(&k, a, &s.ct).unwrap(), "Ada@example.com", "case kept");
        assert_eq!(open(&k, b, &s.ct), Err(SecretError::WrongKeyOrTampered));
        assert_eq!(
            open(&key(2), a, &s.ct),
            Err(SecretError::WrongKeyOrTampered)
        );
        let mut bad = s.ct.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(open(&k, a, &bad), Err(SecretError::WrongKeyOrTampered));
        assert!(!s.ct.windows(3).any(|w| w == b"Ada"));
        assert_ne!(s.ct, seal(&k, a, "Ada@example.com").ct, "random nonce");
    }

    #[test]
    fn another_column_does_not_open_it() {
        // The same bytes sealed for a different column (same id) differ in AAD.
        let k = key(1);
        let id = Uuid::now_v7();
        let mut other = b"users.display_name:".to_vec();
        other.extend_from_slice(id.as_bytes());
        let sealed = k.seal(&other, b"ada@example.com");
        assert!(open(&k, id, &sealed).is_err());
    }

    #[test]
    fn fragments_match_case_insensitively_and_through_idna() {
        assert!(contains_fragment("Ada@Example.com", "ADA@ex"));
        assert!(contains_fragment("x@xn--bcher-kva.example", "bücher"));
        assert!(contains_fragment("x@xn--bcher-kva.example", "@xn--bcher"));
        assert!(!contains_fragment("ada@example.com", "bob"));
        assert!(!contains_fragment("ada@example.com", "   "));
    }
}
