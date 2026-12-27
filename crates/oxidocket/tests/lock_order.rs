// SPDX-License-Identifier: MPL-2.0

//! The lock order in docs/ARCHITECTURE.md (Database): people by id, then what
//! is theirs (sessions, tokens by id). A test either stops a request at one
//! lock and looks at what it holds already, because someone who follows the
//! order could be waiting for that, or runs two real requests that need the
//! same rows.
#![allow(clippy::unwrap_used)]

mod common;
mod email_support;
mod identity_support;
mod invitation_support;

use std::time::Duration;

use common::{RequestBuilder, TestApp, TestUser, own_pool};
use identity_support::{login, session_cookie};
use invitation_support::{run_jobs, setup};
use oxidocket::token_warnings;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Lock what `sql` finds for the person or token `id`; false if someone else
/// holds it.
async fn lock(conn: &mut PgConnection, sql: &str, id: Uuid) -> bool {
    match sqlx::query(sqlx::AssertSqlSafe(format!("{sql} NOWAIT")))
        .bind(id)
        .execute(conn)
        .await
    {
        Ok(_) => true,
        Err(e) => {
            let code = e
                .as_database_error()
                .and_then(sqlx::error::DatabaseError::code);
            assert_eq!(code.as_deref(), Some("55P03"), "{e}");
            false
        }
    }
}

/// As someone who changes the person.
const PERSON: &str = "SELECT 1 FROM users WHERE id = $1 FOR NO KEY UPDATE";
const SESSIONS: &str = "SELECT 1 FROM sessions WHERE user_id = $1 FOR UPDATE";
const AREAS: &str = "SELECT 1 FROM notification_areas WHERE user_id = $1 FOR UPDATE";
const NAMES: &str = "SELECT 1 FROM space_names WHERE project_id = $1 FOR UPDATE";
const TOKENS: &str = "SELECT 1 FROM api_tokens WHERE user_id = $1 FOR UPDATE";
const TOKEN: &str = "SELECT 1 FROM api_tokens WHERE id = $1 FOR UPDATE";

const SETTINGS: &str = "/api/v1/admin/settings";
/// Longer than any of these requests takes, unless it waits.
const PATIENCE: Duration = Duration::from_secs(20);

/// What an administrator can do about someone's sessions and tokens, and what
/// that person can.
#[derive(Debug, Clone, Copy)]
enum Act {
    RevokeToken,
    EndSession,
    SignOut,
    /// Apply the maximum lifetime in force to all tokens.
    Enforce,
    ResetPassword,
    Link,
    Deactivate,
    /// The person's own: the forced change, right after signing on.
    ChangePassword,
}

impl Act {
    /// The request that does it to `about`, `by` an administrator.
    async fn request<'a>(
        self,
        app: &'a TestApp,
        about: &TestUser,
        by: &TestUser,
    ) -> RequestBuilder<'a> {
        let id = about.id;
        let one = async |sql: &str| -> Uuid {
            sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
                .bind(id)
                .fetch_one(app.db())
                .await
                .unwrap()
        };
        let request = match self {
            Self::RevokeToken => {
                let token =
                    one("SELECT id FROM api_tokens WHERE user_id = $1 AND revoked_at IS NULL")
                        .await;
                app.delete(&format!("/api/v1/admin/users/{id}/tokens/{token}"))
            }
            Self::EndSession => {
                let session = one("SELECT id FROM sessions WHERE user_id = $1").await;
                app.delete(&format!("/api/v1/admin/sessions/{session}"))
            }
            Self::SignOut => app.delete(&format!(
                "/api/v1/admin/users/{id}/sessions?revoke_tokens=true"
            )),
            Self::Enforce => {
                let keep = json!({ "max_token_lifetime_days": 90,
                                   "existing_tokens": { "action": "keep" } });
                let set = app.patch(SETTINGS).token(by).json(keep).send().await;
                set.assert_status(200);
                app.patch(SETTINGS)
                    .json(json!({ "existing_tokens": { "action": "expire_now" } }))
            }
            Self::ResetPassword => app.post(&format!("/api/v1/users/{id}/reset-password")),
            Self::Link => {
                let provider = provider(app).await;
                app.post(&format!("/api/v1/admin/users/{id}/identities"))
                    .json(json!({ "provider_id": provider, "subject": about.username }))
            }
            Self::Deactivate => app
                .patch(&format!("/api/v1/users/{id}"))
                .json(json!({ "is_active": false })),
            Self::ChangePassword => {
                sqlx::query("UPDATE users SET must_change_password = true WHERE id = $1")
                    .bind(id)
                    .execute(app.db())
                    .await
                    .unwrap();
                let signed_on = login(app, &about.username, "password123!").await;
                signed_on.assert_status(200);
                return app
                    .post("/api/v1/me/password")
                    .session(&session_cookie(&signed_on))
                    .json(json!({ "new_password": "my own secret", "revoke_tokens": true }));
            }
        };
        request.token(by)
    }
}

