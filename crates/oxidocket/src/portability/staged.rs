// SPDX-License-Identifier: MPL-2.0

//! Personal data inside a stored analysis.
//!
//! An upload is analysed once and the result is kept in
//! `portability_archives.analysis` (jsonb) for the dry runs and the apply. It
//! holds every archive user's record (names, email address, avatar, sign-in
//! identity), and the row lives for hours: so those are sealed before the row
//! is written and opened when it is read back. The archive itself (a compressed file the
//! user brought) is not the database and is out of scope here.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use uuid::Uuid;

use super::analysis::Analysis;
use super::store::StoredArchive;
use crate::{
    crypto::SecretKey,
    error::{ApiError, ApiResult},
};

/// Marks an address in a stored analysis as sealed. It starts with a control
/// character, so no real address can be mistaken for it.
pub const SEALED: &str = "\u{1}sealed:";

/// What an archive user record holds that identifies a person, and so is
/// sealed in the stored analysis.
const PERSONAL: [&str; 5] = [
    "email",
    "username",
    "display_name",
    "avatar_url",
    "external_id",
];

/// The name of a personal space, too: often that of its owner.
const NAMED: [(&str, &[&str]); 2] = [("users", &PERSONAL), ("spaces", &["name"])];

/// Table, column, field and archive: the same sealed value does not open in
/// another upload, for another archive user or as another field.
fn aad(archive_id: Uuid, field: &str, user_id: &str) -> Vec<u8> {
    format!("portability_archives.analysis.{field}:{archive_id}:{user_id}").into_bytes()
}

/// Apply `change(field, record id, text)` to every personal member of every user
/// and space record in a stored analysis (`{"users": [{"record": {"id": .., "email": ..}}]}`).
fn each_personal(analysis: &mut Value, mut change: impl FnMut(&str, &str, &str) -> Option<String>) {
    for (list, fields) in NAMED {
        let Some(items) = analysis.get_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        for item in items {
            let Some(record) = item.get_mut("record") else {
                continue;
            };
            let id = record
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            for field in fields {
                if let Some(member) = record.get_mut(field)
                    && let Some(text) = member.as_str()
                    && let Some(replaced) = change(field, &id, text)
                {
                    *member = Value::String(replaced);
                }
            }
        }
    }
}

/// Seal the personal members (names, address, avatar, sign-in identity) of
/// the users, and the names of the spaces, of an analysis about to be stored.
pub fn seal_personal(analysis: &mut Value, key: &SecretKey, archive_id: Uuid) {
    each_personal(analysis, |field, user_id, text| {
        let sealed = key.seal(&aad(archive_id, field, user_id), text.as_bytes());
        Some(format!("{SEALED}{}", STANDARD.encode(sealed)))
    });
}

/// The inverse of [`seal_personal`]. A value that is not sealed (a row staged
/// before the upgrade) is left as it is.
pub fn open_personal(analysis: &mut Value, key: &SecretKey, archive_id: Uuid) -> ApiResult<()> {
    let mut failed = None;
    each_personal(analysis, |field, user_id, stored| {
        let sealed = stored.strip_prefix(SEALED)?;
        let opened = STANDARD
            .decode(sealed)
            .ok()
            .and_then(|b| key.open(&aad(archive_id, field, user_id), &b).ok())
            .and_then(|p| String::from_utf8(p).ok());
        if opened.is_none() {
            failed = Some(user_id.to_owned());
        }
        opened
    });
    match failed {
        None => Ok(()),
        Some(user) => Err(ApiError::Internal(anyhow::anyhow!(
            "import {archive_id}: a staged value of archive user or space {user} does not open"
        ))),
    }
}

/// [`open_personal`] under the name it had when only addresses were sealed.
pub use open_personal as open_emails;
/// [`seal_personal`] under the name it had when only addresses were sealed.
pub use seal_personal as seal_emails;

/// What sealed texts of a stored analysis are bound to (`crate::sealed_json`).
const TEXT_DOMAIN: &str = "portability_archives.analysis.text";

/// Seal every string of the analysis that holds an address (a project's
/// description, a filter's name): the analysis is a copy of the archive's texts,
/// kept for hours, and may not hold an address in plaintext (see `crate::pi`). And
/// all of what it found, which can name the person whose record it is about.
fn seal_texts(value: &mut Value, key: &SecretKey, archive_id: Uuid, at: &str) {
    match value {
        Value::String(text)
            if at.starts_with("errors.")
                || at.starts_with("warnings.")
                || !crate::pi::detect::find_all(text).is_empty() =>
        {
            *value = crate::sealed_json::seal(key, TEXT_DOMAIN, archive_id, at, text);
        }
        Value::Object(members) => {
            for (name, member) in members.iter_mut() {
                seal_texts(member, key, archive_id, &crate::sealed_json::path(at, name));
            }
        }
        Value::Array(items) => {
            for (n, item) in items.iter_mut().enumerate() {
                seal_texts(item, key, archive_id, &crate::sealed_json::path(at, n));
            }
        }
        _ => {}
    }
}

/// The analysis as `jsonb` for storage: NUL (which Postgres cannot store in
/// text or `jsonb`; the analysis reports it as an error) becomes U+FFFD and
/// the email addresses are sealed.
pub fn storable(analysis: &Analysis, key: &SecretKey, archive_id: Uuid) -> ApiResult<Value> {
    let mut value = serde_json::to_value(analysis).map_err(|e| ApiError::Internal(e.into()))?;
    super::format::without_nul(&mut value);
    seal_personal(&mut value, key, archive_id);
    seal_texts(&mut value, key, archive_id, "");
    Ok(value)
}

/// The analysis stored with an upload, its addresses opened. `None` if the
/// upload was never analysed (or what is stored is not an analysis).
pub fn stored_analysis(stored: &StoredArchive, key: &SecretKey) -> ApiResult<Option<Analysis>> {
    let Some(mut value) = stored.analysis.clone() else {
        return Ok(None);
    };
    open_personal(&mut value, key, stored.id)?;
    crate::sealed_json::open_all(key, TEXT_DOMAIN, Some(stored.id), &mut value);
    Ok(serde_json::from_value(value).ok())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn staged_emails_round_trip_and_stay_bound_to_their_archive() {
        let key = SecretKey::from_bytes([3; 32]);
        let (archive, other) = (Uuid::now_v7(), Uuid::now_v7());
        let original = json!({"users": [
            {"record": {"id": "u1", "email": "a@x.example"}, "has_password": false},
            {"record": {"id": "u2"}, "has_password": true},
            {"record": {"id": "u3", "email": null}, "has_password": true},
        ], "projects": []});
        let mut staged = original.clone();
        seal_personal(&mut staged, &key, archive);
        assert!(!staged.to_string().contains("a@x.example"));
        assert_ne!(staged, original);
        let mut copy = staged.clone();
        open_personal(&mut copy, &key, archive).unwrap();
        assert_eq!(copy, original);
        // Moved to another upload, or opened with another key: refused.
        assert!(open_personal(&mut staged.clone(), &key, other).is_err());
        let wrong = SecretKey::from_bytes([4; 32]);
        assert!(open_personal(&mut staged, &wrong, archive).is_err());
        // Rows staged before the upgrade are plain and left alone.
        let mut legacy = original.clone();
        open_personal(&mut legacy, &key, archive).unwrap();
        assert_eq!(legacy, original);
    }
}
