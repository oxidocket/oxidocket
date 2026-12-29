// SPDX-License-Identifier: MPL-2.0

//! `/admin/email`: set up outgoing email (SendGrid or Amazon SES) and check
//! it with a test message. Credentials are write-only: a request may set
//! (string) or clear (`null`) them, a response only names the ones that are set.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgExecutor;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::settings::{if_match, respond};
use crate::{
    api::{
        body::{JsonBody, non_null},
        secrets::{self, SecretChanges, both},
        serde_util::double_option,
    },
    audit,
    auth::AdminUser,
    crypto::SecretKey,
    email::{self, EmailProvider, Failure, Message, NewSettings, ProviderConfig, Sender, Stored},
    error::{ApiError, ApiResult, Problem},
    sso::Secrets,
    state::AppState,
    users::{self, UserRef},
    work::FieldErrors,
};

/// Longest accepted secret, in bytes (AWS session tokens are the long ones).
const MAX_SECRET: usize = 8192;

/// The email settings as administrators see them. Secrets are never included.
#[derive(Debug, Serialize, ToSchema)]
pub struct EmailSettings {
    pub provider: EmailProvider,
    /// While false nothing is sent, except test messages.
    pub enabled: bool,
    /// `null` when the stored value cannot be decrypted (see `readable`).
    pub from_address: Option<String>,
    pub from_name: Option<String>,
    pub reply_to: Option<String>,
    /// Provider-specific settings (everything except secrets).
    #[schema(value_type = ProviderConfig)]
    pub config: Value,
    /// Names of the write-only secrets that are set (never their values).
    pub secrets_set: Vec<String>,
    /// False when the stored addresses or secrets do not open with this
    /// instance's `OXIDOCKET_SECRET_KEY`: enter them again.
    pub readable: bool,
    /// Changes with every edit; also the `ETag`.
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    /// `null` when the change was not made by a user account.
    pub updated_by: Option<UserRef>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct EmailStatus {
    /// Whether email has been set up.
    pub configured: bool,
    pub settings: Option<EmailSettings>,
}

/// Set up or change outgoing email. Every field is optional once email is
/// set up; the first request needs `provider`, `from_address` and the
/// provider's `config` and `secrets`.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateEmailSettings {
    /// Optional precondition: the `version` you started from (or `If-Match`);
    /// 0 when email was not set up.
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default, deserialize_with = "non_null")]
    #[schema(nullable = false)]
    pub provider: Option<EmailProvider>,
    /// On unless set to false.
    #[serde(default, deserialize_with = "non_null")]
    #[schema(nullable = false)]
    pub enabled: Option<bool>,
    /// The sender. The provider must have verified the address or its domain.
    #[serde(default, deserialize_with = "non_null")]
    #[schema(example = "oxidocket@example.com", nullable = false)]
    pub from_address: Option<String>,
    /// The sender's name; `null` for none.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub from_name: Option<Option<String>>,
    /// Where replies go; `null` for the from address.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub reply_to: Option<Option<String>>,
    /// Replaces the provider-specific settings as a whole.
    #[serde(default, deserialize_with = "non_null")]
    #[schema(value_type = Option<ProviderConfig>, nullable = false)]
    pub config: Option<Value>,
    /// Write-only secrets by name: SendGrid `api_key`; SES
    /// `secret_access_key` and `session_token` (temporary credentials).
    /// A string sets one, `null` clears it, an absent name keeps it.
    #[serde(default)]
    pub secrets: BTreeMap<String, Option<String>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestEmail {
    /// Who receives the test message.
    #[schema(example = "you@example.com")]
    pub to: String,
}

/// Outcome of a test message.
#[derive(Debug, Serialize, ToSchema)]
pub struct EmailTestResult {
    /// Whether the provider accepted the message (not that it was delivered).
    pub ok: bool,
    /// What worked, or the cause of the failure and what to do about it.
    pub message: &'static str,
    /// Failures only: the cause as a stable code.
    pub code: Option<Failure>,
    /// Failures only: whether trying again later can help by itself.
    pub retryable: Option<bool>,
}

