// SPDX-License-Identifier: MPL-2.0

//! Outgoing email: the admin API, what reaches the provider, and what must
//! never leak.

#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod scan_support;

use common::{TestApp, TestResponse, TestUser};
use email_support::{
    API_KEY, EMAIL, EmailStub, FROM, KEY_ID, RECIPIENT, SECRET, configure_sendgrid, patch_email,
    ses, test_message,
};
use oxidocket::{
    coord::jobs::Permanent,
    email::{self, Failure, Message, SendError, sigv4},
};
use serde_json::{Value, json};
use sqlx::PgPool;

fn message() -> Message<'static> {
    Message {
        to: RECIPIENT,
        subject: "Hello Zoë",
        text: "plain",
        html: Some("<p>rich</p>"),
    }
}

async fn setup(pool: PgPool) -> (TestApp, TestUser, EmailStub) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let stub = EmailStub::start(&app).await;
    (app, root, stub)
}

fn error_fields(res: &TestResponse) -> Vec<&str> {
    res.assert_status(422);
    res.json["errors"]
        .as_object()
        .expect("field errors")
        .keys()
        .map(String::as_str)
        .collect()
}

/// The doctor's email check.
async fn email_check(app: &TestApp, admin: &TestUser) -> Value {
    let path = "/api/v1/admin/system/health-checks";
    let res = app.get(path).token(admin).send().await;
    let checks = res.json["checks"].as_array().unwrap();
    checks.iter().find(|c| c["id"] == "email").unwrap().clone()
}

