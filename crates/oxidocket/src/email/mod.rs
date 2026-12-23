// SPDX-License-Identifier: MPL-2.0

//! Outgoing email through SendGrid or Amazon SES, over their HTTPS APIs.
//!
//! Administrators configure it at runtime (`/api/v1/admin/email`, one row in
//! `email_settings`). Everything else sends with [`send`], which reads the
//! configuration in force each time:
//!
//! ```ignore
//! email::send(&state, &Message { to, subject, text, html: Some(html) })
//!     .await
//!     .map_err(SendError::into_job_error)?;
//! ```
//!
//! * [`SendError`] tells a background job whether to try again.
//!   [`SendError::into_job_error`] turns it into what the job queue expects.
//! * A [`Failure`] is a fixed code and hint. What a provider answers can quote
//!   addresses, so it is matched to a `Failure` and never logged or returned.
//! * The provider's host follows from the provider and its validated region.
//!   No setting holds a URL. Tests point the client at a local stub through
//!   `AppState::email_stub`, which exists only with the `testing` feature.

pub mod sendgrid;
pub mod ses;
pub mod sigv4;

use chrono::{DateTime, Utc};
use openidconnect::reqwest::{
    self,
    header::{CONTENT_TYPE, HeaderName, HeaderValue},
};
use sendgrid::SendGridConfig;
use serde::{Deserialize, Serialize};
use ses::SesConfig;
use sqlx::PgExecutor;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    admin::settings::is_domain,
    config::{self, Config},
    crypto::{SecretError, SecretKey},
    error::{ApiError, ApiResult},
    sso::{self, Errors, Secrets},
    state::AppState,
    users::{self, sealed::Column},
};

const JSON: &str = "application/json";
/// Longest subject, in characters.
const MAX_SUBJECT: usize = 200;

/// The email service that delivers messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum EmailProvider {
    Sendgrid,
    Ses,
}

impl EmailProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sendgrid => "sendgrid",
            Self::Ses => "ses",
        }
    }

    /// Names of the write-only secrets this provider accepts.
    pub fn secret_names(self) -> &'static [&'static str] {
        match self {
            Self::Sendgrid => &[sendgrid::API_KEY],
            Self::Ses => &[ses::SECRET_ACCESS_KEY, ses::SESSION_TOKEN],
        }
    }
}

/// Provider-specific settings (everything except secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(untagged)]
#[schema(as = EmailProviderConfig)]
pub enum ProviderConfig {
    SendGrid(SendGridConfig),
    Ses(SesConfig),
}

impl ProviderConfig {
    /// Parse and validate `value`. Errors are keyed `config.<field>`.
    pub fn parse(provider: EmailProvider, value: serde_json::Value) -> ApiResult<Self> {
        match provider {
            EmailProvider::Sendgrid => sso::config_from_value(value).map(Self::SendGrid),
            EmailProvider::Ses => {
                let config = sso::config_from_value::<SesConfig>(value)?.normalized();
                let mut errors = Errors::default();
                config.validate(&mut errors);
                errors.into_result()?;
                Ok(Self::Ses(config))
            }
        }
    }

    pub fn provider(&self) -> EmailProvider {
        match self {
            Self::SendGrid(_) => EmailProvider::Sendgrid,
            Self::Ses(_) => EmailProvider::Ses,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// The setting that says whose credentials the stored secrets are, if
    /// `new` changes it: they must then be entered again. (The same idea as
    /// `sso::ProviderConfig::secret_rebind`. A change of provider needs no
    /// rule: no secret is carried over.) An SES region is not one: AWS
    /// credentials are valid in every region, and are only used to sign.
    pub fn secret_rebind(&self, new: &Self) -> Option<&'static str> {
        match (self, new) {
            (Self::SendGrid(a), Self::SendGrid(b)) => {
                (a.data_residency != b.data_residency).then_some("data_residency")
            }
            (Self::Ses(a), Self::Ses(b)) => {
                (a.access_key_id != b.access_key_id).then_some("access_key_id")
            }
            _ => None,
        }
    }

    /// A secret that has no use with these settings, so it is not kept: a
    /// permanent AWS key has no session token.
    pub fn unused_secret(&self) -> Option<&'static str> {
        match self {
            Self::Ses(c) if !c.is_temporary() => Some(ses::SESSION_TOKEN),
            _ => None,
        }
    }

