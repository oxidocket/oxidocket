// SPDX-License-Identifier: MPL-2.0

//! The "doctor": named health checks with a status and a human hint, so an
//! administrator can see at a glance what needs attention and how to fix it.
//!
//! Each check has a stable `id`, a `title` that matches its status (never
//! "No failed jobs" next to a warning), an optional in-app `action` that
//! fixes the problem, an optional `snippet` for environment-variable fixes,
//! and a `docs` anchor relative to the instance's `docs_url` (`GET /meta`).
//!
//! Gathering facts (database, environment, request) is separate from judging
//! them: [`checks`] is a pure function, unit-tested without touching the
//! environment.

use serde::Serialize;
use utoipa::ToSchema;

use crate::email::EmailState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = CheckStatus)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

/// Where in the app the problem is fixed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Action {
    /// Button text, e.g. "Promote someone".
    pub label: &'static str,
    /// In-app path, e.g. `/admin/users`.
    pub href: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Check {
    /// Stable identifier, e.g. `public_url_https`.
    pub id: &'static str,
    /// Short human title that matches the status.
    pub title: String,
    pub status: Status,
    /// What was found and, when not ok, what to do about it.
    pub hint: String,
    /// The in-app place that fixes it, when there is one.
    pub action: Option<Action>,
    /// Configuration to copy for environment-variable fixes.
    pub snippet: Option<String>,
    /// Docs page and anchor, relative to `docs_url` from `GET /meta`.
    pub docs: &'static str,
}

impl Check {
    fn action(mut self, label: &'static str, href: impl Into<String>) -> Self {
        self.action = Some(Action {
            label,
            href: href.into(),
        });
        self
    }

    fn snippet(mut self, snippet: impl Into<String>) -> Self {
        self.snippet = Some(snippet.into());
        self
    }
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

/// The converter for previews of office documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConverterState {
    NotConfigured,
    /// `office_previews_enabled` is off.
    SwitchedOff,
    Unreachable,
    Ready,
}

/// Everything the checks look at.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // independent facts, not a state
pub struct Facts {
    pub public_url: String,
    /// Users whose encrypted address does not open with this instance's key.
    pub unreadable_emails: i64,
    /// Users whose encrypted names do not open with this instance's key.
    pub unreadable_names: i64,
    pub trusted_proxy_hops: usize,
    /// This request (or a recent one on this pod) carried `X-Forwarded-For`.
    pub forwarded_for_seen: bool,
    pub active_admins: i64,
    pub bootstrap: Bootstrap,
    /// `OXIDOCKET_ADMIN_API_KEY_HASH` is set.
    pub master_key: bool,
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
    pub email: EmailState,
    pub converter: ConverterState,
    /// `unsafe_previews_enabled`.
    pub unsafe_previews: bool,
}

/// Queue waits above these are suspicious / alarming.
pub const STUCK_WARN_SECS: f64 = 600.0;
pub const STUCK_FAIL_SECS: f64 = 3600.0;

fn check(
    id: &'static str,
    status: Status,
    title: impl Into<String>,
    hint: impl Into<String>,
    docs: &'static str,
) -> Check {
    Check {
        id,
        title: title.into(),
        status,
        hint: hint.into(),
        action: None,
        snippet: None,
        docs,
    }
}

const CONFIG_DOCS: &str = "operations.md#configuration-reference";
const MASTER_KEY_DOCS: &str = "operations.md#the-master-admin-api-key";
const ADMIN_DOCS: &str = "operations.md#administration";
const JOBS_DOCS: &str = "operations.md#metrics";
const UPGRADE_DOCS: &str = "operations.md#upgrading";
const EMAIL_DOCS: &str = "operations.md#outgoing-email";
const PREVIEW_DOCS: &str = "operations.md#office-previews";
const LOCKOUT_DOCS: &str = "operations.md#locked-out-accounts";
const FIRST_ADMIN_DOCS: &str = "operations.md#the-first-administrator";

