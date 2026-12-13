// SPDX-License-Identifier: MPL-2.0

//! Identity provider administration. Secrets are write-only: requests may set
//! (string) or clear (`null`) them, responses only say which are set.

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::body::{JsonBody, QueryParams},
    audit::{self, Entry},
    auth::AdminUser,
    config::Config,
    error::{ApiError, ApiResult, Problem},
    sso::{
        self, Provider, ProviderConfig, ProviderKind, Secrets, guards,
        ldap::{self, BIND_PASSWORD},
        oidc,
        saml::{self, SP_PRIVATE_KEY},
    },
    state::AppState,
};

const TAG: &str = "auth-providers";

/// An identity provider as administrators see it. Secrets are never included.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuthProvider {
    pub id: Uuid,
    pub kind: ProviderKind,
    pub name: String,
    pub enabled: bool,
    /// Order of login buttons (ascending).
    pub position: i32,
    /// Kind-specific settings: see `LdapConfig`, `OidcConfig`, `SamlConfig`.
    #[schema(value_type = Object)]
    pub config: Value,
    /// Names of the write-only secrets that are set (never their values).
    pub secrets_set: Vec<String>,
    /// Where browsers start a login (POST for LDAP, GET otherwise).
    pub login_url: String,
    /// URL to register at the IdP: OIDC redirect URI or SAML ACS URL.
    pub callback_url: Option<String>,
    /// SAML only: our entity ID and metadata URL.
    pub sp_entity_id: Option<String>,
    pub sp_metadata_url: Option<String>,
    /// Only when this request disabled the provider: active users who sign
    /// in only through it and are now locked out (see `.../impact`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected_users: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl AuthProvider {
    fn new(p: &Provider, config: &Config) -> Self {
        let base = &config.public_url;
        let sp_entity = match &p.config {
            ProviderConfig::Saml(s) => s.sp_entity_id.as_deref(),
            _ => None,
        };
        let sso::EndpointUrls {
            callback_url,
            sp_entity_id,
            sp_metadata_url,
        } = sso::endpoint_urls(config, p.kind, p.id, sp_entity);
        Self {
            id: p.id,
            kind: p.kind,
            name: p.name.clone(),
            enabled: p.enabled,
            position: p.position,
            config: p.config.to_json(),
            secrets_set: p.secret_names.clone(),
            login_url: format!("{base}{}", p.login_path()),
            callback_url,
            sp_entity_id,
            sp_metadata_url,
            affected_users: None,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

/// Create an identity provider.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAuthProvider {
    /// Optional id chosen by the client (any UUID; version 7 recommended), so
    /// the redirect/ACS URLs can be registered at the IdP before saving (see
    /// `GET /admin/auth-providers/urls`). 409 if taken.
    #[serde(default)]
    pub id: Option<Uuid>,
    pub kind: ProviderKind,
    pub name: String,
    /// Off unless set: test a provider before offering it on the sign-on page.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub position: i32,
    /// Kind-specific settings: see `LdapConfig`, `OidcConfig`, `SamlConfig`.
    #[schema(value_type = Object)]
    pub config: Value,
    /// Write-only secrets by name: LDAP `bind_password`, OIDC
    /// `client_secret`, SAML `sp_private_key` (PEM).
    #[serde(default)]
    pub secrets: BTreeMap<String, Option<String>>,
}

/// Update an identity provider. `config` replaces the whole configuration;
/// in `secrets`, a string sets a secret, `null` clears it, and absent names
/// are kept.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAuthProvider {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub position: Option<i32>,
    #[schema(value_type = Option<Object>)]
    pub config: Option<Value>,
    #[serde(default)]
    pub secrets: BTreeMap<String, Option<String>>,
}

/// Outcome of a connectivity test.
#[derive(Debug, Serialize, ToSchema)]
pub struct TestResult {
    pub ok: bool,
    /// What worked, or a short plain-language cause of the failure.
    pub message: String,
    /// Failures only: the technical error chain, for a "Details" disclosure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Instance-wide login settings.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuthSettings {
    /// Whether username/password login with local accounts is offered.
    pub local_login_enabled: bool,
    /// `OXIDOCKET_FORCE_LOCAL_LOGIN` is set: local login is available
    /// regardless of `local_login_enabled`.
    pub local_login_forced: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAuthSettings {
    pub local_login_enabled: Option<bool>,
}

fn validate_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::invalid("name", "is required"));
    }
    if name.chars().count() > 100 {
        return Err(ApiError::invalid("name", "must be at most 100 characters"));
    }
    Ok(name.to_owned())
}