    /// Secrets that must be set, with the reason.
    pub fn required_secrets(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Self::SendGrid(_) => vec![(sendgrid::API_KEY, "is required")],
            Self::Ses(c) => {
                let mut out = vec![(ses::SECRET_ACCESS_KEY, "is required")];
                if c.is_temporary() {
                    out.push((
                        ses::SESSION_TOKEN,
                        "is required with a temporary access key id (ASIA...)",
                    ));
                }
                out
            }
        }
    }
}

const FROM_ADDRESS: Column = Column {
    name: "email_settings.from_address",
};
const FROM_NAME: Column = Column {
    name: "email_settings.from_name",
};
const REPLY_TO: Column = Column {
    name: "email_settings.reply_to",
};

/// Who messages come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub from_address: String,
    pub from_name: Option<String>,
    pub reply_to: Option<String>,
}

/// The configuration as stored: addresses and secrets still sealed.
pub struct Stored {
    pub id: Uuid,
    pub enabled: bool,
    pub config: ProviderConfig,
    pub secret_names: Vec<String>,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    from_address_ct: Vec<u8>,
    from_name_ct: Option<Vec<u8>>,
    reply_to_ct: Option<Vec<u8>>,
    secrets: Vec<u8>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    provider: String,
    enabled: bool,
    from_address_ct: Vec<u8>,
    from_name_ct: Option<Vec<u8>>,
    reply_to_ct: Option<Vec<u8>>,
    config: serde_json::Value,
    secrets: Vec<u8>,
    secret_names: Vec<String>,
    version: i64,
    updated_at: DateTime<Utc>,
    updated_by: Option<Uuid>,
}

impl TryFrom<Row> for Stored {
    type Error = anyhow::Error;

    fn try_from(r: Row) -> anyhow::Result<Self> {
        // Validated on write; only deserialize here.
        let config = match r.provider.as_str() {
            "sendgrid" => ProviderConfig::SendGrid(serde_json::from_value(r.config)?),
            "ses" => ProviderConfig::Ses(serde_json::from_value(r.config)?),
            other => anyhow::bail!("unknown email provider {other:?}"),
        };
        Ok(Self {
            id: r.id,
            enabled: r.enabled,
            config,
            secret_names: r.secret_names,
            version: r.version,
            updated_at: r.updated_at,
            updated_by: r.updated_by,
            from_address_ct: r.from_address_ct,
            from_name_ct: r.from_name_ct,
            reply_to_ct: r.reply_to_ct,
            secrets: r.secrets,
        })
    }
}

fn secrets_aad(id: Uuid) -> Vec<u8> {
    format!("oxidocket:email_settings:{id}").into_bytes()
}

impl Stored {
    pub fn sender(&self, key: &SecretKey) -> Result<Sender, SecretError> {
        let open = |column: Column, ct: &Option<Vec<u8>>| {
            ct.as_deref()
                .map(|ct| column.open(key, self.id, ct))
                .transpose()
        };
        Ok(Sender {
            from_address: FROM_ADDRESS.open(key, self.id, &self.from_address_ct)?,
            from_name: open(FROM_NAME, &self.from_name_ct)?,
            reply_to: open(REPLY_TO, &self.reply_to_ct)?,
        })
    }

    /// The sealed sender settings that are set, by field name.
    pub fn sender_fields(&self) -> Vec<&'static str> {
        let mut out = vec!["from_address"];
        out.extend(self.from_name_ct.is_some().then_some("from_name"));
        out.extend(self.reply_to_ct.is_some().then_some("reply_to"));
        out
    }

    pub fn secrets(&self, key: &SecretKey) -> anyhow::Result<Secrets> {
        key.open_json(&secrets_aad(self.id), &self.secrets)
    }

    /// Whether everything sealed opens with this instance's key.
    pub fn is_readable(&self, key: &SecretKey) -> bool {
        self.sender(key).is_ok() && self.secrets(key).is_ok()
    }
}

const COLUMNS: &str = "id, provider, enabled, from_address_ct, from_name_ct, reply_to_ct, config, \
                       secrets, secret_names, version, updated_at, updated_by";

/// The configuration, or `None` when email was never set up (or removed).
pub async fn load<'e>(db: impl PgExecutor<'e>) -> anyhow::Result<Option<Stored>> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM email_settings"
    )))
    .fetch_optional(db)
    .await?;
    row.map(Stored::try_from).transpose()
}

