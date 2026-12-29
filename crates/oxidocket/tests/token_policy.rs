// SPDX-License-Identifier: MPL-2.0

//! The maximum API token lifetime: the setting, creating and updating tokens
//! under it, what changing it does to existing tokens, and imports.
#![allow(clippy::unwrap_used)]

mod common;
mod portability_support;
mod work_support;

use chrono::{DateTime, TimeDelta, Utc};
use common::{TestApp, TestResponse, TestUser, app_with_key, own_pool};
use oxidocket::coord::events::Event;
use oxidocket::{
    admin::settings::{self, Lock},
    auth::token_policy::{self, Existing},
    config::Config,
};
use portability_support::{
    apply_import, drop_instance, export, fresh_instance, rehash, repack, unpack, upload,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::broadcast::Receiver;
use uuid::Uuid;
use work_support::{listen, open};

const SETTINGS: &str = "/api/v1/admin/settings";
const TOKENS: &str = "/api/v1/me/tokens";
const PREVIEW: &str = "/api/v1/admin/token-policy/preview";

/// An administrator and their browser session (which no token policy ends).
async fn admin(app: &TestApp) -> (TestUser, String) {
    let root = app.admin("root").await;
    let cookie = app.session(&root).await;
    (root, cookie)
}

async fn patch(app: &TestApp, cookie: &str, path: &str, body: Value) -> TestResponse {
    app.patch(path).session(cookie).json(body).send().await
}

/// Set the maximum without touching any token.
async fn set_maximum(app: &TestApp, cookie: &str, days: u32) {
    let body = json!({ "max_token_lifetime_days": days, "existing_tokens": { "action": "keep" } });
    patch(app, cookie, SETTINGS, body).await.assert_status(200);
}

async fn create(app: &TestApp, cookie: &str, expires_at: Value) -> TestResponse {
    app.post(TOKENS)
        .session(cookie)
        .json(json!({ "name": "ci", "scopes": ["read"], "expires_at": expires_at }))
        .send()
        .await
}

fn time(v: &Value) -> DateTime<Utc> {
    v.as_str().expect("a time").parse().expect("RFC 3339")
}

/// A token made `age` days ago that expires in `left` days (`None`: never).
async fn token(app: &TestApp, user: &TestUser, age: i32, left: Option<i32>) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes, created_at, expires_at)
         VALUES ($1, $2, 'old', $3, 'odk_x', '{read}', now() - make_interval(hours => $4 * 24),
                 now() + make_interval(hours => $5 * 24))",
    )
    .bind(id)
    .bind(user.id)
    .bind(id.as_bytes().as_slice())
    .bind(age)
    .bind(left)
    .execute(app.db())
    .await
    .unwrap();
    id
}

async fn times(app: &TestApp, id: Uuid) -> (DateTime<Utc>, Option<DateTime<Utc>>) {
    sqlx::query_as("SELECT created_at, expires_at FROM api_tokens WHERE id = $1")
        .bind(id)
        .fetch_one(app.db())
        .await
        .unwrap()
}

async fn expiry(app: &TestApp, id: Uuid) -> Option<DateTime<Utc>> {
    times(app, id).await.1
}

/// By the database's clock, as when signing on: the host's can differ.
async fn expired(app: &TestApp, id: Uuid) -> bool {
    let now = token_policy::clock(app.db()).await.unwrap();
    expiry(app, id).await.is_some_and(|t| t <= now)
}