/// Combine two results, merging field errors when both are validation failures.
fn both<A, B>(a: ApiResult<A>, b: ApiResult<B>) -> ApiResult<(A, B)> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(ApiError::Validation(mut x)), Err(ApiError::Validation(y))) => {
            for (k, v) in y {
                x.entry(k).or_default().extend(v);
            }
            Err(ApiError::Validation(x))
        }
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

/// Only the secrets `kind` knows may be sent.
fn check_secret_names(
    kind: ProviderKind,
    secrets: &BTreeMap<String, Option<String>>,
) -> ApiResult<()> {
    let errors: BTreeMap<String, Vec<String>> = secrets
        .keys()
        .filter(|n| !kind.secret_names().contains(&n.as_str()))
        .map(|n| {
            (
                format!("secrets.{n}"),
                vec![format!(
                    "unknown secret for {} providers (allowed: {})",
                    kind.as_str(),
                    kind.secret_names().join(", ")
                )],
            )
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errors))
    }
}

/// Apply secret changes to `current` and check them against `config`.
fn merge_secrets(
    config: &ProviderConfig,
    mut current: Secrets,
    changes: BTreeMap<String, Option<String>>,
) -> Result<Secrets, ApiError> {
    let mut errors = BTreeMap::<String, Vec<String>>::new();
    for (name, value) in changes {
        match value {
            Some(v) if v.is_empty() => {
                errors
                    .entry(format!("secrets.{name}"))
                    .or_default()
                    .push("must not be empty (use null to clear)".into());
            }
            Some(v) => {
                current.insert(name, v);
            }
            None => {
                current.remove(&name);
            }
        }
    }
    let mut require = |field: &str, why: &str| {
        if !current.contains_key(field) {
            errors
                .entry(format!("secrets.{field}"))
                .or_default()
                .push(why.into());
        }
    };
    match config {
        ProviderConfig::Ldap(c) if c.bind_dn.is_some() => {
            require(BIND_PASSWORD, "is required when bind_dn is set");
        }
        ProviderConfig::Saml(c) if c.sign_requests => {
            require(SP_PRIVATE_KEY, "is required when sign_requests is enabled");
        }
        _ => {}
    }
    if let ProviderConfig::Saml(_) = config
        && let Some(pem) = current.get(SP_PRIVATE_KEY)
        && openssl::pkey::PKey::private_key_from_pem(pem.as_bytes()).is_err()
    {
        errors
            .entry(format!("secrets.{SP_PRIVATE_KEY}"))
            .or_default()
            .push("must be a PEM private key".into());
    }
    if errors.is_empty() {
        Ok(current)
    } else {
        Err(ApiError::Validation(errors))
    }
}