/// Whether messages can be sent, as far as the settings say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailState {
    NotConfigured,
    Disabled,
    /// Set up and on, but not readable with this instance's key.
    Unreadable,
    Ready,
}

pub async fn current_state(state: &AppState) -> anyhow::Result<EmailState> {
    Ok(match load(&state.db).await? {
        None => EmailState::NotConfigured,
        Some(s) if !s.enabled => EmailState::Disabled,
        Some(s) if !s.is_readable(&state.config.secret_key) => EmailState::Unreadable,
        Some(_) => EmailState::Ready,
    })
}

/// The 409 for something that needs email while it cannot be sent.
pub fn not_configured(why: &str) -> ApiError {
    ApiError::ConflictOf(
        "email_not_configured",
        format!("{why}; change it with PATCH /api/v1/admin/email"),
    )
}

/// Let one transaction at a time change the configuration. Taken before
/// [`load`], so two administrators cannot both create it or overwrite each
/// other's edit.
pub async fn lock<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('email_settings', 0))")
        .execute(db)
        .await?;
    Ok(())
}

/// A complete, validated configuration to store.
pub struct NewSettings<'a> {
    /// The current row's id, or a new one.
    pub id: Uuid,
    pub enabled: bool,
    pub config: &'a ProviderConfig,
    pub sender: &'a Sender,
    pub secrets: &'a Secrets,
    pub updated_by: Option<Uuid>,
}

/// Create or replace the configuration. The caller holds [`lock`] and audits
/// in the same transaction.
pub async fn save<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    new: &NewSettings<'_>,
) -> anyhow::Result<Stored> {
    let seal = |column: Column, plain: &Option<String>| {
        plain
            .as_deref()
            .map(|plain| column.seal(key, new.id, plain))
    };
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO email_settings (id, provider, enabled, from_address_ct, from_name_ct,
                reply_to_ct, config, secrets, secret_names, updated_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (id) DO UPDATE SET provider = $2, enabled = $3, from_address_ct = $4,
                from_name_ct = $5, reply_to_ct = $6, config = $7, secrets = $8,
                secret_names = $9, updated_by = $10, updated_at = now(),
                version = nextval('email_settings_version_seq')
         RETURNING {COLUMNS}"
    )))
    .bind(new.id)
    .bind(new.config.provider().as_str())
    .bind(new.enabled)
    .bind(FROM_ADDRESS.seal(key, new.id, &new.sender.from_address))
    .bind(seal(FROM_NAME, &new.sender.from_name))
    .bind(seal(REPLY_TO, &new.sender.reply_to))
    .bind(new.config.to_json())
    .bind(key.seal_json(&secrets_aad(new.id), new.secrets)?)
    .bind(new.secrets.keys().collect::<Vec<_>>())
    .bind(new.updated_by)
    .fetch_one(db)
    .await?;
    row.try_into()
}

/// Remove the configuration, credentials included. Returns whether there was one.
pub async fn delete<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<bool> {
    Ok(sqlx::query("DELETE FROM email_settings")
        .execute(db)
        .await?
        .rows_affected()
        > 0)
}

/// Problems with an (IDNA-canonical) address that will be put into a message
/// header. Stricter than an account's address: a provider reads
/// `x<ada@example.org>` or `a,b@example.org` as something else than one
/// address, so characters with a meaning in address lists are refused.
pub fn address_errors(address: &str) -> Vec<String> {
    let safe = address.split_once('@').is_some_and(|(local, domain)| {
        !local.contains(['<', '>', '(', ')', '[', ']', ',', ';', ':', '\\', '"'])
            && is_domain(domain)
    });
    if safe {
        users::email_errors(address)
    } else {
        vec!["must be a valid email address".into()]
    }
}

/// One message to one person. `text` is always sent; `html` is an
/// alternative the caller has escaped.
pub struct Message<'a> {
    pub to: &'a str,
    pub subject: &'a str,
    pub text: &'a str,
    pub html: Option<&'a str>,
}

/// A composed message, for whoever it goes to.
pub struct Mail {
    pub subject: String,
    pub text: String,
    pub html: String,
}

impl Mail {
    pub fn to<'a>(&'a self, address: &'a str) -> Message<'a> {
        Message {
            to: address,
            subject: &self.subject,
            text: &self.text,
            html: Some(&self.html),
        }
    }
}

