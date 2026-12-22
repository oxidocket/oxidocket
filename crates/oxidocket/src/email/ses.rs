// SPDX-License-Identifier: MPL-2.0

//! Amazon SES: the API v2 `SendEmail` operation, signed with SigV4.
//!
//! <https://docs.aws.amazon.com/ses/latest/APIReference-V2/API_SendEmail.html>

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use openidconnect::reqwest::{
    StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

use super::{Envelope, Failure, JSON, Outgoing, secret_header, sigv4};
use crate::sso::{Errors, Secrets};

pub const SECRET_ACCESS_KEY: &str = "secret_access_key";
pub const SESSION_TOKEN: &str = "session_token";

/// How the access key ids of temporary credentials start.
const TEMPORARY: &str = "ASIA";

const PATH: &str = "/v2/email/outbound-emails";
/// The name SES signs under (its host prefix is `email`).
const SERVICE: &str = "ses";

/// Amazon SES settings (the secrets are `secret_access_key` and, for
/// temporary credentials, `session_token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SesConfig {
    /// AWS region whose SES sends the messages.
    #[schema(example = "eu-west-1")]
    pub region: String,
    pub access_key_id: String,
    /// Optional SES configuration set to send with.
    #[serde(default)]
    pub configuration_set: Option<String>,
}

/// `eu-west-1`, `us-gov-east-1`. The region becomes part of a host name, so
/// nothing but this shape may pass. China and the isolated partitions use
/// another domain and are refused.
fn is_region(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let [area, middle @ .., number] = parts.as_slice() else {
        return false;
    };
    let word = |w: &&str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase());
    s.len() <= 32
        && area.len() == 2
        && word(area)
        && *area != "cn"
        && !middle.is_empty()
        && middle.iter().all(|w| word(w) && !w.starts_with("iso"))
        && (1..=2).contains(&number.len())
        && number.bytes().all(|b| b.is_ascii_digit())
}

impl SesConfig {
    #[must_use]
    pub(super) fn normalized(self) -> Self {
        Self {
            region: self.region.trim().to_owned(),
            access_key_id: self.access_key_id.trim().to_owned(),
            configuration_set: self
                .configuration_set
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
        }
    }

    pub(super) fn validate(&self, errors: &mut Errors) {
        if !is_region(&self.region) {
            errors.add("region", "must be an AWS region such as eu-west-1");
        }
        // These settings are shown and audited in plaintext, so a secret
        // pasted into the wrong field must not pass, nor be repeated.
        let id = &self.access_key_id;
        if !(16..=128).contains(&id.len())
            || !(id.starts_with("AKIA") || id.starts_with(TEMPORARY))
            || !id
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            errors.add(
                "access_key_id",
                "must be an AWS access key id: AKIA or ASIA followed by capital letters and digits \
                 (not the secret access key)",
            );
        }
        if self.configuration_set.as_deref().is_some_and(|s| {
            s.len() > 64
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }) {
            errors.add(
                "configuration_set",
                "must be at most 64 letters, digits, hyphens and underscores",
            );
        }
        // Every AWS secret access key has 40 characters, and one in four has
        // only letters and digits.
        if self
            .configuration_set
            .as_deref()
            .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            errors.add(
                "configuration_set",
                "looks like a secret access key; enter the name of a configuration set",
            );
        }
    }

    /// Temporary credentials only work together with their session token.
    pub fn is_temporary(&self) -> bool {
        self.access_key_id.starts_with(TEMPORARY)
    }

    pub(super) fn base_url(&self) -> String {
        format!("https://email.{}.amazonaws.com", self.region)
    }
}

/// `"Name" <address>`: SES takes the sender as one header value, so a name is
/// quoted, or written as RFC 2047 encoded words when it is not plain ASCII.
fn mailbox(name: Option<&str>, address: &str) -> String {
    let Some(name) = name else {
        return address.to_owned();
    };
    if name.is_ascii() && !name.contains("=?") {
        let quoted = name.replace('\\', "\\\\").replace('"', "\\\"");
        return format!("\"{quoted}\" <{address}>");
    }
    // An encoded word is at most 75 characters: 45 bytes give 60 of base64
    // plus the 12 of `=?UTF-8?B?` and `?=`. Never split a character.
    let mut words = vec![String::new()];
    for c in name.chars() {
        if words.last().is_some_and(|w| w.len() + c.len_utf8() > 45) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
    }
    let words: Vec<String> = words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w)))
        .collect();
    format!("{} <{address}>", words.join(" "))
}

