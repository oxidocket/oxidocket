// SPDX-License-Identifier: MPL-2.0

//! The email that warns people before their API tokens expire.
//!
//! * **When.** Housekeeping calls [`queue_due`] each minute, on one pod at a
//!   time. It looks at the tokens, not at a schedule, so nothing is lost by a
//!   restart. It does nothing until email is set up.
//! * **One job per person**, which finds their tokens itself. Its payload is
//!   the user's id only; no token is named outside the message.
//! * **Once per token and expiry.** `api_token_expiry_warnings` has what was
//!   sent.
//! * **At most one email a day per person**, whatever they do. They choose the
//!   address, the names and the expiry, so without a limit the server would
//!   write anything to anyone. A job takes the day's email in
//!   `api_token_warning_emails` ([`reserve`]) before it sends, and gives it
//!   back only if the message certainly did not go out. So another worker, a
//!   retry or a crash cannot send a second one.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::{
    admin::settings,
    api::me::token_name_owner,
    auth::token_policy,
    coord::jobs::{self, Job, Permanent},
    email::{self, EmailState, Failure, Mail, SendError, escape_html},
    pi,
    state::AppState,
    users,
};

/// The job that warns one person.
pub const JOB: &str = "tokens.expiry_warning";
/// The page where people manage their tokens.
const PAGE: &str = "/settings/tokens";
/// The most tokens one email names. It counts the others.
const MAX_NAMED: usize = 10;
/// The most jobs one [`queue_due`] adds; the next one continues.
const BATCH: i64 = 1000;

/// SQL: token `t` of user `u` expires within 7 days and its owner should be
/// told, and was not. Not if it was made for 7 days or less.
macro_rules! due {
    () => {
        concat!(
            "u.is_active AND u.email_ct IS NOT NULL AND ",
            token_policy::active!(),
            "
            AND t.expires_at <= statement_timestamp() + interval '168 hours'
            AND t.expires_at > t.created_at + interval '168 hours'
            AND NOT EXISTS (SELECT 1 FROM api_token_expiry_warnings w
                             WHERE w.token_id = t.id AND w.expires_at = t.expires_at)"
        )
    };
}

/// SQL: the last email `e` to a person was long enough ago for another one.
macro_rules! a_day_ago {
    () => {
        "e.sent_at <= statement_timestamp() - interval '24 hours'"
    };
}

#[derive(Serialize, Deserialize)]
struct Payload {
    user_id: Uuid,
}

/// Queue a job for everyone who has a token to be warned about. Returns how
/// many. The caller makes sure that one pod does this at a time.
///
/// Someone who was sent an email in the last day waits, and so do those whose job
/// failed or was canceled: for a day too, or for an hour if a token has less
/// than two days left.
pub async fn queue_due(state: &AppState, conn: &mut PgConnection) -> anyhow::Result<usize> {
    if email::page(&state.config, PAGE).is_err()
        || email::current_state(state).await? != EmailState::Ready
    {
        return Ok(0);
    }
    let people: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT DISTINCT t.user_id FROM api_tokens t JOIN users u ON u.id = t.user_id
          WHERE ",
        due!(),
        " AND NOT EXISTS (
                SELECT 1 FROM api_token_warning_emails e
                 WHERE e.user_id = t.user_id AND NOT ",
        a_day_ago!(),
        ") AND NOT EXISTS (
                SELECT 1 FROM jobs j
                 WHERE j.kind = $1 AND j.payload->>'user_id' = t.user_id::text
                   AND (j.status IN ('queued', 'running')
                        OR j.status IN ('failed', 'cancelled')
                           AND j.finished_at > statement_timestamp() - CASE
                             WHEN t.expires_at > statement_timestamp() + interval '48 hours'
                             THEN interval '24 hours' ELSE interval '1 hour' END))
          LIMIT $2"
    ))
    .bind(JOB)
    .bind(BATCH)
    .fetch_all(&mut *conn)
    .await?;
    for user_id in &people {
        let payload = serde_json::to_value(Payload { user_id: *user_id })?;
        jobs::enqueue_with_attempts(&mut *conn, JOB, payload, None, email::SEND_ATTEMPTS).await?;
    }
    Ok(people.len())
}