async fn ldap(app: &TestApp, root: &TestUser) {
    app.post("/api/v1/admin/auth-providers")
        .token(root)
        .json(json!({
            "kind": "ldap", "name": "Corp", "enabled": true,
            "config": { "url": "ldap://127.0.0.1:1", "user_base_dn": "ou=people,dc=example,dc=org",
                        "bind_dn": "cn=admin,dc=example,dc=org" },
            "secrets": { "bind_password": "s3cr3t-bind-pw" },
        }))
        .send()
        .await
        .assert_status(201);
}

async fn provider(app: &TestApp) -> Uuid {
    sqlx::query_scalar("SELECT id FROM auth_providers")
        .fetch_one(app.db())
        .await
        .unwrap()
}

/// Whoever changes a person waits for them before touching what is theirs.
async fn assert_the_person_comes_first(pool: PgPool, act: Act) {
    let app = TestApp::new(own_pool(pool).await);
    let about = app.admin("about").await;
    let by = app.admin("by").await;
    ldap(&app, &by).await;
    app.session(&about).await;
    let request = act.request(&app, &about, &by).await;

    let mut tx = app.db().begin().await.unwrap();
    assert!(lock(&mut tx, PERSON, about.id).await);
    let (res, held) = tokio::join!(request.send(), async {
        app.someone_waits_for_a_lock().await;
        let mut held = Vec::new();
        // A failed statement ends a transaction, so each has its own.
        for (sql, what) in [(SESSIONS, "sessions"), (TOKENS, "tokens")] {
            let mut other = app.db().begin().await.unwrap();
            if !lock(&mut other, sql, about.id).await {
                held.push(what);
            }
        }
        tx.rollback().await.unwrap();
        held
    });
    assert_eq!(held, [""; 0], "{act:?} holds them while it waits");
    assert!(res.status.is_success(), "{}", res.text());
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn resetting_a_password_locks_the_person_first(pool: PgPool) {
    assert_the_person_comes_first(pool, Act::ResetPassword).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn linking_an_identity_locks_the_person_first(pool: PgPool) {
    assert_the_person_comes_first(pool, Act::Link).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deactivating_someone_locks_them_first(pool: PgPool) {
    assert_the_person_comes_first(pool, Act::Deactivate).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_forced_password_change_locks_the_person_first(pool: PgPool) {
    assert_the_person_comes_first(pool, Act::ChangePassword).await;
}

/// Someone can become an administrator while a change of theirs waits for the
/// others. Another change then locks all of them by id, so this one must too:
/// it holds the person already when it waits for an administrator after them.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_person_and_the_administrators_are_locked_by_id(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root").await;
    ldap(&app, &root).await;
    for (i, act) in [Act::Deactivate, Act::Link].into_iter().enumerate() {
        let about = app.user(&format!("about{i}")).await;
        let by = app.admin(&format!("by{i}")).await;
        assert!(about.id < by.id);
        let request = act.request(&app, &about, &by).await;
        let mut tx = app.db().begin().await.unwrap();
        assert!(lock(&mut tx, PERSON, by.id).await);
        let (res, ()) = tokio::join!(request.send(), async {
            app.someone_waits_for_a_lock().await;
            let mut other = app.db().begin().await.unwrap();
            assert!(!lock(&mut other, PERSON, about.id).await, "{act:?}");
            other.rollback().await.unwrap();
            tx.rollback().await.unwrap();
        });
        assert!(res.status.is_success(), "{act:?}: {}", res.text());
    }
    app.db().close().await;
}

/// As after a look that found nothing in any project.
async fn leave_out_areas(app: &TestApp, user: &TestUser) {
    sqlx::query(
        "INSERT INTO notification_areas (user_id, project_id, area, updated_at, shown, unread)
         SELECT $1, id, 'pages', now(), false, false FROM projects",
    )
    .bind(user.id)
    .execute(app.db())
    .await
    .unwrap();
}

/// Settings and accounts that change both: tokens first, and then what a
/// trigger marks for the notifications.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn tokens_are_locked_before_notifications(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root").await;
    let ada = app.user("ada").await;
    let bob = app.user("bob").await;
    let space = app.post("/api/v1/me/space").token(&ada).json(json!({}));
    space.send().await.assert_status(201);
    let account = app.patch(&format!("/api/v1/users/{}", bob.id));
    let account = account.json(json!({ "is_admin": true, "is_active": false }));
    let settings = app.patch(SETTINGS).json(
        json!({ "personal_spaces_enabled": false, "max_token_lifetime_days": 90,
                "existing_tokens": { "action": "expire_now" } }),
    );
    for (request, about) in [(account, &bob), (settings, &ada)] {
        leave_out_areas(&app, about).await;
        let mut tx = app.db().begin().await.unwrap();
        assert!(lock(&mut tx, AREAS, about.id).await);
        let (res, ()) = tokio::join!(request.token(&root).send(), async {
            app.someone_waits_for_a_lock().await;
            let mut other = app.db().begin().await.unwrap();
            assert!(!lock(&mut other, TOKENS, about.id).await);
            other.rollback().await.unwrap();
            tx.rollback().await.unwrap();
        });
        res.assert_status(200);
    }
    app.db().close().await;
}

/// Beside an import, which holds the names of its new accounts until it ends,
/// and may take everyone's areas last: whoever waits for a name must not hold
/// areas yet.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_is_named_before_notifications_are_locked(pool: PgPool) {
    const NAME: &str = "SELECT 1 FROM space_names WHERE user_id = $1 FOR UPDATE";
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root1").await;
    let ada = app.user("ada").await;
    let bob = app.user("bob").await;
    let space = app.post("/api/v1/me/space").token(&ada).json(json!({}));
    let space: Uuid = serde_json::from_value(space.send().await.json["id"].clone()).unwrap();
    leave_out_areas(&app, &ada).await;
    let index =
        |name| oxidocket::users::name::username_index(&app.state.config.secret_key, name).to_vec();
    let rename = json!({ "name": "lovelace", "visibility": "internal" });
    let rename = app.patch("/api/v1/me/space").token(&ada).json(rename);
    let give = app
        .post(&format!("/api/v1/admin/spaces/{space}/owner"))
        .token(&root)
        .json(json!({ "user_id": bob.id }));
    for (what, request) in [("rename", rename), ("give", give)] {
        let mut import = app.db().begin().await.unwrap();
        if what == "rename" {
            sqlx::query("SELECT claim_name($1, $2, NULL, NULL)")
                .bind(index("lovelace"))
                .bind(root.id)
                .execute(&mut *import)
                .await
                .unwrap();
        } else {
            for change in [
                "is_active = false",
                "deactivated_at = now() - interval '8 days'",
            ] {
                let sql = format!("UPDATE users SET {change} WHERE id = $1");
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(ada.id)
                    .execute(app.db())
                    .await
                    .unwrap();
            }
            assert!(lock(&mut import, NAME, bob.id).await);
        }
        let (res, ()) = tokio::join!(request.send(), async {
            app.someone_waits_for_a_lock().await;
            assert!(
                lock(&mut import, AREAS, ada.id).await,
                "{what}: it has areas"
            );
            // The new account has the name, and the space keeps its own.
            import.commit().await.unwrap();
        });
        res.assert_status(if what == "give" { 200 } else { 422 });
    }
    app.db().close().await;
}

/// Someone gets a space, and makes one at the same time: the person comes first,
/// as one takes the name first, and the other the only space they can own.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn making_a_space_locks_the_person_first(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let ada = app.user("ada").await;
    let request = app.post("/api/v1/me/space").token(&ada).json(json!({}));
    let mut give = app.db().begin().await.unwrap();
    assert!(lock(&mut give, PERSON, ada.id).await);
    let (res, ()) = tokio::join!(request.send(), async {
        app.someone_waits_for_a_lock().await;
        give.rollback().await.unwrap();
    });
    res.assert_status(201);
    app.db().close().await;
}