/// Escape text for HTML. `&apos;` is XML; some mail programs show it as it is.
pub fn escape_html(text: &str) -> String {
    quick_xml::escape::escape(text).replace("&apos;", "&#39;")
}

/// An HTML message around `body`.
pub fn html_page(body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><body style=\"font-family:sans-serif;line-height:1.5\">\n\
         {body}</body></html>\n"
    )
}

/// A time as messages say it: "January 5, 2026 at 09:07 UTC".
pub fn moment(at: DateTime<Utc>) -> String {
    at.format("%B %-d, %Y at %H:%M UTC").to_string()
}

/// The address of the page at `path` for a link in a message, or why it would
/// not work for the person who gets it.
pub fn page(config: &Config, path: &str) -> Result<String, String> {
    let base = &config.public_url;
    let web = url::Url::parse(base).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !web || config::is_local_url(base) {
        return Err(format!(
            "OXIDOCKET_PUBLIC_URL is {base}, so the link in the email would not work for the \
             person who gets it. Set it to the address people open, and restart"
        ));
    }
    Ok(format!("{base}{path}"))
}

/// A message with its sender, ready for a provider.
struct Envelope<'a> {
    from: &'a str,
    from_name: Option<&'a str>,
    reply_to: Option<&'a str>,
    to: &'a str,
    subject: &'a str,
    text: &'a str,
    html: Option<&'a str>,
}

/// The HTTP request a provider module builds.
struct Outgoing {
    url: String,
    headers: Vec<(HeaderName, HeaderValue)>,
    /// Exactly the bytes that were signed.
    body: Vec<u8>,
}

/// A header value that debug output does not print.
fn secret_header(value: &str) -> Result<HeaderValue, Failure> {
    let mut value = HeaderValue::from_str(value).map_err(|_| Failure::BadCredentials)?;
    value.set_sensitive(true);
    Ok(value)
}

/// Why a message was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    InvalidRecipient,
    InvalidMessage,
    UnreadableSettings,
    SettingsUnavailable,
    BadCredentials,
    ExpiredCredentials,
    ClockSkew,
    IpNotAllowed,
    NotPermitted,
    UnverifiedSender,
    Sandbox,
    UnverifiedSenderOrSandbox,
    MailFromDomain,
    WrongDataResidency,
    ConfigurationSetNotFound,
    AccountSuspended,
    Throttled,
    QuotaExceeded,
    TooLarge,
    Rejected,
    ProviderUnavailable,
    Unreachable,
    /// The only one after which the message may be on its way.
    NoAnswer,
}

impl Failure {
    /// What went wrong and what to do about it.
    pub fn hint(self) -> &'static str {
        match self {
            Self::InvalidRecipient => {
                "The recipient's address cannot be used with this email provider."
            }
            Self::InvalidMessage => {
                "The message has no text, or its subject is empty, too long or has line breaks."
            }
            Self::UnreadableSettings => {
                "The stored email settings can't be decrypted (was OXIDOCKET_SECRET_KEY changed?). Enter the addresses and credentials again."
            }
            Self::SettingsUnavailable => "The email settings could not be read from the database.",
            Self::BadCredentials => {
                "The provider refused the credentials. Check the SendGrid API key, or the AWS access key id and secret access key."
            }
            Self::ExpiredCredentials => "The AWS session token has expired. Enter new credentials.",
            Self::ClockSkew => "AWS refused the request's time. Check this server's clock.",
            Self::IpNotAllowed => {
                "SendGrid's IP Access Management does not allow this server's IP address. Add the address the server connects from to the allowed list."
            }
            Self::NotPermitted => {
                "The credentials are valid but may not send this message. Give the SendGrid API key the Mail Send permission, or allow ses:SendEmail for the sender (and the configuration set) in the IAM policy."
            }
            Self::UnverifiedSender => {
                "The provider has not verified the from address. Verify the address or its domain with the provider (Amazon SES: in the configured region)."
            }
            Self::Sandbox => {
                "The Amazon SES account is in the sandbox, which only sends to verified addresses. Request production access, or verify the recipient's address."
            }
            Self::UnverifiedSenderOrSandbox => {
                "Amazon SES has not verified an address of this message. Verify the from address in the configured region; if the account is in the sandbox, the recipient's too."
            }
            Self::MailFromDomain => {
                "The custom MAIL FROM domain of the sender is not verified in Amazon SES. Check its MX record."
            }
            Self::WrongDataResidency => {
                "The SendGrid API key belongs to another region. Change data_residency, or use an API key of a subuser in the chosen region."
            }
            Self::ConfigurationSetNotFound => {
                "The SES configuration set does not exist in the configured region."
            }
            Self::AccountSuspended => {
                "The provider has paused or suspended sending for the account. See the provider's console."
            }
            Self::Throttled => "The provider is limiting the sending rate. Try again shortly.",
            Self::QuotaExceeded => {
                "The provider account's sending quota is used up. Wait until it resets, or raise it."
            }
            Self::TooLarge => "The message is too large for the provider.",
            Self::Rejected => "The provider rejected the message.",
            Self::ProviderUnavailable => "The provider has a temporary problem. Try again shortly.",
            Self::Unreachable => {
                "Couldn't connect to the provider. Check that the server may open HTTPS connections to it and, for Amazon SES, that the region exists."
            }
            Self::NoAnswer => {
                "The provider took the connection but did not answer. The message may have been sent."
            }
        }
    }

    /// Whether the same message can succeed later without anyone changing
    /// anything.
    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::SettingsUnavailable
                | Self::ClockSkew
                | Self::Throttled
                | Self::QuotaExceeded
                | Self::ProviderUnavailable
                | Self::Unreachable
                | Self::NoAnswer
        )
    }
}