fn body(config: &SesConfig, e: &Envelope<'_>) -> Value {
    let part = |data: &str| json!({ "Data": data, "Charset": "UTF-8" });
    let mut content = json!({ "Text": part(e.text) });
    if let Some(html) = e.html {
        content["Html"] = part(html);
    }
    let mut body = json!({
        "FromEmailAddress": mailbox(e.from_name, e.from),
        "Destination": { "ToAddresses": [e.to] },
        "Content": { "Simple": { "Subject": part(e.subject), "Body": content } },
        // Links may carry one-time tokens: never rewrite them through a
        // tracking server, whatever the configuration set says.
        "ConfigurationOverrides": {
            "Tracking": { "ClickTrackingEnabled": "DISABLED", "OpenTrackingEnabled": "DISABLED" },
        },
    });
    if let Some(reply_to) = e.reply_to {
        body["ReplyToAddresses"] = json!([reply_to]);
    }
    if let Some(set) = &config.configuration_set {
        body["ConfigurationSetName"] = json!(set);
    }
    body
}

pub(super) fn request(
    base: &str,
    config: &SesConfig,
    secrets: &Secrets,
    envelope: &Envelope<'_>,
    now: DateTime<Utc>,
) -> Result<Outgoing, Failure> {
    // SES has no form for a non-ASCII local part (the domain is IDNA already).
    if !envelope.to.is_ascii() {
        return Err(Failure::InvalidRecipient);
    }
    let secret = secrets
        .get(SECRET_ACCESS_KEY)
        .ok_or(Failure::BadCredentials)?;
    let token = secrets.get(SESSION_TOKEN);
    let host = base.split_once("://").map_or(base, |(_, host)| host);
    let date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let body = body(config, envelope).to_string().into_bytes();

    let mut signed = vec![
        ("content-type", JSON),
        ("host", host),
        ("x-amz-date", &date),
    ];
    if let Some(token) = token {
        signed.push(("x-amz-security-token", token));
    }
    let authorization = sigv4::authorization(
        &sigv4::Credentials {
            access_key_id: &config.access_key_id,
            secret_access_key: secret,
        },
        &config.region,
        SERVICE,
        &date,
        &sigv4::Request {
            method: "POST",
            path: PATH,
            headers: &signed,
            body: &body,
        },
    );
    let mut headers = vec![
        (
            HeaderName::from_static("x-amz-date"),
            HeaderValue::from_str(&date).map_err(|_| Failure::Rejected)?,
        ),
        (
            HeaderName::from_static("authorization"),
            secret_header(&authorization)?,
        ),
    ];
    if let Some(token) = token {
        headers.push((
            HeaderName::from_static("x-amz-security-token"),
            secret_header(token)?,
        ));
    }
    Ok(Outgoing {
        url: format!("{base}{PATH}"),
        headers,
        body,
    })
}

/// The error's name: in the `x-amzn-errortype` header, or `__type` or `code`
/// in the body, possibly with a namespace before `#` or a URL after `:`.
fn error_name(headers: &HeaderMap, body: &Value) -> String {
    let raw = headers
        .get("x-amzn-errortype")
        .and_then(|v| v.to_str().ok())
        .or_else(|| body["__type"].as_str())
        .or_else(|| body["code"].as_str())
        .unwrap_or_default();
    let name = raw.split(':').next().unwrap_or_default();
    name.rsplit('#').next().unwrap_or_default().to_owned()
}