/// These lock no person: their audit entry only refers to the administrator,
/// after they locked sessions or tokens. That must not wait for anyone who
/// changes a person, who may be waiting for those.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ending_sessions_and_tokens_does_not_wait_for_people(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let by = app.admin("by").await;
    let mut waited = Vec::new();
    // `Enforce` is last: it ends the administrator's token too.
    for (i, act) in [
        Act::RevokeToken,
        Act::EndSession,
        Act::SignOut,
        Act::Enforce,
    ]
    .into_iter()
    .enumerate()
    {
        let about = app.user(&format!("about{i}")).await;
        app.session(&about).await;
        let request = act.request(&app, &about, &by).await;
        let mut tx = app.db().begin().await.unwrap();
        for person in [&by, &about] {
            assert!(lock(&mut tx, PERSON, person.id).await);
        }
        match tokio::time::timeout(PATIENCE, request.send()).await {
            Ok(res) => assert!(res.status.is_success(), "{act:?}: {}", res.text()),
            Err(_) => waited.push(act),
        }
        tx.rollback().await.unwrap();
    }
    assert!(waited.is_empty(), "{waited:?}");
    app.db().close().await;
}

/// `act` and then `other` need the same sessions or tokens, which someone
/// holds until both wait. Neither may fail: a deadlock is a 500 for one.
async fn assert_both_finish(pool: PgPool, other: Act) {
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root").await;
    ldap(&app, &root).await;
    let mut failed = Vec::new();
    for (i, (act, needed)) in [
        (Act::RevokeToken, TOKENS),
        (Act::EndSession, SESSIONS),
        (Act::SignOut, TOKENS),
        (Act::ResetPassword, TOKENS),
        (Act::Link, TOKENS),
        (Act::Enforce, TOKENS),
    ]
    .into_iter()
    .enumerate()
    {
        let about = app.admin(&format!("about{i}")).await;
        let by = app.admin(&format!("by{i}")).await;
        app.session(&about).await;
        let first = act.request(&app, &about, &by).await;
        let second = other.request(&app, &about, &by).await;
        let mut tx = app.db().begin().await.unwrap();
        assert!(lock(&mut tx, needed, about.id).await);
        let (first, second) = tokio::join!(first.send(), async {
            app.someone_waits_for_a_lock().await;
            tokio::join!(second.send(), async {
                app.waiting_for_a_lock(2).await;
                tx.rollback().await.unwrap();
            })
            .0
        });
        for (what, res) in [(act, first), (other, second)] {
            if !res.status.is_success() {
                failed.push(format!("{act:?}, {other:?}: {what:?} {}", res.text()));
            }
        }
    }
    assert_eq!(failed, [""; 0]);
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_deactivation_and_another_change_both_finish(pool: PgPool) {
    assert_both_finish(pool, Act::Deactivate).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_password_reset_and_another_change_both_finish(pool: PgPool) {
    assert_both_finish(pool, Act::ResetPassword).await;
}

/// The person changes the password an administrator is resetting, or whose
/// account they are deactivating. The administrator is first; the change is
/// refused then, but not with a 500.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_forced_password_change_loses_to_an_administrator(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let by = app.admin("by").await;
    let mut answers = Vec::new();
    for act in [Act::ResetPassword, Act::Deactivate] {
        let about = app.user(&format!("{act:?}").to_lowercase()).await;
        let change = Act::ChangePassword.request(&app, &about, &by).await;
        let request = act.request(&app, &about, &by).await;
        let mut tx = app.db().begin().await.unwrap();
        assert!(lock(&mut tx, PERSON, about.id).await);
        let (done, change) = tokio::join!(request.send(), async {
            app.someone_waits_for_a_lock().await;
            tokio::join!(change.send(), async {
                app.waiting_for_a_lock(2).await;
                tx.rollback().await.unwrap();
            })
            .0
        });
        answers.push((done.status.as_u16(), change.status.as_u16()));
    }
    assert_eq!(answers, [(200, 422); 2]);
    app.db().close().await;
}

// ---------------------------------------------------------------------------
// People are never locked against those who only refer to them
// ---------------------------------------------------------------------------

/// `FOR NO KEY UPDATE` is what an ordinary UPDATE takes too, unless it changes
/// a column of a unique index that is neither partial nor an expression.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_the_id_is_a_key_of_people(pool: PgPool) {
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT indexrelid::regclass::text FROM pg_index
          WHERE indrelid = 'users'::regclass AND indisunique
            AND indpred IS NULL AND indexprs IS NULL",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(keys, ["users_pkey"]);
}

