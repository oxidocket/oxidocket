// SPDX-License-Identifier: MPL-2.0

//! Runtime configuration, read from `OXIDOCKET_*` environment variables.
//!
//! Twelve-factor style: everything a container needs is an env var, with safe
//! defaults for local development. Secrets are never logged (see `Debug`).

use std::{fmt, net::SocketAddr, path::PathBuf, time::Duration};

use crate::{auth::master_key::MasterKeyHash, converter::Converter};

/// [`Config::settings_wait`]: a change of the settings takes milliseconds.
const SETTINGS_WAIT: Duration = Duration::from_secs(1);
/// [`Config::notify_wait`]: most changes that hold a page or a ticket take
/// milliseconds, and a job that gives up costs little.
const NOTIFY_WAIT: Duration = Duration::from_millis(500);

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
    /// `OXIDOCKET_ADMIN_API_KEY_HASH`: SHA-256 (64 lowercase hex characters)
    /// of the master admin API key; unset, there is no such key. The key
    /// itself is never configured. See `auth::master_key`.
    pub admin_api_key_hash: Option<MasterKeyHash>,
    /// `OXIDOCKET_SECRET_KEY` (required): 32 random bytes, base64-encoded
    /// (`openssl rand -base64 32`). Encrypts personal data (email addresses)
    /// and stored secrets (SSO bind passwords, client secrets) before they
    /// reach the database, and keys the blind indexes used to look them up.
    /// Losing it makes that data unreadable: back it up with the database.
    pub secret_key: crate::crypto::SecretKey,
    /// `OXIDOCKET_FORCE_LOCAL_LOGIN=1`: emergency override that re-enables
    /// username/password login even if an administrator disabled it.
    pub force_local_login: bool,
    /// `OXIDOCKET_ALLOW_SIGNUP` (default false): allow self-registration.
    pub allow_signup: bool,
    /// `OXIDOCKET_TRUSTED_PROXY_HOPS` (default 0): how many reverse proxies
    /// (ingress, load balancer) append to `X-Forwarded-For`. The client IP is
    /// taken that many entries from the right; 0 ignores the header.
    pub trusted_proxy_hops: usize,
    /// How long a request waits for the instance settings while they change
    /// ([`SETTINGS_WAIT`]; only tests have another value).
    pub settings_wait: Duration,
    /// How long a job that notifies people waits for each lock before it goes
    /// back to the queue ([`NOTIFY_WAIT`]; tests wait longer, so that a slow
    /// machine changes nothing).
    pub notify_wait: Duration,
    /// Brute-force limits for login and signup.
    pub login_limits: LoginLimits,
    /// `OXIDOCKET_METRICS_LISTEN` (e.g. `0.0.0.0:9090`; unset or `off` disables):
    /// separate listener for Prometheus `/metrics`, never on the public port.
    pub metrics_listen: Option<SocketAddr>,
    /// `OXIDOCKET_METRICS_TOKEN`: if set, scrapes must send `Authorization: Bearer <token>`.
    pub metrics_token: Option<String>,
    /// `OXIDOCKET_DOCS_URL`: base URL of the documentation for this release
    /// (ends with `/`). Clients join relative doc paths such as
    /// `operations.md#upgrading` onto it. Unset: no doc links.
    pub docs_url: Option<String>,
    /// `OXIDOCKET_CONVERTER_URL`: the converter for previews of office
    /// documents; unset, there are none. Only here, not a setting: it gets the
    /// content of files. `OXIDOCKET_CONVERTER_PARALLEL` (default 1): how many
    /// documents it gets at once; the number of its replicas.
    pub converter: Option<Converter>,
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
            .field("admin_api_key_hash", &self.admin_api_key_hash)
            .field("force_local_login", &self.force_local_login)
            .field("allow_signup", &self.allow_signup)
            .field("trusted_proxy_hops", &self.trusted_proxy_hops)
            .field("login_limits", &self.login_limits)
            .field("metrics_listen", &self.metrics_listen)
            .field("docs_url", &self.docs_url)
            .field("converter", &self.converter)
            .finish_non_exhaustive()
    }
}