/// Which address SES called unverified: `Email address is not verified. The
/// following identities failed the check in region EU-WEST-1: a@x, b@y`.
/// A recipient fails that check only while the account is in the sandbox.
fn unverified(message: &str, e: &Envelope<'_>) -> Failure {
    let failed: Vec<&str> = message
        .rsplit_once(": ")
        .map(|(_, list)| list.split(',').map(str::trim).collect())
        .unwrap_or_default();
    let lists = |address: &str| {
        let address = address.to_lowercase();
        let domain = address.rsplit('@').next().unwrap_or_default();
        failed
            .iter()
            .any(|id| *id == address || *id == domain || id.ends_with(&format!("<{address}>")))
    };
    if lists(e.from) {
        Failure::UnverifiedSender
    } else if lists(e.to) {
        Failure::Sandbox
    } else {
        Failure::UnverifiedSenderOrSandbox
    }
}

/// Why SES refused a message. Its text is only matched, never repeated: it
/// quotes addresses.
pub(super) fn classify(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
    envelope: &Envelope<'_>,
) -> Failure {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let name = error_name(headers, &body);
    let message = body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or_default()
        .to_lowercase();
    if message.contains("quota exceeded") {
        return Failure::QuotaExceeded;
    }
    if message.contains("is not verified") && name != "MailFromDomainNotVerifiedException" {
        return unverified(&message, envelope);
    }
    match name.as_str() {
        "TooManyRequestsException"
        | "ThrottlingException"
        | "Throttling"
        | "LimitExceededException" => Failure::Throttled,
        "UnrecognizedClientException" | "InvalidClientTokenId" | "IncompleteSignature" => {
            Failure::BadCredentials
        }
        // A signature is also refused when this server's clock is wrong.
        "InvalidSignatureException" | "SignatureDoesNotMatch"
            if message.contains("expired") || message.contains("not yet current") =>
        {
            Failure::ClockSkew
        }
        "RequestExpired" | "RequestTimeTooSkewed" => Failure::ClockSkew,
        "InvalidSignatureException" | "SignatureDoesNotMatch" => Failure::BadCredentials,
        "ExpiredTokenException" | "ExpiredToken" => Failure::ExpiredCredentials,
        "AccessDeniedException" | "AccessDenied" | "NotAuthorized" | "OptInRequired" => {
            Failure::NotPermitted
        }
        "MailFromDomainNotVerifiedException" => Failure::MailFromDomain,
        "AccountSuspendedException" | "SendingPausedException" => Failure::AccountSuspended,
        "NotFoundException" => Failure::ConfigurationSetNotFound,
        "BadRequestException" if message.contains("configuration set") => {
            Failure::ConfigurationSetNotFound
        }
        "RequestEntityTooLargeException" => Failure::TooLarge,
        "RequestTimeoutException" | "RequestAbortedException" => Failure::ProviderUnavailable,
        _ => match status.as_u16() {
            408 | 500..=599 => Failure::ProviderUnavailable,
            413 => Failure::TooLarge,
            429 => Failure::Throttled,
            401 | 403 => Failure::NotPermitted,
            _ => Failure::Rejected,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_region_shaped_text_reaches_the_host_name() {
        for ok in [
            "eu-west-1",
            "us-gov-east-1",
            "ap-southeast-7",
            "me-central-1",
        ] {
            assert!(is_region(ok), "{ok}");
        }
        for bad in [
            "",
            "eu",
            "eu-west",
            "eu-1",
            "eu-west-1.evil.example",
            "evil.example/x-y-1",
            "eu-west-1@evil",
            "EU-WEST-1",
            "eu--1",
            "eu-west-123",
            "cn-north-1",
            "us-iso-east-1",
            "us-isob-east-1",
            "eu-west-1\n",
        ] {
            assert!(!is_region(bad), "{bad:?}");
        }
    }

    #[test]
    fn sender_names_are_quoted_or_encoded() {
        assert_eq!(mailbox(None, "a@x.org"), "a@x.org");
        assert_eq!(mailbox(Some("Acme"), "a@x.org"), "\"Acme\" <a@x.org>");
        assert_eq!(
            mailbox(Some("A\" <evil@y.org>, \\"), "a@x.org"),
            r#""A\" <evil@y.org>, \\" <a@x.org>"#
        );
        assert_eq!(
            mailbox(Some("Zoë"), "a@x.org"),
            "=?UTF-8?B?Wm/Dqw==?= <a@x.org>"
        );
        assert!(mailbox(Some("=?UTF-8?B?eA==?="), "a@x.org").starts_with("=?UTF-8?B?PT9V"));
        // Long names: every word fits in 75 characters and decodes alone.
        let name = "日本語".repeat(20);
        let value = mailbox(Some(&name), "a@x.org");
        let mut decoded = String::new();
        for word in value.strip_suffix(" <a@x.org>").unwrap().split(' ') {
            assert!(word.len() <= 75, "{word}");
            let b64 = word
                .strip_prefix("=?UTF-8?B?")
                .and_then(|w| w.strip_suffix("?="))
                .unwrap();
            decoded.push_str(&String::from_utf8(STANDARD.decode(b64).unwrap()).unwrap());
        }
        assert_eq!(decoded, name);
    }

    fn failure(status: u16, name: &str, message: &str) -> Failure {
        let envelope = Envelope {
            from: "noreply@acme.example",
            from_name: None,
            reply_to: None,
            to: "ada@example.org",
            subject: "s",
            text: "t",
            html: None,
        };
        let mut headers = HeaderMap::new();
        headers.insert("x-amzn-errortype", name.parse().unwrap());
        classify(
            StatusCode::from_u16(status).unwrap(),
            &headers,
            json!({ "message": message }).to_string().as_bytes(),
            &envelope,
        )
    }

    #[test]
    fn refusals_are_classified() {
        for (status, name, message, expected) in [
            // Throttling is a 400 as well as a 429.
            (
                400,
                "ThrottlingException",
                "Rate exceeded",
                Failure::Throttled,
            ),
            (429, "TooManyRequestsException", "", Failure::Throttled),
            (
                400,
                "LimitExceededException",
                "Daily message quota exceeded.",
                Failure::QuotaExceeded,
            ),
            (
                403,
                "UnrecognizedClientException",
                "",
                Failure::BadCredentials,
            ),
            (
                403,
                "InvalidSignatureException:http://internal.amazon.com/x",
                "The request signature we calculated does not match",
                Failure::BadCredentials,
            ),
            (
                403,
                "InvalidSignatureException",
                "Signature expired: 20150830T123600Z is now earlier than 20150830T125600Z",
                Failure::ClockSkew,
            ),
            (
                403,
                "ExpiredTokenException",
                "",
                Failure::ExpiredCredentials,
            ),
            (403, "AccessDeniedException", "", Failure::NotPermitted),
            (400, "SendingPausedException", "", Failure::AccountSuspended),
            (
                404,
                "NotFoundException",
                "",
                Failure::ConfigurationSetNotFound,
            ),
            (500, "InternalFailure", "", Failure::ProviderUnavailable),
            (503, "", "", Failure::ProviderUnavailable),
            (400, "BadRequestException", "", Failure::Rejected),
        ] {
            assert_eq!(failure(status, name, message), expected, "{name} {message}");
        }
    }

    #[test]
    fn an_unverified_recipient_means_the_sandbox() {
        let m = |ids: &str| {
            failure(
                400,
                "MessageRejected",
                &format!(
                    "Email address is not verified. The following identities failed the check in region EU-WEST-1: {ids}"
                ),
            )
        };
        assert_eq!(m("noreply@acme.example"), Failure::UnverifiedSender);
        assert_eq!(m("Acme <noreply@acme.example>"), Failure::UnverifiedSender);
        assert_eq!(m("ada@example.org"), Failure::Sandbox);
        assert_eq!(
            m("ada@example.org, noreply@acme.example"),
            Failure::UnverifiedSender
        );
        assert_eq!(m("..."), Failure::UnverifiedSenderOrSandbox);
    }

    #[test]
    fn the_error_name_is_read_from_header_or_body() {
        let none = HeaderMap::new();
        assert_eq!(
            error_name(
                &none,
                &json!({ "__type": "com.amazonaws.ses#MessageRejected" })
            ),
            "MessageRejected"
        );
        assert_eq!(
            error_name(&none, &json!({ "code": "AccessDenied" })),
            "AccessDenied"
        );
        assert_eq!(error_name(&none, &Value::Null), "");
    }
}
