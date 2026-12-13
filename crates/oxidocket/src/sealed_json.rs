// SPDX-License-Identifier: MPL-2.0

//! Personal values sealed inside a JSON document (an audit payload, a job
//! result): `{"sealed": "<base64>"}` in place of the text.
//!
//! The ciphertext's associated data names the document type (`domain`), the
//! member (`field`) and the entry (a UUID: the audit entry, the import), so a
//! value copied into another document, entry or member does not open. Whoever
//! may read the document opens its values with [`open_all`].

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::crypto::SecretKey;

/// The only member of a sealed value.
pub const SEALED_FIELD: &str = "sealed";
/// Shown for a sealed value that does not open.
pub const UNREADABLE: &str = "(unreadable)";

fn aad(domain: &str, field: &str, entry: Uuid) -> Vec<u8> {
    let mut aad = format!("{domain}.{field}:").into_bytes();
    aad.extend_from_slice(entry.as_bytes());
    aad
}

/// One sealed value.
pub fn seal(key: &SecretKey, domain: &str, entry: Uuid, field: &str, plain: &str) -> Value {
    json!({ SEALED_FIELD: STANDARD.encode(key.seal(&aad(domain, field, entry), plain.as_bytes())) })
}

/// Whether `v` is a sealed value (as opposed to plain text).
pub fn is_sealed(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == 1 && o.get(SEALED_FIELD).is_some_and(Value::is_string))
}

/// The path of a member (`users_created.0.username`): what a sealed value is
/// bound to, so a value cannot be moved to another member or array item.
pub fn path(parent: &str, member: impl std::fmt::Display) -> String {
    if parent.is_empty() {
        member.to_string()
    } else {
        format!("{parent}.{member}")
    }
}

/// Replace every sealed member anywhere inside `value` by its text, or by
/// [`UNREADABLE`] when it does not open (`entry` is `None`: it cannot).
pub fn open_all(key: &SecretKey, domain: &str, entry: Option<Uuid>, value: &mut Value) {
    open_at(key, domain, entry, "", value);
}

fn open_at(key: &SecretKey, domain: &str, entry: Option<Uuid>, at: &str, value: &mut Value) {
    match value {
        Value::Object(object) => {
            for (field, member) in object.iter_mut() {
                let here = path(at, field);
                if is_sealed(member) {
                    let plain = entry.and_then(|entry| {
                        let ct = STANDARD.decode(member[SEALED_FIELD].as_str()?).ok()?;
                        let plain = key.open(&aad(domain, &here, entry), &ct).ok()?;
                        String::from_utf8(plain).ok()
                    });
                    *member = Value::String(plain.unwrap_or_else(|| UNREADABLE.to_owned()));
                } else {
                    open_at(key, domain, entry, &here, member);
                }
            }
        }
        Value::Array(items) => {
            for (n, item) in items.iter_mut().enumerate() {
                open_at(key, domain, entry, &path(at, n), item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_open_only_in_their_domain_entry_and_member() {
        let key = SecretKey::from_bytes([1; 32]);
        let entry = Uuid::now_v7();
        let doc = json!({ "rows": [{ "name": seal(&key, "d", entry, "rows.0.name", "Ada") }] });
        assert!(!doc.to_string().contains("Ada"));
        let mut opened = doc.clone();
        open_all(&key, "d", Some(entry), &mut opened);
        assert_eq!(opened["rows"][0]["name"], "Ada");
        for (domain, entry) in [
            ("other", Some(entry)),
            ("d", Some(Uuid::now_v7())),
            ("d", None),
        ] {
            let mut wrong = doc.clone();
            open_all(&key, domain, entry, &mut wrong);
            assert_eq!(wrong["rows"][0]["name"], UNREADABLE);
        }
        // Another item of the same array.
        let mut shifted = json!({ "rows": [{}, doc["rows"][0].clone()] });
        open_all(&key, "d", Some(entry), &mut shifted);
        assert_eq!(shifted["rows"][1]["name"], UNREADABLE, "another array item");
        let mut renamed = doc;
        renamed["rows"][0]["other"] = renamed["rows"][0]["name"].take();
        open_all(&key, "d", Some(entry), &mut renamed);
        assert_eq!(renamed["rows"][0]["other"], UNREADABLE, "another member");
    }
}
