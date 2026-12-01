//! The "doctor": named health checks with a status and a human hint, so an
//! administrator can see at a glance what needs attention and how to fix it.
//!
//! Gathering facts (database, environment, request) is separate from judging
//! them: [`checks`] is a pure function, unit-tested without touching the
//! environment.

use serde::Serialize;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Check {
    /// Stable identifier, e.g. `public_url_https`.
    pub id: &'static str,
    /// Short human title.
    pub title: &'static str,
    pub status: Status,
    /// What was found and, when not ok, what to do about it.
    pub hint: String,
    /// Where to read more (relative to the docs root).
    pub docs: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKey {
    Missing,
    /// Set, but not 32 bytes of base64.
    Malformed,
    Present,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bootstrap {
    /// `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` is not set.
    Unset,
    /// Set, and the `admin` account still uses that password.
    StillInUse,
    /// Set, but no longer the password of `admin`.
    Changed,
}

/// Everything the checks look at.
#[derive(Debug, Clone)]
pub struct Facts {
    pub public_url: String,
    pub secret_key: SecretKey,
    pub trusted_proxy_hops: usize,
    /// This request (or a recent one on this pod) carried `X-Forwarded-For`.
    pub forwarded_for_seen: bool,
    pub active_admins: i64,
    pub bootstrap: Bootstrap,
    pub oldest_queued_secs: f64,
    pub expired_leases: i64,
    pub failed_jobs_24h: i64,
    /// Queued kinds that no handler on this pod can run.
    pub unhandled_kinds: Vec<String>,
    /// Migrations this binary has that the database lacks.
    pub pending_migrations: Vec<i64>,
    /// Migrations in the database this binary does not know (a newer release).
    pub unknown_migrations: Vec<i64>,
    pub failed_migrations: Vec<i64>,
    pub maintenance: bool,
    pub signup_open_to_anyone: bool,
    /// Stored settings that could not be used (`key: reason`).
    pub settings_problems: Vec<String>,
}

/// Queue waits above these are suspicious / alarming.
pub const STUCK_WARN_SECS: f64 = 600.0;
pub const STUCK_FAIL_SECS: f64 = 3600.0;

fn check(
    id: &'static str,
    title: &'static str,
    status: Status,
    hint: impl Into<String>,
    docs: &'static str,
) -> Check {
    Check {
        id,
        title,
        status,
        hint: hint.into(),
        docs,
    }
}

const CONFIG_DOCS: &str = "operations.md#configuration-reference";

fn list(v: &[i64]) -> String {
    v.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
}

#[allow(clippy::too_many_lines)] // one flat list of independent checks
pub fn checks(f: &Facts) -> Vec<Check> {
    use Status::{Fail, Ok, Warn};
    let mut out = Vec::new();

    let https = f.public_url.starts_with("https://");
    let local = f.public_url.contains("://localhost") || f.public_url.contains("://127.0.0.1");
    out.push(match (https, local) {
        (true, _) => check("public_url_https", "Public URL uses HTTPS", Ok,
            format!("OXIDOCKET_PUBLIC_URL is {}.", f.public_url), CONFIG_DOCS),
        (false, true) => check("public_url_https", "Public URL uses HTTPS", Warn,
            format!("OXIDOCKET_PUBLIC_URL is {}. Fine for local development; in production set it to the https:// address users open, or session cookies are sent without the Secure flag.", f.public_url), CONFIG_DOCS),
        (false, false) => check("public_url_https", "Public URL uses HTTPS", Fail,
            format!("OXIDOCKET_PUBLIC_URL is {}. Serve OxiDocket over TLS and set the https:// URL, or session cookies travel unencrypted.", f.public_url), CONFIG_DOCS),
    });

    out.push(match f.secret_key {
        SecretKey::Present => check("secret_key", "Secret key configured", Ok,
            "OXIDOCKET_SECRET_KEY is set. Back it up with the database.", CONFIG_DOCS),
        SecretKey::Missing => check("secret_key", "Secret key configured", Warn,
            "OXIDOCKET_SECRET_KEY is not set, so SSO providers cannot be saved. Generate one with `openssl rand -base64 32` and keep it with your database backups.", CONFIG_DOCS),
        SecretKey::Malformed => check("secret_key", "Secret key configured", Fail,
            "OXIDOCKET_SECRET_KEY is not 32 bytes of base64. Generate one with `openssl rand -base64 32`.", CONFIG_DOCS),
    });

    out.push(match (f.trusted_proxy_hops, f.forwarded_for_seen) {
        (0, true) => check("trusted_proxy_hops", "Client IPs behind a proxy", Warn,
            "Requests arrive with X-Forwarded-For while OXIDOCKET_TRUSTED_PROXY_HOPS is 0. If a proxy or load balancer really is in front of the pods, every client appears to come from it and shares one login rate limit: set the variable to the number of proxies. Clients can send this header themselves, so never raise it without a proxy, or they could spoof their address.", CONFIG_DOCS),
        (0, false) => check("trusted_proxy_hops", "Client IPs behind a proxy", Ok,
            "No proxy detected; client addresses are taken from the connection.", CONFIG_DOCS),
        (n, true) => check("trusted_proxy_hops", "Client IPs behind a proxy", Ok,
            format!("Client addresses are read {n} hop(s) from the right of X-Forwarded-For."), CONFIG_DOCS),
        (n, false) => check("trusted_proxy_hops", "Client IPs behind a proxy", Warn,
            format!("OXIDOCKET_TRUSTED_PROXY_HOPS is {n} but requests arrive without X-Forwarded-For. If nothing proxies the pods, set it to 0; otherwise clients may be able to spoof their address."), CONFIG_DOCS),
    });

    out.push(match f.active_admins {
        n if n <= 0 => check("admins", "More than one administrator", Fail,
            "There is no active administrator.", "operations.md#locked-out-accounts"),
        1 => check("admins", "More than one administrator", Warn,
            "Only one active administrator. If that account is locked out or its owner leaves, nobody can administer the instance. Promote a second person.", "operations.md#locked-out-accounts"),
        n => check("admins", "More than one administrator", Ok,
            format!("{n} active administrators."), "operations.md#locked-out-accounts"),
    });

    out.push(match f.bootstrap {
        Bootstrap::Unset => check("bootstrap_password", "Bootstrap password retired", Ok,
            "OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD is not set.", CONFIG_DOCS),
        Bootstrap::StillInUse => check("bootstrap_password", "Bootstrap password retired", Fail,
            "The `admin` account still uses the password from OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD, which sits in your deployment configuration. Change the password, then remove the variable.", CONFIG_DOCS),
        Bootstrap::Changed => check("bootstrap_password", "Bootstrap password retired", Warn,
            "OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD is still set. It is only needed for the first start; remove it from the deployment.", CONFIG_DOCS),
    });

    let age = f.oldest_queued_secs;
    let mut job_problems = Vec::new();
    if age >= STUCK_WARN_SECS {
        job_problems.push(format!(
            "the oldest runnable job has waited {} minutes",
            (age / 60.0).round()
        ));
    }
    if f.expired_leases > 0 {
        job_problems.push(format!(
            "{} running job(s) lost their worker and will be re-queued",
            f.expired_leases
        ));
    }
    out.push(if job_problems.is_empty() {
        check("jobs_stuck", "Background jobs flowing", Ok, "The job queue is moving.", "operations.md#metrics")
    } else {
        let status = if age >= STUCK_FAIL_SECS { Fail } else { Warn };
        check("jobs_stuck", "Background jobs flowing", status,
            format!("{}. Check that pods are running workers (OXIDOCKET_WORKERS) and see Administration > Jobs.", capitalize(&job_problems.join("; "))),
            "operations.md#metrics")
    });

    out.push(if f.unhandled_kinds.is_empty() {
        check("jobs_unhandled", "Every queued job can run", Ok,
            "This release has a handler for every queued kind of job.", "operations.md#administration")
    } else {
        check("jobs_unhandled", "Every queued job can run", Fail,
            format!("No handler in this release for queued job kind(s) {}; they will fail. Deploy a release that provides them (then retry any that failed), or cancel those queued jobs in Administration > Jobs.", f.unhandled_kinds.join(", ")),
            "operations.md#administration")
    });

    out.push(if f.settings_problems.is_empty() {
        check("settings_readable", "Stored settings are valid", Ok,
            "Every stored instance setting is readable and valid.", "operations.md#administration")
    } else {
        check("settings_readable", "Stored settings are valid", Warn,
            format!("Some stored settings could not be used and act as their defaults: {}. They were written by a newer release or edited outside the API. Set them again in the instance settings.", f.settings_problems.join("; ")),
            "operations.md#administration")
    });

    out.push(if f.failed_jobs_24h > 0 {
        check("jobs_failed", "No failed jobs", Warn,
            format!("{} job(s) failed in the last 24 hours. Inspect their errors and retry them from the jobs console.", f.failed_jobs_24h),
            "operations.md#metrics")
    } else {
        check("jobs_failed", "No failed jobs", Ok, "No job failed in the last 24 hours.", "operations.md#metrics")
    });

    out.push(if !f.failed_migrations.is_empty() {
        check("migrations", "Database schema up to date", Fail,
            format!("Migration(s) {} failed part-way. Restore from backup or fix and re-run `oxidocket migrate`.", list(&f.failed_migrations)),
            "operations.md#upgrading")
    } else if !f.pending_migrations.is_empty() {
        check("migrations", "Database schema up to date", Fail,
            format!("Migration(s) {} have not been applied. Run `oxidocket migrate` (the Helm hook does this on upgrade).", list(&f.pending_migrations)),
            "operations.md#upgrading")
    } else if !f.unknown_migrations.is_empty() {
        check("migrations", "Database schema up to date", Warn,
            format!("The database has migration(s) {} from a newer release. This pod runs older code and tolerates them (rollback mode); finish the upgrade or roll back no further than one release.", list(&f.unknown_migrations)),
            "operations.md#upgrading")
    } else {
        check("migrations", "Database schema up to date", Ok, "Every migration this release knows is applied.", "operations.md#upgrading")
    });

    out.push(if f.maintenance {
        check("maintenance_mode", "Maintenance mode off", Warn,
            "Maintenance mode is on: only administrators can make changes. Turn it off in the instance settings when you are done.",
            "operations.md#administration")
    } else {
        check("maintenance_mode", "Maintenance mode off", Ok, "Everyone can make changes.", "operations.md#administration")
    });

    out.push(if f.signup_open_to_anyone {
        check("signup_policy", "Self-registration restricted", Warn,
            "Anyone who can reach this instance can create an account. Restrict signup to your email domains or turn it off if that is not intended.",
            "operations.md#administration")
    } else {
        check("signup_policy", "Self-registration restricted", Ok, "Self-registration is off or limited to allowed domains.", "operations.md#administration")
    });

    out
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|first| first.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> Facts {
        Facts {
            public_url: "https://pm.example.com".into(),
            secret_key: SecretKey::Present,
            trusted_proxy_hops: 1,
            forwarded_for_seen: true,
            active_admins: 2,
            bootstrap: Bootstrap::Unset,
            oldest_queued_secs: 0.0,
            expired_leases: 0,
            failed_jobs_24h: 0,
            unhandled_kinds: vec![],
            pending_migrations: vec![],
            unknown_migrations: vec![],
            failed_migrations: vec![],
            maintenance: false,
            signup_open_to_anyone: false,
            settings_problems: vec![],
        }
    }

    fn status(f: &Facts, id: &str) -> Status {
        checks(f).into_iter().find(|c| c.id == id).expect(id).status
    }

    #[test]
    fn a_healthy_instance_is_all_ok() {
        let all = checks(&healthy());
        assert!(all.iter().all(|c| c.status == Status::Ok), "{all:#?}");
        let mut ids: Vec<_> = all.iter().map(|c| c.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "ids are unique");
    }

    #[test]
    fn problems_are_flagged() {
        let mut f = healthy();
        f.public_url = "http://pm.example.com".into();
        assert_eq!(status(&f, "public_url_https"), Status::Fail);
        f.public_url = "http://localhost:8080".into();
        assert_eq!(status(&f, "public_url_https"), Status::Warn);

        f.secret_key = SecretKey::Missing;
        assert_eq!(status(&f, "secret_key"), Status::Warn);

        f.trusted_proxy_hops = 0;
        assert_eq!(status(&f, "trusted_proxy_hops"), Status::Warn);
        f.forwarded_for_seen = false;
        assert_eq!(status(&f, "trusted_proxy_hops"), Status::Ok);
        f.trusted_proxy_hops = 2;
        assert_eq!(status(&f, "trusted_proxy_hops"), Status::Warn);

        f.active_admins = 1;
        assert_eq!(status(&f, "admins"), Status::Warn);

        f.bootstrap = Bootstrap::StillInUse;
        assert_eq!(status(&f, "bootstrap_password"), Status::Fail);

        f.oldest_queued_secs = 700.0;
        assert_eq!(status(&f, "jobs_stuck"), Status::Warn);
        f.oldest_queued_secs = 4000.0;
        assert_eq!(status(&f, "jobs_stuck"), Status::Fail);

        f.unhandled_kinds = vec!["orphan.kind".into()];
        assert_eq!(status(&f, "jobs_unhandled"), Status::Fail);
        let hint = &checks(&f)
            .into_iter()
            .find(|c| c.id == "jobs_unhandled")
            .unwrap()
            .hint;
        assert!(hint.contains("Deploy a release") && !hint.contains("OXIDOCKET_WORKERS"));

        f.settings_problems = vec!["default_theme: must be one of dark, light, system".into()];
        assert_eq!(status(&f, "settings_readable"), Status::Warn);

        f.unknown_migrations = vec![900];
        assert_eq!(status(&f, "migrations"), Status::Warn);
        f.pending_migrations = vec![800];
        assert_eq!(status(&f, "migrations"), Status::Fail);

        f.maintenance = true;
        assert_eq!(status(&f, "maintenance_mode"), Status::Warn);
        f.signup_open_to_anyone = true;
        assert_eq!(status(&f, "signup_policy"), Status::Warn);
    }
}
