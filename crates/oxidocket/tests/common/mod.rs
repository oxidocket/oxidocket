//! Shared integration-test harness. Every API test goes through the real
//! router (all middleware included) against a fresh, migrated database:
//!
//! ```ignore
//! #[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
//! async fn creates_project(pool: PgPool) {
//!     let app = TestApp::new(pool);
//!     let alice = app.user("alice").await;
//!     let res = app.post("/api/v1/projects").token(&alice).json(json!({..})).send().await;
//!     res.assert_status(201);
//! }
//! ```
#![allow(dead_code)]

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use oxidocket::{
    auth::{self, token},
    config::Config,
    state::AppState,
    users::{self, email, external},
};
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

pub struct TestApp {
    pub state: AppState,
    pub router: Router,
}

/// A test user with a full-access API token.
#[derive(Clone, Debug)]
pub struct TestUser {
    pub id: Uuid,
    pub username: String,
    pub token: String,
}

impl TestApp {
    pub fn new(pool: PgPool) -> Self {
        Self::with_config(pool, Config::for_tests("postgres://unused"))
    }

    /// Like [`new`](Self::new) with a customised configuration.
    pub fn with_config(pool: PgPool, config: Config) -> Self {
        let state = AppState::new(pool, config);
        let router = oxidocket::app::build(&state);
        Self { state, router }
    }

    /// Deliver events to this pod through Postgres, as `serve` does (needed
    /// by tests that rely on caches being invalidated by events). Holds one
    /// connection, so only the tests that need it ask for it.
    pub async fn listen_for_events(&self) {
        self.state.events.spawn_listener(self.db().clone());
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }

    pub fn db(&self) -> &PgPool {
        &self.state.db
    }

    /// Set (or clear) a user's email address as the application stores it:
    /// sealed, with its blind index. Tests must not write the `email` column.
    pub async fn set_email(&self, id: Uuid, email: Option<&str>) {
        let stored = email.map(|e| email::seal(&self.state.config.secret_key, id, e));
        sqlx::query("UPDATE users SET email_ct = $2, email_bidx = $3 WHERE id = $1")
            .bind(id)
            .bind(stored.as_ref().map(|s| &s.ct))
            .bind(stored.as_ref().map(|s| &s.bidx))
            .execute(self.db())
            .await
            .expect("set email");
        self.state.emails.invalidate();
    }

    /// Link a user to an identity-provider identity as the application stores
    /// it (sealed, with its blind index and provider). Tests must not write
    /// the `external_id` column.
    pub async fn set_external_id(&self, id: Uuid, auth_source: &str, external_id: &str) {
        let c = external::seal(&self.state.config.secret_key, id, external_id);
        sqlx::query(
            "UPDATE users SET auth_source = $2, external_id_ct = $3, external_id_bidx = $4,
                external_provider_id = $5 WHERE id = $1",
        )
        .bind(id)
        .bind(auth_source)
        .bind(&c.stored.ct)
        .bind(&c.stored.bidx)
        .bind(c.provider)
        .execute(self.db())
        .await
        .expect("set external id");
    }

    /// A user's decrypted identity-provider identity (`<provider id>:<subject>`).
    pub async fn external_id_of(&self, id: Uuid) -> Option<String> {
        let ct: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT external_id_ct FROM users WHERE id = $1")
                .bind(id)
                .fetch_one(self.db())
                .await
                .expect("user");
        ct.map(|ct| external::open(&self.state.config.secret_key, id, &ct).expect("opens"))
    }

    /// A user's decrypted email address.
    pub async fn email_of(&self, id: Uuid) -> Option<String> {
        users::get(self.db(), &self.state.config.secret_key, id)
            .await
            .expect("user")
            .email
    }

    /// Insert an active local user (password `password123!`) with an API token.
    pub async fn user(&self, username: &str) -> TestUser {
        self.create_user(username, false, &[]).await
    }

    pub async fn admin(&self, username: &str) -> TestUser {
        self.create_user(username, true, &[]).await
    }

    /// A user whose token has only the given scopes (e.g. `["read"]`).
    pub async fn user_with_scopes(&self, username: &str, scopes: &[&str]) -> TestUser {
        self.create_user(username, false, scopes).await
    }