/// Every audit payload about email, as text.
async fn audit(app: &TestApp) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT action, data FROM audit_log WHERE action LIKE 'email.%' ORDER BY id")
        .fetch_all(app.db())
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_administrators_reach_the_settings(pool: PgPool) {
    let app = TestApp::new(pool);
    let mia = app.user("mia").await;
    app.get(EMAIL).send().await.assert_status(401);
    app.get(EMAIL).token(&mia).send().await.assert_status(403);
    patch_email(&app, &mia, ses()).await.assert_status(403);
    app.delete(EMAIL)
        .token(&mia)
        .send()
        .await
        .assert_status(403);
    test_message(&app, &mia).await.assert_status(403);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_are_created_changed_and_removed(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app.get(EMAIL).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json["configured"], false);
    assert_eq!(res.json["settings"], Value::Null);
    assert_eq!(res.header("etag"), Some("\"0\""));
    app.delete(EMAIL)
        .token(&root)
        .send()
        .await
        .assert_status(404);
    let res = test_message(&app, &root).await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "email_not_configured");

    let res = patch_email(&app, &root, ses()).await;
    res.assert_status(200);
    assert_eq!(res.json["configured"], true);
    let s = &res.json["settings"];
    assert_eq!(s["provider"], "ses");
    assert_eq!(s["enabled"], true);
    assert_eq!(s["from_address"], FROM);
    assert_eq!(s["from_name"], "Acmé");
    assert_eq!(s["reply_to"], "help@acme.example");
    assert_eq!(s["config"], ses()["config"]);
    assert_eq!(s["secrets_set"], json!(["secret_access_key"]));
    assert_eq!(s["readable"], true);
    assert_eq!(s["updated_by"]["username"], "root");
    assert!(!res.text().contains(SECRET), "write-only");
    let first = res.header("etag").unwrap().to_owned();

    // A partial change keeps everything else, the secret included.
    let res = patch_email(&app, &root, json!({ "enabled": false, "from_name": null })).await;
    res.assert_status(200);
    let s = &res.json["settings"];
    assert_eq!(
        (&s["enabled"], &s["from_name"]),
        (&json!(false), &Value::Null)
    );
    assert_eq!(s["from_address"], FROM);
    assert_eq!(s["secrets_set"], json!(["secret_access_key"]));
    assert_ne!(res.header("etag"), Some(first.as_str()));

    // A change that changes nothing is not recorded.
    let before = audit(&app).await.len();
    let version = res.json["settings"]["version"].clone();
    let res = patch_email(&app, &root, json!({ "enabled": false })).await;
    assert_eq!(res.json["settings"]["version"], version);
    assert_eq!(audit(&app).await.len(), before);

    // A stale edit is refused, by header or body.
    let res = app
        .patch(EMAIL)
        .token(&root)
        .header("if-match", &first)
        .json(json!({ "enabled": true }))
        .send()
        .await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "version_conflict");
    patch_email(
        &app,
        &root,
        json!({ "expected_version": 0, "enabled": true }),
    )
    .await
    .assert_status(409);

    app.delete(EMAIL)
        .token(&root)
        .send()
        .await
        .assert_status(204);
    let res = app.get(EMAIL).token(&root).send().await;
    assert_eq!(res.json["configured"], false);

    let log = app
        .get("/api/v1/admin/audit?limit=1")
        .token(&root)
        .send()
        .await;
    let summary = log.json["items"][0]["summary"].as_str().unwrap();
    assert!(summary.ends_with("removed the email settings"), "{summary}");

    let actions: Vec<String> = audit(&app).await.into_iter().map(|(a, _)| a).collect();
    assert_eq!(actions, ["email.update", "email.update", "email.delete"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn invalid_settings_name_every_field(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let errors = |body: Value| {
        let (app, root) = (&app, &root);
        async move {
            let res = patch_email(app, root, body).await;
            error_fields(&res).join(" ")
        }
    };
    assert_eq!(errors(json!({})).await, "from_address provider");
    assert_eq!(errors(json!({ "provider": "smtp" })).await, "provider");
    assert_eq!(
        errors(json!({ "provider": "sendgrid", "from_address": FROM })).await,
        "secrets.api_key"
    );
    assert_eq!(
        errors(json!({
            "provider": "ses", "from_address": "x<a@b.example>", "from_name": "A\r\nBcc: x@y.example",
            "reply_to": "nope", "config": { "region": "evil.example/", "endpoint": "https://evil.example" },
            "secrets": { "api_key": "x" },
        }))
        .await,
        "config.access_key_id config.endpoint from_address from_name reply_to secrets.api_key"
    );
    assert_eq!(
        errors(json!({
            "provider": "ses", "from_address": FROM,
            "config": { "region": "eu-west-1.evil.example", "access_key_id": "no", "configuration_set": "a b" },
        }))
        .await,
        "config.access_key_id config.configuration_set config.region"
    );
    // A secret becomes a header: no line breaks. The message does not echo it.
    let res = patch_email(
        &app,
        &root,
        json!({ "provider": "sendgrid", "from_address": FROM, "secrets": { "api_key": "SG.a\r\nX: y" } }),
    )
    .await;
    assert_eq!(error_fields(&res), ["secrets.api_key"]);
    assert!(!res.text().contains("SG.a"));
    // Too long is not "invisible characters".
    let long = json!({
        "provider": "sendgrid", "from_address": FROM, "secrets": { "api_key": "x".repeat(8193) },
    });
    let res = patch_email(&app, &root, long).await;
    assert_eq!(
        res.json["errors"]["secrets.api_key"],
        json!(["must be at most 8192 characters"])
    );
    // Temporary AWS credentials need their session token.
    let mut temporary = ses();
    temporary["config"]["access_key_id"] = json!("ASIAIOSFODNN7EXAMPLE");
    assert_eq!(errors(temporary).await, "secrets.session_token");
    // Neither provider sends from a local part outside ASCII.
    let mut unicode = ses();
    unicode["from_address"] = json!("zoë@acme.example");
    assert_eq!(errors(unicode).await, "from_address");
}

/// `config` is shown and audited in plaintext, so no field of it may take a
/// credential that was pasted into the wrong place.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_secret_pasted_into_a_plaintext_setting_is_refused(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    // As long as AWS's, but without `/` and `+`, as one in four is.
    let plain = "wJalrXUtnFEMIzK7MDENGzbPxRfiCYEXAMPLEKEY";
    for secret in [SECRET, plain, API_KEY] {
        for field in ["access_key_id", "configuration_set", "region"] {
            let mut body = ses();
            body["config"][field] = json!(secret);
            // The mistake is usually a swap.
            body["secrets"]["secret_access_key"] = json!(KEY_ID);
            let res = patch_email(&app, &root, body).await;
            assert_eq!(error_fields(&res), [format!("config.{field}")]);
            assert!(!res.text().contains(secret), "{}", res.text());
        }
        let res = patch_email(
            &app,
            &root,
            json!({
                "provider": "sendgrid", "from_address": FROM,
                "config": { "data_residency": secret }, "secrets": { "api_key": API_KEY },
            }),
        )
        .await;
        assert_eq!(error_fields(&res), ["config.data_residency"]);
        assert!(!res.text().contains(secret), "{}", res.text());
    }
    // Another kind of AWS identifier (an IAM user's id) is no access key id,
    // and a secret behind the right prefix is still a secret.
    for id in ["AIDAIOSFODNN7EXAMPLE", &format!("AKIA{plain}")] {
        let mut body = ses();
        body["config"]["access_key_id"] = json!(id);
        let res = patch_email(&app, &root, body).await;
        assert_eq!(error_fields(&res), ["config.access_key_id"]);
    }
    assert_eq!(audit(&app).await.len(), 0);
    let res = app.get(EMAIL).token(&root).send().await;
    assert_eq!(res.json["configured"], false);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_api_description_lists_every_provider_setting(pool: PgPool) {
    let app = TestApp::new(pool);
    let spec = app.get("/api/v1/openapi.json").send().await;
    let conflict = &spec.json["paths"]["/api/v1/admin/email/test"]["post"]["responses"]["409"];
    let conflict = conflict["description"].as_str().unwrap();
    assert!(conflict.contains("`email_not_configured`"), "{conflict}");
    let schemas = &spec.json["components"]["schemas"];
    for (name, fields) in [
        ("SendGridConfig", &["data_residency"][..]),
        (
            "SesConfig",
            &["region", "access_key_id", "configuration_set"],
        ),
    ] {
        for field in fields {
            let property = &schemas[name]["properties"][field];
            assert!(property.is_object(), "{name}.{field}");
        }
        let reference = format!("\"#/components/schemas/{name}\"");
        let config = schemas["EmailProviderConfig"].to_string();
        assert!(config.contains(&reference), "{config}");
    }
    for user in ["EmailSettings", "UpdateEmailSettings"] {
        let config = schemas[user]["properties"]["config"].to_string();
        assert!(config.contains("EmailProviderConfig"), "{user}: {config}");
    }
}

/// Two administrators save at once: the second one's precondition is checked
/// after the first one's change, not before.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_edits_do_not_overwrite_each_other(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    configure_sendgrid(&app, &root).await;
    let res = app.get(EMAIL).token(&root).send().await;
    let version = &res.json["settings"]["version"];

    let mut first = app.db().begin().await.unwrap();
    email::lock(&mut *first).await.unwrap();
    sqlx::query("UPDATE email_settings SET version = nextval('email_settings_version_seq')")
        .execute(&mut *first)
        .await
        .unwrap();
    let second = patch_email(
        &app,
        &root,
        json!({ "expected_version": version, "enabled": false }),
    );
    let finish_first = async {
        app.someone_waits_for_a_lock().await;
        first.commit().await.unwrap();
    };
    let (second, ()) = tokio::join!(second, finish_first);
    second.assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn secrets_are_entered_again_when_their_owner_changes(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    patch_email(&app, &root, ses()).await.assert_status(200);

    let config = |region: &str, id: &str| json!({ "region": region, "access_key_id": id });
    // The same credentials work in every region.
    patch_email(
        &app,
        &root,
        json!({ "config": config("us-east-1", KEY_ID) }),
    )
    .await
    .assert_status(200);
    let other = json!({ "config": config("us-east-1", "AKIAI44QH8DHBEXAMPLE") });
    let res = patch_email(&app, &root, other).await;
    assert_eq!(error_fields(&res), ["secrets.secret_access_key"]);

    // A permanent key has no session token: a stored one goes by itself.
    let mut temporary = ses();
    temporary["config"]["access_key_id"] = json!("ASIAIOSFODNN7EXAMPLE");
    temporary["secrets"]["session_token"] = json!("token");
    patch_email(&app, &root, temporary).await.assert_status(200);
    let mut permanent =
        json!({ "config": config("us-east-1", KEY_ID), "secrets": { "session_token": "token" } });
    let res = patch_email(&app, &root, permanent.clone()).await;
    assert_eq!(error_fields(&res), ["secrets.secret_access_key"]);
    permanent["secrets"]["secret_access_key"] = json!(SECRET);
    let res = patch_email(&app, &root, permanent.clone()).await;
    assert_eq!(error_fields(&res), ["secrets.session_token"]);
    permanent["secrets"] = json!({ "secret_access_key": SECRET });
    let res = patch_email(&app, &root, permanent).await;
    res.assert_status(200);
    assert_eq!(
        res.json["settings"]["secrets_set"],
        json!(["secret_access_key"])
    );
    assert_eq!(
        audit(&app).await.pop().unwrap().1["secrets_changed"],
        json!(["secret_access_key", "session_token"])
    );

    // Another provider keeps no secret of the old one.
    let res = patch_email(&app, &root, json!({ "provider": "sendgrid" })).await;
    assert_eq!(error_fields(&res), ["secrets.api_key"]);
    let res = patch_email(
        &app,
        &root,
        json!({ "provider": "sendgrid", "secrets": { "api_key": API_KEY } }),
    )
    .await;
    res.assert_status(200);
    assert_eq!(res.json["settings"]["secrets_set"], json!(["api_key"]));
    assert_eq!(
        res.json["settings"]["config"],
        json!({ "data_residency": "global" })
    );

    // An EU key belongs to another SendGrid subuser.
    let eu = json!({ "config": { "data_residency": "eu" } });
    let res = patch_email(&app, &root, eu).await;
    assert_eq!(error_fields(&res), ["secrets.api_key"]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nothing_secret_or_personal_is_stored_in_plaintext(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    patch_email(&app, &root, ses()).await.assert_status(200);
    stub.answer(400, json!({ "message": format!("Email address is not verified. The following identities failed the check in region EU-WEST-1: {RECIPIENT}") }));
    test_message(&app, &root).await.assert_status(200);
    for needle in [SECRET, FROM, "Acmé", "help@acme.example", RECIPIENT] {
        let hits = scan_support::plaintext_hits(app.db(), needle).await;
        assert!(hits.is_empty(), "{needle} is in {hits:?}");
    }
    let entries = audit(&app).await;
    assert_eq!(entries[0].1["provider"], "ses");
    assert_eq!(
        entries[0].1["secrets_changed"],
        json!(["secret_access_key"])
    );
    assert_eq!(
        entries[1],
        (
            "email.test".into(),
            json!({ "provider": "ses", "ok": false, "code": "sandbox" })
        )
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sendgrid_gets_the_documented_request(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    configure_sendgrid(&app, &root).await;
    patch_email(&app, &root, json!({ "reply_to": "help@acme.example" }))
        .await
        .assert_status(200);
    email::send(&app.state, &message()).await.unwrap();
    let got = stub.last();
    assert_eq!(got.path, "/v3/mail/send");
    assert_eq!(got.header("authorization"), format!("Bearer {API_KEY}"));
    assert_eq!(got.header("content-type"), "application/json");
    assert_eq!(
        got.body,
        json!({
            "personalizations": [{ "to": [{ "email": RECIPIENT }] }],
            "from": { "email": FROM, "name": "Acme" },
            "reply_to": { "email": "help@acme.example" },
            "subject": "Hello Zoë",
            "content": [
                { "type": "text/plain", "value": "plain" },
                { "type": "text/html", "value": "<p>rich</p>" },
            ],
            "tracking_settings": {
                "click_tracking": { "enable": false, "enable_text": false },
                "open_tracking": { "enable": false },
                "subscription_tracking": { "enable": false },
            },
        })
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ses_gets_the_documented_signed_request(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let mut settings = ses();
    settings["config"]["access_key_id"] = json!("ASIAIOSFODNN7EXAMPLE");
    settings["secrets"]["session_token"] = json!("session/token==");
    patch_email(&app, &root, settings).await.assert_status(200);
    email::send(&app.state, &message()).await.unwrap();
    let got = stub.last();
    assert_eq!(got.path, "/v2/email/outbound-emails");
    assert_eq!(
        got.body,
        json!({
            "FromEmailAddress": format!("=?UTF-8?B?QWNtw6k=?= <{FROM}>"),
            "ReplyToAddresses": ["help@acme.example"],
            "Destination": { "ToAddresses": [RECIPIENT] },
            "ConfigurationSetName": "main",
            "ConfigurationOverrides": {
                "Tracking": { "ClickTrackingEnabled": "DISABLED", "OpenTrackingEnabled": "DISABLED" },
            },
            "Content": { "Simple": {
                "Subject": { "Data": "Hello Zoë", "Charset": "UTF-8" },
                "Body": {
                    "Text": { "Data": "plain", "Charset": "UTF-8" },
                    "Html": { "Data": "<p>rich</p>", "Charset": "UTF-8" },
                },
            } },
        })
    );
    // The signature covers what arrived: these headers and exactly this body.
    let names = ["content-type", "host", "x-amz-date", "x-amz-security-token"];
    let headers: Vec<(&str, &str)> = names.iter().map(|n| (*n, got.header(n))).collect();
    assert!(headers.iter().all(|(_, v)| !v.is_empty()), "{headers:?}");
    let expected = sigv4::authorization(
        &sigv4::Credentials {
            access_key_id: "ASIAIOSFODNN7EXAMPLE",
            secret_access_key: SECRET,
        },
        "eu-west-1",
        "ses",
        got.header("x-amz-date"),
        &sigv4::Request {
            method: "POST",
            path: "/v2/email/outbound-emails",
            headers: &headers,
            body: &got.raw,
        },
    );
    assert_eq!(got.header("authorization"), expected);
    assert!(!String::from_utf8_lossy(&got.raw).contains(SECRET));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_test_message_works_while_disabled_and_explains_failures(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    configure_sendgrid(&app, &root).await;
    patch_email(&app, &root, json!({ "enabled": false }))
        .await
        .assert_status(200);
    let res = test_message(&app, &root).await;
    res.assert_status(200);
    assert_eq!(res.json["ok"], true, "{}", res.text());
    assert_eq!(stub.received().len(), 1);

    let refusal = format!("bad key {API_KEY} for {RECIPIENT}");
    stub.answer(401, json!({ "errors": [{ "message": refusal }] }));
    let res = test_message(&app, &root).await;
    res.assert_status(200);
    assert_eq!(res.json["ok"], false);
    assert_eq!(res.json["code"], "bad_credentials");
    assert_eq!(res.json["retryable"], false);
    assert!(res.json["message"].as_str().unwrap().contains("API key"));
    assert!(!res.text().contains(API_KEY) && !res.text().contains(RECIPIENT));

    let res = app
        .post(&format!("{EMAIL}/test"))
        .token(&root)
        .json(json!({ "to": "a,b@example.org" }))
        .send()
        .await;
    assert_eq!(error_fields(&res), ["to"]);
    assert_eq!(stub.received().len(), 2, "nothing was sent");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn send_tells_a_job_whether_to_retry(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    assert_eq!(
        email::send(&app.state, &message()).await,
        Err(SendError::NotConfigured)
    );
    configure_sendgrid(&app, &root).await;
    for (status, expected) in [
        (429, SendError::Retryable(Failure::Throttled)),
        (500, SendError::Retryable(Failure::ProviderUnavailable)),
        (400, SendError::Permanent(Failure::Rejected)),
        // Redirects are not followed: the key goes to the provider only.
        (302, SendError::Permanent(Failure::Rejected)),
    ] {
        stub.answer(status, json!({}));
        assert_eq!(
            email::send(&app.state, &message()).await,
            Err(expected),
            "{status}"
        );
        let permanent = matches!(expected, SendError::Permanent(_));
        assert_eq!(expected.into_job_error().is::<Permanent>(), permanent);
    }
    let sent = stub.received().len();
    assert_eq!(sent, 4, "one request per message, no redirect followed");
    // Header injection is refused before anything is sent.
    let injected = Message {
        subject: "Hi\r\nBcc: eve@example.org",
        ..message()
    };
    assert_eq!(
        email::send(&app.state, &injected).await,
        Err(SendError::Permanent(Failure::InvalidMessage))
    );
    let two = Message {
        to: "x<eve@example.org>",
        ..message()
    };
    assert_eq!(
        email::send(&app.state, &two).await,
        Err(SendError::Permanent(Failure::InvalidRecipient))
    );
    assert_eq!(stub.received().len(), sent);

    patch_email(&app, &root, json!({ "enabled": false }))
        .await
        .assert_status(200);
    assert_eq!(
        email::send(&app.state, &message()).await,
        Err(SendError::NotConfigured)
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn without_a_stub_tests_reach_no_provider(pool: PgPool) {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    configure_sendgrid(&app, &root).await;
    assert_eq!(
        email::send(&app.state, &message()).await,
        Err(SendError::Retryable(Failure::Unreachable))
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn settings_sealed_under_a_lost_key_can_be_entered_again(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    configure_sendgrid(&app, &root).await;
    assert_eq!(email_check(&app, &root).await["status"], "ok");
    // Moving the row to another id breaks the binding, like another key does.
    sqlx::query("UPDATE email_settings SET id = gen_random_uuid()")
        .execute(app.db())
        .await
        .unwrap();
    let res = app.get(EMAIL).token(&root).send().await;
    res.assert_status(200);
    assert_eq!(res.json["settings"]["readable"], false);
    assert_eq!(res.json["settings"]["from_address"], Value::Null);
    assert_eq!(email_check(&app, &root).await["status"], "fail");
    assert_eq!(
        email::send(&app.state, &message()).await,
        Err(SendError::Permanent(Failure::UnreadableSettings))
    );
    let res = patch_email(&app, &root, json!({ "enabled": true })).await;
    assert_eq!(
        error_fields(&res),
        ["from_address", "from_name", "secrets.api_key"]
    );
    configure_sendgrid(&app, &root).await;
    email::send(&app.state, &message()).await.unwrap();
}