/// Outcome of [`send`] for the caller to act on. Its text is safe to store
/// and show: it holds no secret and no address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("Email is not set up, or is turned off.")]
    NotConfigured,
    /// Trying again gives the same answer until someone fixes the cause.
    #[error("{}", .0.hint())]
    Permanent(Failure),
    /// Try again later. After [`Failure::NoAnswer`] the message may already be on its
    /// way, so a retry can deliver it twice.
    #[error("{}", .0.hint())]
    Retryable(Failure),
}

impl From<Failure> for SendError {
    fn from(f: Failure) -> Self {
        if f.is_retryable() {
            Self::Retryable(f)
        } else {
            Self::Permanent(f)
        }
    }
}

impl SendError {
    /// The error a job handler returns: the queue retries it with backoff only
    /// if that can help. Missing configuration fails the job at once.
    pub fn into_job_error(self) -> anyhow::Error {
        match self {
            Self::Retryable(_) => anyhow::Error::new(self),
            Self::NotConfigured | Self::Permanent(_) => {
                crate::coord::jobs::Permanent(self.to_string()).into()
            }
        }
    }
}

/// How often a job tries to send a message: for about 26 hours, so that a
/// daily sending quota can reset.
pub const SEND_ATTEMPTS: i32 = 31;
/// After this many sends without an answer, a job gives up. The message may have
/// arrived each time, so a person gets at most this many copies. (Two
/// repetitions, within a minute, are enough for a dropped connection.)
pub const UNANSWERED_ATTEMPTS: i32 = 3;
/// The member of a job's payload that counts them. Attempts that the provider
/// refused for now sent nothing, so they do not count.
pub const UNANSWERED: &str = "unanswered";

/// How a job that sent a message ends: it is done, tries again later, or fails.
pub async fn finish_job(
    db: &sqlx::PgPool,
    job: Uuid,
    sent: Result<(), SendError>,
) -> anyhow::Result<()> {
    if sent == Err(SendError::Retryable(Failure::NoAnswer)) {
        let unanswered: i32 = sqlx::query_scalar(
            "UPDATE jobs SET payload = payload || jsonb_build_object(
                    $2::text, COALESCE((payload ->> $2)::int, 0) + 1)
              WHERE id = $1 RETURNING (payload ->> $2)::int",
        )
        .bind(job)
        .bind(UNANSWERED)
        .fetch_one(db)
        .await?;
        if unanswered >= UNANSWERED_ATTEMPTS {
            return Err(crate::coord::jobs::Permanent(Failure::NoAnswer.hint().into()).into());
        }
    }
    sent.map_err(SendError::into_job_error)
}

/// Send a message with the configuration in force. `Ok` means the provider
/// accepted it, not that it was delivered.
pub async fn send(state: &AppState, message: &Message<'_>) -> Result<(), SendError> {
    let stored = load(&state.db).await.map_err(|e| {
        tracing::warn!(error = %e, "could not read the email settings");
        Failure::SettingsUnavailable
    })?;
    match stored {
        Some(stored) if stored.enabled => Ok(deliver(state, &stored, message).await?),
        _ => Err(SendError::NotConfigured),
    }
}