fn list(v: &[i64]) -> String {
    v.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `/admin/jobs?status=queued[&kind=...]`, query-encoded.
fn jobs_href(status: &str, kind: Option<&str>) -> String {
    let mut q = form_urlencoded::Serializer::new(String::new());
    q.append_pair("status", status);
    if let Some(k) = kind {
        q.append_pair("kind", k);
    }
    format!("/admin/jobs?{}", q.finish())
}

fn public_url(f: &Facts) -> Check {
    let https = f.public_url.starts_with("https://");
    let local = crate::config::is_local_url(&f.public_url);
    let id = "public_url_https";
    let fix = "OXIDOCKET_PUBLIC_URL=https://oxidocket.example.com";
    match (https, local) {
        (true, _) => check(id, Status::Ok, "Public URL uses HTTPS",
            format!("OXIDOCKET_PUBLIC_URL is {}.", f.public_url), CONFIG_DOCS),
        (false, true) => check(id, Status::Warn, "Public URL is plain HTTP (local only)",
            format!("OXIDOCKET_PUBLIC_URL is {}. Fine for local development; in production set it to the https:// address users open, or session cookies are sent without the Secure flag and nobody can be invited by email.", f.public_url), CONFIG_DOCS)
            .snippet(fix),
        (false, false) => check(id, Status::Fail, "Public URL isn't HTTPS",
            format!("OXIDOCKET_PUBLIC_URL is {}. Serve OxiDocket over TLS and set the https:// URL, or session cookies travel unencrypted.", f.public_url), CONFIG_DOCS)
            .snippet(fix),
    }
}

fn personal_data_encryption(f: &Facts) -> Check {
    if f.unreadable_names > 0 {
        check(
            "personal_data_encryption",
            Status::Fail,
            "Stored names cannot be read",
            format!(
                "{} user(s) have names that do not open with this OXIDOCKET_SECRET_KEY: the key was changed, or the rows were damaged. Restore the original key.",
                f.unreadable_names
            ),
            CONFIG_DOCS,
        )
    } else {
        check(
            "personal_data_encryption",
            Status::Ok,
            "Names and sessions encrypted",
            "Usernames, display names, avatar URLs and the address and user agent of every session are encrypted by the application.",
            CONFIG_DOCS,
        )
    }
}

fn email_encryption(f: &Facts) -> Check {
    if f.unreadable_emails > 0 {
        check(
            "email_encryption",
            Status::Fail,
            "Stored email addresses cannot be read",
            format!(
                "{} stored email address(es) do not open with this OXIDOCKET_SECRET_KEY: the key was changed, or the rows were damaged. Restore the original key. Those users show no email and cannot sign on by email; an administrator can set a new address (PATCH /users/{{id}}).",
                f.unreadable_emails
            ),
            CONFIG_DOCS,
        )
    } else {
        check(
            "email_encryption",
            Status::Ok,
            "Email addresses encrypted",
            "Email addresses are encrypted by the application with OXIDOCKET_SECRET_KEY. Back the key up with the database: without it they cannot be read.",
            CONFIG_DOCS,
        )
    }
}

fn proxy_hops(f: &Facts) -> Check {
    let id = "trusted_proxy_hops";
    match (f.trusted_proxy_hops, f.forwarded_for_seen) {
        (0, true) => check(id, Status::Warn, "Proxy detected, client IPs not trusted",
            "Requests arrive with X-Forwarded-For while OXIDOCKET_TRUSTED_PROXY_HOPS is 0. If a proxy or load balancer really is in front of the pods, every client appears to come from it and shares one sign-on rate limit: set the variable to the number of proxies. Clients can send this header themselves, so never raise it without a proxy, or they could spoof their address.", CONFIG_DOCS)
            .snippet("OXIDOCKET_TRUSTED_PROXY_HOPS=1  # one per proxy in front of the pods"),
        (0, false) => check(id, Status::Ok, "Client IPs read correctly",
            "No proxy detected; client addresses are taken from the connection.", CONFIG_DOCS),
        (n, true) => check(id, Status::Ok, "Client IPs read correctly",
            format!("Client addresses are read {n} hop(s) from the right of X-Forwarded-For."), CONFIG_DOCS),
        (n, false) => check(id, Status::Warn, "Proxy hops set but no proxy seen",
            format!("OXIDOCKET_TRUSTED_PROXY_HOPS is {n} but requests arrive without X-Forwarded-For. If nothing proxies the pods, set it to 0; otherwise clients may be able to spoof their address."), CONFIG_DOCS)
            .snippet("OXIDOCKET_TRUSTED_PROXY_HOPS=0"),
    }
}

fn admins(f: &Facts) -> Check {
    match f.active_admins {
        n if n <= 0 => check("admins", Status::Fail, "No active administrator",
            "There is no active administrator.", FIRST_ADMIN_DOCS)
            .action("Promote someone", "/admin/users"),
        1 => check("admins", Status::Warn, "Only one administrator",
            "If that account is locked out or its owner leaves, nobody can administer the instance. Promote a second person.", LOCKOUT_DOCS)
            .action("Promote someone", "/admin/users"),
        n => check("admins", Status::Ok, format!("{n} administrators"),
            format!("{n} active administrators."), LOCKOUT_DOCS),
    }
}

/// Never a warning (the key is a supported way to automate), but every
/// administrator can see that it exists.
fn master_key(f: &Facts) -> Check {
    let id = "master_admin_key";
    if f.master_key {
        check(
            id,
            Status::Ok,
            "Master admin API key in use",
            "OXIDOCKET_ADMIN_API_KEY_HASH is set: whoever holds that key can administer this instance without an account. Remove the variable when the key is no longer needed.",
            MASTER_KEY_DOCS,
        )
    } else {
        check(
            id,
            Status::Ok,
            "No master admin API key",
            "OXIDOCKET_ADMIN_API_KEY_HASH is not set.",
            MASTER_KEY_DOCS,
        )
    }
}

fn bootstrap(f: &Facts) -> Check {
    let id = "bootstrap_password";
    let remove = "# remove from the deployment:\nOXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD";
    match f.bootstrap {
        Bootstrap::Unset => check(id, Status::Ok, "Bootstrap password retired",
            "OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD is not set.", CONFIG_DOCS),
        Bootstrap::StillInUse => check(id, Status::Fail, "Admin still uses the bootstrap password",
            "The `admin` account still uses the password from OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD, which sits in your deployment configuration. Change the password, then remove the variable.", CONFIG_DOCS)
            .action("Change password", "/settings/security")
            .snippet(remove),
        Bootstrap::Changed => check(id, Status::Warn, "Bootstrap password variable still set",
            "OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD is only needed for the first start; remove it from the deployment.", CONFIG_DOCS)
            .snippet(remove),
    }
}

fn jobs_stuck(f: &Facts) -> Check {
    let age = f.oldest_queued_secs;
    let minutes = (age / 60.0).round();
    let mut problems = Vec::new();
    if age >= STUCK_WARN_SECS {
        problems.push(format!(
            "the oldest runnable job has waited {minutes} minutes"
        ));
    }
    if f.expired_leases > 0 {
        problems.push(format!(
            "{} lost their worker and will be re-queued",
            plural(f.expired_leases, "running job", "running jobs")
        ));
    }
    if problems.is_empty() {
        return check(
            "jobs_stuck",
            Status::Ok,
            "Background jobs flowing",
            "The job queue is moving.",
            JOBS_DOCS,
        );
    }
    let status = if age >= STUCK_FAIL_SECS {
        Status::Fail
    } else {
        Status::Warn
    };
    let title = if age >= STUCK_WARN_SECS {
        format!("Background jobs are stuck (oldest waiting {minutes} min)")
    } else {
        format!(
            "Background jobs are stuck ({} lost their worker)",
            f.expired_leases
        )
    };
    check(
        "jobs_stuck",
        status,
        title,
        format!(
            "{}. Check that pods are running workers (OXIDOCKET_WORKERS).",
            capitalize(&problems.join("; "))
        ),
        JOBS_DOCS,
    )
    .action("Review queued jobs", jobs_href("queued", None))
}

fn jobs_unhandled(f: &Facts) -> Check {
    if f.unhandled_kinds.is_empty() {
        return check(
            "jobs_unhandled",
            Status::Ok,
            "Every queued job can run",
            "This release has a handler for every queued kind of job.",
            ADMIN_DOCS,
        );
    }
    let only = match f.unhandled_kinds.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    };
    check("jobs_unhandled", Status::Fail, "Some queued jobs can't run on this version",
        format!("No handler in this release for queued job kind(s) {}; they will fail. Deploy a release that provides them (then retry any that failed), or cancel those queued jobs.", f.unhandled_kinds.join(", ")),
        ADMIN_DOCS)
        .action("Review queued jobs", jobs_href("queued", only))
}