/// Refer to everyone until the transaction ends, as an import does for the
/// people its rows name. That can be minutes.
async fn refer_to_everyone(app: &TestApp) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut import = app.db().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users FOR KEY SHARE")
        .execute(&mut *import)
        .await
        .unwrap();
    import
}

/// Creating a token holds the settings, so if it waited for the import,
/// nobody could change them before the import ends.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn creating_a_token_during_an_import_does_not_block_the_settings(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root").await;
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    let import = refer_to_everyone(&app).await;

    let body = json!({ "name": "ci", "scopes": ["read"] });
    let request = app.post("/api/v1/me/tokens").session(&cookie).json(body);
    let mut create = std::pin::pin!(request.send());
    let created = tokio::select! {
        res = &mut create => Some(res.status.as_u16()),
        () = app.someone_waits_for_a_lock() => None,
    };
    let change = app.patch(SETTINGS).token(&root);
    let change = change.json(json!({ "instance_name": "Acme" })).send();
    let changed = tokio::time::timeout(PATIENCE, change).await;
    let changed = changed.ok().map(|res| res.status.as_u16());
    import.rollback().await.unwrap();
    // None: it was waiting.
    assert_eq!((created, changed), (Some(201), Some(200)));
    app.db().close().await;
}

/// Nor may anyone wait for the import who holds what those need: locking the
/// administrators one by one, a request held some while it waited for another.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn nothing_about_people_and_tokens_waits_for_an_import(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let mia = app.user("mia").await;
    let bob = app.user("bob").await;
    let root = app.admin("root").await;
    ldap(&app, &root).await;
    let provider = oxidocket::sso::get_provider(app.db(), provider(&app).await)
        .await
        .unwrap()
        .unwrap();
    let cookie = app.session(&mia).await;
    let token: Uuid = sqlx::query_scalar("SELECT id FROM api_tokens WHERE user_id = $1")
        .bind(mia.id)
        .fetch_one(app.db())
        .await
        .unwrap();
    let change_password = Act::ChangePassword.request(&app, &bob, &root).await;
    let import = refer_to_everyone(&app).await;

    let person = format!("/api/v1/users/{}", mia.id);
    let me = |path: &str| app.patch(&format!("/api/v1/me{path}")).session(&cookie);
    let unlink = format!("/api/v1/admin/users/{}/identities/{}", mia.id, provider.id);
    let policy = json!({ "max_token_lifetime_days": 90,
                         "existing_tokens": { "action": "grace", "days": 7 } });
    let mut waited = Vec::new();
    let mut run =
        async |what: &'static str, request: RequestBuilder<'_>| match tokio::time::timeout(
            PATIENCE,
            request.send(),
        )
        .await
        {
            Ok(res) => assert!(res.status.is_success(), "{what}: {}", res.text()),
            Err(_) => waited.push(what),
        };
    let expiry = json!({ "expires_at": "2999-01-01T00:00:00Z" });
    run(
        "changing a token",
        me(&format!("/tokens/{token}")).json(expiry),
    )
    .await;
    run(
        "changing the maximum",
        app.patch(SETTINGS).token(&root).json(policy),
    )
    .await;
    let email = json!({ "email": "mia@example.org", "display_name": "Mia" });
    run("changing your profile", me("").json(email)).await;
    let edit = json!({ "email": "mia@example.net", "is_admin": true });
    run(
        "editing a person",
        app.patch(&person).token(&root).json(edit),
    )
    .await;
    run("changing a password", change_password).await;
    for (what, act) in [
        ("resetting a password", Act::ResetPassword),
        ("linking an identity", Act::Link),
    ] {
        run(what, act.request(&app, &mia, &root).await).await;
    }
    let sign_on = async {
        let mut tx = app.db().begin().await.unwrap();
        let ident = oxidocket::sso::ExternalIdentity {
            subject: "mia".into(),
            email: Some("mia@example.com".into()),
            ..Default::default()
        };
        let key = &app.state.config.secret_key;
        let id = oxidocket::sso::provision::resolve_user(&mut tx, key, &provider, &ident)
            .await
            .unwrap();
        assert_eq!(id.ok(), Some(mia.id));
        tx.commit().await.unwrap();
    };
    let signed_on = tokio::time::timeout(PATIENCE, sign_on).await.is_ok();
    run("unlinking an identity", app.delete(&unlink).token(&root)).await;
    run(
        "deactivating a person",
        Act::Deactivate.request(&app, &mia, &root).await,
    )
    .await;
    import.rollback().await.unwrap();
    assert_eq!(waited, [""; 0]);
    assert!(signed_on, "signing on through SSO waited");
    app.db().close().await;
}