/// Failed-attempt limits within a sliding window, enforced in Postgres so
/// they hold across every pod.
///
/// The tight per-account limit is scoped to one client address (IPv6: one
/// /64), so a single anonymous attacker cannot lock a user out from
/// everywhere. Past `per_user` failures from all addresses, every further
/// attempt on the account is progressively delayed. At the much higher
/// `per_account` ceiling the account is locked until the window passes or an
/// admin unlocks it (see `api::auth::limiter`).
#[derive(Debug, Clone, Copy)]
pub struct LoginLimits {
    /// `OXIDOCKET_LOGIN_MAX_PER_USER` (default 10): failures per account from
    /// one client IP. Also the per-IP signup limit, the authenticated
    /// password-change limit, and the point where slow-down starts.
    pub per_user: u32,
    /// `OXIDOCKET_LOGIN_MAX_PER_IP` (default 50): failures per client IP.
    pub per_ip: u32,
    /// `OXIDOCKET_LOGIN_MAX_PER_ACCOUNT` (default 100): failures per account
    /// from all IPs together before it is locked for the rest of the window
    /// (admins can unlock with `POST /users/{id}/unlock`).
    pub per_account: u32,
    /// `OXIDOCKET_LOGIN_WINDOW_MINUTES` (default 15).
    pub window: Duration,
}

impl Default for LoginLimits {
    fn default() -> Self {
        Self {
            per_user: 10,
            per_ip: 50,
            per_account: 100,
            window: Duration::from_mins(15),
        }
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

/// Boolean flags accept `true/false`, `1/0`, `yes/no` and `on/off`.
fn flag(name: &str, default: bool) -> Result<bool, ConfigError> {
    match var(name).map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(default),
        Some(v) => match v.as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err(ConfigError(format!("{name}={v:?} is not a boolean"))),
        },
    }
}

/// `OXIDOCKET_LISTEN`, on its own so `oxidocket healthcheck` needs no other config.
pub fn listen_from_env() -> Result<SocketAddr, ConfigError> {
    parse("OXIDOCKET_LISTEN", SocketAddr::from(([0, 0, 0, 0], 8080)))
}

/// Scheme, host and port of an address.
pub(crate) fn origin(address: &str) -> Option<url::Origin> {
    url::Url::parse(address)
        .ok()
        .map(|u| u.origin())
        .filter(url::Origin::is_tuple)
}

/// Whether a base URL can only be opened on the machine the server runs on
/// (`localhost`, a loopback address, or the unspecified address).
pub fn is_local_url(url: &str) -> bool {
    match url::Url::parse(url).ok().as_ref().and_then(url::Url::host) {
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => false,
    }
}

impl Config {
    /// Interpret `OXIDOCKET_METRICS_LISTEN`: `host:port` enables the listener;
    /// unset, `off`, `false` or `disabled` leaves it off.
    /// Interpret `OXIDOCKET_DOCS_URL`: an `http(s)://` URL, normalised to end
    /// with `/` so relative paths join onto it.
    pub fn docs_url_from(value: Option<&str>) -> Result<Option<String>, ConfigError> {
        let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        let ok = (v.starts_with("https://") || v.starts_with("http://"))
            && v.len() > "https://".len()
            && !v.chars().any(|c| c.is_whitespace() || c.is_control());
        if !ok {
            return Err(ConfigError(format!(
                "OXIDOCKET_DOCS_URL={v:?} must be an http(s):// URL"
            )));
        }
        Ok(Some(if v.ends_with('/') {
            v.to_owned()
        } else {
            format!("{v}/")
        }))
    }

