//! Lock-out guards for identity linking and provider changes.
//!
//! An administrator "can sign in" when local login is enabled (the stored
//! setting; the `OXIDOCKET_FORCE_LOCAL_LOGIN` emergency override is not
//! counted on) and the account has a password, or when the account is
//! linked to an *enabled* identity provider. Linking an account to a new
//! identity clears its password, and the new link is not proven until the
//! first successful login, so it does not count.
//!
//! Every check first locks the active administrator rows (the same order as
//! the deactivation guard in `api::users`), so concurrent changes serialise
//! and cannot together leave the instance without a usable administrator.

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

/// What-if parameters for [`admins_who_can_sign_in`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Assume {
    /// Treat this user as unable to sign in (being linked or unlinked).
    pub without_user: Option<Uuid>,
    /// Treat this provider as disabled.
    pub provider_disabled: Option<Uuid>,
}

async fn lock_admins(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT id FROM users WHERE is_admin AND is_active ORDER BY id FOR UPDATE")
        .execute(conn)
        .await?;
    Ok(())
}

/// Active administrators who could still sign in under `assume`.
pub async fn admins_who_can_sign_in(
    conn: &mut PgConnection,
    assume: Assume,
) -> sqlx::Result<Vec<Uuid>> {
    lock_admins(&mut *conn).await?;
    sqlx::query_scalar(
        "SELECT u.id FROM users u
           LEFT JOIN auth_providers p
                  ON u.auth_source <> 'local' AND u.external_id LIKE p.id::text || ':%'
          WHERE u.is_admin AND u.is_active
            AND u.id IS DISTINCT FROM $1
            AND ((SELECT local_login_enabled FROM auth_settings WHERE singleton)
                     AND u.password_hash IS NOT NULL
                 OR (p.enabled AND p.id IS DISTINCT FROM $2))
          ORDER BY u.id",
    )
    .bind(assume.without_user)
    .bind(assume.provider_disabled)
    .fetch_all(conn)
    .await
}

/// How a user would sign in: `"password"`, `"sso"` or `"none"`.
pub async fn sign_in_method(conn: &mut PgConnection, user_id: Uuid) -> sqlx::Result<&'static str> {
    let (password, sso): (bool, bool) = sqlx::query_as(
        "SELECT (SELECT local_login_enabled FROM auth_settings WHERE singleton)
                    AND u.password_hash IS NOT NULL,
                COALESCE(bool_or(p.enabled), false)
           FROM users u
           LEFT JOIN auth_providers p
                  ON u.auth_source <> 'local' AND u.external_id LIKE p.id::text || ':%'
          WHERE u.id = $1
          GROUP BY u.id, u.password_hash",
    )
    .bind(user_id)
    .fetch_one(conn)
    .await?;
    Ok(if sso {
        "sso"
    } else if password {
        "password"
    } else {
        "none"
    })
}

/// What disabling (or deleting) a provider would do.
#[derive(Debug, Serialize, ToSchema)]
pub struct ProviderImpact {
    /// Active users who sign in only through this provider (no usable
    /// local password) and would be locked out.
    pub affected_users: i64,
    /// How many of them are administrators.
    pub affected_admins: i64,
    /// No active administrator could sign in afterwards; such a change is
    /// refused.
    pub locks_out_all_admins: bool,
}

pub async fn provider_impact(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> sqlx::Result<ProviderImpact> {
    let (affected_users, affected_admins): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE u.is_admin)
           FROM users u
          WHERE u.is_active AND u.auth_source <> 'local'
            AND u.external_id LIKE $1::text || ':%'
            AND NOT ((SELECT local_login_enabled FROM auth_settings WHERE singleton)
                     AND u.password_hash IS NOT NULL)",
    )
    .bind(provider_id)
    .fetch_one(&mut *conn)
    .await?;
    let now = admins_who_can_sign_in(&mut *conn, Assume::default()).await?;
    let after = admins_who_can_sign_in(
        conn,
        Assume {
            provider_disabled: Some(provider_id),
            ..Assume::default()
        },
    )
    .await?;
    Ok(ProviderImpact {
        affected_users,
        affected_admins,
        // Only a change *caused* by this provider counts.
        locks_out_all_admins: !now.is_empty() && after.is_empty(),
    })
}
