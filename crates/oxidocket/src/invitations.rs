// SPDX-License-Identifier: MPL-2.0

//! Invitations by email: the stored form, the token and the email job.
//! Administrators manage them in `api::admin::invitations`; the person invited
//! uses `api::auth::invitations`.
//!
//! * **Token.** A MAC under the instance key of the invitation's id and
//!   `generation`, so the job can rebuild it for a retry and it is never
//!   stored: the row has its SHA-256, the job only the id and generation.
//!   Sending again raises the generation, which ends the earlier link.
//! * **Link.** The token is in the URL's fragment, which browsers send to no
//!   server, so it reaches no access log. The page posts it in a body.
//! * **Delivery** is read from the send job, so whatever happens to that job
//!   (a crash, a cancellation in the jobs console) shows.

use chrono::{DateTime, Utc};
use quick_xml::escape::escape;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    admin::settings,
    auth::token,
    config::{self, Config},
    coord::jobs::{self, Job, Permanent},
    crypto::SecretKey,
    email::{self, Failure, Message, SendError},
    state::AppState,
    users::sealed::Column,
};

/// The job that sends one invitation.
pub const JOB: &str = "invitations.send";
/// How long a link works.
pub const VALID_DAYS: i32 = 7;
/// How long a finished one is kept for administrators to look at.
const KEEP_DAYS: i32 = 90;
/// About 26 hours of trying, so that a daily sending quota can reset.
const ATTEMPTS: i32 = 31;
/// From this attempt on, a missing answer ends the sending. The message may have
/// arrived each time, so a person gets at most this many copies. (Two
/// repetitions, within a minute, are enough for a dropped connection.)
const UNANSWERED_ATTEMPTS: i32 = 3;

const TOKEN_PREFIX: &str = "odi_";
const TOKEN_CONTEXT: &str = "invitations.token.v1";

const EMAIL: Column = Column {
    name: "invitations.email",
};

/// SQL: `i` was neither accepted nor revoked and has not expired.
macro_rules! pending {
    () => {
        "i.accepted_at IS NULL AND i.revoked_at IS NULL AND i.expires_at > now()"
    };
}

/// SQL: an account can be created from `i`. Not if its address was taken.
macro_rules! usable {
    () => {
        concat!(
            pending!(),
            " AND NOT EXISTS (SELECT 1 FROM users u WHERE u.email_bidx = i.email_bidx)"
        )
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum State {
    /// Waiting to be accepted.
    Pending,
    Accepted,
    /// Not accepted in time. Sending it again revives it.
    Expired,
    Revoked,
}

/// SQL: the [`State`] of `i`.
pub const STATE: &str = "CASE WHEN i.accepted_at IS NOT NULL THEN 'accepted'
          WHEN i.revoked_at IS NOT NULL THEN 'revoked'
          WHEN i.expires_at <= now() THEN 'expired' ELSE 'pending' END";

/// The token of one send.
fn token_of(key: &SecretKey, id: Uuid, generation: i32) -> String {
    let mut message = id.as_bytes().to_vec();
    message.extend_from_slice(&generation.to_be_bytes());
    token::from_bytes(TOKEN_PREFIX, key.mac(TOKEN_CONTEXT, &message))
}

pub fn seal_email(key: &SecretKey, id: Uuid, address: &str) -> Vec<u8> {
    EMAIL.seal(key, id, address)
}

/// The address of invitation `id`; `None` (and a log line) if it does not open.
pub fn open_email(key: &SecretKey, id: Uuid, ct: &[u8]) -> Option<String> {
    EMAIL
        .open(key, id, ct)
        .inspect_err(|error| tracing::warn!(%id, %error, "invitation address does not open"))
        .ok()
}

/// An invitation an account can be created from.
pub struct Usable {
    pub id: Uuid,
    pub email: String,
    pub expires_at: DateTime<Utc>,
}

/// Find the invitation `token` is for; `lock` takes `FOR UPDATE` (inside a
/// transaction). `None` whatever is wrong with it: the caller must not learn
/// which.
pub async fn find_usable<'e>(
    db: impl PgExecutor<'e>,
    key: &SecretKey,
    token: &str,
    lock: bool,
) -> anyhow::Result<Option<Usable>> {
    let sql = concat!(
        "SELECT i.id, i.email_ct, i.expires_at FROM invitations i WHERE i.token_hash = $1 AND ",
        usable!()
    );
    let locked = if lock { " FOR UPDATE" } else { "" };
    let row: Option<(Uuid, Vec<u8>, DateTime<Utc>)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{sql}{locked}")))
            .bind(token::hash(token))
            .fetch_optional(db)
            .await?;
    row.map(|(id, ct, expires_at)| {
        Ok(Usable {
            id,
            email: EMAIL.open(key, id, &ct)?,
            expires_at,
        })
    })
    .transpose()
}

/// The account with this address, if there is one.
pub async fn account_with(tx: &mut PgConnection, bidx: &[u8]) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM users WHERE email_bidx = $1")
        .bind(bidx)
        .fetch_optional(tx)
        .await
}

