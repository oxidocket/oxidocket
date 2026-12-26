// SPDX-License-Identifier: MPL-2.0

//! Lock-out guards for identity linking, provider changes and the local
//! login switch, plus the per-user sign-in summary admins see.
//!
//! An account "can sign in" when local login is enabled (the stored setting;
//! the `OXIDOCKET_FORCE_LOCAL_LOGIN` emergency override is not counted on)
//! and it has a password, or when it is linked to an *enabled* identity
//! provider through a *proven* identity: one that has completed a login
//! (`users.sso_proven_at`). An identity an administrator linked by hand is
//! unproven until first used, so a typo in its subject cannot pass as a way
//! in.
//!
//! Every guard first locks the active administrators ([`lock_admins`]), so
//! concurrent changes serialise and cannot together leave the instance without
//! a usable administrator.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

/// What-if parameters for the guards.
#[derive(Debug, Default, Clone, Copy)]
pub struct Assume {
    /// Treat this user as unable to sign in (being linked or unlinked).
    pub without_user: Option<Uuid>,
    /// Treat this provider as disabled.
    pub provider_disabled: Option<Uuid>,
    /// Use this local-login setting instead of the stored one.
    pub local_login: Option<bool>,
}

/// SQL predicate: user `u` (joined to its provider `p`) can sign in under
/// the assumptions bound as `$1`..`$3`.
const CAN_SIGN_IN: &str = "u.id IS DISTINCT FROM $1
    AND ((COALESCE($3::bool, (SELECT local_login_enabled FROM auth_settings WHERE singleton))
              AND u.password_hash IS NOT NULL)
         OR (p.enabled AND p.id IS DISTINCT FROM $2 AND u.sso_proven_at IS NOT NULL))";

/// Like [`CAN_SIGN_IN`] but an unproven SSO identity also counts: what a
/// user would *lose*, for the affected-users counts shown before a change.
fn can_sign_in_any() -> String {
    CAN_SIGN_IN.replace(" AND u.sso_proven_at IS NOT NULL", "")
}

const JOIN_PROVIDER: &str = "LEFT JOIN auth_providers p
    ON u.auth_source <> 'local' AND u.external_provider_id = p.id";

/// Lock the active administrators and whom a change is about, and return the
/// administrators. All at once, by id: someone may become an administrator
/// while this waits, and another change then locks them in that order too.
/// Lock no other person afterwards.
pub async fn lock_admins(conn: &mut PgConnection, about: Option<Uuid>) -> sqlx::Result<Vec<Uuid>> {
    let people: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT id, is_admin AND is_active FROM users
          WHERE (is_admin AND is_active) OR id = $1 ORDER BY id FOR NO KEY UPDATE",
    )
    .bind(about)
    .fetch_all(conn)
    .await?;
    Ok(people.into_iter().filter(|p| p.1).map(|p| p.0).collect())
}

/// Active administrators who could still sign in under `assume`. Locks them
/// and whom it is about.
pub async fn admins_who_can_sign_in(
    conn: &mut PgConnection,
    assume: Assume,
) -> sqlx::Result<Vec<Uuid>> {
    lock_admins(&mut *conn, assume.without_user).await?;
    who_can_sign_in(conn, assume).await
}

async fn who_can_sign_in(conn: &mut PgConnection, assume: Assume) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT u.id FROM users u {JOIN_PROVIDER}
          WHERE u.is_admin AND u.is_active AND {CAN_SIGN_IN}
          ORDER BY u.id"
    )))
    .bind(assume.without_user)
    .bind(assume.provider_disabled)
    .bind(assume.local_login)
    .fetch_all(conn)
    .await
}

/// What a change would do to who can sign in.
#[derive(Debug, Serialize, ToSchema)]
pub struct Impact {
    /// Active users who have a way in now (counting identities not yet
    /// proven) but would have none afterwards.
    pub affected_users: i64,
    /// How many of them are administrators.
    pub affected_admins: i64,
    /// No active administrator could sign in afterwards (while one can now);
    /// such a change is refused.
    pub locks_out_all_admins: bool,
    /// Provider dry runs only: every user (active or not) whose identity is
    /// linked to the provider. Their identities stop matching if the
    /// provider's issuer, entity ID or directory changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_users: Option<i64>,
}