fn jobs_failed(f: &Facts) -> Check {
    if f.failed_jobs_24h <= 0 {
        return check(
            "jobs_failed",
            Status::Ok,
            "No failed jobs today",
            "No job failed in the last 24 hours.",
            JOBS_DOCS,
        );
    }
    let n = plural(f.failed_jobs_24h, "job", "jobs");
    check(
        "jobs_failed",
        Status::Warn,
        format!("{n} failed in the last 24 hours"),
        "Inspect their errors and retry them once the cause is fixed.",
        JOBS_DOCS,
    )
    .action("Review failed jobs", jobs_href("failed", None))
}

fn settings_readable(f: &Facts) -> Check {
    if f.settings_problems.is_empty() {
        return check(
            "settings_readable",
            Status::Ok,
            "Stored settings are valid",
            "Every stored instance setting is readable and valid.",
            ADMIN_DOCS,
        );
    }
    check("settings_readable", Status::Warn, "Some stored settings are invalid",
        format!("These act as their defaults: {}. They were written by a newer release or edited outside the API. Set them again in the instance settings.", f.settings_problems.join("; ")),
        ADMIN_DOCS)
        .action("Open settings", "/admin/settings")
}

fn migrations(f: &Facts) -> Check {
    let id = "migrations";
    if !f.failed_migrations.is_empty() {
        check(
            id,
            Status::Fail,
            "Database migrations failed",
            format!(
                "Migration(s) {} failed part-way. Restore from backup or fix and re-run `oxidocket migrate`.",
                list(&f.failed_migrations)
            ),
            UPGRADE_DOCS,
        )
    } else if !f.pending_migrations.is_empty() {
        check(id, Status::Fail, "Database migrations pending",
            format!("Migration(s) {} have not been applied. Run `oxidocket migrate` (the Helm hook does this on upgrade).", list(&f.pending_migrations)),
            UPGRADE_DOCS)
            .snippet("oxidocket migrate")
    } else if !f.unknown_migrations.is_empty() {
        check(
            id,
            Status::Warn,
            "Database schema is ahead of this release",
            format!(
                "The database has migration(s) {} from a newer release. This pod runs older code and tolerates them (rollback mode); finish the upgrade or roll back no further than one release.",
                list(&f.unknown_migrations)
            ),
            UPGRADE_DOCS,
        )
    } else {
        check(
            id,
            Status::Ok,
            "Database schema up to date",
            "Every migration this release knows is applied.",
            UPGRADE_DOCS,
        )
    }
}

