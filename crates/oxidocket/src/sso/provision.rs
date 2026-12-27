// SPDX-License-Identifier: MPL-2.0

//! Just-in-time provisioning: map an [`ExternalIdentity`] to an OxiDocket user.
//!
//! Users are linked by `(auth_source, external_id)` where `external_id` is
//! `<provider id>:<subject>`. Scoping by provider means two identity providers
//! of the same kind can never merge different people who happen to share a
//! subject value. A first login whose e-mail address belongs to an existing
//! account is refused (`email_conflict`): addresses are not verified locally,
//! so only an administrator may link such an account
//! (`api::sso::identities`).

use serde_json::json;
use sqlx::{Connection as _, Postgres, Transaction};
use uuid::Uuid;

use super::{ExternalIdentity, Provider};
use crate::{
    audit::{self, Entry},
    crypto::SecretKey,
    error::ApiError,
    spaces,
    users::{directory, email as user_email, external, name},
};

const MAX_USERNAME: usize = 64;

/// Why an authenticated external identity may not sign in. The `code` is
/// shown to the browser (as `?sso_error=`), the message to API clients.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LoginError {
    #[error("your account is deactivated")]
    Inactive,
    #[error("an account with this e-mail address already exists; ask an administrator to link it")]
    EmailConflict,
    #[error("no account is linked to this identity and automatic account creation is disabled")]
    NotProvisioned,
    #[error("the identity provider did not supply a subject identifier")]
    MissingSubject,
}

impl LoginError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Inactive => "account_inactive",
            Self::EmailConflict => "email_conflict",
            Self::NotProvisioned => "not_provisioned",
            Self::MissingSubject => "missing_subject",
        }
    }
}

impl From<LoginError> for ApiError {
    fn from(e: LoginError) -> Self {
        match e {
            LoginError::MissingSubject => ApiError::Internal(anyhow::anyhow!(e)),
            other => ApiError::forbidden(other.to_string()),
        }
    }
}

/// Outcome of [`resolve_user`]: either a user id or a refusal.
pub type Resolved = Result<Uuid, LoginError>;

#[derive(sqlx::FromRow)]
struct Existing {
    id: Uuid,
    is_active: bool,
    is_admin: bool,
    /// Blind index of the stored address (compared, never decrypted here).
    email_bidx: Option<Vec<u8>>,
    /// The sealed display name (opened only to see whether it changed).
    display_name_ct: Option<Vec<u8>>,
}

pub fn external_id(provider_id: Uuid, subject: &str) -> String {
    external::compose(provider_id, subject)
}

/// Find, link or create the user for `ident`, updating synced attributes
/// (display name, e-mail, admin flag) inside `tx`. Writes audit entries.
///
/// Two first logins of the same person can race; the loser's insert is a
/// no-op (`ON CONFLICT DO NOTHING` waits for the winner to commit), and the
/// next round finds the winner's row instead of failing with a 409.
pub async fn resolve_user(
    tx: &mut Transaction<'_, Postgres>,
    key: &SecretKey,
    provider: &Provider,
    ident: &ExternalIdentity,
) -> Result<Resolved, sqlx::Error> {
    for _ in 0..3 {
        if let Some(resolved) = resolve_once(tx, key, provider, ident).await? {
            if let Ok(id) = resolved {
                // The provider just authenticated this identity: it is proven.
                sqlx::query("UPDATE users SET sso_proven_at = now() WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await?;
            }
            return Ok(resolved);
        }
    }
    Err(sqlx::Error::Protocol(
        "could not provision the user after repeated concurrent conflicts".into(),
    ))
}

/// One attempt of [`resolve_user`]; `None` means a concurrent insert won.
async fn resolve_once(
    tx: &mut Transaction<'_, Postgres>,
    key: &SecretKey,
    provider: &Provider,
    ident: &ExternalIdentity,
) -> Result<Option<Resolved>, sqlx::Error> {
    let subject = ident.subject.trim();
    if subject.is_empty() {
        return Ok(Some(Err(LoginError::MissingSubject)));
    }
    let source = provider.kind.as_str();
    let ext_id = external_id(provider.id, subject);
    let ext_bidx = external::blind_index(key, &ext_id);
    let mapping = provider.config.mapping();
    let wants_admin = mapping.grants_admin(&ident.groups);
    let email = ident
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| e.contains('@'));

    let linked: Option<Existing> = sqlx::query_as(
        "SELECT id, is_active, is_admin, email_bidx, display_name_ct FROM users
          WHERE auth_source = $1 AND external_id_bidx = $2 FOR NO KEY UPDATE",
    )
    .bind(source)
    .bind(ext_bidx.as_slice())
    .fetch_optional(&mut **tx)
    .await?;

    let Some(user) = linked else {
        // Another first login of this person can have committed since the query
        // above. Then the address is their own: look again. One query, so that
        // an account is seen with both or not at all.
        let (email_taken, linked_now): (bool, bool) = match email {
            Some(e) => {
                sqlx::query_as(
                    "SELECT EXISTS (SELECT 1 FROM users WHERE email_bidx = $1),
                            EXISTS (SELECT 1 FROM users
                                     WHERE auth_source = $2 AND external_id_bidx = $3)",
                )
                .bind(user_email::blind_index(key, e).as_slice())
                .bind(source)
                .bind(ext_bidx.as_slice())
                .fetch_one(&mut **tx)
                .await?
            }
            None => (false, false),
        };
        if linked_now {
            return Ok(None);
        }
        // Never link by e-mail automatically: users can set their own address
        // without proving it (`PATCH /me`), so a squatter could pre-claim a
        // colleague's address and inherit their SSO login. An administrator
        // links accounts explicitly instead (`POST /admin/users/{id}/identities`).
        if email_taken {
            return Ok(Some(Err(LoginError::EmailConflict)));
        }
        if !mapping.auto_create {
            return Ok(Some(Err(LoginError::NotProvisioned)));
        }
        return Ok(
            create_user(tx, key, provider, ident, &ext_id, email, wants_admin)
                .await?
                .map(Ok),
        );
    };

    if !user.is_active {
        return Ok(Some(Err(LoginError::Inactive)));
    }
    sync_attributes(tx, key, &user, provider, ident, email, wants_admin).await?;
    Ok(Some(Ok(user.id)))
}

