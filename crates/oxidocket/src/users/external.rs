// SPDX-License-Identifier: MPL-2.0

//! The identity-provider identity of an SSO account (`users.external_id`,
//! `<provider id>:<subject>`) at rest. The subject is whatever the provider
//! says identifies the person: a SAML `NameID` is often their email address
//! and an LDAP subject a distinguished name, so it is sealed like an email
//! (see [`sealed`](super::sealed)).
//!
//! * `external_id_ct`: the sealed value.
//! * `external_id_bidx`: blind index of the exact value (subjects are case
//!   sensitive, so nothing is folded). The unique index is
//!   `(auth_source, external_id_bidx)`.
//! * `external_provider_id`: the provider part, which is not personal data,
//!   kept readable so "who is linked to this provider" stays a plain query.

use uuid::Uuid;

use super::sealed::{Field, Stored};
use crate::crypto::{SecretError, SecretKey};

const FIELD: Field = Field {
    name: "users.external_id",
    bidx_context: "users.external_id.bidx.v1",
};

/// `<provider id>:<subject>`: scoping by provider means two providers of one
/// kind never merge people who share a subject.
pub fn compose(provider_id: Uuid, subject: &str) -> String {
    format!("{provider_id}:{subject}")
}

/// The provider an external id belongs to, when it has the usual shape.
pub fn provider_of(external_id: &str) -> Option<Uuid> {
    external_id.split_once(':')?.0.parse().ok()
}

/// The subject part of `<provider id>:<subject>`.
pub fn subject_of(external_id: &str) -> Option<&str> {
    external_id.split_once(':').map(|(_, s)| s)
}

/// Blind index of an external id.
pub fn blind_index(key: &SecretKey, external_id: &str) -> [u8; 32] {
    FIELD.blind_index(key, external_id)
}

/// The three columns written for an external id.
#[derive(Debug, Clone)]
pub struct Columns {
    pub stored: Stored,
    pub provider: Option<Uuid>,
}

pub fn seal(key: &SecretKey, user_id: Uuid, external_id: &str) -> Columns {
    Columns {
        stored: FIELD.seal(key, user_id, external_id, external_id),
        provider: provider_of(external_id),
    }
}

pub fn open(key: &SecretKey, user_id: Uuid, ct: &[u8]) -> Result<String, SecretError> {
    FIELD.open(key, user_id, ct)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ciphertext sealed for one column never opens as the other, and the
    /// blind indexes of the two columns are unrelated (a lower-case value, so
    /// the email folding cannot be what makes them differ).
    #[test]
    fn the_email_and_external_id_columns_do_not_share_ciphertexts_or_indexes() {
        let key = SecretKey::from_bytes([1; 32]);
        let id = Uuid::now_v7();
        let value = "same.value@example.org";
        let as_email = super::super::email::seal(&key, id, value);
        let as_external = seal(&key, id, value);
        assert!(open(&key, id, &as_email.ct).is_err());
        assert!(super::super::email::open(&key, id, &as_external.stored.ct).is_err());
        assert_ne!(as_email.bidx, as_external.stored.bidx);
    }

    #[test]
    fn external_ids_are_sealed_per_row_and_indexed_exactly() {
        let key = SecretKey::from_bytes([1; 32]);
        let (a, b, p) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let id = compose(p, "Alice@Example.org");
        let c = seal(&key, a, &id);
        assert_eq!(c.provider, Some(p));
        assert_eq!(open(&key, a, &c.stored.ct).unwrap(), id);
        assert!(open(&key, b, &c.stored.ct).is_err());
        assert!(!c.stored.ct.windows(5).any(|w| w == b"Alice"));
        // Case matters for subjects; the other provider is another identity.
        assert_ne!(
            c.stored.bidx,
            seal(&key, a, &compose(p, "alice@example.org")).stored.bidx
        );
        assert_ne!(
            c.stored.bidx,
            seal(&key, a, &compose(Uuid::now_v7(), "Alice@Example.org"))
                .stored
                .bidx
        );
        assert_eq!(
            c.stored.bidx,
            seal(&key, b, &id).stored.bidx,
            "same value, same index"
        );
        // Not the email column's index or ciphertext space.
        assert_ne!(
            c.stored.bidx,
            super::super::email::blind_index(&key, &id).to_vec()
        );
        assert_eq!(provider_of("cn=x,dc=example"), None);
        assert_eq!(subject_of(&id), Some("Alice@Example.org"));
    }
}