/// The effect of `assume` compared with the current state.
pub async fn impact(conn: &mut PgConnection, assume: Assume) -> sqlx::Result<Impact> {
    let (affected_users, affected_admins): (i64, i64) =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*), count(*) FILTER (WHERE u.is_admin)
               FROM users u {JOIN_PROVIDER}
              WHERE u.is_active
                AND ({now})
                AND NOT ({after})",
            now = can_sign_in_any()
                .replace("$1", "NULL::uuid")
                .replace("$2", "NULL::uuid")
                .replace("$3::bool", "NULL::bool"),
            after = can_sign_in_any(),
        )))
        .bind(assume.without_user)
        .bind(assume.provider_disabled)
        .bind(assume.local_login)
        .fetch_one(&mut *conn)
        .await?;
    let after = admins_who_can_sign_in(&mut *conn, assume).await?;
    let now = who_can_sign_in(conn, Assume::default()).await?;
    Ok(Impact {
        affected_users,
        affected_admins,
        locks_out_all_admins: !now.is_empty() && after.is_empty(),
        linked_users: None,
    })
}

/// What disabling (or deleting) a provider would do.
pub async fn provider_impact(conn: &mut PgConnection, provider_id: Uuid) -> sqlx::Result<Impact> {
    impact(
        conn,
        Assume {
            provider_disabled: Some(provider_id),
            ..Assume::default()
        },
    )
    .await
}

/// Users (active or not) linked to provider `provider_id`.
pub async fn linked_users(conn: &mut PgConnection, provider_id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM users
          WHERE auth_source <> 'local' AND external_provider_id = $1",
    )
    .bind(provider_id)
    .fetch_one(conn)
    .await
}

/// One way a user can sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SignInMethod {
    /// `password`, `ldap`, `oidc` or `saml`.
    pub method: String,
    /// The identity provider (SSO methods only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    /// SSO only: the identity has completed a login. An identity linked by an
    /// administrator stays unproven until then (a wrong subject never proves).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proven: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct MethodRow {
    id: Uuid,
    password: bool,
    kind: Option<String>,
    provider_id: Option<Uuid>,
    provider_name: Option<String>,
    proven: bool,
}

/// The ways each of `user_ids` can sign in right now (empty: none). Only
/// enabled providers count; local passwords only while local login is on.
pub async fn sign_in_methods<'e>(
    db: impl PgExecutor<'e>,
    user_ids: &[Uuid],
) -> sqlx::Result<HashMap<Uuid, Vec<SignInMethod>>> {
    let rows: Vec<MethodRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.id,
                (SELECT local_login_enabled FROM auth_settings WHERE singleton)
                    AND u.password_hash IS NOT NULL AS password,
                CASE WHEN p.enabled THEN p.kind END AS kind,
                CASE WHEN p.enabled THEN p.id END AS provider_id,
                CASE WHEN p.enabled THEN p.name END AS provider_name,
                u.sso_proven_at IS NOT NULL AS proven
           FROM users u {JOIN_PROVIDER}
          WHERE u.id = ANY($1)"
    )))
    .bind(user_ids)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Vec<SignInMethod>> = HashMap::new();
    for r in rows {
        let methods = out.entry(r.id).or_default();
        if r.password {
            methods.push(SignInMethod {
                method: "password".into(),
                provider_id: None,
                provider_name: None,
                proven: None,
            });
        }
        if let Some(kind) = r.kind {
            methods.push(SignInMethod {
                method: kind,
                provider_id: r.provider_id,
                provider_name: r.provider_name,
                proven: Some(r.proven),
            });
        }
    }
    Ok(out)
}

/// Summary of [`sign_in_methods`] in one word: `sso` (an enabled provider),
/// `password`, or `none`.
pub fn summary(methods: &[SignInMethod]) -> &'static str {
    if methods.iter().any(|m| m.provider_id.is_some()) {
        "sso"
    } else if methods.is_empty() {
        "none"
    } else {
        "password"
    }
}

/// [`summary`] for one user.
pub async fn sign_in_method(conn: &mut PgConnection, user_id: Uuid) -> sqlx::Result<&'static str> {
    let methods = sign_in_methods(conn, &[user_id]).await?;
    Ok(summary(
        methods.get(&user_id).map_or(&[][..], Vec::as_slice),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(method: &str, provider: bool) -> SignInMethod {
        SignInMethod {
            method: method.into(),
            provider_id: provider.then(Uuid::nil),
            provider_name: None,
            proven: provider.then_some(true),
        }
    }

    #[test]
    fn summary_prefers_sso_then_password() {
        assert_eq!(summary(&[]), "none");
        assert_eq!(summary(&[m("password", false)]), "password");
        assert_eq!(summary(&[m("password", false), m("saml", true)]), "sso");
    }

    #[test]
    fn the_current_state_predicate_has_no_parameters_left() {
        assert!(!can_sign_in_any().contains("sso_proven_at"));
        let now = can_sign_in_any()
            .replace("$1", "NULL::uuid")
            .replace("$2", "NULL::uuid")
            .replace("$3::bool", "NULL::bool");
        assert!(!now.contains('$'));
    }
}