async fn view(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    stored: Option<&Stored>,
) -> ApiResult<EmailStatus> {
    let Some(stored) = stored else {
        return Ok(EmailStatus {
            configured: false,
            settings: None,
        });
    };
    let (from_address, from_name, reply_to) = match stored.sender(key) {
        Ok(s) => (Some(s.from_address), s.from_name, s.reply_to),
        Err(_) => (None, None, None),
    };
    Ok(EmailStatus {
        configured: true,
        settings: Some(EmailSettings {
            provider: stored.config.provider(),
            enabled: stored.enabled,
            from_address,
            from_name,
            reply_to,
            config: stored.config.to_json(),
            secrets_set: stored.secret_names.clone(),
            readable: stored.is_readable(key),
            version: stored.version,
            updated_at: stored.updated_at,
            updated_by: users::get_ref(db, key, stored.updated_by).await?,
        }),
    })
}

/// The version of the settings; 0 when there are none.
fn version(stored: Option<&Stored>) -> i64 {
    stored.map_or(0, |s| s.version)
}

async fn respond_with(
    db: impl PgExecutor<'_>,
    key: &SecretKey,
    stored: Option<&Stored>,
) -> ApiResult<Response> {
    Ok(respond(
        StatusCode::OK,
        version(stored),
        &view(db, key, stored).await?,
    ))
}