async fn audits(app: &TestApp, action: &str) -> Vec<Value> {
    sqlx::query_scalar("SELECT data FROM audit_log WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(app.db())
        .await
        .unwrap()
}

#[track_caller]
fn assert_invalid(res: &TestResponse, field: &str, says: &str) {
    res.assert_status(422);
    let fields: Vec<_> = res.json["errors"].as_object().unwrap().keys().collect();
    assert_eq!(fields, [field], "{}", res.text());
    let message = res.json["errors"][field][0].as_str().unwrap();
    assert!(message.contains(says), "{says:?} in {message:?}");
}

fn near(a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    (a - b).abs() < TimeDelta::minutes(1)
}

// ---------------------------------------------------------------------------
// The setting and reading it
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_maximum_is_off_by_default_and_takes_three_values(pool: PgPool) {
    let app = TestApp::new(pool);
    let (root, cookie) = admin(&app).await;
    let mia = app.user("mia").await;
    let policy = async || {
        let res = app.get("/api/v1/me/token-policy").token(&mia).send().await;
        res.assert_status(200);
        res.json
    };
    assert_eq!(policy().await, json!({ "max_lifetime_days": null }));
    app.get("/api/v1/me/token-policy")
        .send()
        .await
        .assert_status(401);
    // No maximum: a token may live forever, or for any time.
    let mine = app.session(&mia).await;
    let res = create(&app, &mine, Value::Null).await;
    res.assert_status(201);
    assert_eq!(res.json["expires_at"], Value::Null);
    create(&app, &mine, json!("2999-01-01T00:00:00Z"))
        .await
        .assert_status(201);

    for bad in [json!(0), json!(31), json!(-90), json!("90"), json!(30.5)] {
        let body = json!({ "max_token_lifetime_days": bad,
                           "existing_tokens": { "action": "keep" } });
        let res = patch(&app, &cookie, SETTINGS, body).await;
        assert_invalid(&res, "max_token_lifetime_days", "must be");
    }
    for days in [365, 90, 30] {
        set_maximum(&app, &cookie, days).await;
        assert_eq!(policy().await, json!({ "max_lifetime_days": days }));
    }
    let shown = app.get(SETTINGS).token(&root).send().await;
    assert_eq!(shown.json["max_token_lifetime_days"], 30);
    // Only people signed on need it.
    let public = app.get("/api/v1/instance").send().await;
    assert!(!public.text().contains("lifetime"), "{}", public.text());
}

// ---------------------------------------------------------------------------
// Creating
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn new_tokens_expire_within_the_maximum(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, root) = admin(&app).await;
    set_maximum(&app, &root, 90).await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    let max = TimeDelta::days(90);

    assert_invalid(
        &create(&app, &cookie, Value::Null).await,
        "expires_at",
        "90 days",
    );
    // A key for `/mcp` only is a token like any other.
    let res = app
        .post(TOKENS)
        .session(&cookie)
        .json(json!({ "name": "agent", "mcp_grants": ["issues.read"] }))
        .send()
        .await;
    assert_invalid(&res, "expires_at", "90 days");
    // Reported together with what else is wrong.
    let res = app
        .post(TOKENS)
        .session(&cookie)
        .json(json!({ "name": "", "scopes": ["read"] }))
        .send()
        .await;
    res.assert_status(422);
    assert!(res.json["errors"]["name"].is_array() && res.json["errors"]["expires_at"].is_array());

    // "Now + 90 days" by a clock that is a little ahead.
    let res = create(
        &app,
        &cookie,
        json!(Utc::now() + max + TimeDelta::minutes(4)),
    )
    .await;
    res.assert_status(201);
    assert_eq!(
        time(&res.json["expires_at"]),
        time(&res.json["created_at"]) + max,
        "stored as exactly the maximum"
    );
    let logged = audits(&app, "token.create").await.pop().unwrap();
    assert_eq!(time(&logged["expires_at"]), time(&res.json["expires_at"]));

    let late = json!(Utc::now() + max + TimeDelta::minutes(6));
    assert_invalid(&create(&app, &cookie, late).await, "expires_at", "90 days");
    let past = json!(Utc::now() - TimeDelta::minutes(1));
    assert_invalid(&create(&app, &cookie, past).await, "expires_at", "future");

    let soon = Utc::now() + TimeDelta::days(5);
    let res = create(&app, &cookie, json!(soon)).await;
    res.assert_status(201);
    assert!(near(time(&res.json["expires_at"]), soon));
}

