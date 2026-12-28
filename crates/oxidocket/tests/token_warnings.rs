// SPDX-License-Identifier: MPL-2.0

//! The email that warns people before their API tokens expire.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;

use std::{sync::atomic::Ordering, time::Duration};

use common::{TestApp, TestUser, own_pool};
use email_support::{EmailStub, configure_sendgrid, patch_email, start_hanging_up};
use identity_support::app_with;
use invitation_support::{PUBLIC_URL, invited, recipients, run_jobs, setup, text_and_html};
use oxidocket::{bootstrap, coord::jobs, token_warnings};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use uuid::Uuid;

/// A token called `name`, made `age` hours ago, that expires in `left` hours.
async fn token(app: &TestApp, user: &TestUser, name: &str, age: i32, left: i32) -> Uuid {
    let cookie = app.session(user).await;
    let res = app
        .post("/api/v1/me/tokens")
        .session(&cookie)
        .json(json!({ "name": name, "scopes": ["read"] }))
        .send()
        .await;
    res.assert_status(201);
    let id: Uuid = res.json["id"].as_str().unwrap().parse().unwrap();
    sqlx::query(
        "UPDATE api_tokens SET created_at = now() - make_interval(hours => $2),
                expires_at = now() + make_interval(hours => $3) WHERE id = $1",
    )
    .bind(id)
    .bind(age)
    .bind(left)
    .execute(app.db())
    .await
    .unwrap();
    id
}

