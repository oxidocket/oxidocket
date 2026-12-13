// SPDX-License-Identifier: MPL-2.0

//! OIDC login end to end against an in-process mock identity provider
//! (discovery, JWKS, token endpoint, RS256 ID tokens). The mock accepts an
//! authorization code any number of times, like a lax IdP would, so the test
//! proves that OxiDocket itself refuses a replayed callback.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::{Json, Router, extract::State, routing::get, routing::post};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use common::{TestApp, TestResponse};
use openssl::{hash::MessageDigest, pkey::PKey, rsa::Rsa, sign::Signer};
use serde_json::{Value, json};
use sqlx::PgPool;

const CLIENT: &str = "oxi-client";

#[derive(Clone)]
struct Mock {
    base: String,
    key: Arc<PKey<openssl::pkey::Private>>,
    /// The nonce the next ID token carries (set by the test from the
    /// authorization URL, as a real IdP would remember it).
    nonce: Arc<Mutex<String>>,
    token_requests: Arc<AtomicUsize>,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

async fn discovery(State(m): State<Mock>) -> Json<Value> {
    Json(json!({
        "issuer": m.base,
        "authorization_endpoint": format!("{}/authorize", m.base),
        "token_endpoint": format!("{}/token", m.base),
        "jwks_uri": format!("{}/jwks", m.base),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
    }))
}

async fn jwks(State(m): State<Mock>) -> Json<Value> {
    let rsa = m.key.rsa().unwrap();
    Json(json!({ "keys": [{
        "kty": "RSA", "use": "sig", "alg": "RS256", "kid": "k1",
        "n": b64(&rsa.n().to_vec()), "e": b64(&rsa.e().to_vec()),
    }]}))
}

/// Any code is accepted, any number of times.
async fn token(State(m): State<Mock>) -> Json<Value> {
    m.token_requests.fetch_add(1, Ordering::SeqCst);
    let now = chrono::Utc::now().timestamp();
    let header = b64(br#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#);
    let claims = b64(json!({
        "iss": m.base, "sub": "erin-sub", "aud": CLIENT, "iat": now, "exp": now + 300,
        "nonce": *m.nonce.lock().unwrap(), "preferred_username": "erin",
        "email": "erin@example.org", "email_verified": true, "name": "Erin",
    })
    .to_string()
    .as_bytes());
    let input = format!("{header}.{claims}");
    let mut signer = Signer::new(MessageDigest::sha256(), &m.key).unwrap();
    signer.update(input.as_bytes()).unwrap();
    let id_token = format!("{input}.{}", b64(&signer.sign_to_vec().unwrap()));
    Json(json!({
        "access_token": "at", "token_type": "Bearer", "expires_in": 300, "id_token": id_token,
    }))
}

async fn start_mock() -> Mock {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock = Mock {
        base: format!("http://{}", listener.local_addr().unwrap()),
        key: Arc::new(PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap()),
        nonce: Arc::default(),
        token_requests: Arc::default(),
    };
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/token", post(token))
        .with_state(mock.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    mock
}

fn query(url: &str, key: &str) -> String {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .unwrap()
        .1
        .into_owned()
}

fn set_cookie(res: &TestResponse, prefix: &str) -> Option<String> {
    res.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with(prefix))
        .map(|c| c.split(';').next().unwrap().to_owned())
        .filter(|c| !c.ends_with('='))
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oidc_login_works_and_a_replayed_callback_is_refused(pool: PgPool) {
    let mock = start_mock().await;
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let res = app
        .post("/api/v1/admin/auth-providers")
        .token(&root)
        .json(json!({
            "kind": "oidc", "name": "Mock", "enabled": true,
            "config": { "issuer_url": mock.base, "client_id": CLIENT,
                        "mapping": { "groups": "groups" } },
            "secrets": { "client_secret": "s" },
        }))
        .send()
        .await;
    res.assert_status(201);
    let id = res.json["id"].as_str().unwrap().to_owned();

    // Start: redirect to the IdP with state, nonce and PKCE; sealed cookie set.
    let res = app
        .get(&format!("/api/v1/auth/oidc/{id}/login?return_to=/projects"))
        .send()
        .await;
    res.assert_status(303);
    let authorize = res.header("location").unwrap().to_owned();
    assert!(authorize.starts_with(&format!("{}/authorize?", mock.base)));
    assert_eq!(query(&authorize, "code_challenge_method"), "S256");
    let state = query(&authorize, "state");
    *mock.nonce.lock().unwrap() = query(&authorize, "nonce");
    let flow_cookie = set_cookie(&res, "oxidocket_sso_").unwrap();

    // The IdP sends the browser back with a code.
    let callback = format!("/api/v1/auth/oidc/{id}/callback?code=c1&state={state}");
    let res = app
        .get(&callback)
        .header("cookie", &flow_cookie)
        .send()
        .await;
    res.assert_status(303);
    assert_eq!(res.header("location"), Some("/projects"));
    let session = set_cookie(&res, "oxidocket_session=").unwrap();
    let who = oxidocket::auth::session::lookup(
        app.db(),
        &app.state.config.secret_key,
        session.split('=').nth(1).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(who.username, "erin");

    // Replay: same cookie, same state, same (still accepted by the IdP) code.
    let res = app
        .get(&callback)
        .header("cookie", &flow_cookie)
        .send()
        .await;
    assert_eq!(
        res.header("location"),
        Some("/login?sso_error=login_expired")
    );
    assert!(set_cookie(&res, "oxidocket_session=").is_none());
    assert_eq!(
        mock.token_requests.load(Ordering::SeqCst),
        2,
        "the mock really accepted the code twice"
    );
    let logins: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'auth.login'")
            .fetch_one(app.db())
            .await
            .unwrap();
    assert_eq!(logins, 1);
}
