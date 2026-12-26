// SPDX-License-Identifier: MPL-2.0

//! Invitations: the admin API, the email job and accepting.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;

use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use common::{TestApp, TestResponse, TestUser};
use email_support::{EmailStub, configure_sendgrid, patch_email, start_hanging_up};
use identity_support::{app_with, audit_count, login, session_cookie};
use invitation_support::{
    ACCEPT, ADA, LOOKUP, NEW_PASSWORD, PATH, PUBLIC_URL, accept, accept_from, act, create,
    delivered, emailed_token, get, invited, lookup, post_public, recipients, run_jobs, setup,
    text_and_html,
};
use oxidocket::{app::job_registry, bootstrap, config::Config, coord::jobs, users::NewUser};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{net::TcpListener, time::timeout};

/// An app that can send invitations once a provider is started.
async fn bare(pool: PgPool, change: impl FnOnce(&mut Config)) -> (TestApp, TestUser) {
    let app = app_with(pool, |c| {
        c.public_url = PUBLIC_URL.into();
        c.trusted_proxy_hops = 1;
        change(c);
    });
    let root = app.admin("root").await;
    configure_sendgrid(&app, &root).await;
    (app, root)
}

/// [`bare`] with a provider that takes connections and never answers.
async fn hanging(pool: PgPool) -> (TestApp, TestUser, TcpListener) {
    let (app, root) = bare(pool, |_| ()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    app.state.email_stub.set(url).unwrap();
    (app, root, listener)
}

fn account(username: &str, email: &str) -> NewUser {
    NewUser {
        username: username.into(),
        email: Some(email.into()),
        display_name: None,
        password_hash: String::new(),
        is_admin: false,
        must_change_password: false,
    }
}

async fn pi(app: &TestApp, admin: &TestUser, action: &str, email: &str) -> Value {
    let res = app
        .post(&format!("/api/v1/admin/pi/{action}"))
        .token(admin)
        .json(json!({ "email": email }))
        .send()
        .await;
    res.assert_status(200);
    res.json
}

async fn users(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(app.db())
        .await
        .unwrap()
}

async fn expire(app: &TestApp, id: &str) {
    sqlx::query(
        "UPDATE invitations SET expires_at = now() - interval '1 second' WHERE id = $1::uuid",
    )
    .bind(id)
    .execute(app.db())
    .await
    .unwrap();
}

#[track_caller]
fn assert_conflict(res: &TestResponse, kind: &str) {
    res.assert_status(409);
    assert_eq!(res.json["type"], kind, "{}", res.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_invitation_is_delivered_accepted_and_recorded(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let res = create(&app, &root, ADA).await;
    res.assert_status(201);
    let id = res.json["id"].as_str().unwrap().to_owned();
    assert_eq!(res.json["email"], ADA);
    assert_eq!(res.json["state"], "pending");
    assert_eq!(res.json["accepted_user_id"], Value::Null);
    assert_eq!(res.json["delivery"]["status"], "queued");

    run_jobs(&app).await;
    assert_eq!(recipients(&stub), json!([ADA]));
    let shown = get(&app, &root, &id).await;
    assert_eq!(shown["delivery"]["status"], "sent");
    assert!(shown["delivery"]["sent_at"].is_string());

    let token = emailed_token(&stub);
    let found = lookup(&app, &token).await;
    found.assert_status(200);
    assert_eq!(found.json["email"], ADA);
    let fields: BTreeSet<_> = found.json.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        fields,
        ["email", "expires_at", "password_min_length"]
            .map(str::to_owned)
            .into()
    );

    let res = accept(&app, &token, "ada").await;
    res.assert_status(201);
    assert_eq!(res.json["user"]["email"], ADA);
    assert_eq!(res.json["user"]["display_name"], "Ada L.");
    assert_eq!(
        res.json["user"]["is_admin"], false,
        "never an administrator"
    );
    assert_eq!(res.json["user"]["is_active"], true);
    let me = app
        .get("/api/v1/me")
        .session(&session_cookie(&res))
        .send()
        .await;
    me.assert_status(200);
    assert_eq!(me.json["username"], "ada");
    login(&app, "ada@example.org", NEW_PASSWORD)
        .await
        .assert_status(200);

    let shown = get(&app, &root, &id).await;
    assert_eq!(shown["state"], "accepted");
    let user_id = shown["accepted_user_id"].as_str().unwrap();
    assert_eq!(user_id, res.json["user"]["id"]);

    // The log says who joined, and how.
    let log = app
        .get("/api/v1/admin/audit?action=user.signup")
        .token(&root)
        .send()
        .await;
    let entry = &log.json["items"][0];
    assert_eq!(entry["summary"], "ada accepted an invitation");
    assert_eq!(entry["target_id"], user_id);
    assert_eq!(entry["data"]["invitation_id"], id);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_administrators_manage_invitations(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    let id = invited(&app, &root, ADA).await;
    let mia = app.user("mia").await;
    create(&app, &mia, "b@example.org").await.assert_status(403);
    for path in [PATH.to_owned(), format!("{PATH}/{id}")] {
        app.get(&path).send().await.assert_status(401);
        app.get(&path).token(&mia).send().await.assert_status(403);
    }
    for action in ["resend", "revoke"] {
        act(&app, &mia, &id, action).await.assert_status(403);
        let missing = uuid::Uuid::now_v7().to_string();
        act(&app, &root, &missing, action).await.assert_status(404);
    }
    let shown = get(&app, &root, &id).await;
    assert_eq!(shown["state"], "pending");
    assert_eq!(shown["invited_by"]["username"], "root");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn creating_validates_the_address_and_grants_nothing(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    for bad in ["", "ada", "x<ada@example.org>", "a,b@example.org"] {
        let res = create(&app, &root, bad).await;
        res.assert_status(422);
        assert!(res.json["errors"]["email"].is_array(), "{bad}");
    }
    app.post(PATH)
        .token(&root)
        .json(json!({ "email": ADA, "is_admin": true }))
        .send()
        .await
        .assert_status(422);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_invitation_that_could_not_work_is_refused_at_once(pool: PgPool) {
    let app = app_with(pool.clone(), |c| c.public_url = PUBLIC_URL.into());
    let root = app.admin("root").await;
    assert_conflict(&create(&app, &root, ADA).await, "email_not_configured");
    configure_sendgrid(&app, &root).await;
    let id = invited(&app, &root, ADA).await;

    patch_email(&app, &root, json!({ "enabled": false })).await;
    assert_conflict(
        &create(&app, &root, "b@example.org").await,
        "email_not_configured",
    );
    assert_conflict(
        &act(&app, &root, &id, "resend").await,
        "email_not_configured",
    );
    patch_email(&app, &root, json!({ "enabled": true })).await;

    // Settings of another key: no message could be sent either.
    sqlx::query("UPDATE email_settings SET id = gen_random_uuid()")
        .execute(app.db())
        .await
        .unwrap();
    let res = create(&app, &root, "b@example.org").await;
    assert_conflict(&res, "email_not_configured");
    assert!(
        res.text().contains("OXIDOCKET_SECRET_KEY"),
        "{}",
        res.text()
    );
    configure_sendgrid(&app, &root).await;

    // Whoever follows the link could not sign on.
    let sign_on = |on: bool| {
        app.patch("/api/v1/admin/auth-settings")
            .token(&root)
            .json(json!({ "local_login_enabled": on }))
    };
    sqlx::query("UPDATE auth_settings SET local_login_enabled = false")
        .execute(app.db())
        .await
        .unwrap();
    assert_conflict(
        &create(&app, &root, "b@example.org").await,
        "password_sign_on_disabled",
    );
    sign_on(true).send().await.assert_status(200);

    // Nobody else can open a link to this machine.
    for url in ["http://localhost:8080", "http://127.0.0.1", "oxi.example"] {
        let local = app_with(pool.clone(), |c| c.public_url = url.into());
        let res = create(&local, &root, "b@example.org").await;
        assert_conflict(&res, "public_url_not_reachable");
        assert!(res.text().contains("OXIDOCKET_PUBLIC_URL"), "{url}");
        assert_conflict(
            &act(&local, &root, &id, "resend").await,
            "public_url_not_reachable",
        );
    }
    invited(&app, &root, "b@example.org").await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn one_address_has_one_account_or_one_pending_invitation(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    let mia = app.user("mia").await;
    let res = create(&app, &root, "MIA@example.com").await;
    assert_conflict(&res, "email_in_use");
    assert!(res.text().contains(&mia.id.to_string()), "{}", res.text());

    let first = invited(&app, &root, ADA).await;
    let res = create(&app, &root, " ada@EXAMPLE.org ").await;
    assert_conflict(&res, "invitation_pending");
    assert!(res.text().contains(&first), "{}", res.text());

    // Resending revives an expired one ...
    expire(&app, &first).await;
    let res = act(&app, &root, &first, "resend").await;
    res.assert_status(200);
    assert_eq!(res.json["state"], "pending");
    // ... and a new one replaces it, once.
    expire(&app, &first).await;
    let (a, b) = tokio::join!(create(&app, &root, ADA), create(&app, &root, ADA));
    let mut statuses = [&a, &b].map(|r| r.status.as_u16());
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 409]);
    assert_eq!(get(&app, &root, &first).await["state"], "revoked");
    act(&app, &root, &first, "resend").await.assert_status(409);
    let second = if a.status == 201 { a } else { b };
    let second = second.json["id"].as_str().unwrap();
    act(&app, &root, second, "revoke").await.assert_status(200);
    let first = invited(&app, &root, ADA).await;

    // An account that took the address since.
    app.set_email(mia.id, Some(ADA)).await;
    assert_conflict(&act(&app, &root, &first, "resend").await, "email_in_use");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_invitations_of_one_address_give_one(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    let (a, b, c) = tokio::join!(
        create(&app, &root, ADA),
        create(&app, &root, ADA),
        create(&app, &root, ADA)
    );
    let mut statuses = [a, b, c].map(|r| r.status.as_u16());
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 409, 409]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_list_is_paged_and_filtered_by_state(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let (accepted, token) = delivered(&app, &root, &stub, "a@example.org").await;
    accept(&app, &token, "ada").await.assert_status(201);
    let expired = invited(&app, &root, "b@example.org").await;
    expire(&app, &expired).await;
    let revoked = invited(&app, &root, "c@example.org").await;
    act(&app, &root, &revoked, "revoke")
        .await
        .assert_status(200);
    let pending = invited(&app, &root, "d@example.org").await;

    let list = async |query: &str| {
        let res = app
            .get(&format!("{PATH}?{query}"))
            .token(&root)
            .send()
            .await;
        res.assert_status(200);
        let ids: Vec<String> = res.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_owned())
            .collect();
        (ids, res.json)
    };
    for (state, id) in [
        ("accepted", &accepted),
        ("expired", &expired),
        ("revoked", &revoked),
        ("pending", &pending),
    ] {
        let (ids, page) = list(&format!("state={state}")).await;
        assert_eq!(ids, [id.as_str()], "{state}");
        assert_eq!(page["items"][0]["state"], state);
        assert_eq!(page["total"], 1);
    }
    let (first, page) = list("limit=3").await;
    assert_eq!(first, [pending, revoked, expired], "newest first");
    assert_eq!(page["total"], 4);
    let cursor = page["next_cursor"].as_str().unwrap();
    let (rest, page) = list(&format!("limit=3&cursor={cursor}")).await;
    assert_eq!(rest, [accepted]);
    assert_eq!(page["next_cursor"], Value::Null);

    let bad = app
        .get(&format!("{PATH}?state=open"))
        .token(&root)
        .send()
        .await;
    bad.assert_status(422);
    assert!(bad.json["errors"]["state"].is_array(), "{}", bad.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_failed_send_is_visible_and_resending_fixes_it(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    stub.answer(
        403,
        json!({ "errors": [{ "message": "not a verified sender ada@example.org" }] }),
    );
    let id = invited(&app, &root, ADA).await;
    run_jobs(&app).await;
    let delivery = get(&app, &root, &id).await["delivery"].clone();
    assert_eq!(delivery["status"], "failed");
    let error = delivery["error"].as_str().unwrap();
    assert!(
        error.contains("has not verified the from address"),
        "{error}"
    );
    let old = emailed_token(&stub);

    stub.answer(202, json!({}));
    let res = act(&app, &root, &id, "resend").await;
    res.assert_status(200);
    assert_eq!(res.json["delivery"]["status"], "queued");
    assert_eq!(res.json["delivery"]["error"], Value::Null);
    run_jobs(&app).await;
    assert_eq!(get(&app, &root, &id).await["delivery"]["status"], "sent");

    // Each send has its own link, and only the newest one works.
    let new = emailed_token(&stub);
    assert_ne!(old, new);
    lookup(&app, &old).await.assert_status(404);
    lookup(&app, &new).await.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn throttling_is_retried_for_more_than_a_day(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    stub.answer(429, json!({}));
    let id = invited(&app, &root, ADA).await;
    run_jobs(&app).await;
    let delivery = get(&app, &root, &id).await["delivery"].clone();
    assert_eq!(delivery["status"], "retrying");
    assert_eq!(delivery["attempts"], 1);
    assert!(delivery["next_attempt_at"].is_string());
    assert!(delivery["error"].as_str().unwrap().contains("limiting"));

    // The last attempt but one still leaves another; run each one now.
    let mut waited = 0.0;
    loop {
        let (status, wait): (String, f64) =
            sqlx::query_as("SELECT status, extract(epoch FROM run_at - now())::float8 FROM jobs")
                .fetch_one(app.db())
                .await
                .unwrap();
        if status == "failed" {
            break;
        }
        waited += wait;
        sqlx::query("UPDATE jobs SET run_at = now()")
            .execute(app.db())
            .await
            .unwrap();
        run_jobs(&app).await;
    }
    let hours = waited / 3600.0;
    assert!((25.0..28.0).contains(&hours), "{hours} hours");
    assert_eq!(get(&app, &root, &id).await["delivery"]["status"], "failed");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nothing_is_sent_for_an_invitation_that_changed_meanwhile(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    // Revoked before the job ran.
    let id = invited(&app, &root, ADA).await;
    act(&app, &root, &id, "revoke").await.assert_status(200);
    run_jobs(&app).await;
    assert!(stub.received().is_empty());
    assert_eq!(get(&app, &root, &id).await["delivery"]["status"], "skipped");

    // Expired before the job ran.
    let id = invited(&app, &root, ADA).await;
    expire(&app, &id).await;
    run_jobs(&app).await;
    assert!(stub.received().is_empty());

    // Resent before the first job ran: one message, with the new link.
    let id = invited(&app, &root, ADA).await;
    act(&app, &root, &id, "resend").await.assert_status(200);
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 1);
    let token = emailed_token(&stub);
    accept(&app, &token, "ada").await.assert_status(201);

    // Accepted: running every job again (the jobs console can) sends nothing.
    sqlx::query("UPDATE jobs SET status = 'queued', run_at = now()")
        .execute(app.db())
        .await
        .unwrap();
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn finished_invitations_cannot_be_resent_or_revoked(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let (used, token) = delivered(&app, &root, &stub, ADA).await;
    accept(&app, &token, "ada").await.assert_status(201);
    let revoked = invited(&app, &root, "b@example.org").await;
    act(&app, &root, &revoked, "revoke")
        .await
        .assert_status(200);
    for (id, kind) in [
        (&used, "invitation_accepted"),
        (&revoked, "invitation_revoked"),
    ] {
        for action in ["resend", "revoke"] {
            assert_conflict(&act(&app, &root, id, action).await, kind);
        }
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_unusable_invitation_gets_the_same_answer(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let mia = app.user("mia").await;
    let (_, used) = delivered(&app, &root, &stub, "used@example.org").await;
    accept(&app, &used, "ada").await.assert_status(201);
    let (id, expired) = delivered(&app, &root, &stub, "expired@example.org").await;
    expire(&app, &id).await;
    let (id, revoked) = delivered(&app, &root, &stub, "revoked@example.org").await;
    act(&app, &root, &id, "revoke").await.assert_status(200);
    let (id, resent) = delivered(&app, &root, &stub, "resent@example.org").await;
    act(&app, &root, &id, "resend").await.assert_status(200);
    // Someone took the address while the invitation was open.
    let (_, taken) = delivered(&app, &root, &stub, "taken@example.org").await;
    app.set_email(mia.id, Some("Taken@example.org")).await;

    let unknown = lookup(&app, "nonsense").await;
    unknown.assert_status(404);
    let before = users(&app).await;
    for (what, token) in [
        ("used", used),
        ("expired", expired),
        ("revoked", revoked),
        ("resent", resent),
        ("taken", taken),
        ("unknown", "nonsense".into()),
        ("empty", String::new()),
    ] {
        // A name that is taken must not be reported to someone without a
        // usable invitation either.
        for res in [
            lookup(&app, &token).await,
            accept(&app, &token, "mia").await,
        ] {
            assert_eq!(res.status, unknown.status, "{what}");
            assert_eq!(res.json, unknown.json, "{what}");
            assert!(res.header("set-cookie").is_none(), "{what}");
        }
    }
    assert_eq!(users(&app).await, before);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn simultaneous_accepts_create_one_account(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    let before = users(&app).await;
    let (a, b, c) = tokio::join!(
        accept(&app, &token, "ada1"),
        accept(&app, &token, "ada2"),
        accept(&app, &token, "ada3")
    );
    let mut statuses = [a, b, c].map(|r| r.status.as_u16());
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 404, 404]);
    assert_eq!(users(&app).await, before + 1);
    assert_eq!(audit_count(&app, "user.signup").await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_sign_up_racing_for_the_address_leaves_one_account(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let (id, token) = delivered(&app, &root, &stub, ADA).await;
    // What a sign-up does, about to commit.
    let mut tx = app.db().begin().await.unwrap();
    account("squatter", ADA)
        .insert(&mut *tx, &app.state.config.secret_key)
        .await
        .unwrap();
    let (res, ()) = tokio::join!(accept(&app, &token, "ada"), async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    });
    // Not "the address is in use".
    res.assert_status(404);
    assert_eq!(res.json, lookup(&app, "nonsense").await.json);
    assert_eq!(users(&app).await, 2, "root and the squatter");
    assert_eq!(get(&app, &root, &id).await["state"], "pending");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_refused_form_leaves_the_invitation_usable(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let (id, token) = delivered(&app, &root, &stub, ADA).await;

    // Another site's form cannot send the header.
    let form = json!({ "token": token, "username": "ada", "password": NEW_PASSWORD });
    for (path, body) in [(LOOKUP, json!({ "token": token })), (ACCEPT, form)] {
        app.post(path).json(body).send().await.assert_status(403);
    }
    let res = accept(&app, &token, "ROOT").await;
    res.assert_status(422);
    assert_eq!(res.json["errors"]["username"], json!(["is already taken"]));
    let weak = json!({ "token": token, "username": "a", "password": "short" });
    let res = post_public(&app, ACCEPT, "198.51.100.1", weak).await;
    res.assert_status(422);
    assert!(res.json["errors"]["username"].is_array());
    assert!(res.json["errors"]["password"].is_array());
    // The address comes from the invitation, and rights from nobody.
    for extra in ["email", "is_admin"] {
        let mut body = json!({ "token": token, "username": "ada", "password": NEW_PASSWORD });
        body[extra] = json!("x@example.org");
        post_public(&app, ACCEPT, "198.51.100.1", body)
            .await
            .assert_status(422);
    }
    assert_eq!(get(&app, &root, &id).await["state"], "pending");
    // Without a display name it is the username, as at sign-up.
    let body = json!({ "token": token, "username": "ada", "password": NEW_PASSWORD });
    let res = post_public(&app, ACCEPT, "198.51.100.1", body).await;
    res.assert_status(201);
    assert_eq!(res.json["user"]["display_name"], "ada");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn guesses_are_rate_limited_but_a_whole_office_can_accept(pool: PgPool) {
    let (app, root) = bare(pool, |c| {
        c.login_limits.per_ip = c.login_limits.per_user + 2;
    })
    .await;
    let stub = EmailStub::start(&app).await;
    let limits = app.state.config.login_limits;
    let office = "203.0.113.7";
    for n in 0..=limits.per_ip {
        let (_, token) = delivered(&app, &root, &stub, &format!("p{n}@example.org")).await;
        accept_from(&app, office, &token, &format!("person{n}"))
            .await
            .assert_status(201);
    }

    // Trying names against one invitation.
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    for _ in 0..limits.per_user {
        accept_from(&app, office, &token, "root")
            .await
            .assert_status(422);
    }
    accept_from(&app, office, &token, "ada")
        .await
        .assert_status(429);

    // Trying tokens, through either endpoint.
    let attacker = "203.0.113.8";
    for n in 0..limits.per_ip {
        let body = json!({ "token": format!("guess-{n}") });
        post_public(&app, LOOKUP, attacker, body)
            .await
            .assert_status(404);
    }
    let body = json!({ "token": "one-more" });
    post_public(&app, LOOKUP, attacker, body)
        .await
        .assert_status(429);
    accept_from(&app, attacker, "one-more", "eve")
        .await
        .assert_status(429);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn accepting_works_with_sign_up_off_and_waits_for_maintenance(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let maintenance = |on: bool| {
        app.patch("/api/v1/admin/settings")
            .token(&root)
            .json(json!({ "signup": { "mode": "off" }, "maintenance": { "enabled": on } }))
    };
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    maintenance(true).send().await.assert_status(200);
    // The page can say what is going on; the account has to wait.
    lookup(&app, &token).await.assert_status(200);
    let res = accept(&app, &token, "ada").await;
    res.assert_status(503);
    assert_eq!(res.json["type"], "maintenance");
    maintenance(false).send().await.assert_status(200);
    accept(&app, &token, "ada").await.assert_status(201);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn without_password_sign_on_no_account_is_created(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let (id, token) = delivered(&app, &root, &stub, ADA).await;
    sqlx::query("UPDATE auth_settings SET local_login_enabled = false")
        .execute(app.db())
        .await
        .unwrap();
    let before = users(&app).await;
    for res in [
        lookup(&app, &token).await,
        accept(&app, &token, "ada").await,
    ] {
        res.assert_status(403);
        assert!(res.text().contains("single sign-on"), "{}", res.text());
    }
    assert_eq!(users(&app).await, before);
    assert_eq!(get(&app, &root, &id).await["state"], "pending");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_message_escapes_the_name_an_administrator_chose(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let name = r#"<img src=x onerror="a()"> & 'Co'"#;
    app.patch("/api/v1/admin/settings")
        .token(&root)
        .json(json!({ "instance_name": name }))
        .send()
        .await
        .assert_status(200);
    invited(&app, &root, ADA).await;
    run_jobs(&app).await;
    let (text, html) = text_and_html(&stub);
    assert!(text.contains(name), "{text}");
    assert!(!html.contains("<img"), "{html}");
    assert!(html.contains("&lt;img src=x"), "{html}");
    let subject = stub.last().body["subject"].as_str().unwrap().to_owned();
    assert!(subject.contains(name), "{subject}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_revocation_and_an_accept_cannot_both_win(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    let before = users(&app).await;
    // The revocation is about to commit when the accept has checked the token.
    let (id, token) = delivered(&app, &root, &stub, ADA).await;
    let change = async |sql: &'static str, id: &str| {
        let mut tx = app.db().begin().await.unwrap();
        sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
        tx
    };
    let tx = change(
        "UPDATE invitations SET revoked_at = now() WHERE id = $1::uuid",
        &id,
    )
    .await;
    let (res, ()) = tokio::join!(accept(&app, &token, "ada"), async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    });
    res.assert_status(404);
    assert_eq!(users(&app).await, before);

    // The other way around.
    let id = invited(&app, &root, ADA).await;
    let tx = change(
        "UPDATE invitations SET accepted_at = now() WHERE id = $1::uuid",
        &id,
    )
    .await;
    let (res, ()) = tokio::join!(act(&app, &root, &id, "revoke"), async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    });
    assert_conflict(&res, "invitation_accepted");
    assert_eq!(get(&app, &root, &id).await["state"], "accepted");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_address_that_joins_while_it_is_invited_again_is_refused(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    let id = invited(&app, &root, ADA).await;
    // What an accept does, about to commit.
    let mut tx = app.db().begin().await.unwrap();
    sqlx::query("UPDATE invitations SET accepted_at = now() WHERE id = $1::uuid")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
    account("ada", ADA)
        .insert(&mut *tx, &app.state.config.secret_key)
        .await
        .unwrap();
    let again = app
        .post("/api/v1/admin/invitations")
        .token(&root)
        .json(json!({ "email": ADA }));
    let (res, ()) = tokio::join!(again.send(), async {
        app.someone_waits_for_a_lock().await;
        tx.commit().await.unwrap();
    });
    assert_conflict(&res, "email_in_use");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_cancelled_send_is_shown_as_failed(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    let id = invited(&app, &root, ADA).await;
    let job: uuid::Uuid = sqlx::query_scalar("SELECT id FROM jobs")
        .fetch_one(app.db())
        .await
        .unwrap();
    app.post(&format!("/api/v1/admin/jobs/{job}/cancel"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    let delivery = get(&app, &root, &id).await["delivery"].clone();
    assert_eq!(delivery["status"], "failed");
    assert!(delivery["error"].as_str().unwrap().contains("cancelled"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn erasing_an_address_deletes_its_invitations(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    // One accepted (the account has another address since), one revoked and
    // one pending, whose email is still queued.
    let (accepted, token) = delivered(&app, &root, &stub, ADA).await;
    let account = accept(&app, &token, "ada").await;
    let account = account.json["user"]["id"].as_str().unwrap().parse();
    app.set_email(account.unwrap(), Some("new@example.org"))
        .await;
    let revoked = invited(&app, &root, ADA).await;
    act(&app, &root, &revoked, "revoke")
        .await
        .assert_status(200);
    let pending = invited(&app, &root, ADA).await;
    let other = invited(&app, &root, "b@example.org").await;

    let found = pi(&app, &root, "find", "ada@EXAMPLE.org").await;
    assert_eq!(found["invitations"], 3, "{found}");
    assert_eq!(found["count"], 0, "none in free text");
    let erased = pi(&app, &root, "erase", " ada@EXAMPLE.org ").await;
    assert_eq!(erased["invitations"], 3, "{erased}");
    assert_eq!(erased["erased"], 0);
    for id in [&accepted, &revoked, &pending] {
        let res = app.get(&format!("{PATH}/{id}")).token(&root).send().await;
        res.assert_status(404);
    }
    get(&app, &root, &other).await;
    let again = pi(&app, &root, "erase", ADA).await;
    assert_eq!(again["invitations"], 0);

    // The log has the counts, never the address.
    let log: Vec<(String, Value)> = sqlx::query_as(
        "SELECT action, data FROM audit_log WHERE action LIKE 'pi.%' ORDER BY action, id",
    )
    .fetch_all(app.db())
    .await
    .unwrap();
    let counts: BTreeSet<(&str, i64)> = log
        .iter()
        .map(|(action, data)| (action.as_str(), data["invitations"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        counts,
        [("pi.erase", 0), ("pi.erase", 3), ("pi.find", 3)].into()
    );
    assert!(log.iter().all(|(_, data)| !data.to_string().contains('@')));

    // The queued email of the deleted one is not sent.
    let sent = stub.received().len();
    run_jobs(&app).await;
    assert_eq!(stub.received().len(), sent + 1, "only the other one");
    assert_eq!(unfinished_jobs(&app).await, 0);

    // An address that is never recognized in free text.
    invited(&app, &root, "sales&co@example.org").await;
    let erased = pi(&app, &root, "erase", "Sales&Co@example.org").await;
    assert_eq!(erased["invitations"], 1);
}

async fn unfinished_jobs(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM jobs WHERE status <> 'succeeded'")
        .fetch_one(app.db())
        .await
        .unwrap()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_send_that_is_running_survives_the_erasure(pool: PgPool) {
    let (app, root, provider) = hanging(pool).await;
    invited(&app, &root, ADA).await;
    let (ran, ()) = tokio::join!(jobs::run_once(&app.state, "test"), async {
        let (connection, _) = provider.accept().await.unwrap();
        let erased = pi(&app, &root, "erase", ADA).await;
        assert_eq!(erased["invitations"], 1);
        drop(connection);
    });
    assert!(ran.unwrap());
    // The send failed; the next attempt finds nothing to send.
    assert_eq!(unfinished_jobs(&app).await, 1);
    sqlx::query("UPDATE jobs SET run_at = now()")
        .execute(app.db())
        .await
        .unwrap();
    run_jobs(&app).await;
    let result: Value = sqlx::query_scalar("SELECT result FROM jobs WHERE status = 'succeeded'")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(result, json!({ "sent": false }));
}

/// The provider may have accepted what it read, so the person could get every
/// repetition.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_provider_that_hangs_up_gets_few_copies(pool: PgPool) {
    let (app, root) = bare(pool, |_| ()).await;
    let read = start_hanging_up(&app).await;
    let id = invited(&app, &root, ADA).await;
    // More rounds than the job has attempts.
    for _ in 0..40 {
        sqlx::query("UPDATE jobs SET run_at = now()")
            .execute(app.db())
            .await
            .unwrap();
        run_jobs(&app).await;
    }
    assert_eq!(read.load(Ordering::SeqCst), 3);
    let delivery = get(&app, &root, &id).await["delivery"].clone();
    assert_eq!(delivery["status"], "failed");
    let error = delivery["error"].as_str().unwrap();
    assert!(error.contains("may have been sent"), "{error}");
}

/// The limit is for messages that may have arrived. One that the provider
/// refused for now did not.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_unanswered_sends_count_towards_the_limit(pool: PgPool) {
    let (app, root) = bare(pool, |_| ()).await;
    let read = start_hanging_up(&app).await;
    invited(&app, &root, ADA).await;
    // As after four sends that were throttled.
    sqlx::query("UPDATE jobs SET attempts = 4")
        .execute(app.db())
        .await
        .unwrap();
    for (sends, status) in [(1, "queued"), (2, "queued"), (3, "failed"), (3, "failed")] {
        run_jobs(&app).await;
        assert_eq!(read.load(Ordering::SeqCst), sends);
        let all: Vec<String> = sqlx::query_scalar("SELECT status FROM jobs")
            .fetch_all(app.db())
            .await
            .unwrap();
        assert_eq!(all, [status], "after {sends} sends");
        sqlx::query("UPDATE jobs SET run_at = now()")
            .execute(app.db())
            .await
            .unwrap();
    }

    // An administrator who starts one again gets as many tries as before.
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM jobs")
        .fetch_one(app.db())
        .await
        .unwrap();
    app.post(&format!("/api/v1/admin/jobs/{id}/retry"))
        .token(&root)
        .send()
        .await
        .assert_status(200);
    run_jobs(&app).await;
    let job = jobs::get(app.db(), id).await.unwrap().unwrap();
    assert_eq!(job.status, "queued");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_provider_that_hangs_does_not_hold_up_other_jobs(pool: PgPool) {
    let (app, root, provider) = hanging(pool).await;
    for n in 0..6 {
        invited(&app, &root, &format!("p{n}@example.org")).await;
    }
    let mut state = app.state.clone();
    let mut registry = job_registry();
    registry.register("unrelated", |_, _| async { Ok(json!({})) });
    state.jobs = Arc::new(registry);
    let workers = jobs::spawn_workers(&state, 2);
    let _held = provider.accept().await.unwrap();
    let job = jobs::enqueue(app.db(), "unrelated", json!({}), None)
        .await
        .unwrap();
    // Each send times out after 10 s, so three rounds of two would take 30.
    let done = async {
        while jobs::get(app.db(), job).await.unwrap().unwrap().status != "succeeded" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let done = timeout(Duration::from_secs(15), done).await;
    workers.iter().for_each(tokio::task::JoinHandle::abort);
    done.expect("another worker is free");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn finished_invitations_are_deleted_after_90_days(pool: PgPool) {
    let (app, root, _stub) = setup(pool).await;
    // The days since each ended, and how.
    for (n, (days, column)) in [
        (91, "accepted_at"),
        (91, "revoked_at"),
        (91, "expires_at"),
        (89, "accepted_at"),
        (89, "revoked_at"),
        (89, "expires_at"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = invited(&app, &root, &format!("p{n}@example.org")).await;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE invitations SET {column} = now() - make_interval(days => $2)
              WHERE id = $1::uuid"
        )))
        .bind(id)
        .bind(days)
        .execute(app.db())
        .await
        .unwrap();
    }
    invited(&app, &root, ADA).await;
    let left = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM invitations")
            .fetch_one(app.db())
            .await
            .unwrap()
    };
    assert_eq!(left().await, 7);
    let period = Duration::from_millis(50);
    let housekeeping = bootstrap::spawn_housekeeping_every(app.state.clone(), period);
    let pruned = async {
        while left().await == 7 {
            tokio::time::sleep(period).await;
        }
    };
    timeout(Duration::from_secs(20), pruned).await.unwrap();
    tokio::time::sleep(period * 4).await;
    housekeeping.abort();
    assert_eq!(left().await, 4);
}

/// A personal space has the name: said like that of an account, and the
/// invitation still works.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_name_of_a_space_is_taken(pool: PgPool) {
    let (app, root, stub) = setup(pool).await;
    app.post("/api/v1/me/space")
        .token(&root)
        .json(json!({ "name": "ada" }))
        .send()
        .await
        .assert_status(201);
    let (_, token) = delivered(&app, &root, &stub, ADA).await;
    let refused = accept(&app, &token, "Ada").await;
    refused.assert_status(422);
    assert_eq!(refused.json, accept(&app, &token, "root").await.json);
    assert!(accept(&app, &token, "ada2").await.status.is_success());
}