// ---------------------------------------------------------------------------
// Updating
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_owner_changes_when_a_token_expires(pool: PgPool) {
    let app = TestApp::new(pool);
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    let id = token(&app, &mia, 10, None).await;
    let path = format!("{TOKENS}/{id}");
    let soon = Utc::now() + TimeDelta::days(20);

    let res = patch(&app, &cookie, &path, json!({ "expires_at": soon })).await;
    res.assert_status(200);
    assert_eq!(res.json["id"], json!(id));
    assert_eq!(res.json["name"], "old");
    assert!(res.json.get("token").is_none());
    assert!(near(time(&res.json["expires_at"]), soon));
    let stored = expiry(&app, id).await.unwrap();
    let logged = audits(&app, "token.update").await;
    assert_eq!(logged.len(), 1);
    let change = &logged[0]["changes"]["expires_at"];
    assert_eq!(change["before"], Value::Null);
    assert_eq!(time(&change["after"]), stored);

    // Nothing changed: nothing recorded.
    for same in [json!({}), json!({ "expires_at": stored })] {
        patch(&app, &cookie, &path, same).await.assert_status(200);
    }
    assert_eq!(audits(&app, "token.update").await.len(), 1);

    let now = token_policy::clock(app.db()).await.unwrap();
    let past = json!({ "expires_at": now });
    let res = patch(&app, &cookie, &path, past).await;
    assert_invalid(&res, "expires_at", "future");
    let res = patch(&app, &cookie, &path, json!({ "name": "new" })).await;
    res.assert_status(422);

    // Without a maximum, null means "never".
    let res = patch(&app, &cookie, &path, json!({ "expires_at": null })).await;
    res.assert_status(200);
    assert_eq!(res.json["expires_at"], Value::Null);
    let log = app
        .get("/api/v1/admin/audit?action=token.update")
        .token(&app.admin("root").await)
        .send()
        .await;
    assert_eq!(
        log.json["items"][0]["summary"],
        "mia changed when the API token “old” expires"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_the_owner_in_a_browser_updates_a_live_token(pool: PgPool) {
    let app = TestApp::new(pool);
    let mia = app.user("mia").await;
    let (_, root) = admin(&app).await;
    let cookie = app.session(&mia).await;
    let id = token(&app, &mia, 10, Some(10)).await;
    let path = format!("{TOKENS}/{id}");
    let before = expiry(&app, id).await;
    let body = json!({ "expires_at": Utc::now() + TimeDelta::days(20) });

    let send =
        async |req: common::RequestBuilder<'_>| req.json(body.clone()).send().await.status.as_u16();
    assert_eq!(send(app.patch(&path)).await, 401);
    assert_eq!(send(app.patch(&path).token(&mia)).await, 403);
    assert_eq!(
        send(app.patch(&path).session_without_csrf(&cookie)).await,
        403
    );
    assert_eq!(send(app.patch(&path).session(&root)).await, 404);
    let unknown = format!("{TOKENS}/{}", Uuid::now_v7());
    assert_eq!(send(app.patch(&unknown).session(&cookie)).await, 404);
    assert_eq!(expiry(&app, id).await, before);

    // Expired: it stays that way.
    let expired = token(&app, &mia, 10, Some(-1)).await;
    let was = expiry(&app, expired).await;
    let res = patch(&app, &cookie, &format!("{TOKENS}/{expired}"), body.clone()).await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "token_expired");
    assert_eq!(expiry(&app, expired).await, was);

    app.delete(&path)
        .session(&cookie)
        .send()
        .await
        .assert_status(204);
    patch(&app, &cookie, &path, body).await.assert_status(404);
}

/// An expired token stays in both lists until someone revokes it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn expired_tokens_are_listed_and_revoked_ones_are_not(pool: PgPool) {
    let app = TestApp::new(pool);
    let mia = app.user("mia").await;
    let (_, root) = admin(&app).await;
    let cookie = app.session(&mia).await;
    no_tokens(&app).await;
    let live = token(&app, &mia, 10, Some(10)).await;
    let expired = token(&app, &mia, 10, Some(-1)).await;
    let gone = token(&app, &mia, 10, Some(10)).await;
    let as_admin = format!("/api/v1/admin/users/{}/tokens", mia.id);
    let assert_listed = async |wanted: &[Uuid]| {
        for (path, cookie) in [(TOKENS, &cookie), (as_admin.as_str(), &root)] {
            let res = app.get(path).session(cookie).send().await;
            res.assert_status(200);
            let items = res.json["items"].as_array().unwrap();
            let ids: Vec<_> = items.iter().map(|t| t["id"].clone()).collect();
            assert_eq!(json!(ids), json!(wanted), "{path}");
        }
    };
    let revoke = async |path: String, cookie: &str| {
        let res = app.delete(&path).session(cookie).send().await;
        res.assert_status(204);
    };

    revoke(format!("{TOKENS}/{gone}"), &cookie).await;
    assert_listed(&[expired, live]).await;
    revoke(format!("{as_admin}/{expired}"), &root).await;
    assert_listed(&[live]).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_update_is_measured_from_the_creation(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, root) = admin(&app).await;
    set_maximum(&app, &root, 90).await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    let set = async |id: Uuid, to: Value| {
        let path = format!("{TOKENS}/{id}");
        patch(&app, &cookie, &path, json!({ "expires_at": to })).await
    };

    let id = token(&app, &mia, 60, Some(5)).await;
    let limit = times(&app, id).await.0 + TimeDelta::days(90);
    let tolerance = TimeDelta::minutes(5);
    // The exact limit, and up to 5 minutes more, give the limit.
    for to in [limit, limit + TimeDelta::microseconds(1), limit + tolerance] {
        set(id, json!(to)).await.assert_status(200);
        assert_eq!(expiry(&app, id).await, Some(limit), "{to}");
    }
    let res = set(id, json!(limit + tolerance + TimeDelta::microseconds(1))).await;
    assert_invalid(&res, "expires_at", "90 days");
    // 90 days from now would be a renewal.
    let res = set(id, json!(Utc::now() + TimeDelta::days(90))).await;
    assert_invalid(&res, "expires_at", "90 days");
    assert_invalid(&set(id, Value::Null).await, "expires_at", "90 days");
    assert_eq!(expiry(&app, id).await, Some(limit));

    // Kept over the limit: shorter is fine, longer is not.
    let kept = token(&app, &mia, 200, Some(100)).await;
    let current = expiry(&app, kept).await.unwrap();
    let res = set(kept, json!(current + TimeDelta::seconds(1))).await;
    assert_invalid(&res, "expires_at", "90 days");
    let shorter = current - TimeDelta::days(50);
    set(kept, json!(shorter)).await.assert_status(200);
    assert_eq!(expiry(&app, kept).await, Some(shorter));
    set(kept, json!(current)).await.assert_status(422);
    // One that never expired: any date is shorter.
    let forever = token(&app, &mia, 200, None).await;
    set(forever, json!(current)).await.assert_status(200);
}

/// The limit of a kept token passed a moment ago: the tolerance must not
/// store that moment, which would end the token.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_tolerance_never_expires_a_token(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, root) = admin(&app).await;
    set_maximum(&app, &root, 30).await;
    let mia = app.user("mia").await;
    let id = token(&app, &mia, 30, Some(10)).await;
    let to = times(&app, id).await.0 + TimeDelta::days(30) + TimeDelta::minutes(4);
    let cookie = app.session(&mia).await;
    let path = format!("{TOKENS}/{id}");
    patch(&app, &cookie, &path, json!({ "expires_at": to }))
        .await
        .assert_status(200);
    assert_eq!(expiry(&app, id).await, Some(to));
}