// ---------------------------------------------------------------------------
// Several tokens: by id
// ---------------------------------------------------------------------------

/// Two tokens of `user`. The one with the higher id was stored first and
/// expires first, so any other order starts with it.
async fn two_tokens(app: &TestApp, user: &TestUser) -> (Uuid, Uuid) {
    sqlx::query("DELETE FROM api_tokens WHERE user_id = $1")
        .bind(user.id)
        .execute(app.db())
        .await
        .unwrap();
    let (low, high) = (Uuid::now_v7(), Uuid::now_v7());
    assert!(low < high);
    for (id, hours) in [(high, 50), (low, 100)] {
        sqlx::query(
            "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes, created_at, expires_at)
             VALUES ($1, $2, 'ci', $3, 'odk_x', '{read}', now() - interval '100 days',
                     now() + make_interval(hours => $4))",
        )
        .bind(id)
        .bind(user.id)
        .bind(id.as_bytes().as_slice())
        .bind(hours)
        .execute(app.db())
        .await
        .unwrap();
    }
    (low, high)
}

/// While `work` waits for the token with the lower id, it must not hold the
/// other one.
async fn assert_by_id<T>(app: &TestApp, user: &TestUser, work: impl AsyncFnOnce() -> T) -> T {
    let two = two_tokens(app, user).await;
    assert_in_order(app, TOKEN, two, work).await
}