/// Delete the invitations of an address, whatever became of them. A send job
/// that finds its invitation gone sends nothing.
pub async fn erase(conn: &mut PgConnection, bidx: &[u8]) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM invitations WHERE email_bidx = $1")
        .bind(bidx)
        .execute(conn)
        .await?
        .rows_affected())
}

/// Delete invitations [`KEEP_DAYS`] after they were accepted, revoked or
/// expired, so that addresses are not kept forever.
pub async fn prune<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM invitations
          WHERE COALESCE(accepted_at, revoked_at, expires_at) < now() - make_interval(days => $1)",
    )
    .bind(KEEP_DAYS)
    .execute(db)
    .await?;
    Ok(())
}

/// One send of an invitation, queued: what its row has to remember.
pub struct QueuedSend {
    pub token_hash: Vec<u8>,
    pub job_id: Uuid,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    invitation_id: Uuid,
    generation: i32,
}

/// Queue the email of `generation`, visible to the workers on commit.
pub async fn queue_send(
    tx: &mut PgConnection,
    key: &SecretKey,
    id: Uuid,
    generation: i32,
    by: Option<Uuid>,
) -> anyhow::Result<QueuedSend> {
    let payload = serde_json::to_value(Payload {
        invitation_id: id,
        generation,
    })?;
    Ok(QueuedSend {
        token_hash: token::hash(&token_of(key, id, generation)),
        job_id: jobs::enqueue_with_attempts(tx, JOB, payload, by, ATTEMPTS).await?,
    })
}

/// The page that accepts invitations, or why a link to it would not work for
/// the person who gets it.
pub fn accept_page(config: &Config) -> Result<String, String> {
    let base = &config.public_url;
    let web = url::Url::parse(base).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !web || config::is_local_url(base) {
        return Err(format!(
            "OXIDOCKET_PUBLIC_URL is {base}, so the link in the email would not work for the \
             person you invite. Set it to the address people open, and restart"
        ));
    }
    Ok(format!("{base}/invite"))
}

/// Job handler: send the invitation, unless it was accepted, revoked or sent
/// again since. (A change while the provider is being called comes too late,
/// but then the link that arrives no longer works.) The result says whether
/// it was `sent`.
pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let Payload {
        invitation_id: id,
        generation,
    } = serde_json::from_value(job.payload)?;
    let row: Option<(Vec<u8>, DateTime<Utc>)> = sqlx::query_as(concat!(
        "SELECT i.email_ct, i.expires_at FROM invitations i
          WHERE i.id = $1 AND i.generation = $2 AND ",
        usable!()
    ))
    .bind(id)
    .bind(generation)
    .fetch_optional(&state.db)
    .await?;
    let Some((ct, expires_at)) = row else {
        return Ok(json!({ "sent": false }));
    };
    let key = &state.config.secret_key;
    let to = EMAIL
        .open(key, id, &ct)
        .map_err(|e| Permanent(e.to_string()))?;
    let page = accept_page(&state.config).map_err(Permanent)?;
    let link = format!("{page}#{}", token_of(key, id, generation));
    let settings = settings::current(&state).await?;
    let mail = compose(&settings.settings.instance_name, &link, expires_at);
    let message = Message {
        to: &to,
        subject: &mail.subject,
        text: &mail.text,
        html: Some(&mail.html),
    };
    outcome(email::send(&state, &message).await, job.attempts)
}