// ---------------------------------------------------------------------------
// Changing the maximum
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn tightening_needs_a_decision_about_existing_tokens(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, cookie) = admin(&app).await;
    let set = async |body: Value| patch(&app, &cookie, SETTINGS, body).await;
    let only = |days: Value| json!({ "max_token_lifetime_days": days });

    assert_invalid(&set(only(json!(90))).await, "existing_tokens", "expire_now");
    let shown = app.get(SETTINGS).session(&cookie).send().await;
    assert_eq!(shown.json["max_token_lifetime_days"], Value::Null);
    assert_eq!(shown.json["version"], 0);

    set_maximum(&app, &cookie, 90).await;
    assert_invalid(&set(only(json!(30))).await, "existing_tokens", "expire_now");
    // The same or a looser maximum needs none.
    set(only(json!(90))).await.assert_status(200);
    set(only(json!(365))).await.assert_status(200);
    set(only(Value::Null)).await.assert_status(200);

    // An action needs a maximum.
    let keep = json!({ "action": "keep" });
    let res = set(json!({ "existing_tokens": keep })).await;
    assert_invalid(&res, "existing_tokens", "maximum");
    set_maximum(&app, &cookie, 90).await;
    let res = set(json!({ "max_token_lifetime_days": null, "existing_tokens": keep })).await;
    assert_invalid(&res, "existing_tokens", "maximum");

    for (bad, field) in [
        (json!("keep"), "existing_tokens"),
        (json!({}), "existing_tokens.action"),
        (json!({ "action": "delete" }), "existing_tokens.action"),
        (json!({ "action": "grace" }), "existing_tokens.days"),
        (
            json!({ "action": "grace", "days": 0 }),
            "existing_tokens.days",
        ),
        (
            json!({ "action": "grace", "days": 366 }),
            "existing_tokens.days",
        ),
        (
            json!({ "action": "grace", "days": "9" }),
            "existing_tokens.days",
        ),
        (
            json!({ "action": "keep", "days": 9 }),
            "existing_tokens.days",
        ),
        (
            json!({ "action": "keep", "when": 1 }),
            "existing_tokens.when",
        ),
    ] {
        let res = set(json!({ "max_token_lifetime_days": 30, "existing_tokens": bad })).await;
        assert_invalid(&res, field, "");
    }
    // Together with other mistakes.
    let res = set(json!({ "instance_name": "", "existing_tokens": {} })).await;
    let fields: Vec<_> = res.json["errors"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["existing_tokens.action", "instance_name"]);

    // Never part of the stored document.
    let doc: Value = sqlx::query_scalar("SELECT settings FROM instance_settings")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert!(doc.get("existing_tokens").is_none(), "{doc}");
}

/// Tokens of every kind for a maximum of 90 days, with their expiry before.
struct Mix {
    /// Never expires, made 200 days ago.
    forever: Uuid,
    /// Never expires, made 10 days ago: 80 days of its time are left.
    young: Uuid,
    /// 300 days left, made 200 days ago.
    long: Uuid,
    /// Over the limit, but only 3 days are left.
    ending: Uuid,
    /// Within the limit, expired or revoked.
    untouched: Vec<(Uuid, Option<DateTime<Utc>>)>,
}

async fn mix(app: &TestApp, user: &TestUser) -> Mix {
    let exact = token(app, user, 10, Some(80)).await;
    let short = token(app, user, 0, Some(5)).await;
    let expired = token(app, user, 300, Some(-1)).await;
    let revoked = token(app, user, 300, None).await;
    sqlx::query("UPDATE api_tokens SET revoked_at = now() WHERE id = $1")
        .bind(revoked)
        .execute(app.db())
        .await
        .unwrap();
    let mut untouched = Vec::new();
    for id in [exact, short, expired, revoked] {
        untouched.push((id, expiry(app, id).await));
    }
    Mix {
        forever: token(app, user, 200, None).await,
        young: token(app, user, 10, None).await,
        long: token(app, user, 200, Some(300)).await,
        ending: token(app, user, 200, Some(3)).await,
        untouched,
    }
}

impl Mix {
    async fn assert_others_untouched(&self, app: &TestApp) {
        for (id, before) in &self.untouched {
            assert_eq!(expiry(app, *id).await, *before);
        }
    }
}