/// The same for the rows that `sql` finds.
async fn assert_in_order<T>(
    app: &TestApp,
    sql: &str,
    (low, high): (Uuid, Uuid),
    work: impl AsyncFnOnce() -> T,
) -> T {
    let mut tx = app.db().begin().await.unwrap();
    assert!(lock(&mut tx, sql, low).await);
    let (done, free) = tokio::join!(work(), async {
        app.someone_waits_for_a_lock().await;
        let free = lock(&mut tx, sql, high).await;
        tx.rollback().await.unwrap();
        free
    });
    assert!(free, "it locked the higher id first");
    done
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_warning_is_recorded_in_the_order_of_ids(pool: PgPool) {
    let (app, _, stub) = setup(own_pool(pool).await).await;
    let mia = app.user("mia").await;
    assert_by_id(&app, &mia, async || {
        let payload = json!({ "user_id": mia.id });
        oxidocket::coord::jobs::enqueue(app.db(), token_warnings::JOB, payload, None)
            .await
            .unwrap();
        run_jobs(&app).await;
    })
    .await;
    assert_eq!(stub.received().len(), 1);
    let result: Value = sqlx::query_scalar("SELECT result FROM jobs WHERE kind = $1")
        .bind(token_warnings::JOB)
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(result, json!({ "tokens": 2 }));
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_new_maximum_changes_tokens_in_the_order_of_ids(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root").await;
    let cookie = app.session(&root).await;
    let mia = app.user("mia").await;
    let res = assert_by_id(&app, &mia, async || {
        app.patch("/api/v1/admin/settings")
            .session(&cookie)
            .json(json!({ "max_token_lifetime_days": 90,
                          "existing_tokens": { "action": "expire_now" } }))
            .send()
            .await
    })
    .await;
    res.assert_status(200);
    app.db().close().await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn all_tokens_are_revoked_in_the_order_of_ids(pool: PgPool) {
    let app = TestApp::new(own_pool(pool).await);
    let mia = app.user("mia").await;
    let cookie = app.session(&mia).await;
    let res = assert_by_id(&app, &mia, async || {
        app.delete("/api/v1/me/tokens")
            .session(&cookie)
            .send()
            .await
    })
    .await;
    res.assert_status(204);
    app.db().close().await;
}

/// Signing out everywhere, a new password, and the clean-up of old sessions.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sessions_are_deleted_in_the_order_of_ids(pool: PgPool) {
    const SESSION: &str = "SELECT 1 FROM sessions WHERE id = $1 FOR UPDATE";
    const THEIRS: &str = "SELECT id FROM sessions WHERE user_id = $1 ORDER BY id";
    let app = TestApp::new(own_pool(pool).await);
    let by = app.admin("by").await;
    for (what, left) in [("all", 0), ("password", 1), ("expired", 0)] {
        let mia = app.user(&format!("mia-{what}")).await;
        app.session(&mia).await;
        app.session(&mia).await;
        let theirs = async || -> Vec<Uuid> {
            let ids = sqlx::query_scalar(THEIRS).bind(mia.id);
            ids.fetch_all(app.db()).await.unwrap()
        };
        let password = if what == "password" {
            // From a session of its own, the last one, which it uses first.
            Some(Act::ChangePassword.request(&app, &mia, &by).await)
        } else {
            None
        };
        let ids = theirs().await;
        // The one with the lowest id is stored last, so any other order starts
        // with another one.
        let low = Uuid::from_u128(ids[0].as_u128() >> 64);
        sqlx::query("UPDATE sessions SET id = $2 WHERE id = $1")
            .bind(ids[0])
            .bind(low)
            .execute(app.db())
            .await
            .unwrap();
        if what == "expired" {
            sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 hour'")
                .execute(app.db())
                .await
                .unwrap();
        }
        assert_in_order(&app, SESSION, (low, ids[ids.len() - 1]), async || {
            if let Some(password) = password {
                password.send().await.assert_status(204);
            } else if what == "all" {
                let done = oxidocket::auth::session::destroy_all_for_user(app.db(), mia.id).await;
                assert_eq!(done.unwrap(), 2);
            } else {
                let pod = oxidocket::bootstrap::spawn_housekeeping_every(
                    app.state.clone(),
                    Duration::from_secs(3600),
                );
                while !theirs().await.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                pod.abort();
            }
        })
        .await;
        assert_eq!(theirs().await.len(), left, "{what}");
    }
    app.db().close().await;
}

// ------------------------------------------------------------------- spaces

/// A request about a space waits for the project with the people locked and no
/// name taken: people, projects, names.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_space_is_locked_between_people_and_names(pool: PgPool) {
    const PROJECT: &str = "SELECT 1 FROM projects WHERE id = $1 FOR UPDATE";
    let app = TestApp::new(own_pool(pool).await);
    let root = app.admin("root1").await;
    let ada = app.user("ada").await;
    let bob = app.user("bob").await;
    let made = app
        .post("/api/v1/me/space")
        .token(&ada)
        .json(json!({}))
        .send()
        .await;
    made.assert_status(201);
    let space: Uuid = made.json["id"].as_str().unwrap().parse().unwrap();
    let rename = app
        .patch("/api/v1/me/space")
        .token(&ada)
        .json(json!({ "name": "lovelace" }));
    let give = app
        .post(&format!("/api/v1/admin/spaces/{space}/owner"))
        .token(&root)
        .json(json!({ "user_id": bob.id }));
    for (request, people) in [(rename, false), (give, true)] {
        if people {
            for change in [
                "is_active = false",
                "deactivated_at = now() - interval '8 days'",
            ] {
                let sql = format!("UPDATE users SET {change} WHERE id = $1");
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(ada.id)
                    .execute(app.db())
                    .await
                    .unwrap();
            }
        }
        let mut tx = app.db().begin().await.unwrap();
        assert!(lock(&mut tx, PROJECT, space).await);
        let (res, ()) = tokio::join!(request.send(), async {
            app.someone_waits_for_a_lock().await;
            assert!(lock(&mut tx, NAMES, space).await, "it took a name first");
            if people {
                let mut other = app.db().begin().await.unwrap();
                assert!(!lock(&mut other, PERSON, bob.id).await, "people come first");
            }
            tx.rollback().await.unwrap();
        });
        res.assert_status(200);
    }
}
