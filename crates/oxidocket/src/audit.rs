// SPDX-License-Identifier: MPL-2.0

//! Append-only audit trail. Record inside the same transaction as the change.
//!
//! **Personal data in an entry.** The log is permanent, so an entry records
//! *who* by user id, never by name. Where a value has to be kept for a security
//! review (the address and user agent of a sign-in, what a rename changed from
//! and to) it is sealed inside the payload with [`seal_fields`]: the field
//! holds `{"sealed": "<base64>"}` instead of the text, bound to the entry (the
//! UUID in the payload's `entry`) and the field name, so a value copied into
//! another entry or field does not open. Whoever may read the log (administrators
//! today; the planned per-user view) opens them with [`open_fields`].

use serde_json::{Map, Value, json};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::crypto::SecretKey;

pub struct Entry<'a> {
    pub actor_id: Option<Uuid>,
    /// Dotted verb, e.g. `project.create`, `user.deactivate`, `auth.login_failed`.
    pub action: &'a str,
    pub target_type: &'a str,
    pub target_id: String,
    pub project_id: Option<Uuid>,
    pub data: Value,
}

/// Who made an administrator's change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    User(Uuid),
    /// The master admin API key (`auth::master_key`), which is no user.
    MasterKey,
}

/// The payload member that says how a change without a user was made.
pub const VIA_FIELD: &str = "via";
/// [`VIA_FIELD`] of the changes made with the master admin API key.
pub const VIA_MASTER_KEY: &str = "master_key";
/// The payload member for what an entry about something else counted in personal
/// spaces, or that can name one. Only shown to those who may know of spaces, so the other members must
/// not include it.
pub const IN_SPACES: &str = "in_personal_spaces";

impl Actor {
    /// The user, for nullable "who did it" columns.
    pub fn user_id(self) -> Option<Uuid> {
        match self {
            Self::User(id) => Some(id),
            Self::MasterKey => None,
        }
    }

    /// An audit entry by this actor, outside any project. `data` must be a
    /// JSON object. A change by the master key has no `actor_id` and carries
    /// `"via": "master_key"`.
    pub fn entry<'a>(
        self,
        action: &'a str,
        target_type: &'a str,
        target_id: &impl ToString,
        mut data: Value,
    ) -> Entry<'a> {
        if self == Self::MasterKey {
            data[VIA_FIELD] = json!(VIA_MASTER_KEY);
        }
        Entry {
            actor_id: self.user_id(),
            action,
            target_type,
            target_id: target_id.to_string(),
            project_id: None,
            data,
        }
    }
}

/// Record an entry. One about a personal space also keeps whose it is now: the
/// space can have another owner when the log is read.
pub async fn record<'e>(db: impl PgExecutor<'e>, e: Entry<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO audit_log (actor_id, action, target_type, target_id, project_id, data, space_owner_id)
         VALUES ($1, $2, $3, $4, $5, $6,
                 (SELECT owner_id FROM projects WHERE id = $5 AND kind = 'personal'))",
    )
    .bind(e.actor_id)
    .bind(e.action)
    .bind(e.target_type)
    .bind(e.target_id)
    .bind(e.project_id)
    .bind(e.data)
    .execute(db)
    .await?;
    Ok(())
}

/// The payload member that names the entry a sealed value belongs to.
pub const ENTRY_FIELD: &str = "entry";
/// What sealed values of an audit payload are bound to ([`crate::sealed_json`]).
const DOMAIN: &str = "audit_log.data";
/// Shown for a sealed value that does not open.
pub use crate::sealed_json::UNREADABLE;

/// One sealed value bound to the audit entry `entry` (put the same id in the
/// payload's [`ENTRY_FIELD`]), for values nested deeper than the top level.
pub fn sealed(key: &SecretKey, entry: Uuid, field: &str, plain: &str) -> Value {
    crate::sealed_json::seal(key, DOMAIN, entry, field, plain)
}

/// Seal `fields` (name, value; `None` and empty values are left out) into the
/// object `data`, and name the entry they are bound to. `data` must be a JSON
/// object (anything else is replaced by one). Returns `data`.
#[must_use]
pub fn seal_fields(key: &SecretKey, data: Value, fields: &[(&str, Option<&str>)]) -> Value {
    let mut object = match data {
        Value::Object(o) => o,
        _ => Map::new(),
    };
    let entry = object
        .get(ENTRY_FIELD)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(Uuid::now_v7);
    for (field, value) in fields {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            object.insert(
                (*field).to_owned(),
                crate::sealed_json::seal(key, DOMAIN, entry, field, value),
            );
        }
    }
    object.insert(ENTRY_FIELD.to_owned(), json!(entry));
    Value::Object(object)
}

/// Replace every sealed member of the object `data` by its text (or
/// [`UNREADABLE`]), for a reader who may see them. Nested objects are walked.
pub fn open_fields(key: &SecretKey, data: &mut Value) {
    let entry: Option<Uuid> = data
        .get(ENTRY_FIELD)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    crate::sealed_json::open_all(key, DOMAIN, entry, data);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> SecretKey {
        SecretKey::from_bytes([b; 32])
    }

    #[test]
    fn sealed_fields_open_for_their_own_entry_and_field_only() {
        let k = key(1);
        let data = seal_fields(
            &k,
            json!({ "reason": "wrong_password" }),
            &[
                ("ip", Some("203.0.113.7")),
                ("user_agent", None),
                ("x", Some("")),
            ],
        );
        let text = data.to_string();
        assert!(!text.contains("203.0.113.7"));
        assert!(data.get("user_agent").is_none() && data.get("x").is_none());
        assert_eq!(data["reason"], "wrong_password");
        let mut opened = data.clone();
        open_fields(&k, &mut opened);
        assert_eq!(opened["ip"], "203.0.113.7");
        // Another key: unreadable, not a panic.
        let mut wrong = data.clone();
        open_fields(&key(2), &mut wrong);
        assert_eq!(wrong["ip"], UNREADABLE);
        // Moved to another field of the same entry.
        let mut moved = data.clone();
        moved["user_agent"] = moved["ip"].clone();
        open_fields(&k, &mut moved);
        assert_eq!(moved["user_agent"], UNREADABLE);
        // Moved to another entry.
        let mut other = data.clone();
        other[ENTRY_FIELD] = json!(Uuid::now_v7());
        open_fields(&k, &mut other);
        assert_eq!(other["ip"], UNREADABLE);
        // Without an entry nothing opens.
        let mut orphan = data;
        orphan.as_object_mut().unwrap().remove(ENTRY_FIELD);
        open_fields(&k, &mut orphan);
        assert_eq!(orphan["ip"], UNREADABLE);
    }

    #[test]
    fn several_calls_keep_one_entry_id() {
        let k = key(1);
        let first = seal_fields(&k, json!({}), &[("a", Some("1"))]);
        let second = seal_fields(&k, first.clone(), &[("b", Some("2"))]);
        assert_eq!(first[ENTRY_FIELD], second[ENTRY_FIELD]);
        let mut opened = second;
        open_fields(&k, &mut opened);
        assert_eq!(
            (opened["a"].as_str(), opened["b"].as_str()),
            (Some("1"), Some("2"))
        );
    }
}