/// Drop the harness's own tokens, so counts are about the test's.
async fn no_tokens(app: &TestApp) {
    sqlx::query("DELETE FROM api_tokens")
        .execute(app.db())
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn expire_now_ends_every_token_over_the_limit(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, cookie) = admin(&app).await;
    let (mia, bob) = (app.user("mia").await, app.user("bob").await);
    no_tokens(&app).await;
    let mix = mix(&app, &mia).await;
    let agent = app.mcp_key(&bob, &["issues.read"]).await;

    let body = json!({ "max_token_lifetime_days": 90,
                       "existing_tokens": { "action": "expire_now" } });
    let res = patch(&app, &cookie, SETTINGS, body).await;
    res.assert_status(200);
    assert_eq!(res.json["max_token_lifetime_days"], 90);
    assert_eq!(res.json["tokens_changed"], 5);
    for id in [mix.forever, mix.young, mix.long, mix.ending] {
        assert!(near(expiry(&app, id).await.unwrap(), Utc::now()));
    }
    mix.assert_others_untouched(&app).await;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    let res = app.post("/mcp").token(&agent).json(ping).send().await;
    res.assert_status(401);

    let logged = audits(&app, "instance.settings_update").await;
    assert_eq!(logged.len(), 1);
    assert_eq!(
        logged[0]["changes"]["max_token_lifetime_days"],
        json!({ "before": null, "after": 90 })
    );
    assert_eq!(
        logged[0]["existing_tokens"],
        json!({ "action": "expire_now", "tokens_changed": 5 })
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_grace_period_only_ever_shortens(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, cookie) = admin(&app).await;
    let mia = app.user("mia").await;
    no_tokens(&app).await;
    let mix = mix(&app, &mia).await;
    let ending = expiry(&app, mix.ending).await;

    let body = json!({ "max_token_lifetime_days": 90,
                       "existing_tokens": { "action": "grace", "days": 14 } });
    let res = patch(&app, &cookie, SETTINGS, body).await;
    res.assert_status(200);
    assert_eq!(res.json["tokens_changed"], 3);
    let grace = Utc::now() + TimeDelta::days(14);
    for id in [mix.forever, mix.long] {
        assert!(near(expiry(&app, id).await.unwrap(), grace));
    }
    // Its own maximum is later than the grace period.
    let (created, expires) = times(&app, mix.young).await;
    assert_eq!(expires, Some(created + TimeDelta::days(90)));
    assert_eq!(expiry(&app, mix.ending).await, ending, "ends sooner anyway");
    mix.assert_others_untouched(&app).await;
    let logged = audits(&app, "instance.settings_update").await;
    assert_eq!(
        logged[0]["existing_tokens"],
        json!({ "action": "grace", "days": 14, "tokens_changed": 3 })
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn kept_tokens_can_be_dealt_with_later(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, cookie) = admin(&app).await;
    let mia = app.user("mia").await;
    no_tokens(&app).await;
    let mix = mix(&app, &mia).await;
    let over = [mix.forever, mix.young, mix.long, mix.ending];
    let mut before = Vec::new();
    for id in over {
        before.push(expiry(&app, id).await);
    }

    let body = json!({ "max_token_lifetime_days": 90, "existing_tokens": { "action": "keep" } });
    let res = patch(&app, &cookie, SETTINGS, body).await;
    assert_eq!(res.json["tokens_changed"], 0);
    let version = res.json["version"].clone();
    for (id, was) in over.iter().zip(&before) {
        assert_eq!(expiry(&app, *id).await, *was);
    }
    // Loosening and removing the maximum extend nothing.
    let loosen = json!({ "max_token_lifetime_days": 365 });
    let res = patch(&app, &cookie, SETTINGS, loosen).await;
    res.assert_status(200);
    assert!(res.json.get("tokens_changed").is_none());
    let remove = json!({ "max_token_lifetime_days": null });
    let res = patch(&app, &cookie, SETTINGS, remove).await;
    res.assert_status(200);
    assert_eq!(res.json["max_token_lifetime_days"], Value::Null);
    assert!(res.json.get("tokens_changed").is_none());
    for (id, was) in over.iter().zip(&before) {
        assert_eq!(expiry(&app, *id).await, *was);
    }
    set_maximum(&app, &cookie, 90).await;
    mix.assert_others_untouched(&app).await;

    // The maximum stays; only the tokens change.
    let version = version.as_i64().unwrap() + 3;
    let now = json!({ "existing_tokens": { "action": "expire_now" }, "expected_version": version });
    let res = patch(&app, &cookie, SETTINGS, now.clone()).await;
    res.assert_status(200);
    assert_eq!(res.json["version"], version, "the settings did not change");
    assert_eq!(res.json["tokens_changed"], 4);
    for id in over {
        assert!(near(expiry(&app, id).await.unwrap(), Utc::now()));
    }
    let logged = audits(&app, "instance.settings_update").await;
    assert_eq!(logged.last().unwrap()["changes"], json!({}));
    assert_eq!(
        logged.last().unwrap()["existing_tokens"]["tokens_changed"],
        4
    );
    let again = patch(&app, &cookie, SETTINGS, now).await;
    assert_eq!(again.json["tokens_changed"], 0);
    let log = app
        .get("/api/v1/admin/audit?action=instance.settings_update")
        .session(&cookie)
        .send()
        .await;
    let said: Vec<_> = log.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["summary"].as_str().unwrap())
        .collect();
    assert_eq!(
        said[1],
        "root expired 4 API tokens over the maximum lifetime"
    );
    // A stale edit acts on nothing.
    let stale = json!({ "existing_tokens": { "action": "expire_now" }, "expected_version": 1 });
    patch(&app, &cookie, SETTINGS, stale)
        .await
        .assert_status(409);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_change_can_be_previewed(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    let (_, cookie) = admin(&app).await;
    let (mia, bob) = (app.user("mia").await, app.user("bob").await);
    no_tokens(&app).await;
    mix(&app, &mia).await;
    token(&app, &bob, 0, Some(60)).await;
    let preview = async |days: &str| {
        let path = format!("{PREVIEW}?max_lifetime_days={days}");
        app.get(&path).bearer(&key).send().await
    };
    let res = preview("90").await;
    res.assert_status(200);
    assert_eq!(
        res.json,
        json!({ "max_lifetime_days": 90, "tokens": 4, "owners": 1 })
    );
    let res = preview("30").await;
    assert_eq!(
        (&res.json["tokens"], &res.json["owners"]),
        (&json!(6), &json!(2))
    );
    for bad in ["31", "0", "x"] {
        assert_invalid(&preview(bad).await, "max_lifetime_days", "");
    }
    app.get(PREVIEW)
        .session(&cookie)
        .send()
        .await
        .assert_status(422);
    let path = format!("{PREVIEW}?max_lifetime_days=90");
    let mine = app.session(&mia).await;
    app.get(&path)
        .session(&mine)
        .send()
        .await
        .assert_status(403);
}

/// A day is 24 hours to clients and to the server; the session's time zone,
/// where a day can have 25, must not make a token that is exactly at the
/// limit count as over it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_limit_ignores_daylight_saving_time(pool: PgPool) {
    let app = TestApp::new(pool);
    let mia = app.user("mia").await;
    no_tokens(&app).await;
    let mut conn = app.db().acquire().await.unwrap();
    sqlx::query("SET TIME ZONE 'America/Denver'")
        .execute(&mut *conn)
        .await
        .unwrap();
    // 90 days that contain the change to summer time and the one from it.
    for created in ["2099-02-01T00:00:00Z", "2099-10-01T00:00:00Z"] {
        let id = token(&app, &mia, 0, Some(1)).await;
        sqlx::query(
            "UPDATE api_tokens SET created_at = $2::timestamptz,
                    expires_at = $2::timestamptz + interval '2160 hours' WHERE id = $1",
        )
        .bind(id)
        .bind(created)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    let over = token_policy::over_limit(&mut *conn, 90).await.unwrap();
    assert_eq!((over.tokens, over.owners), (0, 0));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn open_streams_of_expired_tokens_end(pool: PgPool) {
    let app = TestApp::new(pool);
    listen(&app).await;
    let (_, cookie) = admin(&app).await;
    let mia = app.user("mia").await;
    let (_, mut sse, _) = open(&app, Some(&mia), &format!("user:{}", mia.id)).await;
    assert_eq!(sse.next().await.0, "ready");
    let body = json!({ "max_token_lifetime_days": 90,
                       "existing_tokens": { "action": "expire_now" } });
    patch(&app, &cookie, SETTINGS, body)
        .await
        .assert_status(200);
    assert_eq!(sse.next().await.0, "revoked");
    assert!(sse.ended().await);
}

/// What everyone was told since the last call: (topic, kind, data).
async fn told(app: &TestApp, rx: &mut Receiver<Event>) -> Vec<(String, String, Value)> {
    let end = Event::new("probe:0", "end", json!({}));
    app.state.events.publish(app.db(), &end).await.unwrap();
    let mut told = Vec::new();
    loop {
        let event = rx.recv().await.unwrap();
        match event.kind.as_str() {
            "end" => return told,
            "token.updated" | "token.revoked" => told.push((event.topic, event.kind, event.data)),
            _ => {}
        }
    }
}

/// Open tabs show when a token expires.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn owners_are_told_about_another_expiry(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_, cookie) = admin(&app).await;
    let (mia, bob) = (app.user("mia").await, app.user("bob").await);
    no_tokens(&app).await;
    let id = token(&app, &mia, 1, None).await;
    token(&app, &mia, 1, Some(300)).await;
    token(&app, &bob, 1, Some(20)).await;
    let own = app.session(&mia).await;
    listen(&app).await;
    let mut rx = app.state.events.subscribe();
    let updated = vec![(
        format!("user:{}", mia.id),
        "token.updated".to_owned(),
        json!({}),
    )];

    let path = format!("{TOKENS}/{id}");
    let later = json!({ "expires_at": Utc::now() + TimeDelta::days(200) });
    patch(&app, &own, &path, later.clone())
        .await
        .assert_status(200);
    assert_eq!(told(&app, &mut rx).await, updated);
    for nothing_new in [later, json!({})] {
        patch(&app, &own, &path, nothing_new)
            .await
            .assert_status(200);
        assert_eq!(told(&app, &mut rx).await, []);
    }

    // Once for both of their tokens, and only to those who had one changed.
    let apply = async |body: Value| {
        patch(&app, &cookie, SETTINGS, body)
            .await
            .assert_status(200)
            .status
    };
    let grace = json!({ "action": "grace", "days": 7 });
    apply(json!({ "max_token_lifetime_days": 90, "existing_tokens": grace })).await;
    assert_eq!(told(&app, &mut rx).await, updated);
    apply(json!({ "max_token_lifetime_days": 30, "existing_tokens": { "action": "keep" } })).await;
    assert_eq!(told(&app, &mut rx).await, []);
    apply(json!({ "existing_tokens": { "action": "expire_now" } })).await;
    let told = told(&app, &mut rx).await;
    assert!(
        told.iter().all(|(_, kind, _)| kind == "token.revoked"),
        "{told:?}"
    );
}

/// The operator, before there is any account.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_master_admin_key_can_decide_about_tokens(pool: PgPool) {
    let (app, key) = app_with_key(pool);
    let mia = app.user("mia").await;
    no_tokens(&app).await;
    let id = token(&app, &mia, 200, None).await;
    let body = json!({ "max_token_lifetime_days": 90,
                       "existing_tokens": { "action": "expire_now" } });
    let res = app.patch(SETTINGS).bearer(&key).json(body).send().await;
    res.assert_status(200);
    assert_eq!(res.json["tokens_changed"], 1);
    assert!(expired(&app, id).await);
    let logged = audits(&app, "instance.settings_update").await;
    assert_eq!(logged[0]["existing_tokens"]["tokens_changed"], 1);
}

/// An import can hold the settings for minutes. Whoever wants a token
/// meanwhile is told to come back, and does not keep others waiting.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn tokens_do_not_wait_long_for_the_settings(pool: PgPool) {
    // Watched from outside the pool that fills up.
    let watch = TestApp::new(pool.clone());
    let pool = own_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let (mia, bob) = (app.user("mia").await, app.user("bob").await);
    let cookie = app.session(&mia).await;
    let id = token(&app, &mia, 1, Some(300)).await;
    let mut import = app.db().begin().await.unwrap();
    settings::load(&mut *import, Lock::Update).await.unwrap();

    let path = format!("{TOKENS}/{id}");
    let all = async {
        // More than the pool has connections.
        let creating =
            futures_util::future::join_all((0..12).map(|_| create(&app, &cookie, Value::Null)));
        let updating = patch(&app, &cookie, &path, json!({ "expires_at": null }));
        let reading = async {
            watch.someone_waits_for_a_lock().await;
            app.get("/api/v1/me").token(&bob).send().await
        };
        tokio::join!(creating, updating, reading)
    };
    let all = tokio::time::timeout(std::time::Duration::from_secs(20), all).await;
    import.rollback().await.unwrap();
    // Other waits of the same transaction are as long as before.
    let mut tx = app.db().begin().await.unwrap();
    let timeout = "SELECT current_setting('lock_timeout')";
    let before: String = sqlx::query_scalar(timeout)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    settings::hold(
        &mut tx,
        settings::Lock::Share,
        std::time::Duration::from_secs(1),
    )
    .await
    .unwrap();
    let after: String = sqlx::query_scalar(timeout)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(before, after);
    tx.rollback().await.unwrap();
    let (mut refused, updated, read) = all.expect("they wait for the import");
    read.assert_status(200);
    refused.push(updated);
    for res in refused {
        res.assert_status(503);
        assert_eq!(res.json["type"], "overloaded");
        assert_eq!(res.header("retry-after"), Some("5"));
    }
    create(&app, &cookie, Value::Null).await.assert_status(201);
    pool.close().await;
}