    /// Interpret `OXIDOCKET_SECRET_KEY`. The key is mandatory: without it the
    /// server could neither read nor write personal data, so it refuses to
    /// start instead of limping along unencrypted.
    pub fn secret_key_from(value: Option<&str>) -> Result<crate::crypto::SecretKey, ConfigError> {
        let v = value
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                ConfigError(
            "OXIDOCKET_SECRET_KEY is required: it encrypts email addresses and stored secrets. \
             Generate one with `openssl rand -base64 32`, keep it with your database backups, \
             and set it for every pod"
                .into(),
        )
            })?;
        v.parse()
            .map_err(|e| ConfigError(format!("OXIDOCKET_SECRET_KEY: {e}")))
    }

    /// Interpret `OXIDOCKET_ADMIN_API_KEY_HASH`. The error never repeats the
    /// value: it may be the key itself, pasted by mistake.
    pub fn admin_api_key_hash_from(
        value: Option<&str>,
    ) -> Result<Option<MasterKeyHash>, ConfigError> {
        let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        MasterKeyHash::parse(v).map(Some).ok_or_else(|| {
            ConfigError(
                "OXIDOCKET_ADMIN_API_KEY_HASH must be the SHA-256 hash of the key, as 64 \
                 lowercase hexadecimal characters, not the key itself. Make one with \
                 `ruby scripts/hash_api_key.rb`"
                    .into(),
            )
        })
    }

    pub fn metrics_listen_from(value: Option<&str>) -> Result<Option<SocketAddr>, ConfigError> {
        match value.map(str::trim) {
            None | Some("off" | "false" | "disabled") => Ok(None),
            Some(v) => v.parse().map(Some).map_err(|_| {
                ConfigError(format!(
                    "OXIDOCKET_METRICS_LISTEN={v:?} must be host:port or `off`"
                ))
            }),
        }
    }

    /// Interpret `OXIDOCKET_CONVERTER_URL`. The error never repeats the value.
    pub fn converter_from(
        url: Option<&str>,
        parallel: u16,
    ) -> Result<Option<Converter>, ConfigError> {
        let Some(url) = url.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        if !(1..=16).contains(&parallel) {
            return Err(ConfigError(
                "OXIDOCKET_CONVERTER_PARALLEL must be between 1 and 16".into(),
            ));
        }
        Converter::new(url, parallel)
            .map(Some)
            .map_err(|e| ConfigError(format!("OXIDOCKET_CONVERTER_URL {e}")))
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        let database_url = var("OXIDOCKET_DATABASE_URL")
            .or_else(|| var("DATABASE_URL"))
            .ok_or_else(|| ConfigError("OXIDOCKET_DATABASE_URL is required".into()))?;
        let listen = listen_from_env()?;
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
            admin_api_key_hash: Self::admin_api_key_hash_from(
                var("OXIDOCKET_ADMIN_API_KEY_HASH").as_deref(),
            )?,
            secret_key: Self::secret_key_from(var("OXIDOCKET_SECRET_KEY").as_deref())?,
            force_local_login: flag("OXIDOCKET_FORCE_LOCAL_LOGIN", false)?,
            allow_signup: flag("OXIDOCKET_ALLOW_SIGNUP", false)?,
            trusted_proxy_hops: parse("OXIDOCKET_TRUSTED_PROXY_HOPS", 0)?,
            settings_wait: SETTINGS_WAIT,
            notify_wait: NOTIFY_WAIT,
            login_limits: LoginLimits {
                per_user: parse("OXIDOCKET_LOGIN_MAX_PER_USER", 10)?,
                per_ip: parse("OXIDOCKET_LOGIN_MAX_PER_IP", 50)?,
                per_account: parse("OXIDOCKET_LOGIN_MAX_PER_ACCOUNT", 100)?,
                window: Duration::from_mins(parse("OXIDOCKET_LOGIN_WINDOW_MINUTES", 15u64)?),
            },
            metrics_listen: Self::metrics_listen_from(var("OXIDOCKET_METRICS_LISTEN").as_deref())?,
            metrics_token: var("OXIDOCKET_METRICS_TOKEN"),
            docs_url: Self::docs_url_from(var("OXIDOCKET_DOCS_URL").as_deref())?,
            converter: Self::converter_from(
                var("OXIDOCKET_CONVERTER_URL").as_deref(),
                parse("OXIDOCKET_CONVERTER_PARALLEL", 1)?,
            )?,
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
            admin_api_key_hash: None,
            secret_key: crate::crypto::SecretKey::from_bytes([7; 32]),
            force_local_login: false,
            allow_signup: false,
            trusted_proxy_hops: 0,
            settings_wait: SETTINGS_WAIT,
            notify_wait: Duration::from_secs(60),
            login_limits: LoginLimits::default(),
            metrics_listen: None,
            metrics_token: None,
            docs_url: None,
            converter: None,
        }
    }

    /// Cookies get the `Secure` flag whenever we are served over HTTPS.
    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_urls_are_recognized() {
        for local in [
            "http://localhost:8080",
            "https://LOCALHOST",
            "http://oxi.localhost",
            "http://127.0.0.1:8080",
            "http://127.1.2.3",
            "http://0.0.0.0:8080",
            "http://[::1]:8080",
        ] {
            assert!(is_local_url(local), "{local}");
        }
        for other in [
            "https://pm.example.com",
            "http://10.0.0.5",
            "https://localhost.example.com",
        ] {
            assert!(!is_local_url(other), "{other}");
        }
    }

    #[test]
    fn there_is_no_converter_unless_it_is_configured() {
        for unset in [None, Some(""), Some("  ")] {
            assert!(Config::converter_from(unset, 1).unwrap().is_none());
        }
        let on = Config::converter_from(Some("http://converter:3000"), 2).unwrap();
        assert_eq!(on.unwrap().parallel, 2);
        for (url, parallel) in [
            ("http://converter:3000", 0),
            ("http://converter:3000", 17),
            ("http://me:hunter2@converter", 1),
        ] {
            let error = Config::converter_from(Some(url), parallel).unwrap_err();
            assert!(!error.to_string().contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn the_secret_key_is_mandatory_and_validated() {
        let missing = Config::secret_key_from(None).unwrap_err().to_string();
        assert!(
            missing.contains("OXIDOCKET_SECRET_KEY is required"),
            "{missing}"
        );
        assert!(missing.contains("openssl rand -base64 32"), "{missing}");
        assert!(Config::secret_key_from(Some("   ")).is_err());
        assert!(Config::secret_key_from(Some("not base64!")).is_err());
        let short = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [1u8; 16]);
        assert!(Config::secret_key_from(Some(&short)).is_err());
        let ok = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [1u8; 32]);
        assert!(Config::secret_key_from(Some(&ok)).is_ok());
    }

    #[test]
    fn a_malformed_admin_key_hash_is_refused_without_repeating_it() {
        let hash = "ab".repeat(32);
        for unset in [None, Some(""), Some("  ")] {
            assert!(Config::admin_api_key_hash_from(unset).unwrap().is_none());
        }
        // Secrets made from files often end in a newline.
        for ok in [hash.clone(), format!("{hash}\n")] {
            assert!(
                Config::admin_api_key_hash_from(Some(&ok))
                    .unwrap()
                    .is_some()
            );
        }
        let key = format!("odk_{}", "A".repeat(43));
        for bad in [&key, "nonsense", &hash.to_uppercase(), &hash[..62]] {
            let error = Config::admin_api_key_hash_from(Some(bad))
                .unwrap_err()
                .to_string();
            assert!(error.contains("OXIDOCKET_ADMIN_API_KEY_HASH"), "{error}");
            assert!(!error.contains(bad), "{error}");
        }
    }

    #[test]
    fn debug_output_does_not_contain_the_admin_key_hash() {
        let mut config = Config::for_tests("postgres://unused");
        config.admin_api_key_hash =
            Config::admin_api_key_hash_from(Some(&"ab".repeat(32))).unwrap();
        let shown = format!("{config:?}");
        assert!(
            shown.contains("admin_api_key_hash: Some(<redacted>)"),
            "{shown}"
        );
        // Neither as text nor as the bytes (0xab is 171).
        assert!(!shown.contains("abab") && !shown.contains("171"), "{shown}");
    }
}
