//! Opaque random tokens. Plaintext is shown to the user once; only the
//! SHA-256 digest is stored, so a database leak does not leak credentials.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

/// Prefix for personal access tokens; makes leaked tokens greppable by secret scanners.
pub const API_TOKEN_PREFIX: &str = "odk_";

/// 256 bits of OS randomness, URL-safe base64, with the given prefix.
pub fn generate(prefix: &str) -> String {
    let bytes: [u8; 32] = rand::random();
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Domain separation for keys made only for `/mcp`.
const MCP_ONLY_DOMAIN: &[u8] = b"oxidocket.mcp-only-key.v1:";

/// The stored digest of a key made only for `/mcp`. It differs from
/// [`hash`], so a release that predates MCP grants (a pod in a rolling
/// upgrade, or after a rollback) looks the key up by `hash(raw)`, finds
/// nothing and answers 401, instead of reading the key's scope marker as
/// "may read the REST API".
pub fn hash_mcp_only(token: &str) -> Vec<u8> {
    Sha256::new()
        .chain_update(MCP_ONLY_DOMAIN)
        .chain_update(token.as_bytes())
        .finalize()
        .to_vec()
}

/// The digest to store for a new key.
pub fn storage_hash(token: &str, mcp_only: bool) -> Vec<u8> {
    if mcp_only {
        hash_mcp_only(token)
    } else {
        hash(token)
    }
}

/// Every digest a presented key can be stored under.
pub fn lookup_hashes(token: &str) -> Vec<Vec<u8>> {
    vec![hash(token), hash_mcp_only(token)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_prefixed_and_hash_deterministically() {
        let a = generate(API_TOKEN_PREFIX);
        let b = generate(API_TOKEN_PREFIX);
        assert!(a.starts_with("odk_"));
        assert_ne!(a, b);
        assert_eq!(a.len(), 4 + 43);
        assert_eq!(hash(&a), hash(&a));
        assert_ne!(hash(&a), hash(&b));
        assert_eq!(hash(&a).len(), 32);
        assert_ne!(hash_mcp_only(&a), hash(&a));
        assert_eq!(storage_hash(&a, false), hash(&a));
        assert_eq!(storage_hash(&a, true), hash_mcp_only(&a));
        assert_eq!(lookup_hashes(&a), [hash(&a), hash_mcp_only(&a)]);
    }
}
