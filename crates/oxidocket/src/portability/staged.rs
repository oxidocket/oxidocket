//! Email addresses inside a stored analysis.
//!
//! An upload is analysed once and the result is kept in
//! `portability_archives.analysis` (jsonb) for the dry runs and the apply. It
//! holds every archive user's record, email address included, and the row
//! lives for hours: so the addresses are sealed before the row is written and
//! opened when it is read back. The archive itself (a compressed file the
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
const SEALED: &str = "\u{1}sealed:";

/// Table, column and archive: the same sealed address does not open in
/// another upload or for another archive user.
fn aad(archive_id: Uuid, user_id: &str) -> Vec<u8> {
    format!("portability_archives.analysis.email:{archive_id}:{user_id}").into_bytes()
}

/// Apply `change(user id, email)` to the `email` of every user record in a
/// stored analysis (`{"users": [{"record": {"id": .., "email": ..}}]}`).
fn each_email(analysis: &mut Value, mut change: impl FnMut(&str, &str) -> Option<String>) {
    let Some(users) = analysis.get_mut("users").and_then(Value::as_array_mut) else {
        return;
    };
    for user in users {
        let Some(record) = user.get_mut("record") else {
            continue;
        };
        let id = record
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Some(email) = record.get_mut("email")
            && let Some(text) = email.as_str()
            && let Some(replaced) = change(&id, text)
        {
            *email = Value::String(replaced);
        }
    }
}

/// Seal the users' email addresses of an analysis about to be stored.
pub fn seal_emails(analysis: &mut Value, key: &SecretKey, archive_id: Uuid) {
    each_email(analysis, |user_id, email| {
        let sealed = key.seal(&aad(archive_id, user_id), email.as_bytes());
        Some(format!("{SEALED}{}", STANDARD.encode(sealed)))
    });
}

/// The inverse of [`seal_emails`]. A value that is not sealed (a row staged
/// before the upgrade) is left as it is.
pub fn open_emails(analysis: &mut Value, key: &SecretKey, archive_id: Uuid) -> ApiResult<()> {
    let mut failed = None;
    each_email(analysis, |user_id, stored| {
        let sealed = stored.strip_prefix(SEALED)?;
        let opened = STANDARD
            .decode(sealed)
            .ok()
            .and_then(|b| key.open(&aad(archive_id, user_id), &b).ok())
            .and_then(|p| String::from_utf8(p).ok());
        if opened.is_none() {
            failed = Some(user_id.to_owned());
        }
        opened
    });
    match failed {
        None => Ok(()),
        Some(user) => Err(ApiError::Internal(anyhow::anyhow!(
            "import {archive_id}: the staged email of archive user {user} does not open"
        ))),
    }
}

/// The analysis as `jsonb` for storage: NUL (which Postgres cannot store in
/// text or `jsonb`; the analysis reports it as an error) becomes U+FFFD and
/// the email addresses are sealed.
pub fn storable(analysis: &Analysis, key: &SecretKey, archive_id: Uuid) -> ApiResult<Value> {
    let mut value = serde_json::to_value(analysis).map_err(|e| ApiError::Internal(e.into()))?;
    super::format::without_nul(&mut value);
    seal_emails(&mut value, key, archive_id);
    Ok(value)
}

/// The analysis stored with an upload, its addresses opened. `None` if the
/// upload was never analysed (or what is stored is not an analysis).
pub fn stored_analysis(stored: &StoredArchive, key: &SecretKey) -> ApiResult<Option<Analysis>> {
    let Some(mut value) = stored.analysis.clone() else {
        return Ok(None);
    };
    open_emails(&mut value, key, stored.id)?;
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
        seal_emails(&mut staged, &key, archive);
        assert!(!staged.to_string().contains("a@x.example"));
        assert_ne!(staged, original);
        let mut copy = staged.clone();
        open_emails(&mut copy, &key, archive).unwrap();
        assert_eq!(copy, original);
        // Moved to another upload, or opened with another key: refused.
        assert!(open_emails(&mut staged.clone(), &key, other).is_err());
        let wrong = SecretKey::from_bytes([4; 32]);
        assert!(open_emails(&mut staged, &wrong, archive).is_err());
        // Rows staged before the upgrade are plain and left alone.
        let mut legacy = original.clone();
        open_emails(&mut legacy, &key, archive).unwrap();
        assert_eq!(legacy, original);
    }
}