async fn create_user(
    tx: &mut Transaction<'_, Postgres>,
    key: &SecretKey,
    provider: &Provider,
    ident: &ExternalIdentity,
    ext_id: &str,
    email: Option<&str>,
    wants_admin: Option<bool>,
) -> Result<Option<Uuid>, sqlx::Error> {
    let base = username_candidate(ident);
    let username = unique_username(tx, key, &base).await?;
    let display_name = ident
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or(&username)
        .to_owned();
    let id = Uuid::now_v7();
    let is_admin = wants_admin.unwrap_or(false);
    // The id is part of what the address is sealed for, so it is chosen first.
    let stored = email.map(|e| user_email::seal(key, id, e));
    let ext = external::seal(key, id, ext_id);
    let names = name::seal(key, id, &username, &display_name, None);
    // In a savepoint: the name can still be taken by a personal space.
    let mut savepoint = tx.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO users (id, username_ct, username_bidx, email_ct, email_bidx,
                            display_name_ct, auth_source,
                            external_id_ct, external_id_bidx, external_provider_id, is_admin)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&names.username.ct)
    .bind(&names.username.bidx)
    .bind(stored.as_ref().map(|s| &s.ct))
    .bind(stored.as_ref().map(|s| &s.bidx))
    .bind(&names.display_name)
    .bind(provider.kind.as_str())
    .bind(&ext.stored.ct)
    .bind(&ext.stored.bidx)
    .bind(provider.id)
    .bind(is_admin)
    .execute(&mut *savepoint)
    .await;
    match inserted {
        Ok(done) if done.rows_affected() > 0 => savepoint.commit().await?,
        Ok(_) => return Ok(None),
        Err(e)
            if e.as_database_error()
                .is_some_and(sqlx::error::DatabaseError::is_unique_violation) =>
        {
            savepoint.rollback().await?;
            return Ok(None);
        }
        Err(e) => return Err(e),
    }
    directory::announce_users(&mut **tx, &[id]).await?;
    audit::record(
        &mut **tx,
        Entry {
            actor_id: Some(id),
            action: "user.sso_provisioned",
            target_type: "user",
            target_id: id.to_string(),
            project_id: None,
            data: json!({
                "provider_id": provider.id,
                "provider": provider.name,
                "is_admin": is_admin,
            }),
        },
    )
    .await?;
    Ok(Some(id))
}