/// Secrets the request must re-enter (a string) or clear (`null`):
/// * the kind's secret when the fields that decide where it is sent change
///   (`url`, `bind_dn`, `issuer_url`, `client_id`, `idp_sso_url`, ...), so an
///   administrator cannot redirect a stored secret to a server they control;
/// * every stored secret, when the stored ones can no longer be decrypted
///   (lost or rotated `OXIDOCKET_SECRET_KEY`).
fn require_resupplied_secrets(
    state: &AppState,
    current: &Provider,
    new_config: &ProviderConfig,
    changes: &BTreeMap<String, Option<String>>,
) -> ApiResult<()> {
    let mut errors = BTreeMap::<String, Vec<String>>::new();
    if let Some((secret, fields)) = current.config.secret_rebind(new_config)
        && current.secret_names.iter().any(|n| n == secret)
        && !changes.contains_key(secret)
    {
        errors
            .entry(format!("secrets.{secret}"))
            .or_default()
            .push(format!(
                "must be re-entered because {} changed",
                fields
                    .iter()
                    .map(|f| sso::setting_label(f))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
    }
    if let Err(e) = current.secrets(&state.config) {
        tracing::warn!(provider = %current.id, error = %e, "stored provider secrets are unreadable");
        for name in current
            .secret_names
            .iter()
            .filter(|n| !changes.contains_key(*n))
        {
            errors.entry(format!("secrets.{name}")).or_default().push(
                "the stored value cannot be decrypted (was OXIDOCKET_SECRET_KEY changed?); \
                 re-enter it, or send null to clear it"
                    .into(),
            );
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errors))
    }
}

async fn load(state: &AppState, id: Uuid) -> ApiResult<Provider> {
    sso::get_provider(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("identity provider"))
}

/// List identity providers (unpaginated: a small, bounded set).
#[utoipa::path(
    get, path = "/admin/auth-providers", tag = TAG, operation_id = "listAuthProviders",
    responses((status = 200, body = [AuthProvider]), (status = 401, body = Problem), (status = 403, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_providers(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> ApiResult<Json<Vec<AuthProvider>>> {
    let providers = sso::list_providers(&state.db).await?;
    Ok(Json(
        providers
            .iter()
            .map(|p| AuthProvider::new(p, &state.config))
            .collect(),
    ))
}

/// Create an identity provider.
#[utoipa::path(
    post, path = "/admin/auth-providers", tag = TAG, operation_id = "createAuthProvider",
    request_body = CreateAuthProvider,
    responses(
        (status = 201, body = AuthProvider), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn create_provider(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<CreateAuthProvider>,
) -> ApiResult<(StatusCode, Json<AuthProvider>)> {
    let ((name, config), ()) = both(
        both(
            validate_name(&body.name),
            ProviderConfig::parse(body.kind, body.config),
        ),
        check_secret_names(body.kind, &body.secrets),
    )?;
    let secrets = merge_secrets(&config, Secrets::new(), body.secrets)?;
    let id = match body.id {
        Some(id) => checked_new_id(&state, id).await?,
        None => Uuid::now_v7(),
    };
    let sealed = Provider::seal_secrets(&state.config, id, &secrets)?;
    let names: Vec<&String> = secrets.keys().collect();

    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO auth_providers (id, kind, name, enabled, position, config, secrets, secret_names)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(body.kind.as_str())
    .bind(&name)
    .bind(body.enabled)
    .bind(body.position)
    .bind(config.to_json())
    .bind(sealed)
    .bind(&names)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        Entry {
            actor_id: Some(admin.id),
            action: "auth_provider.create",
            target_type: "auth_provider",
            target_id: id.to_string(),
            project_id: None,
            data: json!({ "kind": body.kind, "name": name, "enabled": body.enabled, "secrets_set": names }),
        },
    )
    .await?;
    tx.commit().await?;
    let p = load(&state, id).await?;
    Ok((
        StatusCode::CREATED,
        Json(AuthProvider::new(&p, &state.config)),
    ))
}

/// A client-chosen id for a new provider. Refused: the nil and max UUIDs,
/// and the id of a deleted provider whose users are still linked to it
/// (`<id>:<subject>` external ids), which would silently re-attach them.
async fn checked_new_id(state: &AppState, id: Uuid) -> ApiResult<Uuid> {
    if id.is_nil() || id.is_max() {
        return Err(ApiError::invalid("id", "must not be the nil or max UUID"));
    }
    let mut conn = state.db.acquire().await?;
    let linked = guards::linked_users(&mut conn, id).await?;
    if linked > 0 {
        return Err(ApiError::conflict(format!(
            "{} still linked to a deleted provider with this id. Unlink them first (Users → sign-on), or let the server pick a new id.",
            if linked == 1 {
                "1 user is".to_owned()
            } else {
                format!("{linked} users are")
            }
        )));
    }
    Ok(id)
}

/// Get an identity provider.
#[utoipa::path(
    get, path = "/admin/auth-providers/{id}", tag = TAG, operation_id = "getAuthProvider",
    params(("id" = Uuid, Path, description = "Provider id")),
    responses((status = 200, body = AuthProvider), (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_provider(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AuthProvider>> {
    Ok(Json(AuthProvider::new(
        &load(&state, id).await?,
        &state.config,
    )))
}

/// Update an identity provider.
#[utoipa::path(
    patch, path = "/admin/auth-providers/{id}", tag = TAG, operation_id = "updateAuthProvider",
    params(("id" = Uuid, Path, description = "Provider id")),
    request_body = UpdateAuthProvider,
    responses(
        (status = 200, body = AuthProvider), (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn update_provider(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    JsonBody(body): JsonBody<UpdateAuthProvider>,
) -> ApiResult<Json<AuthProvider>> {
    let current = load(&state, id).await?;
    let ((name, config), ()) = both(
        both(
            body.name.as_deref().map(validate_name).transpose(),
            body.config.map_or_else(
                || Ok(current.config.clone()),
                |v| ProviderConfig::parse(current.kind, v),
            ),
        ),
        check_secret_names(current.kind, &body.secrets),
    )?;
    let secrets_changed: Vec<String> = body.secrets.keys().cloned().collect();
    require_resupplied_secrets(&state, &current, &config, &body.secrets)?;
    // Secrets sealed under a lost or rotated key cannot be opened. Start from
    // an empty set instead of failing forever; the check above made sure
    // every such secret is re-entered (or explicitly cleared) in this request.
    let existing = current.secrets(&state.config).unwrap_or_default();
    let secrets = merge_secrets(&config, existing, body.secrets)?;
    let sealed = Provider::seal_secrets(&state.config, id, &secrets)?;
    let names: Vec<&String> = secrets.keys().collect();

    let mut tx = state.db.begin().await?;
    let disabling = current.enabled && body.enabled == Some(false);
    let impact = if disabling {
        Some(refuse_admin_lockout(&mut tx, id).await?)
    } else {
        None
    };
    sqlx::query(
        "UPDATE auth_providers SET name = COALESCE($2, name), enabled = COALESCE($3, enabled),
                position = COALESCE($4, position), config = $5, secrets = $6, secret_names = $7,
                updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(&name)
    .bind(body.enabled)
    .bind(body.position)
    .bind(config.to_json())
    .bind(sealed)
    .bind(&names)
    .execute(&mut *tx)
    .await?;
    ensure_a_way_to_sign_in(&mut tx, &state.config).await?;
    audit::record(
        &mut *tx,
        Entry {
            actor_id: Some(admin.id),
            action: "auth_provider.update",
            target_type: "auth_provider",
            target_id: id.to_string(),
            project_id: None,
            data: json!({
                "name": name,
                "enabled": body.enabled,
                "position": body.position,
                "config_changes": current.config.audit_diff(&config),
                "secrets_changed": secrets_changed,
            }),
        },
    )
    .await?;
    tx.commit().await?;
    oidc::forget(id);
    let mut view = AuthProvider::new(&load(&state, id).await?, &state.config);
    view.affected_users = impact.map(|i| i.affected_users);
    Ok(Json(view))
}

/// Refuse to disable or delete a provider that is the last way any active
/// administrator can sign on; otherwise return what the change does.
async fn refuse_admin_lockout(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: Uuid,
) -> ApiResult<guards::Impact> {
    let impact = guards::provider_impact(tx, id).await?;
    if impact.locks_out_all_admins {
        return Err(ApiError::conflict(
            "no administrator could sign on without this provider; enable local sign-on and make \
             sure an administrator has a password, or link an administrator to another provider \
             first",
        ));
    }
    Ok(impact)
}

/// What disabling or deleting this provider would do (dry run): how many
/// active users would be locked out, and whether it is refused because no
/// administrator could sign on afterwards.
#[utoipa::path(
    get, path = "/admin/auth-providers/{id}/impact", tag = TAG, operation_id = "getAuthProviderImpact",
    params(("id" = Uuid, Path, description = "Provider id")),
    responses(
        (status = 200, body = guards::Impact), (status = 401, body = Problem),
        (status = 403, body = Problem), (status = 404, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn provider_impact(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<guards::Impact>> {
    load(&state, id).await?;
    let mut tx = state.db.begin().await?;
    let mut impact = guards::provider_impact(&mut tx, id).await?;
    impact.linked_users = Some(guards::linked_users(&mut tx, id).await?);
    tx.rollback().await?;
    Ok(Json(impact))
}

/// Delete an identity provider. Users it created keep their accounts but can
/// no longer sign on through it.
#[utoipa::path(
    delete, path = "/admin/auth-providers/{id}", tag = TAG, operation_id = "deleteAuthProvider",
    params(("id" = Uuid, Path, description = "Provider id")),
    responses((status = 204), (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn delete_provider(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let p = load(&state, id).await?;
    let mut tx = state.db.begin().await?;
    if p.enabled {
        refuse_admin_lockout(&mut tx, id).await?;
    }
    sqlx::query("DELETE FROM auth_providers WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    ensure_a_way_to_sign_in(&mut tx, &state.config).await?;
    audit::record(
        &mut *tx,
        Entry {
            actor_id: Some(admin.id),
            action: "auth_provider.delete",
            target_type: "auth_provider",
            target_id: id.to_string(),
            project_id: None,
            data: json!({ "kind": p.kind, "name": p.name }),
        },
    )
    .await?;
    tx.commit().await?;
    oidc::forget(id);
    Ok(StatusCode::NO_CONTENT)
}

/// Refuse changes that would leave no way to sign on at all.
async fn ensure_a_way_to_sign_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    config: &Config,
) -> ApiResult<()> {
    if config.force_local_login {
        return Ok(());
    }
    let ok: bool = sqlx::query_scalar(
        "SELECT (SELECT local_login_enabled FROM auth_settings WHERE singleton)
             OR EXISTS (SELECT 1 FROM auth_providers WHERE enabled)",
    )
    .fetch_one(&mut **tx)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::conflict(
            "local sign-on is disabled and this would leave no enabled sign-on method; \
             enable local sign-on or another provider first",
        ))
    }
}

/// Test connectivity and configuration of an identity provider. Error text
/// never includes secrets.
#[utoipa::path(
    post, path = "/admin/auth-providers/{id}/test", tag = TAG, operation_id = "testAuthProvider",
    params(("id" = Uuid, Path, description = "Provider id")),
    responses((status = 200, body = TestResult), (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn test_provider(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<TestResult>> {
    let p = load(&state, id).await?;
    let Ok(secrets) = p.secrets(&state.config) else {
        let detail = "stored secrets cannot be decrypted with the current OXIDOCKET_SECRET_KEY";
        return Ok(Json(TestResult {
            ok: false,
            message: sso::explain_failure("", detail),
            detail: Some(detail.into()),
        }));
    };
    let outcome = match &p.config {
        ProviderConfig::Ldap(c) => {
            ldap::test_connection(c, secrets.get(BIND_PASSWORD).map(String::as_str))
                .await
                .map_err(|e| e.to_string())
        }
        ProviderConfig::Oidc(c) => oidc::test_connection(p.id, c)
            .await
            .map_err(|e| e.to_string()),
        ProviderConfig::Saml(c) => saml::test_connection(
            c,
            &p.saml_urls(&state.config, c),
            secrets.get(SP_PRIVATE_KEY).map(String::as_str),
        )
        .await
        .map_err(|e| e.to_string()),
    };
    let target = match &p.config {
        ProviderConfig::Ldap(c) => c.url.as_str(),
        ProviderConfig::Oidc(c) => c.issuer_url.as_str(),
        ProviderConfig::Saml(c) => c.idp_sso_url.as_str(),
    };
    Ok(Json(match outcome {
        Ok(message) => TestResult {
            ok: true,
            message,
            detail: None,
        },
        Err(technical) => TestResult {
            ok: false,
            message: sso::explain_failure(target, &technical),
            detail: Some(technical),
        },
    }))
}

async fn settings(state: &AppState) -> ApiResult<AuthSettings> {
    let local_login_enabled: bool =
        sqlx::query_scalar("SELECT local_login_enabled FROM auth_settings WHERE singleton")
            .fetch_one(&state.db)
            .await?;
    Ok(AuthSettings {
        local_login_enabled,
        local_login_forced: state.config.force_local_login,
    })
}

/// Get instance-wide login settings.
#[utoipa::path(
    get, path = "/admin/auth-settings", tag = TAG, operation_id = "getAuthSettings",
    responses((status = 200, body = AuthSettings), (status = 401, body = Problem), (status = 403, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_settings(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> ApiResult<Json<AuthSettings>> {
    Ok(Json(settings(&state).await?))
}

/// Update instance-wide login settings. Disabling local login requires at
/// least one enabled identity provider and an administrator who can still
/// sign on through a proven SSO identity (see `.../impact`);
/// `OXIDOCKET_FORCE_LOCAL_LOGIN=1` re-enables it in an emergency.
#[utoipa::path(
    patch, path = "/admin/auth-settings", tag = TAG, operation_id = "updateAuthSettings",
    request_body = UpdateAuthSettings,
    responses((status = 200, body = AuthSettings), (status = 401, body = Problem), (status = 403, body = Problem), (status = 409, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn update_settings(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<UpdateAuthSettings>,
) -> ApiResult<Json<AuthSettings>> {
    if let Some(enabled) = body.local_login_enabled {
        let mut tx = state.db.begin().await?;
        if !enabled {
            let impact = local_login_impact(&mut tx, false).await?;
            if impact.locks_out_all_admins {
                return Err(ApiError::conflict(
                    "no administrator could sign on without local sign-on: an administrator needs a \
                     linked identity on an enabled provider that has been used to sign on at least \
                     once",
                ));
            }
        }
        sqlx::query(
            "UPDATE auth_settings SET local_login_enabled = $1, updated_at = now() WHERE singleton",
        )
        .bind(enabled)
        .execute(&mut *tx)
        .await?;
        if !enabled {
            // The emergency override is not a reason to allow a lockout.
            let any_provider: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM auth_providers WHERE enabled)")
                    .fetch_one(&mut *tx)
                    .await?;
            if !any_provider {
                return Err(ApiError::conflict(
                    "enable at least one identity provider before disabling local sign-on",
                ));
            }
        }
        audit::record(
            &mut *tx,
            Entry {
                actor_id: Some(admin.id),
                action: "auth_settings.update",
                target_type: "auth_settings",
                target_id: "local_login".into(),
                project_id: None,
                data: json!({ "local_login_enabled": enabled }),
            },
        )
        .await?;
        tx.commit().await?;
    }
    Ok(Json(settings(&state).await?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UrlsParams {
    pub kind: ProviderKind,
    /// The id the provider will be created with.
    pub id: Uuid,
    /// SAML: our entity ID, if not the default.
    pub sp_entity_id: Option<String>,
}

/// The URLs to register at the identity provider for a provider that is
/// not saved yet (create it with the same `id`). Nothing is stored.
#[utoipa::path(
    get, path = "/admin/auth-providers/urls", tag = TAG, operation_id = "previewAuthProviderUrls",
    params(UrlsParams),
    responses(
        (status = 200, body = sso::EndpointUrls), (status = 401, body = Problem),
        (status = 403, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn preview_urls(
    State(state): State<AppState>,
    _admin: AdminUser,
    QueryParams(q): QueryParams<UrlsParams>,
) -> Json<sso::EndpointUrls> {
    Json(sso::endpoint_urls(
        &state.config,
        q.kind,
        q.id,
        q.sp_entity_id.as_deref(),
    ))
}

async fn local_login_impact(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    enabled: bool,
) -> ApiResult<guards::Impact> {
    Ok(guards::impact(
        tx,
        guards::Assume {
            local_login: Some(enabled),
            ..guards::Assume::default()
        },
    )
    .await?)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SettingsImpactParams {
    /// The local-login setting to evaluate.
    pub local_login_enabled: bool,
}

/// What changing the local-login switch would do (dry run): how many active
/// users would lose their only way in, and whether it is refused because no
/// administrator could sign on afterwards.
#[utoipa::path(
    get, path = "/admin/auth-settings/impact", tag = TAG, operation_id = "getAuthSettingsImpact",
    params(SettingsImpactParams),
    responses(
        (status = 200, body = guards::Impact), (status = 401, body = Problem),
        (status = 403, body = Problem)
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn settings_impact(
    State(state): State<AppState>,
    _admin: AdminUser,
    QueryParams(q): QueryParams<SettingsImpactParams>,
) -> ApiResult<Json<guards::Impact>> {
    let mut tx = state.db.begin().await?;
    let impact = local_login_impact(&mut tx, q.local_login_enabled).await?;
    tx.rollback().await?;
    Ok(Json(impact))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_providers, create_provider))
        .routes(routes!(get_provider, update_provider, delete_provider))
        .routes(routes!(test_provider))
        .routes(routes!(provider_impact))
        .routes(routes!(settings_impact))
        .routes(routes!(preview_urls))
        .routes(routes!(get_settings, update_settings))
}
