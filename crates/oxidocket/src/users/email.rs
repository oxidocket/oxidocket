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

use crate::crypto::{SecretError, SecretKey};

/// Domain separation for the blind index (a different context gives an
/// unrelated MAC from the same instance key). Changing the context or the
/// normalisation changes every index: they would all need recomputing.
pub const BIDX_CONTEXT: &str = "users.email.bidx.v1";

/// Associated-data prefix naming the table and column the ciphertext lives in.
const AAD_PREFIX: &[u8] = b"users.email:";

/// The one normalisation for comparing addresses: surrounding whitespace
/// removed, the domain in IDNA ASCII form (`users::canonical_email`) and the
/// whole address case-folded.
pub fn normalize(email: &str) -> String {
    super::canonical_email(email.trim()).to_lowercase()
}

/// Blind index of an address (normalised first).
pub fn blind_index(key: &SecretKey, email: &str) -> [u8; 32] {
    key.mac(BIDX_CONTEXT, normalize(email).as_bytes())
}

fn aad(user_id: Uuid) -> Vec<u8> {
    let mut aad = AAD_PREFIX.to_vec();
    aad.extend_from_slice(user_id.as_bytes());
    aad
}

/// What is stored for an address: both columns, always written together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub ct: Vec<u8>,
    pub bidx: Vec<u8>,
}

/// Seal `email` for the row of `user_id`.
pub fn seal(key: &SecretKey, user_id: Uuid, email: &str) -> Stored {
    Stored {
        ct: key.seal(&aad(user_id), email.as_bytes()),
        bidx: blind_index(key, email).to_vec(),
    }
}

/// Open the ciphertext of `user_id`'s row.
pub fn open(key: &SecretKey, user_id: Uuid, ct: &[u8]) -> Result<String, SecretError> {
    let plain = key.open(&aad(user_id), ct)?;
    String::from_utf8(plain).map_err(|_| SecretError::Corrupt)
}

/// Case-insensitive substring match of a search fragment against an address,
/// also through IDNA (so `Bücher` finds `x@xn--bcher-kva.example`). An empty
/// fragment matches nothing.
pub fn contains_fragment(email: &str, fragment: &str) -> bool {
    let fragment = fragment.trim().to_lowercase();
    if fragment.is_empty() {
        return false;
    }
    let email = email.to_lowercase();
    email.contains(&fragment) || {
        let ascii = if fragment.contains('@') {
            normalize(&fragment)
        } else {
            idna::domain_to_ascii(&fragment).unwrap_or_default()
        };
        !ascii.is_empty() && ascii != fragment && email.contains(&ascii)
    }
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
