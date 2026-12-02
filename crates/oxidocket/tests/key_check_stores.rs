//! With no recorded key check (a database coming from a release before it),
//! a key is only recorded after it has opened a value from every sealed store:
//! whichever store happens to hold data must be able to refuse a wrong key.
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

mod common;

use common::TestApp;
use oxidocket::{
    crypto::SecretKey,
    db,
    portability::{
        format::ScopeKind,
        staged,
        store::{self, NewArchive},
    },
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

fn wrong() -> SecretKey {
    SecretKey::from_bytes([9; 32])
}

/// A database whose only sealed data lives in one store: the others are
/// emptied, and the key check is forgotten (as before the check existed).
async fn only_this_store(app: &TestApp) {
    sqlx::query("DELETE FROM instance_key_check")
        .execute(app.db())
        .await
        .unwrap();
    sqlx::query("UPDATE users SET email_ct = NULL, email_bidx = NULL")
        .execute(app.db())
        .await
        .unwrap();
}

async fn assert_wrong_key_refused_and_right_key_recorded(app: &TestApp) {
    let err = db::verify_key(app.db(), &wrong()).await.unwrap_err();
    assert!(err.to_string().contains("OXIDOCKET_SECRET_KEY"), "{err}");
    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM instance_key_check")
        .fetch_one(app.db())
        .await
        .unwrap();
    assert_eq!(recorded, 0, "a refused key records nothing");
    db::verify_key(app.db(), &app.state.config.secret_key)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_wrong_key_is_refused_when_only_provider_secrets_are_sealed(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let root = app.admin("root").await;
    app.post("/api/v1/admin/auth-providers")
        .token(&root)
        .json(json!({
            "kind": "ldap", "name": "Corp", "enabled": true,
            "config": {"url": "ldap://127.0.0.1:1", "user_base_dn": "ou=p,dc=e,dc=o", "bind_dn": "cn=a,dc=e,dc=o"},
            "secrets": {"bind_password": "pw"}
        }))
        .send()
        .await
        .assert_status(201);
    only_this_store(&app).await;
    assert_wrong_key_refused_and_right_key_recorded(&app).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_wrong_key_is_refused_when_only_emails_are_sealed(pool: PgPool) {
    let app = TestApp::new(pool);
    app.user("alice").await;
    sqlx::query("DELETE FROM instance_key_check")
        .execute(app.db())
        .await
        .unwrap();
    assert_wrong_key_refused_and_right_key_recorded(&app).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_wrong_key_is_refused_when_only_sso_identities_are_sealed(pool: PgPool) {
    let app = TestApp::new(pool);
    let u = app.user("alice").await;
    app.set_external_id(u.id, "ldap", &format!("{}:uid-1", Uuid::now_v7()))
        .await;
    only_this_store(&app).await;
    assert_wrong_key_refused_and_right_key_recorded(&app).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_wrong_key_is_refused_when_only_staged_archives_are_sealed(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let owner = app.admin("root").await;
    let mut conn = pool.acquire().await.unwrap();
    store::save(
        &mut conn,
        &app.state.config.secret_key,
        NewArchive {
            id: Uuid::now_v7(),
            kind: "export",
            scope: ScopeKind::Instance,
            source: "oxidocket",
            project_ids: vec![],
            created_by: owner.id,
            filename: "x.tar.zst".into(),
        },
        b"archive bytes",
    )
    .await
    .unwrap();
    drop(conn);
    only_this_store(&app).await;
    assert_wrong_key_refused_and_right_key_recorded(&app).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_wrong_key_is_refused_when_only_a_staged_analysis_is_sealed(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let owner = app.admin("root").await;
    let id = Uuid::now_v7();
    let mut analysis = json!({"users": [{"record": {"id": "u1", "email": "a@example.com"}}]});
    staged::seal_emails(&mut analysis, &app.state.config.secret_key, id);
    sqlx::query(
        "INSERT INTO portability_archives (id, kind, scope, created_by, filename, expires_at, analysis)
         VALUES ($1, 'upload', 'instance', $2, 'x', now() + interval '1 hour', $3)",
    )
    .bind(id)
    .bind(owner.id)
    .bind(&analysis)
    .execute(&pool)
    .await
    .unwrap();
    only_this_store(&app).await;
    assert_wrong_key_refused_and_right_key_recorded(&app).await;
}

/// Plain data from before the encryption (nothing sealed yet) records any
/// valid key: there is nothing it could contradict.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_database_with_nothing_sealed_accepts_the_first_key(pool: PgPool) {
    db::verify_key(&pool, &wrong()).await.unwrap();
}