// ---------------------------------------------------------------------------
// Races
// ---------------------------------------------------------------------------

/// An app whose requests wait for the settings as long as a test needs.
fn patient(pool: PgPool) -> TestApp {
    let mut config = Config::for_tests("postgres://unused");
    config.settings_wait = std::time::Duration::from_secs(60);
    TestApp::with_config(pool, config)
}

/// Tighten to 30 days in `tx`, as the handler does.
async fn tighten(tx: &mut sqlx::PgConnection, app: &TestApp, by: &TestUser) {
    let before = settings::load(&mut *tx, Lock::Update).await.unwrap();
    let change = json!({ "max_token_lifetime_days": 30 });
    let next = before
        .settings
        .patched(change.as_object().unwrap())
        .unwrap();
    let changes = before.settings.diff(&next);
    settings::save(&mut *tx, &next, &changes, Some(by.id))
        .await
        .unwrap();
    token_policy::apply(tx, &app.state.events, 30, Existing::ExpireNow)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_token_created_during_the_change_obeys_it(pool: PgPool) {
    let pool = own_pool(pool).await;
    let app = patient(pool.clone());
    let (root, _) = admin(&app).await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    // This pod has the old settings cached.
    app.get("/api/v1/instance").send().await.assert_status(200);

    let mut tx = app.db().begin().await.unwrap();
    settings::load(&mut *tx, Lock::Update).await.unwrap();
    let (res, ()) = tokio::join!(create(&app, &cookie, Value::Null), async {
        app.someone_waits_for_a_lock().await;
        tighten(&mut tx, &app, &root).await;
        tx.commit().await.unwrap();
    });
    assert_invalid(&res, "expires_at", "30 days");
    pool.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_change_sees_the_token_being_created(pool: PgPool) {
    let pool = own_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let (_, root) = admin(&app).await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    no_tokens(&app).await;

    // Creating has read the settings and waits for its owner's row...
    let mut owner = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(mia.id)
        .execute(&mut *owner)
        .await
        .unwrap();
    let change = async {
        app.waiting_for_a_lock(1).await;
        // ...so the change waits for it, and then finds the new token.
        let body = json!({ "max_token_lifetime_days": 30,
                           "existing_tokens": { "action": "expire_now" } });
        patch(&app, &root, SETTINGS, body).await
    };
    let release = async {
        app.waiting_for_a_lock(2).await;
        owner.rollback().await.unwrap();
    };
    let (created, changed, ()) = tokio::join!(create(&app, &cookie, Value::Null), change, release);
    created.assert_status(201);
    changed.assert_status(200);
    assert_eq!(changed.json["tokens_changed"], 1);
    let id = created.json["id"].as_str().unwrap().parse().unwrap();
    assert!(expired(&app, id).await);
    pool.close().await;
}

/// The update's transaction is older than the change, so to its `now()` the
/// token expired just now is still live.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_update_during_the_change_does_not_revive_a_token(pool: PgPool) {
    let pool = own_pool(pool).await;
    let app = patient(pool.clone());
    let (root, _) = admin(&app).await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    let id = token(&app, &mia, 1, Some(300)).await;

    let mut tx = app.db().begin().await.unwrap();
    settings::load(&mut *tx, Lock::Update).await.unwrap();
    let path = format!("{TOKENS}/{id}");
    let body = json!({ "expires_at": Utc::now() + TimeDelta::days(20) });
    let (res, ()) = tokio::join!(patch(&app, &cookie, &path, body), async {
        app.someone_waits_for_a_lock().await;
        tighten(&mut tx, &app, &root).await;
        tx.commit().await.unwrap();
    });
    res.assert_status(409);
    assert_eq!(res.json["type"], "token_expired");
    assert!(expired(&app, id).await);
    pool.close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_change_sees_the_update_being_made(pool: PgPool) {
    let pool = own_pool(pool).await;
    let app = TestApp::new(pool.clone());
    let (_, root) = admin(&app).await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    no_tokens(&app).await;
    let id = token(&app, &mia, 1, Some(5)).await;

    // The update has read the settings and waits for the token.
    let mut held = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM api_tokens WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *held)
        .await
        .unwrap();
    let path = format!("{TOKENS}/{id}");
    let update = patch(&app, &cookie, &path, json!({ "expires_at": null }));
    let change = async {
        app.waiting_for_a_lock(1).await;
        let body = json!({ "max_token_lifetime_days": 30,
                           "existing_tokens": { "action": "expire_now" } });
        patch(&app, &root, SETTINGS, body).await
    };
    let release = async {
        app.waiting_for_a_lock(2).await;
        held.rollback().await.unwrap();
    };
    let (updated, changed, ()) = tokio::join!(update, change, release);
    updated.assert_status(200);
    assert_eq!(updated.json["expires_at"], Value::Null);
    changed.assert_status(200);
    assert_eq!(changed.json["tokens_changed"], 1);
    assert!(expired(&app, id).await);
    pool.close().await;
}

// ---------------------------------------------------------------------------
// Imports
// ---------------------------------------------------------------------------

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_restores_the_maximum_and_keeps_tokens(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let (root_a, cookie) = admin(&a).await;
    set_maximum(&a, &cookie, 90).await;
    let first = export(&a, &root_a, "/api/v1/admin/export").await;

    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    no_tokens_but(&b, &root_b).await;
    let kept = token(&b, &root_b, 200, Some(300)).await;
    let before = expiry(&b, kept).await;
    let plan = upload(&b, &root_b, "/api/v1/admin/import", first.clone()).await;
    plan.assert_status(201);
    let warning = |plan: &Value| {
        let all = plan["warnings"].as_array().unwrap();
        all.iter()
            .find(|w| w["code"] == "tokens_over_maximum")
            .map(|w| w["message"].as_str().unwrap().to_owned())
    };
    let message = warning(&plan.json).expect("a warning");
    assert!(message.contains("90 days"), "{message}");
    assert!(message.contains("2 API tokens"), "{message}");
    apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;
    assert_eq!(expiry(&b, kept).await, before);
    let shown = b.get(SETTINGS).token(&root_b).send().await;
    assert_eq!(shown.json["max_token_lifetime_days"], 90);

    // The settings come out as they went in; a second import changes nothing.
    let second = export(&b, &root_b, "/api/v1/admin/export").await;
    let of = |bytes: &[u8]| {
        let mut files = unpack(bytes).into_iter();
        files
            .find(|(n, _)| n == "instance_settings.ndjson")
            .unwrap()
    };
    assert_eq!(of(&first), of(&second));
    let plan = upload(&b, &root_b, "/api/v1/admin/import", second).await;
    assert_eq!(warning(&plan.json), None);
    drop_instance(&pool, b, &db_b).await;
}

/// An archive from before the setting existed says nothing about it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_without_the_setting_keeps_the_maximum(pool: PgPool) {
    let a = TestApp::new(pool.clone());
    let (root_a, _) = admin(&a).await;
    let mut members = unpack(&export(&a, &root_a, "/api/v1/admin/export").await);
    let (_, line) = members
        .iter_mut()
        .find(|(n, _)| n == "instance_settings.ndjson")
        .unwrap();
    let mut record: Value = serde_json::from_slice(line).unwrap();
    let settings = record["settings"].as_object_mut().unwrap();
    assert!(settings.remove("max_token_lifetime_days").is_some());
    settings.insert("instance_name".into(), json!("Restored"));
    *line = format!("{record}\n").into_bytes();
    rehash(&mut members);

    let (b, db_b) = fresh_instance(&pool).await;
    let (root_b, cookie_b) = admin(&b).await;
    set_maximum(&b, &cookie_b, 90).await;
    let plan = upload(&b, &root_b, "/api/v1/admin/import", repack(&members)).await;
    plan.assert_status(201);
    apply_import(&b, &root_b, plan.json["id"].as_str().unwrap(), json!({})).await;
    let shown = b.get(SETTINGS).token(&root_b).send().await;
    assert_eq!(shown.json["instance_name"], "Restored");
    assert_eq!(shown.json["max_token_lifetime_days"], 90);
    drop_instance(&pool, b, &db_b).await;
}