/// The outgoing email settings.
#[utoipa::path(
    get, path = "/admin/email", tag = "admin", operation_id = "getEmailSettings",
    responses(
        (status = 200, body = EmailStatus,
         headers(("ETag" = String, description = "`\"<version>\"`; send it back as `If-Match` when saving"))),
        (status = 401, body = Problem), (status = 403, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_email(State(state): State<AppState>, _admin: AdminUser) -> ApiResult<Response> {
    let stored = email::load(&state.db).await?;
    respond_with(&state.db, &state.config.secret_key, stored.as_ref()).await
}

/// Trimmed; blank text means none.
fn optional(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// The sender after the change.
fn merged_sender(
    key: &SecretKey,
    current: Option<&Stored>,
    body: &UpdateEmailSettings,
) -> ApiResult<Sender> {
    let mut errors = FieldErrors::default();
    let old = current.map(|c| (c.sender(key).ok(), c.sender_fields()));
    if let Some((None, fields)) = &old {
        let sent = [
            ("from_address", body.from_address.is_some()),
            ("from_name", body.from_name.is_some()),
            ("reply_to", body.reply_to.is_some()),
        ];
        for (field, _) in sent.iter().filter(|(f, sent)| !sent && fields.contains(f)) {
            errors.add(
                field,
                "the stored value cannot be decrypted (was OXIDOCKET_SECRET_KEY changed?); \
                 enter it again",
            );
        }
    } else if old.is_none() && body.from_address.is_none() {
        errors.add("from_address", "is required");
    }
    let old = old.and_then(|(sender, _)| sender);
    let (old_address, old_name, old_reply_to) = match old {
        Some(s) => (Some(s.from_address), s.from_name, s.reply_to),
        None => (None, None, None),
    };
    let from_address = body.from_address.clone().or(old_address);
    let sender = Sender {
        from_address: users::canonical_email(from_address.unwrap_or_default().trim()),
        from_name: optional(body.from_name.clone().unwrap_or(old_name)),
        reply_to: users::normalize_email(body.reply_to.clone().unwrap_or(old_reply_to)),
    };
    let mut check = |field: &str, address: &str| {
        for e in email::address_errors(address) {
            errors.add(field, e);
        }
        // Neither provider sends from another local part (the domain is IDNA).
        if !address.is_ascii() {
            errors.add(field, "must have only ASCII characters before the @");
        }
    };
    if !sender.from_address.is_empty() || body.from_address.is_some() {
        check("from_address", &sender.from_address);
    }
    if let Some(reply_to) = &sender.reply_to {
        check("reply_to", reply_to);
    }
    if let Some(name) = &sender.from_name {
        for e in users::display_name_errors(name) {
            errors.add("from_name", e);
        }
    }
    errors.finish()?;
    Ok(sender)
}

/// The provider and its settings after the change.
fn merged_config(
    current: Option<&Stored>,
    provider: Option<EmailProvider>,
    body: &UpdateEmailSettings,
) -> ApiResult<ProviderConfig> {
    let provider = provider.ok_or_else(|| ApiError::invalid("provider", "is required"))?;
    match (&body.config, current) {
        (Some(value), _) => ProviderConfig::parse(provider, value.clone()),
        (None, Some(c)) if c.config.provider() == provider => Ok(c.config.clone()),
        (None, _) => ProviderConfig::parse(provider, json!({})),
    }
}

/// The secrets after the change. `current` is `None` when the provider
/// changes: the old provider's secrets are dropped.
fn merged_secrets(
    key: &SecretKey,
    current: Option<&Stored>,
    config: &ProviderConfig,
    mut changes: SecretChanges,
) -> ApiResult<Secrets> {
    let mut result = Secrets::new();
    let mut errors = FieldErrors::default();
    if let Some(name) = config.unused_secret() {
        // Drops a stored one, instead of asking to enter it again.
        if changes.insert(name.to_owned(), None).flatten().is_some() {
            errors.add(
                &format!("secrets.{name}"),
                "is only for a temporary access key id (ASIA...)",
            );
        }
    }
    if let Some(current) = current {
        let stored = current.secrets(key);
        let rebind = current.config.secret_rebind(config);
        let rebound = if rebind.is_some() {
            config.provider().secret_names()
        } else {
            &[]
        };
        secrets::require_resupplied(
            &current.secret_names,
            &changes,
            rebound,
            rebind.as_slice(),
            stored.is_ok(),
        )?;
        result = stored.unwrap_or_default();
    }
    for (name, value) in &changes {
        let Some(value) = value else { continue };
        let field = format!("secrets.{name}");
        if value.len() > MAX_SECRET {
            errors.add(&field, format!("must be at most {MAX_SECRET} characters"));
        }
        // They are sent as HTTP header values.
        if !value.bytes().all(|b| b.is_ascii_graphic()) {
            errors.add(
                &field,
                "must have only visible ASCII characters, without spaces or line breaks",
            );
        }
    }
    secrets::apply(&mut result, changes, &mut errors);
    for (name, why) in config.required_secrets() {
        let field = format!("secrets.{name}");
        if !result.contains_key(name) && !errors.contains(&field) {
            errors.add(&field, why);
        }
    }
    errors.finish()?;
    Ok(result)
}

/// Names of the settings that differ (never their values: addresses and the
/// sender's name are personal data, and the audit log is permanent).
fn changed_fields(
    key: &SecretKey,
    old: Option<&Stored>,
    enabled: bool,
    config: &ProviderConfig,
    sender: &Sender,
) -> Vec<&'static str> {
    let before = old.and_then(|o| o.sender(key).ok());
    let before = before.as_ref();
    [
        (
            "provider",
            old.map(|o| o.config.provider()) != Some(config.provider()),
        ),
        ("enabled", old.map(|o| o.enabled) != Some(enabled)),
        ("config", old.map(|o| &o.config) != Some(config)),
        (
            "from_address",
            before.map(|b| &b.from_address) != Some(&sender.from_address),
        ),
        (
            "from_name",
            before.and_then(|b| b.from_name.as_ref()) != sender.from_name.as_ref(),
        ),
        (
            "reply_to",
            before.and_then(|b| b.reply_to.as_ref()) != sender.reply_to.as_ref(),
        ),
    ]
    .into_iter()
    .filter_map(|(name, changed)| changed.then_some(name))
    .collect()
}

/// Set up or change outgoing email. Takes effect with the next message, on
/// every pod.
///
/// A stored secret is kept unless `secrets` names it. It must be entered
/// again when the setting that says whose it is changes (SES
/// `access_key_id`, SendGrid `data_residency`); a change of `provider`
/// drops the old provider's secrets.
#[utoipa::path(
    patch, path = "/admin/email", tag = "admin", operation_id = "updateEmailSettings",
    request_body = UpdateEmailSettings,
    params(("If-Match" = Option<String>, Header, description = "`\"<version>\"` from the ETag")),
    responses(
        (status = 200, body = EmailStatus, headers(("ETag" = String, description = "The new version"))),
        (status = 400, body = Problem, description = "Malformed If-Match"),
        (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 409, body = Problem, description = "Changed since the expected version (`version_conflict`)"),
        (status = 422, body = Problem, description = "Invalid settings (field errors)"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn update_email(
    State(state): State<AppState>,
    admin: AdminUser,
    headers: HeaderMap,
    JsonBody(body): JsonBody<UpdateEmailSettings>,
) -> ApiResult<Response> {
    let expected = if_match(&headers)?.or(body.expected_version);
    let key = &state.config.secret_key;
    let mut tx = state.db.begin().await?;
    email::lock(&mut *tx).await?;
    let current = email::load(&mut *tx).await?;
    let current = current.as_ref();
    if expected.is_some_and(|v| v != version(current)) {
        return Err(ApiError::ConflictOf(
            "version_conflict",
            "the email settings changed in the meantime; load them and apply your edit again"
                .into(),
        ));
    }

    let provider = body.provider.or(current.map(|c| c.config.provider()));
    let same_provider = current.filter(|c| Some(c.config.provider()) == provider);
    let (sender, (config, new_secrets)) = both(
        merged_sender(key, current, &body),
        both(
            merged_config(current, provider, &body),
            provider.map_or(Ok(()), |p| {
                secrets::check_names(p.as_str(), p.secret_names(), &body.secrets)
            }),
        )
        .and_then(|(config, ())| {
            let merged = merged_secrets(key, same_provider, &config, body.secrets.clone())?;
            Ok((config, merged))
        }),
    )?;
    let enabled = body.enabled.or(current.map(|c| c.enabled)).unwrap_or(true);

    let changed = changed_fields(key, current, enabled, &config, &sender);
    // The ones entered, and stored ones that are gone. (Clearing a secret
    // that is not set changes nothing.)
    let entered = body.secrets.iter().filter(|(_, v)| v.is_some());
    let gone = current
        .iter()
        .flat_map(|c| &c.secret_names)
        .filter(|name| !new_secrets.contains_key(*name));
    let secrets_changed: BTreeSet<&String> = entered.map(|(name, _)| name).chain(gone).collect();
    if changed.is_empty() && secrets_changed.is_empty() {
        return respond_with(&mut *tx, key, current).await;
    }
    let stored = email::save(
        &mut *tx,
        key,
        &NewSettings {
            id: current.map_or_else(Uuid::now_v7, |c| c.id),
            enabled,
            config: &config,
            sender: &sender,
            secrets: &new_secrets,
            updated_by: admin.actor().user_id(),
        },
    )
    .await?;
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "email.update",
            "email_settings",
            &"email",
            json!({
                "changed": changed,
                "provider": config.provider(),
                "enabled": enabled,
                "config": config.to_json(),
                "secrets_changed": secrets_changed,
                "version": stored.version,
            }),
        ),
    )
    .await?;
    let answer = respond_with(&mut *tx, key, Some(&stored)).await?;
    tx.commit().await?;
    Ok(answer)
}

/// Remove the email settings and the stored credentials. Nothing is sent
/// until email is set up again. To pause it instead, set `enabled` to false.
#[utoipa::path(
    delete, path = "/admin/email", tag = "admin", operation_id = "deleteEmailSettings",
    responses(
        (status = 204), (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 404, body = Problem, description = "Email is not set up"),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn delete_email(State(state): State<AppState>, admin: AdminUser) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    email::lock(&mut *tx).await?;
    if !email::delete(&mut *tx).await? {
        return Err(ApiError::not_found("email settings"));
    }
    audit::record(
        &mut *tx,
        admin
            .actor()
            .entry("email.delete", "email_settings", &"email", json!({})),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Send a test message with the stored settings, even while they are turned
/// off. A refusal by the provider is a 200 with `ok: false` and a hint.
#[utoipa::path(
    post, path = "/admin/email/test", tag = "admin", operation_id = "sendTestEmail",
    request_body = TestEmail,
    responses(
        (status = 200, body = EmailTestResult),
        (status = 401, body = Problem), (status = 403, body = Problem),
        (status = 409, body = Problem, description = "Email is not set up (`email_not_configured`)"),
        (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn test_email(
    State(state): State<AppState>,
    admin: AdminUser,
    JsonBody(body): JsonBody<TestEmail>,
) -> ApiResult<Json<EmailTestResult>> {
    let to = users::canonical_email(body.to.trim());
    let errors = email::address_errors(&to);
    if !errors.is_empty() {
        return Err(ApiError::Validation(BTreeMap::from([(
            "to".to_owned(),
            errors,
        )])));
    }
    let stored = email::load(&state.db)
        .await?
        .ok_or_else(|| email::not_configured("outgoing email is not set up"))?;
    let text = format!(
        "This is a test message from OxiDocket ({}).\n\nIf you can read it, outgoing email works.\n",
        state.config.public_url
    );
    let message = Message {
        to: &to,
        subject: "OxiDocket test message",
        text: &text,
        html: None,
    };
    let failure = email::deliver(&state, &stored, &message).await.err();
    audit::record(
        &state.db,
        admin.actor().entry(
            "email.test",
            "email_settings",
            &"email",
            json!({
                "provider": stored.config.provider(),
                "ok": failure.is_none(),
                "code": failure,
            }),
        ),
    )
    .await?;
    Ok(Json(EmailTestResult {
        ok: failure.is_none(),
        message: failure.map_or("The provider accepted the test message.", Failure::hint),
        code: failure,
        retryable: failure.map(Failure::is_retryable),
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_email, update_email, delete_email))
        .routes(routes!(test_email))
}