/// Forget finished jobs after a week, so that [`queue_due`] has few to look at.
/// Also failed ones: while a provider refuses, there is a new one every day.
pub async fn prune<'e>(db: impl PgExecutor<'e>) -> sqlx::Result<()> {
    jobs::prune(db, JOB, &["succeeded", "failed", "cancelled"]).await
}

#[derive(sqlx::FromRow)]
struct Due {
    id: Uuid,
    name: String,
    expires_at: DateTime<Utc>,
    email_ct: Vec<u8>,
}

/// Job handler: tell one person which of their tokens expire within 7 days.
/// The result has the number of tokens in the message, 0 if none was sent.
pub async fn run_job(state: AppState, job: Job) -> anyhow::Result<Value> {
    let Payload { user_id } = serde_json::from_value(job.payload)?;
    let key = &state.config.secret_key;
    let nothing = json!({ "tokens": 0 });

    let mut due: Vec<Due> = sqlx::query_as(concat!(
        "SELECT t.id, t.name, t.expires_at, u.email_ct
           FROM api_tokens t JOIN users u ON u.id = t.user_id
          WHERE t.user_id = $1 AND ",
        due!(),
        " ORDER BY t.expires_at, t.id"
    ))
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    let Some(address) = due
        .first()
        .map(|d| users::email::open(key, user_id, &d.email_ct))
    else {
        return Ok(nothing);
    };
    let to = address.map_err(|e| Permanent(e.to_string()))?;
    let mut names = pi::Batch::new();
    for t in &mut due {
        names.text(token_name_owner(t.id), &mut t.name);
    }
    names.resolve(&mut *state.db.acquire().await?, key).await?;

    let link = email::page(&state.config, PAGE).map_err(Permanent)?;
    let settings = settings::current(&state).await?;
    let mail = compose(&settings.settings.instance_name, &link, &due);
    let Some(reserved) = reserve(&state.db, user_id).await? else {
        return Ok(nothing);
    };
    match email::send(&state, &mail.to(&to)).await {
        Ok(()) => {}
        // It may have arrived, so this was the email of the day. The next one
        // is due tomorrow, as these tokens are not recorded.
        Err(e @ SendError::Retryable(Failure::NoAnswer)) => {
            return Err(Permanent(e.to_string()).into());
        }
        Err(e) => {
            release(&state.db, user_id, reserved).await?;
            if e == SendError::NotConfigured {
                return Ok(nothing);
            }
            return Err(e.into_job_error());
        }
    }
    // Each row locks its token, so by id (docs/ARCHITECTURE.md).
    let (ids, expiries): (Vec<Uuid>, Vec<DateTime<Utc>>) =
        due.iter().map(|t| (t.id, t.expires_at)).unzip();
    sqlx::query(
        "INSERT INTO api_token_expiry_warnings (token_id, expires_at)
         SELECT * FROM unnest($1::uuid[], $2::timestamptz[]) AS t (id, expires_at)
          ORDER BY id
         ON CONFLICT DO NOTHING",
    )
    .bind(ids)
    .bind(expiries)
    .execute(&state.db)
    .await?;
    Ok(json!({ "tokens": due.len() }))
}

/// Take the one email a day that `user_id` may get; `None` if it is taken.
/// Not part of a transaction: it must be there even if this pod dies.
async fn reserve(db: &PgPool, user_id: Uuid) -> sqlx::Result<Option<DateTime<Utc>>> {
    sqlx::query_scalar(concat!(
        "INSERT INTO api_token_warning_emails AS e (user_id, sent_at)
         VALUES ($1, statement_timestamp())
         ON CONFLICT (user_id) DO UPDATE SET sent_at = excluded.sent_at WHERE ",
        a_day_ago!(),
        " RETURNING sent_at"
    ))
    .bind(user_id)
    .fetch_optional(db)
    .await
}

