// SPDX-License-Identifier: MPL-2.0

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
    auth::{
        self,
        password::{self, By},
        token,
    },
    config::Config,
    state::AppState,
    users::{self, email, external, name},
};
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const ANY_ID: &str = "01936f7e-4c2a-7d10-9b3e-5a4f2c1d0e8b";

/// A documented path with every `{parameter}` replaced by an id nothing has,
/// to call each operation of the OpenAPI document.
pub fn fill_path(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find('}')
            .map_or(rest.len(), |e| start + e + 1);
        out.push_str(ANY_ID);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Every Rust file of the server: its path in `src`, and its text.
pub fn sources() -> Vec<(String, String)> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut dirs = vec![src.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path.strip_prefix(&src).expect("in src").to_string_lossy();
                found.push((
                    name.into_owned(),
                    std::fs::read_to_string(&path).expect("a text"),
                ));
            }
        }
    }
    found.sort();
    found
}

/// Rows of `tables` that this session read so far, to test that a query uses
/// an index. The count can include earlier transactions: compare two of them.
pub async fn rows_read(conn: &mut sqlx::PgConnection, tables: &[&str]) -> i64 {
    sqlx::query_scalar(
        "SELECT sum(seq_tup_read + COALESCE(idx_tup_fetch, 0))::bigint
           FROM pg_stat_xact_user_tables WHERE relname = ANY($1)",
    )
    .bind(tables)
    .fetch_one(conn)
    .await
    .expect("statistics are readable")
}

/// How many blocks of the test's database `work` touches, whichever
/// connections of its [`own_pool`] it uses, and whatever triggers and foreign
/// keys do. Unlike the time, this does not depend on what else runs.
pub async fn blocks_touched<T>(pool: &PgPool, work: impl Future<Output = T>) -> (i64, T) {
    let so_far = async || -> i64 {
        // A connection reports what it did when it gets to it: ask all of them.
        let all = (0..OWN_CONNECTIONS).map(|_| pool.acquire());
        for conn in futures_util::future::join_all(all).await {
            sqlx::query("SELECT pg_stat_force_next_flush()")
                .execute(&mut *conn.expect("a connection"))
                .await
                .expect("reported");
        }
        sqlx::query_scalar(
            "SELECT blks_hit + blks_read FROM pg_stat_database WHERE datname = current_database()",
        )
        .fetch_one(pool)
        .await
        .expect("statistics are readable")
    };
    let before = so_far().await;
    let out = work.await;
    (so_far().await - before, out)
}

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

/// The hash of the password of every test user, made once: they are slow, and
/// wait for each other.
pub async fn password_hash() -> &'static str {
    static HASH: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    let make = || async {
        let hash = password::hash(By::SERVER, "password123!".into());
        hash.await.expect("hash")
    };
    HASH.get_or_init(make).await
}

/// An app whose operator set the hash of the returned key.
pub fn app_with_key(pool: PgPool) -> (TestApp, String) {
    let key = token::generate(token::API_TOKEN_PREFIX);
    let mut config = Config::for_tests("postgres://unused");
    // Nobody can be invited to a server on localhost.
    config.public_url = "https://oxi.example".into();
    config.admin_api_key_hash =
        Config::admin_api_key_hash_from(Some(&hex::encode(token::hash(&key)))).expect("a hash");
    (TestApp::with_config(pool, config), key)
}

const OWN_CONNECTIONS: u32 = 5;

/// The test's database with connections of its own. The pools that
/// `sqlx::test` hands out share 20 connections in each test binary, so tests
/// that hold one while they wait for another can wait for each other. What such
/// a pool has taken of the 20 goes back only at the end of its test, even if its
/// connections are closed before. Close your own pool at the end, or the
/// database cannot be deleted.
pub async fn own_pool(pool: PgPool) -> PgPool {
    own_pool_with(pool.connect_options().as_ref().clone()).await
}

pub async fn own_pool_with(options: sqlx::postgres::PgConnectOptions) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(OWN_CONNECTIONS)
        .connect_with(options)
        .await
        .expect("a pool")
}

