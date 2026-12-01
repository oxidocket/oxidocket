//! Just-in-time provisioning: map an [`ExternalIdentity`] to an OxiDocket user.
//!
//! Users are linked by `(auth_source, external_id)` where `external_id` is
//! `<provider id>:<subject>`. Scoping by provider means two identity providers
//! of the same kind can never merge different people who happen to share a
//! subject value. An existing local account is only linked by e-mail when the
//! administrator enabled `link_by_email` for the provider and the provider
//! vouches for the address; otherwise an e-mail clash is refused.

use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{ExternalIdentity, Provider};
use crate::{
    audit::{self, Entry},
    error::ApiError,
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
    auth_source: String,
    email: Option<String>,
    display_name: String,
}

pub fn external_id(provider_id: Uuid, subject: &str) -> String {
    format!("{provider_id}:{subject}")
}

/// Find, link or create the user for `ident`, updating synced attributes
/// (display name, e-mail, admin flag) inside `tx`. Writes audit entries.
///
/// Two first logins of the same person can race; the loser's insert is a
/// no-op (`ON CONFLICT DO NOTHING` waits for the winner to commit), and the
/// next round finds the winner's row instead of failing with a 409.
pub async fn resolve_user(
    tx: &mut Transaction<'_, Postgres>,
    provider: &Provider,
    ident: &ExternalIdentity,
) -> Result<Resolved, sqlx::Error> {
    for _ in 0..3 {
        if let Some(resolved) = resolve_once(tx, provider, ident).await? {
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
    provider: &Provider,
    ident: &ExternalIdentity,
) -> Result<Option<Resolved>, sqlx::Error> {
    let subject = ident.subject.trim();
    if subject.is_empty() {
        return Ok(Some(Err(LoginError::MissingSubject)));
    }
    let source = provider.kind.as_str();
    let ext_id = external_id(provider.id, subject);
    let mapping = provider.config.mapping();
    let wants_admin = mapping.grants_admin(&ident.groups);
    let email = ident
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| e.contains('@'));

    let linked: Option<Existing> = sqlx::query_as(
        "SELECT id, is_active, is_admin, auth_source, email, display_name FROM users
          WHERE auth_source = $1 AND external_id = $2 FOR UPDATE",
    )
    .bind(source)
    .bind(&ext_id)
    .fetch_optional(&mut **tx)
    .await?;

    let user = if let Some(user) = linked {
        user
    } else {
        let by_email: Option<Existing> =
            match email {
                Some(e) => sqlx::query_as(
                    "SELECT id, is_active, is_admin, auth_source, email, display_name FROM users
                      WHERE lower(email) = lower($1) FOR UPDATE",
                )
                .bind(e)
                .fetch_optional(&mut **tx)
                .await?,
                None => None,
            };
        match by_email {
            Some(existing)
                if mapping.link_by_email
                    && ident.email_verified
                    && existing.auth_source == "local"
                    // Administrator accounts are never taken over automatically.
                    && !existing.is_admin =>
            {
                if !existing.is_active {
                    return Ok(Some(Err(LoginError::Inactive)));
                }
                sqlx::query(
                    "UPDATE users SET auth_source = $2, external_id = $3, updated_at = now() WHERE id = $1",
                )
                .bind(existing.id)
                .bind(source)
                .bind(&ext_id)
                .execute(&mut **tx)
                .await?;
                audit_sso(tx, existing.id, "user.sso_linked", provider, subject).await?;
                existing
            }
            Some(_) => return Ok(Some(Err(LoginError::EmailConflict))),
            None if !mapping.auto_create => return Ok(Some(Err(LoginError::NotProvisioned))),
            None => {
                return Ok(
                    create_user(tx, provider, ident, &ext_id, email, wants_admin)
                        .await?
                        .map(Ok),
                );
            }
        }
    };

    if !user.is_active {
        return Ok(Some(Err(LoginError::Inactive)));
    }
    sync_attributes(tx, &user, provider, ident, email, wants_admin).await?;
    Ok(Some(Ok(user.id)))
}

async fn create_user(
    tx: &mut Transaction<'_, Postgres>,
    provider: &Provider,
    ident: &ExternalIdentity,
    ext_id: &str,
    email: Option<&str>,
    wants_admin: Option<bool>,
) -> Result<Option<Uuid>, sqlx::Error> {
    let base = username_candidate(ident);
    let username = unique_username(tx, &base).await?;
    let display_name = ident
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or(&username)
        .to_owned();
    let id = Uuid::now_v7();
    let is_admin = wants_admin.unwrap_or(false);
    let inserted = sqlx::query(
        "INSERT INTO users (id, username, email, display_name, auth_source, external_id, is_admin)
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&username)
    .bind(email)
    .bind(&display_name)
    .bind(provider.kind.as_str())
    .bind(ext_id)
    .bind(is_admin)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Ok(None);
    }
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
                "username": username,
                "is_admin": is_admin,
            }),
        },
    )
    .await?;
    Ok(Some(id))
}

async fn sync_attributes(
    tx: &mut Transaction<'_, Postgres>,
    user: &Existing,
    provider: &Provider,
    ident: &ExternalIdentity,
    email: Option<&str>,
    wants_admin: Option<bool>,
) -> Result<(), sqlx::Error> {
    let display_name = ident
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty() && *d != user.display_name);
    // Only adopt a changed e-mail if no other account uses it.
    let email = match email {
        Some(e)
            if user
                .email
                .as_deref()
                .is_none_or(|cur| !cur.eq_ignore_ascii_case(e)) =>
        {
            let taken: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM users WHERE lower(email) = lower($1) AND id <> $2)",
            )
            .bind(e)
            .bind(user.id)
            .fetch_one(&mut **tx)
            .await?;
            (!taken).then_some(e)
        }
        _ => None,
    };
    let admin_change = wants_admin.filter(|w| *w != user.is_admin);
    if display_name.is_none() && email.is_none() && admin_change.is_none() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE users SET display_name = COALESCE($2, display_name), email = COALESCE($3, email),
                is_admin = COALESCE($4, is_admin), updated_at = now()
          WHERE id = $1",
    )
    .bind(user.id)
    .bind(display_name)
    .bind(email)
    .bind(admin_change)
    .execute(&mut **tx)
    .await?;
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

async fn audit_sso(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    action: &str,
    provider: &Provider,
    subject: &str,
) -> Result<(), sqlx::Error> {
    audit::record(
        &mut **tx,
        Entry {
            actor_id: Some(user_id),
            action,
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: json!({ "provider_id": provider.id, "provider": provider.name, "subject": subject }),
        },
    )
    .await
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
    base: &str,
) -> Result<String, sqlx::Error> {
    let taken: Vec<String> = sqlx::query_scalar(
        "SELECT lower(username) FROM users WHERE lower(username) = $1 OR lower(username) LIKE $2",
    )
    .bind(base)
    .bind(format!("{}-%", base.replace('%', "").replace('_', "\\_")))
    .fetch_all(&mut **tx)
    .await?;
    if !taken.iter().any(|t| t == base) {
        return Ok(base.to_owned());
    }
    // At most taken.len() candidates can be taken, so this always finds one.
    Ok((2..=taken.len() + 2)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !taken.contains(c))
        .unwrap_or_else(|| format!("{base}-{}", Uuid::now_v7().simple())))
}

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