/// Give back what [`reserve`] returned: nothing was sent.
async fn release(db: &PgPool, user_id: Uuid, reserved: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM api_token_warning_emails WHERE user_id = $1 AND sent_at = $2")
        .bind(user_id)
        .bind(reserved)
        .execute(db)
        .await?;
    Ok(())
}

/// The message. The names and `instance` are people's free text, so they are
/// escaped in the HTML.
fn compose(instance: &str, link: &str, due: &[Due]) -> Mail {
    let (what, them) = match due.len() {
        1 => ("An API token of yours expires".to_owned(), "it"),
        n => (format!("{n} of your API tokens expire"), "them"),
    };
    let subject = format!("{what} soon on {instance}");
    let (mut list, mut items) = (Vec::new(), Vec::new());
    for t in due.iter().take(MAX_NAMED) {
        let at = email::moment(t.expires_at);
        list.push(format!("- {}: {at}", t.name));
        items.push(format!(
            "<li><strong>{}</strong>: {at}</li>",
            escape_html(&t.name)
        ));
    }
    if let more @ 1.. = due.len().saturating_sub(MAX_NAMED) {
        list.push(format!("and {more} more"));
        items.push(format!("<li>and {more} more</li>"));
    }
    let (list, items) = (list.join("\n"), items.join("\n"));
    let advice = format!(
        "Whatever uses {them} stops working then. Create a new token and use it instead. You may \
         also be able to change the expiry, if this instance's maximum token lifetime allows it."
    );
    let text = format!("{what} within 7 days on {instance}:\n\n{list}\n\n{advice}\n\n{link}\n");
    let (instance, href) = (escape_html(instance), escape_html(link));
    let html = email::html_page(&format!(
        "<p>{what} within 7 days on {instance}:</p>\n<ul>\n{items}\n</ul>\n<p>{advice}</p>\n\
         <p><a href=\"{href}\">Manage your API tokens</a></p>\n"
    ));
    Mail {
        subject,
        text,
        html,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due(name: &str) -> Due {
        Due {
            id: Uuid::nil(),
            name: name.into(),
            expires_at: "2026-01-05T09:07:00Z".parse().unwrap(),
            email_ct: Vec::new(),
        }
    }

    #[test]
    fn the_message_names_each_token_and_when_it_expires() {
        let link = "https://x.example/settings/tokens";
        let one = compose("A&B", link, &[due("ci <1>")]);
        assert_eq!(one.subject, "An API token of yours expires soon on A&B");
        assert!(
            one.text
                .contains("- ci <1>: January 5, 2026 at 09:07 UTC\n")
        );
        assert!(one.text.contains("uses it stops") && one.text.ends_with(&format!("{link}\n")));
        assert!(
            one.text
                .contains("then. Create a new token and use it instead"),
            "{}",
            one.text
        );
        assert!(one.html.contains("on A&amp;B:") && one.html.contains("ci &lt;1&gt;"));
        let two = compose("A&B", link, &[due("a"), due("b")]);
        assert_eq!(two.subject, "2 of your API tokens expire soon on A&B");
        assert!(two.text.contains("uses them stops"));
    }

    #[test]
    fn the_message_names_at_most_ten_tokens() {
        let mail = |n: usize| {
            let due: Vec<_> = (1..=n).map(|i| due(&format!("ci-{i}."))).collect();
            compose("Acme", "https://x.example", &due)
        };
        let ten = mail(10);
        assert!(ten.text.contains("ci-10.") && !ten.text.contains("more\n"));
        let many = mail(12);
        assert_eq!(many.subject, "12 of your API tokens expire soon on Acme");
        for part in [&many.text, &many.html] {
            assert!(
                part.contains("ci-10.") && !part.contains("ci-11."),
                "{part}"
            );
            assert!(part.contains("and 2 more"), "{part}");
        }
    }
}