    async fn create_user(&self, username: &str, is_admin: bool, scopes: &[&str]) -> TestUser {
        let id = Uuid::now_v7();
        let hash = auth::password::hash("password123!".into())
            .await
            .expect("hash");
        let stored = email::seal(
            &self.state.config.secret_key,
            id,
            &format!("{username}@example.com"),
        );
        sqlx::query(
            "INSERT INTO users (id, username, email_ct, email_bidx, display_name, password_hash, is_admin)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(username)
        .bind(&stored.ct)
        .bind(&stored.bidx)
        .bind(username.to_uppercase())
        .bind(hash)
        .bind(is_admin)
        .execute(self.db())
        .await
        .expect("insert user");
        let raw = token::generate(token::API_TOKEN_PREFIX);
        let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_owned()).collect();
        sqlx::query(
            "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes)
             VALUES ($1, $2, 'test', $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(token::hash(&raw))
        .bind(&raw[..8])
        .bind(scopes)
        .execute(self.db())
        .await
        .expect("insert token");
        TestUser {
            id,
            username: username.to_owned(),
            token: raw,
        }
    }

    /// A new key for an existing user, made for the `/mcp` endpoint only: the
    /// given grants and (like the API creates it) the `mcp` scope marker, so
    /// it has no REST access.
    pub async fn mcp_key(&self, user: &TestUser, grants: &[&str]) -> TestUser {
        self.key_with(user, &["mcp"], grants).await
    }

    /// A new key for an existing user with explicit scopes and MCP grants.
    pub async fn key_with(&self, user: &TestUser, scopes: &[&str], grants: &[&str]) -> TestUser {
        let raw = token::generate(token::API_TOKEN_PREFIX);
        sqlx::query(
            "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes, mcp_grants)
             VALUES ($1, $2, 'test-key', $3, $4, $5, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(user.id)
        .bind(token::storage_hash(&raw, scopes == ["mcp"]))
        .bind(&raw[..8])
        .bind(scopes.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
        .bind(grants.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
        .execute(self.db())
        .await
        .expect("insert key");
        TestUser {
            id: user.id,
            username: user.username.clone(),
            token: raw,
        }
    }

    /// Create a browser session; returns the raw cookie value.
    pub async fn session(&self, user: &TestUser) -> String {
        let cookie =
            auth::session::create(self.db(), &self.state.config, user.id, Some("test"), None)
                .await
                .expect("session");
        cookie.value().to_owned()
    }

    pub fn get(&self, path: &str) -> RequestBuilder<'_> {
        self.request(Method::GET, path)
    }
    pub fn post(&self, path: &str) -> RequestBuilder<'_> {
        self.request(Method::POST, path)
    }
    pub fn put(&self, path: &str) -> RequestBuilder<'_> {
        self.request(Method::PUT, path)
    }
    pub fn patch(&self, path: &str) -> RequestBuilder<'_> {
        self.request(Method::PATCH, path)
    }
    pub fn delete(&self, path: &str) -> RequestBuilder<'_> {
        self.request(Method::DELETE, path)
    }

    pub fn request(&self, method: Method, path: &str) -> RequestBuilder<'_> {
        RequestBuilder {
            app: self,
            builder: Request::builder().method(method).uri(path),
            body: Body::empty(),
        }
    }
}

pub struct RequestBuilder<'a> {
    app: &'a TestApp,
    builder: axum::http::request::Builder,
    body: Body,
}

impl RequestBuilder<'_> {
    pub fn token(mut self, user: &TestUser) -> Self {
        self.builder = self
            .builder
            .header(header::AUTHORIZATION, format!("Bearer {}", user.token));
        self
    }

    /// Authenticate with a session cookie, including the CSRF header the UI sends.
    pub fn session(self, cookie: &str) -> Self {
        self.session_without_csrf(cookie)
            .header(auth::CSRF_HEADER, auth::CSRF_VALUE)
    }

    pub fn session_without_csrf(mut self, cookie: &str) -> Self {
        self.builder = self
            .builder
            .header(header::COOKIE, format!("{}={cookie}", auth::SESSION_COOKIE));
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.builder = self.builder.header(name, value);
        self
    }

    #[allow(clippy::needless_pass_by_value)] // ergonomic: `.json(json!({..}))`
    pub fn json(mut self, value: Value) -> Self {
        self.builder = self
            .builder
            .header(header::CONTENT_TYPE, "application/json");
        self.body = Body::from(value.to_string());
        self
    }

    pub fn body(mut self, content_type: &str, bytes: impl Into<Body>) -> Self {
        self.builder = self.builder.header(header::CONTENT_TYPE, content_type);
        self.body = bytes.into();
        self
    }

    pub async fn send(self) -> TestResponse {
        let req = self.builder.body(self.body).expect("request");
        let res = self
            .app
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("infallible");
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        TestResponse {
            status,
            headers,
            bytes,
            json,
        }
    }
}

#[derive(Debug)]
pub struct TestResponse {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub bytes: Vec<u8>,
    pub json: Value,
}

impl TestResponse {
    #[track_caller]
    pub fn assert_status(&self, expected: u16) -> &Self {
        assert_eq!(
            self.status.as_u16(),
            expected,
            "unexpected status; body: {}",
            String::from_utf8_lossy(&self.bytes)
        );
        self
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}
