// SPDX-License-Identifier: MPL-2.0

//! SendGrid: `POST /v3/mail/send`.
//!
//! <https://www.twilio.com/docs/sendgrid/api-reference/mail-send/mail-send>

use openidconnect::reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

use super::{Envelope, Failure, Outgoing, secret_header};
use crate::sso::Secrets;

pub const API_KEY: &str = "api_key";

/// Where SendGrid processes the messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DataResidency {
    #[default]
    Global,
    /// Needs the API key of a SendGrid subuser created in the EU region.
    Eu,
}

/// SendGrid settings (the secret is `api_key`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SendGridConfig {
    #[serde(default)]
    pub data_residency: DataResidency,
}

impl SendGridConfig {
    pub(super) fn base_url(&self) -> &'static str {
        match self.data_residency {
            DataResidency::Global => "https://api.sendgrid.com",
            DataResidency::Eu => "https://api.eu.sendgrid.com",
        }
    }
}

fn body(e: &Envelope<'_>) -> Value {
    // text/plain comes before text/html.
    let mut content = vec![json!({ "type": "text/plain", "value": e.text })];
    if let Some(html) = e.html {
        content.push(json!({ "type": "text/html", "value": html }));
    }
    let mut from = json!({ "email": e.from });
    if let Some(name) = e.from_name {
        from["name"] = json!(name);
    }
    let mut body = json!({
        "personalizations": [{ "to": [{ "email": e.to }] }],
        "from": from,
        "subject": e.subject,
        "content": content,
        // Links may carry one-time tokens: never rewrite them through a
        // tracking server, whatever the account's defaults are.
        "tracking_settings": {
            "click_tracking": { "enable": false, "enable_text": false },
            "open_tracking": { "enable": false },
            "subscription_tracking": { "enable": false },
        },
    });
    if let Some(reply_to) = e.reply_to {
        body["reply_to"] = json!({ "email": reply_to });
    }
    body
}

pub(super) fn request(
    base: &str,
    secrets: &Secrets,
    envelope: &Envelope<'_>,
) -> Result<Outgoing, Failure> {
    let key = secrets.get(API_KEY).ok_or(Failure::BadCredentials)?;
    Ok(Outgoing {
        url: format!("{base}/v3/mail/send"),
        headers: vec![(
            header::AUTHORIZATION,
            secret_header(&format!("Bearer {key}"))?,
        )],
        body: body(envelope).to_string().into_bytes(),
    })
}

/// Why SendGrid refused a message. Its text is only matched, never repeated:
/// it can quote addresses.
pub(super) fn classify(status: StatusCode, body: &[u8]) -> Failure {
    let text = String::from_utf8_lossy(body).to_lowercase();
    if text.contains("regional attribute") {
        return Failure::WrongDataResidency;
    }
    // SendGrid answers 401 for these too, although the key is fine.
    if matches!(status.as_u16(), 401 | 403) {
        if text.contains("whitelist") {
            return Failure::IpNotAllowed;
        }
        if text.contains("account disabled") || text.contains("account is disabled") {
            return Failure::AccountSuspended;
        }
    }
    match status.as_u16() {
        401 if text.contains("credits exceeded") => Failure::QuotaExceeded,
        401 => Failure::BadCredentials,
        403 if text.contains("verified sender") => Failure::UnverifiedSender,
        403 if text.contains("temporarily blocked") => Failure::Throttled,
        403 => Failure::NotPermitted,
        408 | 500..=599 => Failure::ProviderUnavailable,
        413 => Failure::TooLarge,
        429 => Failure::Throttled,
        _ => Failure::Rejected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_are_classified() {
        let c = |status: u16, message: &str| {
            let body = json!({ "errors": [{ "message": message }] }).to_string();
            classify(StatusCode::from_u16(status).unwrap(), body.as_bytes())
        };
        for (status, message, expected) in [
            (
                401,
                "The provided authorization grant is invalid",
                Failure::BadCredentials,
            ),
            (401, "Maximum credits exceeded", Failure::QuotaExceeded),
            (
                403,
                "The from address does not match a verified Sender Identity.",
                Failure::UnverifiedSender,
            ),
            (
                401,
                "The requestor's IP Address is not whitelisted",
                Failure::IpNotAllowed,
            ),
            (401, "Account Disabled", Failure::AccountSuspended),
            (403, "access forbidden", Failure::NotPermitted),
            (
                403,
                "User is not authorized to send mail based on their regional attribute.",
                Failure::WrongDataResidency,
            ),
            (
                403,
                "You are temporarily blocked from sending emails due to repeated bad requests.",
                Failure::Throttled,
            ),
            (429, "too many requests", Failure::Throttled),
            (413, "", Failure::TooLarge),
            (400, "bad", Failure::Rejected),
            (302, "", Failure::Rejected),
            (503, "", Failure::ProviderUnavailable),
        ] {
            assert_eq!(c(status, message), expected, "{status} {message}");
        }
    }
}