async fn sync_attributes(
    tx: &mut Transaction<'_, Postgres>,
    key: &SecretKey,
    user: &Existing,
    provider: &Provider,
    ident: &ExternalIdentity,
    email: Option<&str>,
    wants_admin: Option<bool>,
) -> Result<(), sqlx::Error> {
    let current_name = user
        .display_name_ct
        .as_deref()
        .and_then(|ct| name::DISPLAY_NAME.open(key, user.id, ct).ok());
    let display_name = ident
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty() && Some(*d) != current_name.as_deref())
        .map(|d| name::DISPLAY_NAME.seal(key, user.id, d));
    // Only adopt a changed e-mail if no other account uses it.
    let email = match email {
        Some(e) => {
            let bidx = user_email::blind_index(key, e);
            if user.email_bidx.as_deref() == Some(bidx.as_slice()) {
                None
            } else {
                let taken: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM users WHERE email_bidx = $1 AND id <> $2)",
                )
                .bind(bidx.as_slice())
                .bind(user.id)
                .fetch_one(&mut **tx)
                .await?;
                (!taken).then(|| user_email::seal(key, user.id, e))
            }
        }
        None => None,
    };
    let admin_change = wants_admin.filter(|w| *w != user.is_admin);
    if display_name.is_none() && email.is_none() && admin_change.is_none() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE users SET display_name_ct = COALESCE($2, display_name_ct),
                email_ct = COALESCE($3, email_ct), email_bidx = COALESCE($4, email_bidx),
                is_admin = COALESCE($5, is_admin), updated_at = now()
          WHERE id = $1",
    )
    .bind(user.id)
    .bind(display_name)
    .bind(email.as_ref().map(|s| &s.ct))
    .bind(email.as_ref().map(|s| &s.bidx))
    .bind(admin_change)
    .execute(&mut **tx)
    .await?;
    directory::announce_users(&mut **tx, &[user.id]).await?;
    if let Some(is_admin) = admin_change {
        audit::record(
            &mut **tx,
            Entry {
                actor_id: None,
                action: if is_admin {
                    "user.admin_granted"
                } else {
                    "user.admin_revoked"
                },
                target_type: "user",
                target_id: user.id.to_string(),
                project_id: None,
                data: json!({ "via": "sso_group_mapping", "provider_id": provider.id }),
            },
        )
        .await?;
    }
    Ok(())
}

/// Preferred username for a new account: the mapped username, else the
/// e-mail local part, else the subject; sanitised to `[a-z0-9._-]`.
pub fn username_candidate(ident: &ExternalIdentity) -> String {
    let raw = ident
        .username
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .or_else(|| ident.email.as_deref().and_then(|e| e.split('@').next()))
        .unwrap_or(&ident.subject);
    let out: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut out = out
        .trim_matches(|c| matches!(c, '.' | '_' | '-'))
        .to_owned();
    out.truncate(MAX_USERNAME - 6);
    if out.is_empty() {
        "user".to_owned()
    } else {
        out
    }
}

/// `base`, or `base-2`, `base-3`, ... whichever is free.
async fn unique_username(
    tx: &mut Transaction<'_, Postgres>,
    key: &SecretKey,
    base: &str,
) -> Result<String, sqlx::Error> {
    // Usernames are sealed: free candidates are found through their blind
    // indexes, one query for the first [`USERNAME_PROBES`] of them.
    let candidates: Vec<String> = std::iter::once(base.to_owned())
        .chain((2..=USERNAME_PROBES).map(|n| format!("{base}-{n}")))
        .collect();
    let indexes: Vec<Vec<u8>> = candidates
        .iter()
        .map(|c| name::username_index(key, c).to_vec())
        .collect();
    let taken = spaces::names::unavailable(&mut **tx, &indexes).await?;
    Ok(candidates
        .into_iter()
        .zip(indexes)
        .find(|(_, index)| !taken.contains(index))
        .map_or_else(
            || format!("{base}-{}", Uuid::now_v7().simple()),
            |(candidate, _)| candidate,
        ))
}

/// How many `base`, `base-2`, ... a new account's username is chosen from
/// before falling back to a random suffix.
const USERNAME_PROBES: usize = 200;

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(username: Option<&str>, email: Option<&str>, subject: &str) -> ExternalIdentity {
        ExternalIdentity {
            subject: subject.into(),
            username: username.map(Into::into),
            email: email.map(Into::into),
            ..ExternalIdentity::default()
        }
    }

    #[test]
    fn username_prefers_mapped_then_email_then_subject() {
        assert_eq!(
            username_candidate(&ident(Some("Alice"), Some("x@y"), "s")),
            "alice"
        );
        assert_eq!(
            username_candidate(&ident(None, Some("Bob.Smith@corp.example"), "s")),
            "bob.smith"
        );
        assert_eq!(username_candidate(&ident(Some(" "), None, "S-1")), "s-1");
    }

    #[test]
    fn username_is_sanitised() {
        assert_eq!(
            username_candidate(&ident(Some("José O'Brien"), None, "s")),
            "jos__o_brien"
        );
        assert_eq!(
            username_candidate(&ident(Some("__..__"), None, "s")),
            "user"
        );
        assert_eq!(
            username_candidate(&ident(Some(&"a".repeat(200)), None, "s")).len(),
            58
        );
    }

    #[test]
    fn external_ids_are_scoped_by_provider() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        assert_ne!(external_id(a, "sub"), external_id(b, "sub"));
    }
}