/// Send a message with `stored`, even if it is turned off (the
/// administrator's test).
pub async fn deliver(
    state: &AppState,
    stored: &Stored,
    message: &Message<'_>,
) -> Result<(), Failure> {
    let result = attempt(state, stored, message).await;
    if let Err(failure) = result {
        tracing::warn!(
            provider = stored.config.provider().as_str(),
            ?failure,
            "email not sent"
        );
    }
    result
}

async fn attempt(state: &AppState, stored: &Stored, m: &Message<'_>) -> Result<(), Failure> {
    let to = users::canonical_email(m.to.trim());
    if !address_errors(&to).is_empty() {
        return Err(Failure::InvalidRecipient);
    }
    // No control characters: a line break would start another header.
    if !users::text_errors(m.subject, 1, MAX_SUBJECT).is_empty()
        || m.text.trim().is_empty()
        || m.html.is_some_and(|h| h.trim().is_empty())
    {
        return Err(Failure::InvalidMessage);
    }
    let key = &state.config.secret_key;
    let sender = stored
        .sender(key)
        .map_err(|_| Failure::UnreadableSettings)?;
    let secrets = stored
        .secrets(key)
        .map_err(|_| Failure::UnreadableSettings)?;
    let envelope = Envelope {
        from: &sender.from_address,
        from_name: sender.from_name.as_deref(),
        reply_to: sender.reply_to.as_deref(),
        to: &to,
        subject: m.subject.trim(),
        text: m.text,
        html: m.html,
    };
    let base = base_url(state, &stored.config);
    let outgoing = match &stored.config {
        ProviderConfig::SendGrid(_) => sendgrid::request(&base, &secrets, &envelope)?,
        ProviderConfig::Ses(c) => ses::request(&base, c, &secrets, &envelope, Utc::now())?,
    };

    let mut request = sso::http_client()
        .post(&outgoing.url)
        .header(CONTENT_TYPE, JSON)
        .body(outgoing.body);
    for (name, value) in outgoing.headers {
        request = request.header(name, value);
    }
    let response = request.send().await.map_err(|e| transport_failure(&e))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let headers = response.headers().clone();
    let body = response.bytes().await.unwrap_or_default();
    Err(match &stored.config {
        ProviderConfig::SendGrid(_) => sendgrid::classify(status, &body),
        ProviderConfig::Ses(_) => ses::classify(status, &headers, &body, &envelope),
    })
}

fn transport_failure(e: &reqwest::Error) -> Failure {
    // Connection details only: no header, body or address is in it.
    tracing::debug!(error = %sso::error_chain(e), "email provider not reached");
    if e.is_connect() {
        Failure::Unreachable
    } else {
        // Too late, or the connection broke: the request may have gone out.
        Failure::NoAnswer
    }
}

/// The provider's address: a constant, or built from the validated region.
#[cfg(not(feature = "testing"))]
fn base_url(_: &AppState, config: &ProviderConfig) -> String {
    provider_url(config)
}

/// Tests never reach a real provider: without a stub nothing answers.
#[cfg(feature = "testing")]
fn base_url(state: &AppState, _: &ProviderConfig) -> String {
    state
        .email_stub
        .get()
        .cloned()
        .unwrap_or_else(|| "http://127.0.0.1:1".to_owned())
}