/// Leave only the token the test calls the API with.
async fn no_tokens_but(app: &TestApp, user: &TestUser) {
    sqlx::query("DELETE FROM api_tokens WHERE user_id <> $1")
        .bind(user.id)
        .execute(app.db())
        .await
        .unwrap();
}

/// Before the settings an import only writes new users, whom nobody else sees
/// yet. So it keeps to the lock order: while it waits for someone who creates a
/// token, it holds no user that they need.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_import_waiting_for_the_settings_holds_no_user(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let (root, _) = admin(&app).await;
    let archive = export(&app, &root, "/api/v1/admin/export").await;
    let (b, db_b) = fresh_instance(&pool).await;
    let root_b = b.admin("root").await;
    let plan = upload(&b, &root_b, "/api/v1/admin/import", archive).await;
    let id = plan.json["id"].as_str().unwrap().to_owned();

    let mut creating = b.db().begin().await.unwrap();
    settings::load(&mut *creating, Lock::Share).await.unwrap();
    let ((), ()) = tokio::join!(
        async {
            apply_import(&b, &root_b, &id, json!({})).await;
        },
        async {
            b.someone_waits_for_a_lock().await;
            // It holds no user yet: this would deadlock otherwise.
            sqlx::query("SELECT 1 FROM users FOR UPDATE NOWAIT")
                .execute(&mut *creating)
                .await
                .unwrap();
            creating.commit().await.unwrap();
        }
    );
    drop_instance(&pool, b, &db_b).await;
}
