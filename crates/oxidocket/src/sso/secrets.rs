//! Encryption at rest for write-only secrets (LDAP bind passwords, OIDC
//! client secrets, SAML SP private keys).
//!
//! XChaCha20-Poly1305 (`RustCrypto`) with a random 192-bit nonce per message
//! and caller-supplied associated data, so a ciphertext only opens in the
//! context (row) it was sealed for. The key comes from `OXIDOCKET_SECRET_KEY`
//! (32 bytes, base64) and is never logged.
//!
//! Sealed format: `0x01 || nonce (24 bytes) || ciphertext+tag`.

use std::{fmt, str::FromStr};

use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, Generate, KeyInit, Payload},
};

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;

/// The instance secret key. `Debug` never prints the key material.
#[derive(Clone)]
pub struct SecretKey([u8; 32]);

impl SecretKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&self.0.into())
    }

    /// Encrypt `plaintext`, binding it to `aad`.
    pub fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let nonce = XNonce::generate();
        let ct = self
            .cipher()
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
        let mut out = Vec::with_capacity(1 + NONCE_LEN + ct.len());
        out.push(VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    /// HMAC-SHA256 of `msg` under a key derived from the instance key for
    /// `context` (domain separation: the AEAD key itself is never used as a
    /// MAC key, and different contexts never share a MAC).
    pub fn mac(&self, context: &str, msg: &[u8]) -> [u8; 32] {
        use hmac::{Hmac, KeyInit as _, Mac};
        use sha2::{Digest, Sha256};
        let derived = Sha256::new()
            .chain_update(b"oxidocket mac key v1\0")
            .chain_update(context.as_bytes())
            .chain_update([0])
            .chain_update(self.0)
            .finalize();
        let mut m = <Hmac<Sha256>>::new_from_slice(&derived).expect("HMAC accepts any key length");
        m.update(msg);
        m.finalize().into_bytes().into()
    }

    /// Decrypt a value produced by [`seal`](Self::seal) with the same `aad`.
    pub fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, SecretError> {
        let (&version, rest) = sealed.split_first().ok_or(SecretError::Corrupt)?;
        if version != VERSION || rest.len() < NONCE_LEN {
            return Err(SecretError::Corrupt);
        }
        let (nonce, ct) = rest.split_at(NONCE_LEN);
        let nonce = XNonce::try_from(nonce).map_err(|_| SecretError::Corrupt)?;
        self.cipher()
            .decrypt(&nonce, Payload { msg: ct, aad })
            .map_err(|_| SecretError::WrongKeyOrTampered)
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(<redacted>)")
    }
}

impl FromStr for SecretKey {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = STANDARD
            .decode(s.trim())
            .map_err(|_| "must be base64 (generate with `openssl rand -base64 32`)".to_owned())?;
        let key: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "must decode to exactly 32 bytes".to_owned())?;
        Ok(Self(key))
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecretError {
    #[error("sealed secret is malformed")]
    Corrupt,
    #[error("secret cannot be decrypted (wrong OXIDOCKET_SECRET_KEY or tampered data)")]
    WrongKeyOrTampered,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> SecretKey {
        SecretKey::from_bytes([b; 32])
    }

    #[test]
    fn macs_depend_on_key_context_and_message() {
        let m = key(1).mac("ctx", b"msg");
        assert_eq!(m, key(1).mac("ctx", b"msg"));
        assert_ne!(m, key(2).mac("ctx", b"msg"));
        assert_ne!(m, key(1).mac("other", b"msg"));
        assert_ne!(m, key(1).mac("ctx", b"msg2"));
    }

    #[test]
    fn round_trip() {
        let sealed = key(1).seal(b"row-1", b"hunter2");
        assert_eq!(key(1).open(b"row-1", &sealed).unwrap(), b"hunter2");
    }

    #[test]
    fn ciphertext_does_not_contain_plaintext_and_nonces_differ() {
        let a = key(1).seal(b"row", b"super-secret-value");
        let b = key(1).seal(b"row", b"super-secret-value");
        assert_ne!(a, b, "random nonce per message");
        assert!(!a.windows(6).any(|w| w == b"secret"));
    }

    #[test]
    fn wrong_key_wrong_aad_and_tampering_fail() {
        let sealed = key(1).seal(b"row-1", b"hunter2");
        assert_eq!(
            key(2).open(b"row-1", &sealed),
            Err(SecretError::WrongKeyOrTampered)
        );
        assert_eq!(
            key(1).open(b"row-2", &sealed),
            Err(SecretError::WrongKeyOrTampered)
        );
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(
            key(1).open(b"row-1", &bad),
            Err(SecretError::WrongKeyOrTampered)
        );
        assert_eq!(key(1).open(b"row-1", &[]), Err(SecretError::Corrupt));
        assert_eq!(key(1).open(b"row-1", &[9; 40]), Err(SecretError::Corrupt));
    }

    #[test]
    fn parses_base64_key_and_redacts_debug() {
        let k: SecretKey = STANDARD.encode([3u8; 32]).parse().unwrap();
        assert_eq!(format!("{k:?}"), "SecretKey(<redacted>)");
        assert!("not base64!".parse::<SecretKey>().is_err());
        assert!(STANDARD.encode([3u8; 16]).parse::<SecretKey>().is_err());
    }
}