fn maintenance(f: &Facts) -> Check {
    if f.maintenance {
        check(
            "maintenance_mode",
            Status::Warn,
            "Maintenance mode is on",
            "Only administrators can make changes. Turn it off when you are done.",
            ADMIN_DOCS,
        )
        .action("Turn it off", "/admin/settings")
    } else {
        check(
            "maintenance_mode",
            Status::Ok,
            "Maintenance mode off",
            "Everyone can make changes.",
            ADMIN_DOCS,
        )
    }
}

fn signup(f: &Facts) -> Check {
    if f.signup_open_to_anyone {
        check("signup_policy", Status::Warn, "Anyone can sign up",
            "Anyone who can reach this instance can create an account. Restrict sign-up to your email domains or turn it off if that is not intended.", ADMIN_DOCS)
            .action("Restrict sign-up", "/admin/settings#signup")
    } else {
        check(
            "signup_policy",
            Status::Ok,
            "Sign-up restricted",
            "Self-registration is off or limited to allowed domains.",
            ADMIN_DOCS,
        )
    }
}

/// The converter is optional too.
fn converter(f: &Facts) -> Check {
    let (status, title, hint) = match f.converter {
        ConverterState::NotConfigured => (
            Status::Ok,
            "Office previews not set up",
            "Office documents can be downloaded, but not looked at here. To show them, run the converter and set OXIDOCKET_CONVERTER_URL.",
        ),
        ConverterState::SwitchedOff => (
            Status::Ok,
            "Office previews turned off",
            "A converter is configured, but office previews are turned off in the settings.",
        ),
        ConverterState::Unreachable => (
            Status::Warn,
            "The document converter does not answer",
            "OXIDOCKET_CONVERTER_URL is set, but its /health does not answer with 200, so office documents have no previews. Check that the converter runs and that the network policy lets this pod reach it.",
        ),
        ConverterState::Ready if f.unsafe_previews => (
            Status::Warn,
            "Office previews work, unsafe formats included",
            "Spreadsheets and old formats (.xls, .doc, .ppt, .rtf) go to LibreOffice as they are. It had a hole without a fix when this release was made: a crafted spreadsheet can run code in the converter (GHSA-84jm-m229-j23p). Turn them off unless you trust everyone who can attach files, or run a converter that is fixed.",
        ),
        ConverterState::Ready => (
            Status::Ok,
            "Office previews work",
            "The document converter answers. Spreadsheets and old formats are off. LibreOffice still reads the text documents and presentations of everyone who can attach files, cleaned by OxiDocket first, so keep the converter without a way out.",
        ),
    };
    let check = check("converter", status, title, hint, PREVIEW_DOCS);
    if status == Status::Warn && f.converter == ConverterState::Ready {
        check.action("Open settings", "/admin/settings#attachments")
    } else {
        check
    }
}