#[cfg_attr(feature = "testing", allow(dead_code))]
fn provider_url(config: &ProviderConfig) -> String {
    match config {
        ProviderConfig::SendGrid(c) => c.base_url().to_owned(),
        ProviderConfig::Ses(c) => c.base_url(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn hosts_follow_from_the_provider_and_region() {
        let url = |p, v| provider_url(&ProviderConfig::parse(p, v).unwrap());
        assert_eq!(
            url(EmailProvider::Sendgrid, json!({})),
            "https://api.sendgrid.com"
        );
        assert_eq!(
            url(EmailProvider::Sendgrid, json!({ "data_residency": "eu" })),
            "https://api.eu.sendgrid.com"
        );
        assert_eq!(
            url(
                EmailProvider::Ses,
                json!({ "region": "eu-west-1", "access_key_id": "AKIAIOSFODNN7EXAMPLE" })
            ),
            "https://email.eu-west-1.amazonaws.com"
        );
    }

    #[test]
    fn addresses_that_read_as_something_else_in_a_header_are_refused() {
        for ok in [
            "ada@example.org",
            "a.b+c@xn--bcher-kva.example",
            "é@example.org",
        ] {
            assert!(address_errors(ok).is_empty(), "{ok}");
        }
        for bad in [
            "ada",
            "x<ada@example.org>",
            "x<ada@example.org",
            "a,b@example.org",
            "a;b@example.org",
            "\"a b\"@example.org",
            "ada@example.org\r\nBcc: b@example.org",
            "ada@example.org,b@example.org",
            "ada@[127.0.0.1]",
        ] {
            assert!(!address_errors(bad).is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn debug_output_hides_credentials() {
        let envelope = Envelope {
            from: "noreply@acme.example",
            from_name: None,
            reply_to: None,
            to: "ada@example.org",
            subject: "s",
            text: "t",
            html: None,
        };
        let secrets: Secrets = [
            sendgrid::API_KEY,
            ses::SECRET_ACCESS_KEY,
            ses::SESSION_TOKEN,
        ]
        .map(|name| (name.to_owned(), format!("hidden-{name}")))
        .into();
        let config = SesConfig {
            region: "eu-west-1".into(),
            access_key_id: "ASIAIOSFODNN7EXAMPLE".into(),
            configuration_set: None,
        };
        let base = "http://127.0.0.1:1";
        let sendgrid = sendgrid::request(base, &secrets, &envelope).unwrap();
        let ses = ses::request(base, &config, &secrets, &envelope, Utc::now()).unwrap();
        let sensitive = |o: &Outgoing| {
            let names = o.headers.iter().filter(|(_, v)| v.is_sensitive());
            names.map(|(n, _)| n.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(sensitive(&sendgrid), ["authorization"]);
        assert_eq!(sensitive(&ses), ["authorization", "x-amz-security-token"]);
    }

    #[tokio::test]
    async fn a_missing_answer_is_told_from_a_missing_connection() {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(200))
            .build()
            .unwrap();
        let failure = async |address: String| {
            let sent = client.post(format!("http://{address}")).send().await;
            transport_failure(&sent.unwrap_err())
        };
        // The system accepts the connection; nobody ever answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        assert_eq!(failure(address).await, Failure::NoAnswer);
        // Nothing listens on port 1.
        assert_eq!(
            failure("127.0.0.1:1".to_owned()).await,
            Failure::Unreachable
        );
    }

    /// A firewall that drops packets, or a proxy that never finishes TLS.
    /// Nothing was sent, so it must not read as "may have been sent".
    #[tokio::test]
    async fn a_connection_that_is_never_completed_counts_as_none() {
        // The system accepts the connection; nobody ever answers the TLS hello.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let sent = sso::http_client().post(url).send().await;
        assert_eq!(transport_failure(&sent.unwrap_err()), Failure::Unreachable);
    }

    #[test]
    fn jobs_retry_only_what_can_heal() {
        use crate::coord::jobs::Permanent;
        for (error, permanent) in [
            (SendError::NotConfigured, true),
            (Failure::BadCredentials.into(), true),
            (Failure::Sandbox.into(), true),
            (Failure::Throttled.into(), false),
            (Failure::QuotaExceeded.into(), false),
            (Failure::NoAnswer.into(), false),
        ] {
            let text = error.to_string();
            let job = error.into_job_error();
            assert_eq!(job.is::<Permanent>(), permanent, "{text}");
            assert_eq!(job.to_string(), text);
        }
    }

    #[test]
    fn html_special_characters_are_escaped() {
        assert_eq!(
            escape_html(r#"<a href="x">Bob's &apos;</a>"#),
            "&lt;a href=&quot;x&quot;&gt;Bob&#39;s &amp;apos;&lt;/a&gt;"
        );
    }

    #[test]
    fn links_lead_only_to_an_address_others_can_open() {
        let page = |url: &str| {
            let mut config = Config::for_tests("postgres://unused");
            config.public_url = url.into();
            super::page(&config, "/invite")
        };
        assert_eq!(
            page("https://x.example").as_deref(),
            Ok("https://x.example/invite")
        );
        assert!(page("http://10.0.0.5:8080").is_ok());
        for bad in [
            "http://localhost:8080",
            "x.example",
            "ftp://x.example",
            "http://",
            "",
        ] {
            assert!(page(bad).is_err(), "{bad}");
        }
    }
}
