//! Runtime configuration, read from `OXIDOCKET_*` environment variables.
//!
//! Twelve-factor style: everything a container needs is an env var, with safe
//! defaults for local development. Secrets are never logged (see `Debug`).

use std::{fmt, net::SocketAddr, path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct Config {
    /// `OXIDOCKET_DATABASE_URL` (falls back to `DATABASE_URL`).
    pub database_url: String,
    /// `OXIDOCKET_LISTEN` (default `0.0.0.0:8080`).
    pub listen: SocketAddr,
    /// `OXIDOCKET_PUBLIC_URL`: externally visible base URL, used for SSO
    /// callbacks, links in emails, and cookie security decisions.
    pub public_url: String,
    /// `OXIDOCKET_UI_DIR`: directory holding the built web UI (optional).
    pub ui_dir: Option<PathBuf>,
    /// `OXIDOCKET_DB_MAX_CONNECTIONS` (default 20).
    pub db_max_connections: u32,
    /// `OXIDOCKET_SESSION_TTL_HOURS` (default 336 = 14 days).
    pub session_ttl: Duration,
    /// `OXIDOCKET_REDIS_URL`: optional; when unset, Postgres coordinates.
    pub redis_url: Option<String>,
    /// `OXIDOCKET_WORKERS` (default 4): background job concurrency per pod.
    pub workers: usize,
    /// `OXIDOCKET_LOG_FORMAT`: `json` (default in containers) or `pretty`.
    pub log_json: bool,
    /// `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD`: if set and no users exist, an
    /// `admin` account is created on startup with this password.
    pub bootstrap_admin_password: Option<String>,
    /// `OXIDOCKET_SECRET_KEY`: 32 random bytes, base64-encoded (`openssl rand
    /// -base64 32`). Encrypts stored secrets such as SSO bind passwords and
    /// client secrets. Required before secrets can be saved or used.
    pub secret_key: Option<crate::sso::secrets::SecretKey>,
    /// `OXIDOCKET_FORCE_LOCAL_LOGIN=1`: emergency override that re-enables
    /// username/password login even if an administrator disabled it.
    pub force_local_login: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"<redacted>")
            .field("listen", &self.listen)
            .field("public_url", &self.public_url)
            .field("ui_dir", &self.ui_dir)
            .field("db_max_connections", &self.db_max_connections)
            .field("session_ttl", &self.session_ttl)
            .field("redis_url", &self.redis_url.as_ref().map(|_| "<redacted>"))
            .field("workers", &self.workers)
            .field("log_json", &self.log_json)
            .field("force_local_login", &self.force_local_login)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("invalid configuration: {0}")]
pub struct ConfigError(String);

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T, ConfigError> {
    match var(name) {
        Some(v) => v
            .parse()
            .map_err(|_| ConfigError(format!("{name}={v:?} could not be parsed"))),
        None => Ok(default),
    }
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let database_url = var("OXIDOCKET_DATABASE_URL")
            .or_else(|| var("DATABASE_URL"))
            .ok_or_else(|| ConfigError("OXIDOCKET_DATABASE_URL is required".into()))?;
        let listen = parse("OXIDOCKET_LISTEN", SocketAddr::from(([0, 0, 0, 0], 8080)))?;
        let public_url = var("OXIDOCKET_PUBLIC_URL")
            .unwrap_or_else(|| format!("http://localhost:{}", listen.port()))
            .trim_end_matches('/')
            .to_owned();
        Ok(Self {
            database_url,
            listen,
            public_url,
            ui_dir: var("OXIDOCKET_UI_DIR").map(PathBuf::from),
            db_max_connections: parse("OXIDOCKET_DB_MAX_CONNECTIONS", 20)?,
            session_ttl: Duration::from_secs(parse("OXIDOCKET_SESSION_TTL_HOURS", 336u64)? * 3600),
            redis_url: var("OXIDOCKET_REDIS_URL"),
            workers: parse("OXIDOCKET_WORKERS", 4)?,
            log_json: var("OXIDOCKET_LOG_FORMAT").is_none_or(|f| f != "pretty"),
            bootstrap_admin_password: var("OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD"),
            secret_key: var("OXIDOCKET_SECRET_KEY")
                .map(|v| v.parse())
                .transpose()
                .map_err(|e| ConfigError(format!("OXIDOCKET_SECRET_KEY: {e}")))?,
            force_local_login: var("OXIDOCKET_FORCE_LOCAL_LOGIN")
                .is_some_and(|v| v == "1" || v == "true"),
        })
    }

    /// Configuration for tests: no listener, no UI, Postgres coordination.
    pub fn for_tests(database_url: impl Into<String>) -> Self {
        Self {
            database_url: database_url.into(),
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            public_url: "http://localhost:8080".into(),
            ui_dir: None,
            db_max_connections: 5,
            session_ttl: Duration::from_secs(3600),
            redis_url: None,
            workers: 1,
            log_json: false,
            bootstrap_admin_password: None,
            secret_key: Some(crate::sso::secrets::SecretKey::from_bytes([7; 32])),
            force_local_login: false,
        }
    }

    /// Cookies get the `Secure` flag whenever we are served over HTTPS.
    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }
}