/// How the job ends after its `attempt`th try.
fn outcome(sent: Result<(), SendError>, attempt: i32) -> anyhow::Result<Value> {
    match sent {
        Ok(()) => Ok(json!({ "sent": true })),
        Err(e @ SendError::Retryable(Failure::NoAnswer)) if attempt >= UNANSWERED_ATTEMPTS => {
            Err(Permanent(e.to_string()).into())
        }
        Err(e) => Err(e.into_job_error()),
    }
}

/// Escape text for HTML. `&apos;` is XML; some mail programs show it as it is.
fn escape_html(text: &str) -> String {
    escape(text).replace("&apos;", "&#39;")
}

struct Mail {
    subject: String,
    text: String,
    html: String,
}

/// The message. `instance` is an administrator's free text, so it is escaped
/// in the HTML like everything else.
fn compose(instance: &str, link: &str, expires_at: DateTime<Utc>) -> Mail {
    let until = expires_at.format("%B %-d, %Y at %H:%M UTC");
    let subject = format!("You are invited to {instance}");
    let text = format!(
        "You are invited to {instance}.\n\n\
         Open this link to choose a username and a password:\n\n{link}\n\n\
         The link works once, until {until}. Don't forward it: whoever opens it can create \
         the account.\n\n\
         If you did not expect this invitation, you can ignore this message.\n"
    );
    let (name, href) = (escape_html(instance), escape_html(link));
    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><body style=\"font-family:sans-serif;line-height:1.5\">\n\
         <p>You are invited to <strong>{name}</strong>.</p>\n\
         <p><a href=\"{href}\">Create your account</a></p>\n\
         <p>If the link does not open, copy this address into your browser:<br>{href}</p>\n\
         <p>The link works once, until {until}. Don't forward it: whoever opens it can create \
         the account.</p>\n\
         <p>If you did not expect this invitation, you can ignore this message.</p>\n\
         </body></html>\n"
    );
    Mail {
        subject,
        text,
        html,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_belongs_to_one_send_of_one_invitation() {
        let key = SecretKey::from_bytes([1; 32]);
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let token = token_of(&key, a, 1);
        assert_eq!(token, token_of(&key, a, 1), "a retry rebuilds it");
        assert_ne!(token, token_of(&key, a, 2));
        assert_ne!(token, token_of(&key, b, 1));
        assert_ne!(token, token_of(&SecretKey::from_bytes([2; 32]), a, 1));
        // Nothing in it needs escaping in a URL fragment.
        assert_eq!(token.len(), TOKEN_PREFIX.len() + 43);
        assert!(
            token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        );
    }

    #[test]
    fn the_message_says_what_to_do_and_escapes_the_name() {
        let until = "2026-01-05T09:07:00Z".parse().unwrap();
        let mail = compose("A&B \"<b>\"", "https://x.example/invite#odi_t", until);
        assert_eq!(mail.subject, "You are invited to A&B \"<b>\"");
        assert!(mail.text.contains("\nhttps://x.example/invite#odi_t\n"));
        assert!(mail.text.contains("until January 5, 2026 at 09:07 UTC"));
        assert!(mail.html.contains("A&amp;B &quot;&lt;b&gt;&quot;"));
        assert!(!mail.html.contains("<b>"));
    }

    #[test]
    fn html_special_characters_are_escaped() {
        assert_eq!(
            escape_html(r#"<a href="x">Bob's &apos;</a>"#),
            "&lt;a href=&quot;x&quot;&gt;Bob&#39;s &amp;apos;&lt;/a&gt;"
        );
    }

    #[test]
    fn a_message_that_may_have_arrived_is_repeated_less_often() {
        let ends = |failure, attempt| {
            outcome(Err(SendError::Retryable(failure)), attempt)
                .unwrap_err()
                .is::<Permanent>()
        };
        assert!(!ends(Failure::NoAnswer, 2));
        assert!(ends(Failure::NoAnswer, 3));
        assert!(!ends(Failure::Throttled, 30));
    }

    #[test]
    fn links_lead_only_to_an_address_others_can_open() {
        let page = |url: &str| {
            let mut config = Config::for_tests("postgres://unused");
            config.public_url = url.into();
            accept_page(&config)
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