/// What housekeeping does each minute; returns how many emails it queued.
async fn queue(app: &TestApp) -> usize {
    let mut tx = app.db().begin().await.unwrap();
    let queued = token_warnings::queue_due(&app.state, &mut tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    queued
}

async fn warned(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM api_token_expiry_warnings")
        .fetch_one(app.db())
        .await
        .unwrap()
}

async fn audit_entries(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(app.db())
        .await
        .unwrap()
}

/// Let the retries and the pauses after a job and an email be over.
async fn a_day_later(app: &TestApp) {
    sqlx::raw_sql(
        "UPDATE jobs SET run_at = now(), finished_at = finished_at - interval '25 hours';
         UPDATE api_token_warning_emails SET sent_at = sent_at - interval '25 hours'",
    )
    .execute(app.db())
    .await
    .unwrap();
}

/// Queue the job for `user`, whether something is due or not.
async fn enqueue(app: &TestApp, user: &TestUser) {
    let payload = json!({ "user_id": user.id });
    jobs::enqueue(app.db(), token_warnings::JOB, payload, None)
        .await
        .unwrap();
}

/// Give a token another expiry: an SQL expression.
async fn expires(app: &TestApp, id: Uuid, sql: &str) {
    let sql = format!("UPDATE api_tokens SET expires_at = {sql} WHERE id = $1");
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .execute(app.db())
        .await
        .unwrap();
}

async fn job_rows(app: &TestApp) -> Vec<(String, Value, Option<Value>, Option<String>)> {
    sqlx::query_as(
        "SELECT status, payload, result, last_error FROM jobs WHERE kind = $1 ORDER BY id",
    )
    .bind(token_warnings::JOB)
    .fetch_all(app.db())
    .await
    .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_owner_gets_one_email_for_all_tokens_about_to_expire(pool: PgPool) {
    let (app, _, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    let bob = app.user("bob").await;
    token(&app, &mia, "later <b>", 2000, 160).await;
    token(&app, &mia, "sooner ada@example.org", 2000, 30).await;
    token(&app, &mia, "far", 2000, 170).await;
    token(&app, &bob, "far", 2000, 500).await;

    let logged = audit_entries(&app).await;
    assert_eq!(queue(&app).await, 1);
    assert_eq!(queue(&app).await, 0, "already queued");
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 1);
    assert_eq!(recipients(&stub), json!(["mia@example.com"]));
    let (text, html) = text_and_html(&stub);
    let link = format!("{PUBLIC_URL}/settings/tokens");
    assert!(text.contains(&link) && html.contains(&format!("href=\"{link}\"")));
    let place = |name: &str| text.find(name).unwrap_or_else(|| panic!("{name}: {text}"));
    assert!(place("sooner ada@example.org") < place("later <b>"));
    assert!(html.contains("later &lt;b&gt;") && !html.contains("<b>"));
    assert!(!text.contains("far") && !text.contains("odk_"), "{text}");
    assert_eq!(warned(&app).await, 2);

    // The job does not say which tokens, and the audit log nothing at all.
    assert_eq!(audit_entries(&app).await, logged);
    let rows = job_rows(&app).await;
    let (status, payload, result, _) = &rows[0];
    assert_eq!(status, "succeeded");
    assert_eq!(payload, &json!({ "user_id": mia.id }));
    assert_eq!(result, &Some(json!({ "tokens": 2 })));

    // Once is enough, however often a job runs.
    a_day_later(&app).await;
    assert_eq!(queue(&app).await, 0);
    enqueue(&app, &mia).await;
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn some_tokens_need_no_warning(pool: PgPool) {
    let (app, _, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    // Made for 7 days or less: its owner knows.
    token(&app, &mia, "short", 68, 100).await;
    token(&app, &mia, "expired", 2000, -1).await;
    let revoked = token(&app, &mia, "revoked", 2000, 10).await;
    sqlx::query("UPDATE api_tokens SET revoked_at = now() WHERE id = $1")
        .bind(revoked)
        .execute(app.db())
        .await
        .unwrap();
    let gone = app.user("gone").await;
    token(&app, &gone, "inactive", 2000, 10).await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(gone.id)
        .execute(app.db())
        .await
        .unwrap();
    let nowhere = app.user("nowhere").await;
    token(&app, &nowhere, "no address", 2000, 10).await;
    app.set_email(nowhere.id, None).await;
    assert_eq!(queue(&app).await, 0);

    // Also when that happens after the job was queued.
    for user in [&mia, &gone, &nowhere] {
        enqueue(&app, user).await;
    }
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 0);
    assert_eq!(warned(&app).await, 0);
    for (status, _, result, _) in job_rows(&app).await {
        assert_eq!(
            (status.as_str(), result),
            ("succeeded", Some(json!({ "tokens": 0 })))
        );
    }

    // A minute longer than 7 days counts.
    let id = token(&app, &mia, "long enough", 68, 100).await;
    sqlx::query(
        "UPDATE api_tokens SET created_at = created_at - interval '1 minute' WHERE id = $1",
    )
    .bind(id)
    .execute(app.db())
    .await
    .unwrap();
    a_day_later(&app).await;
    assert_eq!(queue(&app).await, 1);
}

/// Whoever controls the token, its name and the (unproven) address could
/// otherwise make the server write to anyone all day.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_person_gets_at_most_one_email_a_day(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    let id = token(&app, &mia, "ci", 2000, 40).await;
    // Everything that could send another one.
    let sent = async || {
        queue(&app).await;
        run_jobs(&app).await;
        enqueue(&app, &mia).await;
        run_jobs(&app).await;
        stub.received().len()
    };
    let mut counts = vec![("first", sent().await)];
    expires(&app, id, "expires_at - interval '1 minute'").await;
    counts.push(("another expiry", sent().await));
    app.set_email(mia.id, Some("someone@example.org")).await;
    expires(&app, id, "expires_at - interval '1 minute'").await;
    counts.push(("another address", sent().await));
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .session(&app.session(&mia).await)
        .send()
        .await
        .assert_status(204);
    token(&app, &mia, "another", 2000, 30).await;
    counts.push(("another token", sent().await));
    let job: Uuid = sqlx::query_scalar(
        "UPDATE jobs SET status = 'failed' WHERE id = (SELECT max(id::text)::uuid FROM jobs WHERE kind = $1)
         RETURNING id",
    )
    .bind(token_warnings::JOB)
    .fetch_one(app.db())
    .await
    .unwrap();
    app.post(&format!("/api/v1/admin/jobs/{job}/retry"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    counts.push(("a retry", sent().await));
    sqlx::query("DELETE FROM jobs")
        .execute(app.db())
        .await
        .unwrap();
    counts.push(("deleted jobs", sent().await));
    let expected: Vec<_> = counts.iter().map(|(what, _)| (*what, 1)).collect();
    assert_eq!(counts, expected);

    // The next day there is one about what is left to say.
    a_day_later(&app).await;
    assert_eq!(sent().await, 2);
    assert_eq!(recipients(&stub), json!(["someone@example.org"]));
    assert!(text_and_html(&stub).0.contains("another"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn another_expiry_gets_another_warning(pool: PgPool) {
    let (app, _, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    let id = token(&app, &mia, "ci", 2000, 100).await;
    queue(&app).await;
    run_jobs(&app).await;
    expires(&app, id, "expires_at + interval '20 hours'").await;
    assert_eq!(queue(&app).await, 0, "not on the same day");
    a_day_later(&app).await;
    assert_eq!(queue(&app).await, 1);
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 2);
    // Back to an expiry it was warned about.
    expires(&app, id, "expires_at - interval '20 hours'").await;
    a_day_later(&app).await;
    assert_eq!(queue(&app).await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_send_is_retried_and_counts_once(pool: PgPool) {
    let (app, _, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    token(&app, &mia, "ci", 2000, 100).await;
    stub.answer(429, json!({}));
    queue(&app).await;
    run_jobs(&app).await;
    assert_eq!(warned(&app).await, 0, "nothing was sent");
    assert_eq!(job_rows(&app).await[0].0, "queued");
    assert_eq!(queue(&app).await, 0, "the job tries again itself");

    stub.answer(202, json!({}));
    a_day_later(&app).await;
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 2);
    assert_eq!(warned(&app).await, 1);

    // Refused for good: the job fails, and there is a new one only tomorrow.
    let bob = app.user("bob").await;
    token(&app, &bob, "secret name", 2000, 100).await;
    stub.answer(401, json!({}));
    assert_eq!(queue(&app).await, 1);
    run_jobs(&app).await;
    let (status, _, _, error) = job_rows(&app).await.pop().unwrap();
    assert_eq!(status, "failed");
    let error = error.unwrap();
    assert!(
        !error.contains("secret name") && !error.contains("bob"),
        "{error}"
    );
    assert_eq!(queue(&app).await, 0);
    a_day_later(&app).await;
    assert_eq!(queue(&app).await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn without_email_nothing_happens(pool: PgPool) {
    let app = app_with(pool.clone(), |c| c.public_url = PUBLIC_URL.into());
    let root = app.admin("root").await;
    let mia = app.user("mia").await;
    token(&app, &mia, "ci", 2000, 100).await;
    let run = async || {
        enqueue(&app, &mia).await;
        run_jobs(&app).await;
        let (status, _, result, _) = job_rows(&app).await.pop().unwrap();
        assert_eq!(
            (status.as_str(), result),
            ("succeeded", Some(json!({ "tokens": 0 })))
        );
        assert_eq!(warned(&app).await, 0);
    };
    assert_eq!(queue(&app).await, 0);
    run().await;
    configure_sendgrid(&app, &root).await;
    patch_email(&app, &root, json!({ "enabled": false })).await;
    a_day_later(&app).await;
    assert_eq!(queue(&app).await, 0);
    run().await;

    // A link nobody else can open is not worth an email.
    patch_email(&app, &root, json!({ "enabled": true })).await;
    a_day_later(&app).await;
    let local = TestApp::new(pool);
    assert_eq!(queue(&local).await, 0);
    // Once email works, the warning is still due.
    let stub = EmailStub::start(&app).await;
    assert_eq!(queue(&app).await, 1);
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 1);
}

/// Two pods run a job for the same person at the same time.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_workers_send_one_email(pool: PgPool) {
    let pool = own_pool(pool).await;
    let (one, _, stub) = setup(pool.clone()).await;
    let mia = one.user("mia").await;
    token(&one, &mia, "ci", 2000, 100).await;
    let other = app_with(pool.clone(), |c| c.public_url = PUBLIC_URL.into());
    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", provider.local_addr().unwrap());
    other.state.email_stub.set(url).unwrap();
    for _ in 0..2 {
        enqueue(&one, &mia).await;
    }

    let (first, second) = tokio::join!(jobs::run_once(&other.state, "other"), async {
        let (mut connection, _) = provider.accept().await.unwrap();
        // The other worker is sending. That keeps nobody from using the token.
        sqlx::query("SELECT 1 FROM api_tokens FOR NO KEY UPDATE NOWAIT")
            .execute(one.db())
            .await
            .unwrap();
        let run = jobs::run_once(&one.state, "one").await;
        let mut request = vec![0; 64 * 1024];
        let _ = connection.read(&mut request).await.unwrap();
        connection
            .write_all(b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        run
    });
    assert!(first.unwrap() && second.unwrap());
    assert_eq!(stub.received().len(), 0, "sent by the other worker only");
    let mut results: Vec<_> = job_rows(&one).await.into_iter().map(|r| r.2).collect();
    results.sort_by_key(|r| r.as_ref().map(ToString::to_string));
    assert_eq!(
        results,
        [Some(json!({ "tokens": 0 })), Some(json!({ "tokens": 1 }))]
    );
    pool.close().await;
}

/// The provider may have accepted what it read, so that was the email of the
/// day.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_provider_that_hangs_up_gets_one_try_a_day(pool: PgPool) {
    let app = app_with(pool, |c| c.public_url = PUBLIC_URL.into());
    let root = app.admin("root").await;
    configure_sendgrid(&app, &root).await;
    let read = start_hanging_up(&app).await;
    let mia = app.user("mia").await;
    token(&app, &mia, "ci", 2000, 40).await;
    for day in 1..=3 {
        for _ in 0..2 {
            queue(&app).await;
            enqueue(&app, &mia).await;
            run_jobs(&app).await;
            sqlx::query("UPDATE jobs SET run_at = now(), finished_at = now() - interval '2 hours'")
                .execute(app.db())
                .await
                .unwrap();
        }
        assert_eq!(read.load(Ordering::SeqCst), day);
        assert_eq!(
            job_rows(&app)
                .await
                .iter()
                .filter(|j| j.0 == "failed")
                .count(),
            day
        );
        a_day_later(&app).await;
    }
    assert_eq!(warned(&app).await, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_job_is_repeated_sooner_when_time_is_short(pool: PgPool) {
    let (app, _, stub) = setup(pool).await;
    let (mia, bob) = (app.user("mia").await, app.user("bob").await);
    token(&app, &mia, "soon", 2000, 10).await;
    token(&app, &bob, "later", 2000, 100).await;
    stub.answer(401, json!({}));
    assert_eq!(queue(&app).await, 2);
    run_jobs(&app).await;
    assert_eq!(queue(&app).await, 0, "not every minute");
    sqlx::query("UPDATE jobs SET finished_at = finished_at - interval '61 minutes'")
        .execute(app.db())
        .await
        .unwrap();
    assert_eq!(queue(&app).await, 1);
    let payload = job_rows(&app).await.pop().unwrap().1;
    assert_eq!(payload, json!({ "user_id": mia.id }));
}

/// Many people can be warned at once; a person who was just invited is
/// waiting for the message.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_invitation_does_not_wait_for_the_warnings(pool: PgPool) {
    let pool = own_pool(pool).await;
    let app = app_with(pool.clone(), |c| c.public_url = PUBLIC_URL.into());
    let root = app.admin("root").await;
    configure_sendgrid(&app, &root).await;
    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", provider.local_addr().unwrap());
    app.state.email_stub.set(url).unwrap();
    for name in ["mia", "bob"] {
        let user = app.user(name).await;
        token(&app, &user, "ci", 2000, 100).await;
    }
    assert_eq!(queue(&app).await, 2);

    let (first, second) = tokio::join!(jobs::run_once(&app.state, "one"), async {
        // The first warning is being sent, the second is next in line.
        let (_warning, _) = provider.accept().await.unwrap();
        invited(&app, &root, "ada@example.org").await;
        tokio::join!(jobs::run_once(&app.state, "two"), async {
            let sending = tokio::time::timeout(Duration::from_secs(20), provider.accept());
            drop(sending.await);
        })
        .0
    });
    assert!(first.unwrap());
    assert!(second.unwrap(), "the other worker found nothing to do");
    let tried: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM jobs WHERE attempts > 0 ORDER BY kind")
            .fetch_all(app.db())
            .await
            .unwrap();
    assert_eq!(tried, ["invitations.send", token_warnings::JOB]);
    pool.close().await;
}

/// Wait until housekeeping has run from beginning to end: it does all its
/// work in one transaction, which also deletes expired sessions.
async fn housekeeping_ran(app: &TestApp) {
    let someone = app.user("someone").await;
    app.session(&someone).await;
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second' WHERE user_id = $1")
        .bind(someone.id)
        .execute(app.db())
        .await
        .unwrap();
    let gone = async {
        while sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sessions WHERE user_id = $1)")
            .bind(someone.id)
            .fetch_one(app.db())
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), gone)
        .await
        .expect("housekeeping runs");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn finished_jobs_are_deleted_after_a_week(pool: PgPool) {
    let app = TestApp::new(pool);
    for (kind, status, days) in [
        (token_warnings::JOB, "succeeded", 8),
        (token_warnings::JOB, "failed", 8),
        (token_warnings::JOB, "cancelled", 8),
        (token_warnings::JOB, "succeeded", 6),
        (token_warnings::JOB, "failed", 6),
        ("invitations.send", "succeeded", 8),
    ] {
        let id = jobs::enqueue(app.db(), kind, json!({}), None)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE jobs SET status = $2, finished_at = now() - make_interval(days => $3) WHERE id = $1",
        )
        .bind(id)
        .bind(status)
        .bind(days)
        .execute(app.db())
        .await
        .unwrap();
    }
    let pod = bootstrap::spawn_housekeeping_every(app.state.clone(), Duration::from_millis(50));
    housekeeping_ran(&app).await;
    pod.abort();
    // Housekeeping also queues the cleanup of attachments.
    let left: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, status FROM jobs WHERE kind <> 'attachments.cleanup' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    let left: Vec<_> = left.iter().map(|(k, s)| (k.as_str(), s.as_str())).collect();
    assert_eq!(
        left,
        [
            (token_warnings::JOB, "succeeded"),
            (token_warnings::JOB, "failed"),
            ("invitations.send", "succeeded"),
        ]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn housekeeping_queues_the_warnings(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    token(&app, &mia, "ci", 2000, 100).await;
    let period = Duration::from_millis(50);
    // As after a restart, on two pods.
    let pods = [0, 1].map(|_| bootstrap::spawn_housekeeping_every(app.state.clone(), period));
    let sent = async {
        while stub.received().is_empty() {
            run_jobs(&app).await;
            tokio::time::sleep(period).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), sent)
        .await
        .unwrap();
    // It looks again, and finds nothing more to do.
    housekeeping_ran(&app).await;
    run_jobs(&app).await;
    for pod in pods {
        pod.abort();
    }
    assert_eq!(stub.received().len(), 1);

    let shown = app
        .get("/api/v1/admin/jobs?kind=tokens.expiry_warning")
        .token(&root)
        .send()
        .await;
    assert_eq!(
        shown.json["items"][0]["kind_label"],
        "API token expiry email"
    );
}