/// `ask` again while the server is too busy (429, 503), as people are told to.
/// On a busy computer that can take a while, but not without end.
pub async fn until_answered(ask: impl AsyncFn() -> TestResponse) -> TestResponse {
    let answered = async {
        loop {
            let res = ask().await;
            if !matches!(res.status.as_u16(), 429 | 503) {
                return res;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let answered = tokio::time::timeout(std::time::Duration::from_mins(3), answered).await;
    answered.expect("the server stays too busy")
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

    /// What the badge of `user` shows. The server counts for 2 seconds at most,
    /// which a busy computer can exceed however little there is to count.
    pub async fn unread(&self, user: &TestUser) -> i64 {
        let ask = async || {
            self.get("/api/v1/notifications/unread-count")
                .token(user)
                .send()
                .await
        };
        let res = until_answered(ask).await;
        res.assert_status(200);
        res.json["unread"].as_i64().expect("a number")
    }

    /// Wait until a statement of this test's database waits for a lock.
    pub async fn someone_waits_for_a_lock(&self) {
        self.waiting_for_a_lock(1).await;
    }

    /// Wait until `n` statements of this test's database wait for a lock.
    pub async fn waiting_for_a_lock(&self, n: i64) {
        let waiting = async {
            while sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM pg_stat_activity
                  WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(self.db())
            .await
            .expect("pg_stat_activity is readable")
                < n
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), waiting)
            .await
            .expect("nobody waited for a lock");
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
        self.state.directory.invalidate();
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

    /// The id of the user with this username (found through its blind index:
    /// the `username` column holds a placeholder).
    pub async fn id_of(&self, username: &str) -> Uuid {
        users::id_by_username(self.db(), &self.state.config.secret_key, username)
            .await
            .expect("query")
            .unwrap_or_else(|| panic!("no user {username}"))
    }

    /// Change a user's username as the application stores it (sealed, with
    /// its blind index). Tests must not write the `username` column.
    pub async fn set_username(&self, id: Uuid, username: &str) {
        let current = users::get(self.db(), &self.state.config.secret_key, id)
            .await
            .expect("user");
        self.set_names(id, username, &current.display_name).await;
    }

    /// Seal a user's username and display name again for the row `id` (after a
    /// test changed the id itself, which they are bound to).
    pub async fn set_names(&self, id: Uuid, username: &str, display_name: &str) {
        let sealed = name::seal(
            &self.state.config.secret_key,
            id,
            username,
            display_name,
            None,
        );
        sqlx::query(
            "UPDATE users SET username_ct = $2, username_bidx = $3, display_name_ct = $4 WHERE id = $1",
        )
        .bind(id)
        .bind(&sealed.username.ct)
        .bind(&sealed.username.bidx)
        .bind(&sealed.display_name)
        .execute(self.db())
        .await
        .expect("set names");
        self.state.directory.invalidate();
    }

    /// The address of the newest session, decrypted.
    pub async fn latest_session_ip(&self) -> Option<String> {
        let (id, ct): (Uuid, Option<Vec<u8>>) =
            sqlx::query_as("SELECT id, ip_ct FROM sessions ORDER BY created_at DESC LIMIT 1")
                .fetch_one(self.db())
                .await
                .expect("a session");
        ct.map(|ct| {
            auth::session::IP
                .open(&self.state.config.secret_key, id, &ct)
                .expect("opens")
        })
    }

    /// A user's decrypted email address.
    pub async fn email_of(&self, id: Uuid) -> Option<String> {
        users::get(self.db(), &self.state.config.secret_key, id)
            .await
            .expect("user")
            .email
    }

    /// Insert an active local user (password `password123!`) with an API token
    /// that reaches all that its owner does, personal spaces included.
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
        let hash = password_hash().await;
        let stored = email::seal(
            &self.state.config.secret_key,
            id,
            &format!("{username}@example.com"),
        );
        let names = name::seal(
            &self.state.config.secret_key,
            id,
            username,
            &username.to_uppercase(),
            None,
        );
        sqlx::query(
            "INSERT INTO users (id, username_ct, username_bidx, email_ct, email_bidx,
                                display_name_ct, password_hash, is_admin)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(&names.username.ct)
        .bind(&names.username.bidx)
        .bind(&stored.ct)
        .bind(&stored.bidx)
        .bind(&names.display_name)
        .bind(hash)
        .bind(is_admin)
        .execute(self.db())
        .await
        .expect("insert user");
        let raw = token::generate(token::API_TOKEN_PREFIX);
        let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_owned()).collect();
        sqlx::query(
            "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix, scopes, mcp_grants)
             VALUES ($1, $2, 'test', $3, $4, $5, '{spaces.include}')",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(token::hash(&raw))
        .bind(&raw[..8])
        .bind(scopes)
        .execute(self.db())
        .await
        .expect("insert token");
        // Written straight into the table: tell the cached directory.
        self.state.directory.invalidate();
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

    /// The user as they are signed on in a browser: what they do as `.token(..)`
    /// is by a session.
    pub async fn in_person(&self, user: &TestUser) -> TestUser {
        TestUser {
            id: user.id,
            username: user.username.clone(),
            token: format!("{SESSION}{}", self.session(user).await),
        }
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

/// Marks the `token` of a user who is signed on.
const SESSION: &str = "session ";

impl TestUser {
    /// The header that a request of theirs carries.
    pub fn credential(&self) -> (header::HeaderName, String) {
        match self.token.strip_prefix(SESSION) {
            Some(cookie) => (header::COOKIE, format!("{}={cookie}", auth::SESSION_COOKIE)),
            None => (header::AUTHORIZATION, format!("Bearer {}", self.token)),
        }
    }
}

pub struct RequestBuilder<'a> {
    app: &'a TestApp,
    builder: axum::http::request::Builder,
    body: Body,
}

impl RequestBuilder<'_> {
    /// As the user: by their API token, or by a session if they are
    /// [`TestApp::in_person`].
    pub fn token(mut self, user: &TestUser) -> Self {
        let (name, value) = user.credential();
        if name == header::COOKIE {
            self = self.header(auth::CSRF_HEADER, auth::CSRF_VALUE);
        }
        self.builder = self.builder.header(name, value);
        self
    }

    /// Authenticate with a raw bearer key that belongs to no test user.
    pub fn bearer(self, key: &str) -> Self {
        self.header("authorization", &format!("Bearer {key}"))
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

    /// The answer as it comes, with its body not read yet.
    pub async fn response(self) -> axum::response::Response {
        let req = self.builder.body(self.body).expect("request");
        let answered = self.app.router.clone().oneshot(req).await;
        answered.expect("infallible")
    }

    pub async fn send(self) -> TestResponse {
        let res = self.response().await;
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