/// Email is optional, so leaving it out is not a problem.
fn email(f: &Facts) -> Check {
    let (status, title, hint) = match f.email {
        EmailState::NotConfigured => (
            Status::Ok,
            "Email not set up",
            "OxiDocket sends no email. To set it up, use PATCH /admin/email.",
        ),
        EmailState::Disabled => (
            Status::Ok,
            "Email turned off",
            "Email is set up but turned off (`enabled` in PATCH /admin/email).",
        ),
        EmailState::Unreadable => (
            Status::Fail,
            "Stored email settings cannot be read",
            "The addresses or credentials do not open with this OXIDOCKET_SECRET_KEY, so no email is sent. Restore the original key, or enter them again with PATCH /admin/email.",
        ),
        EmailState::Ready => (
            Status::Ok,
            "Email set up",
            "Check that messages go out with POST /admin/email/test.",
        ),
    };
    check("email", status, title, hint, EMAIL_DOCS)
}

pub fn checks(f: &Facts) -> Vec<Check> {
    vec![
        public_url(f),
        email_encryption(f),
        personal_data_encryption(f),
        proxy_hops(f),
        admins(f),
        bootstrap(f),
        master_key(f),
        jobs_stuck(f),
        jobs_unhandled(f),
        settings_readable(f),
        jobs_failed(f),
        migrations(f),
        maintenance(f),
        signup(f),
        email(f),
        converter(f),
    ]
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
            unreadable_emails: 0,
            unreadable_names: 0,
            trusted_proxy_hops: 1,
            forwarded_for_seen: true,
            active_admins: 2,
            bootstrap: Bootstrap::Unset,
            master_key: false,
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
            email: EmailState::Ready,
            converter: ConverterState::Ready,
            unsafe_previews: false,
        }
    }

    fn get(f: &Facts, id: &str) -> Check {
        checks(f).into_iter().find(|c| c.id == id).expect(id)
    }

    /// (status, title, action href) of a check.
    fn seen(f: &Facts, id: &str) -> (Status, String, Option<String>) {
        let c = get(f, id);
        (c.status, c.title, c.action.map(|a| a.href))
    }

    fn ok(title: &str) -> (Status, String, Option<String>) {
        (Status::Ok, title.to_owned(), None)
    }

    fn bad(status: Status, title: &str, href: Option<&str>) -> (Status, String, Option<String>) {
        (status, title.to_owned(), href.map(str::to_owned))
    }

    #[test]
    fn a_healthy_instance_is_all_ok_with_passing_titles() {
        let f = healthy();
        let all = checks(&f);
        assert!(all.iter().all(|c| c.status == Status::Ok), "{all:#?}");
        assert!(
            all.iter()
                .all(|c| c.action.is_none() && c.snippet.is_none())
        );
        let mut ids: Vec<_> = all.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "ids are unique");
        for (id, title) in [
            ("admins", "2 administrators"),
            ("bootstrap_password", "Bootstrap password retired"),
            ("master_admin_key", "No master admin API key"),
            ("public_url_https", "Public URL uses HTTPS"),
            ("email_encryption", "Email addresses encrypted"),
            ("personal_data_encryption", "Names and sessions encrypted"),
            ("trusted_proxy_hops", "Client IPs read correctly"),
            ("jobs_stuck", "Background jobs flowing"),
            ("jobs_unhandled", "Every queued job can run"),
            ("jobs_failed", "No failed jobs today"),
            ("settings_readable", "Stored settings are valid"),
            ("migrations", "Database schema up to date"),
            ("maintenance_mode", "Maintenance mode off"),
            ("signup_policy", "Sign-up restricted"),
            ("email", "Email set up"),
            ("converter", "Office previews work"),
        ] {
            assert_eq!(seen(&f, id), ok(title), "{id}");
        }
    }

    #[test]
    fn a_master_key_is_visible_to_every_administrator() {
        let mut f = healthy();
        f.master_key = true;
        assert_eq!(
            seen(&f, "master_admin_key"),
            ok("Master admin API key in use")
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)] // one assertion per failing variant of every check
    fn failing_titles_match_their_status_and_point_at_a_fix() {
        use Status::{Fail, Warn};
        let mut f = healthy();
        f.public_url = "http://pm.example.com".into();
        assert_eq!(
            seen(&f, "public_url_https"),
            bad(Fail, "Public URL isn't HTTPS", None)
        );
        f.public_url = "http://localhost:8080".into();
        assert_eq!(
            seen(&f, "public_url_https"),
            bad(Warn, "Public URL is plain HTTP (local only)", None)
        );
        assert!(
            get(&f, "public_url_https")
                .snippet
                .unwrap()
                .starts_with("OXIDOCKET_PUBLIC_URL=https://")
        );

        f.unreadable_emails = 2;
        assert_eq!(
            seen(&f, "email_encryption"),
            bad(Fail, "Stored email addresses cannot be read", None)
        );
        f.unreadable_emails = 0;

        f.trusted_proxy_hops = 0;
        assert_eq!(
            seen(&f, "trusted_proxy_hops"),
            bad(Warn, "Proxy detected, client IPs not trusted", None)
        );
        f.forwarded_for_seen = false;
        f.trusted_proxy_hops = 2;
        assert_eq!(
            seen(&f, "trusted_proxy_hops"),
            bad(Warn, "Proxy hops set but no proxy seen", None)
        );
        assert_eq!(
            get(&f, "trusted_proxy_hops").snippet.as_deref(),
            Some("OXIDOCKET_TRUSTED_PROXY_HOPS=0")
        );

        f.active_admins = 1;
        assert_eq!(
            seen(&f, "admins"),
            bad(Warn, "Only one administrator", Some("/admin/users"))
        );
        assert_eq!(get(&f, "admins").action.unwrap().label, "Promote someone");
        f.active_admins = 0;
        assert_eq!(
            seen(&f, "admins"),
            bad(Fail, "No active administrator", Some("/admin/users"))
        );
        assert_eq!(
            get(&f, "admins").docs,
            "operations.md#the-first-administrator"
        );

        f.bootstrap = Bootstrap::StillInUse;
        assert_eq!(
            seen(&f, "bootstrap_password"),
            bad(
                Fail,
                "Admin still uses the bootstrap password",
                Some("/settings/security")
            )
        );
        f.bootstrap = Bootstrap::Changed;
        assert_eq!(
            seen(&f, "bootstrap_password"),
            bad(Warn, "Bootstrap password variable still set", None)
        );

        f.oldest_queued_secs = 700.0;
        assert_eq!(
            seen(&f, "jobs_stuck"),
            bad(
                Warn,
                "Background jobs are stuck (oldest waiting 12 min)",
                Some("/admin/jobs?status=queued")
            )
        );
        f.oldest_queued_secs = 4000.0;
        assert_eq!(get(&f, "jobs_stuck").status, Fail);

        f.unhandled_kinds = vec!["export.project".into()];
        assert_eq!(
            seen(&f, "jobs_unhandled"),
            bad(
                Fail,
                "Some queued jobs can't run on this version",
                Some("/admin/jobs?status=queued&kind=export.project")
            )
        );
        let hint = get(&f, "jobs_unhandled").hint;
        assert!(hint.contains("Deploy a release") && !hint.contains("OXIDOCKET_WORKERS"));
        f.unhandled_kinds.push("a&b".into());
        assert_eq!(
            get(&f, "jobs_unhandled").action.unwrap().href,
            "/admin/jobs?status=queued"
        );

        f.failed_jobs_24h = 120;
        assert_eq!(
            seen(&f, "jobs_failed"),
            bad(
                Warn,
                "120 jobs failed in the last 24 hours",
                Some("/admin/jobs?status=failed")
            )
        );
        f.failed_jobs_24h = 1;
        assert_eq!(
            get(&f, "jobs_failed").title,
            "1 job failed in the last 24 hours"
        );

        f.settings_problems = vec!["default_theme: must be one of dark, light, system".into()];
        assert_eq!(
            seen(&f, "settings_readable"),
            bad(
                Warn,
                "Some stored settings are invalid",
                Some("/admin/settings")
            )
        );

        f.unknown_migrations = vec![900];
        assert_eq!(
            seen(&f, "migrations"),
            bad(Warn, "Database schema is ahead of this release", None)
        );
        f.pending_migrations = vec![800];
        assert_eq!(
            seen(&f, "migrations"),
            bad(Fail, "Database migrations pending", None)
        );
        f.failed_migrations = vec![800];
        assert_eq!(
            seen(&f, "migrations"),
            bad(Fail, "Database migrations failed", None)
        );

        f.maintenance = true;
        assert_eq!(
            seen(&f, "maintenance_mode"),
            bad(Warn, "Maintenance mode is on", Some("/admin/settings"))
        );
        f.signup_open_to_anyone = true;
        assert_eq!(
            seen(&f, "signup_policy"),
            bad(Warn, "Anyone can sign up", Some("/admin/settings#signup"))
        );

        for (state, status, title) in [
            (
                ConverterState::NotConfigured,
                Status::Ok,
                "Office previews not set up",
            ),
            (
                ConverterState::SwitchedOff,
                Status::Ok,
                "Office previews turned off",
            ),
            (
                ConverterState::Unreachable,
                Warn,
                "The document converter does not answer",
            ),
        ] {
            f.converter = state;
            assert_eq!(seen(&f, "converter"), bad(status, title, None));
        }
        f.converter = ConverterState::Ready;
        f.unsafe_previews = true;
        assert_eq!(
            seen(&f, "converter"),
            bad(
                Warn,
                "Office previews work, unsafe formats included",
                Some("/admin/settings#attachments")
            )
        );
        f.email = EmailState::NotConfigured;
        assert_eq!(seen(&f, "email"), ok("Email not set up"));
        f.email = EmailState::Disabled;
        assert_eq!(seen(&f, "email"), ok("Email turned off"));
        f.email = EmailState::Unreadable;
        assert_eq!(
            seen(&f, "email"),
            bad(Fail, "Stored email settings cannot be read", None)
        );

        // Docs are relative anchors for the UI to join onto `docs_url`.
        assert!(
            checks(&f)
                .iter()
                .all(|c| c.docs.starts_with("operations.md#"))
        );
    }
}
