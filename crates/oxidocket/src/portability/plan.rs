// SPDX-License-Identifier: MPL-2.0

//! The dry run: combine an upload's [`Analysis`] with the instance's current
//! state and say exactly what an import would do (counts, conflicts, user
//! mapping, privileges granted) without writing. [`apply`](super::apply)
//! recomputes the plan inside its transaction and refuses to run while it
//! has errors.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

pub use super::plan_spaces::SpacePlan;
use super::{
    analysis::{Analysis, Finding, UserSummary},
    format::{ScopeKind, UserRecord},
    plan_spaces::plan_spaces,
};
use crate::{
    admin::settings::{self, Lock},
    auth::token_policy,
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    sealed_json,
    spaces::names,
    users::{self, email, external},
    work::projects::valid_key,
};

/// What to do with one archive user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserChoice {
    /// Create the account (a placeholder unless the archive has its account).
    Create,
    /// Use this existing local user.
    Map(Uuid),
}

impl Serialize for UserChoice {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Create => s.serialize_str("create"),
            Self::Map(id) => id.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for UserChoice {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == "create" {
            return Ok(Self::Create);
        }
        Uuid::try_parse(&s)
            .map(Self::Map)
            .map_err(|_| serde::de::Error::custom("must be a local user id or \"create\""))
    }
}

/// Choices for an import. Everything is optional: by default projects keep
/// their keys and users are matched automatically.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportOptions {
    /// New key for the project of a single-project archive.
    #[serde(default)]
    pub project_key: Option<String>,
    /// New keys by archive key, for archives with several projects.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub project_keys: BTreeMap<String, String>,
    /// A name and colour by archive key: for a copy imported under a new
    /// key, so it is not mistaken for the original.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub project_details: BTreeMap<String, ProjectDetails>,
    /// Overrides by archive user id: a local user id, or `"create"`.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    #[schema(value_type = BTreeMap<String, String>)]
    pub user_mapping: BTreeMap<Uuid, UserChoice>,
    /// Apply again although the last apply of this same plan failed.
    #[serde(default, deserialize_with = "crate::api::body::null_as_default")]
    #[schema(nullable)]
    pub retry: bool,
    /// Only to apply: the `fingerprint` of the plan that was reviewed. If the
    /// import would do something else by now, it is refused (409). Without it,
    /// it is refused if there is a new warning of a high risk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

/// A project's name and colour here, instead of the archive's.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectDetails {
    /// 1-80 characters.
    pub name: Option<String>,
    /// `#rrggbb`.
    pub color: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ProjectPlan {
    pub archive_key: String,
    /// The key the project will have here.
    pub key: String,
    pub name: String,
    /// The name it gets here, when `project_details` sets one.
    pub new_name: Option<String>,
    /// The colour it gets here, when `project_details` sets one.
    pub new_color: Option<String>,
    pub issues: u64,
    /// In the trash or not.
    pub pages: u64,
    /// What its attachments take.
    pub attachment_bytes: i64,
    /// `true` when the archive's ids are kept; `false` when they already
    /// exist here (e.g. re-importing into the source instance) and every id
    /// of the project is regenerated.
    pub ids_preserved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UserAction {
    /// Use an existing account.
    Match,
    /// Create an inactive placeholder (no password, no email, no sign-in
    /// identity; an admin can activate it).
    CreatePlaceholder,
    /// Restore the full account from a full-instance archive.
    CreateAccount,
    /// An account with the same username exists but signs in differently:
    /// map this user explicitly (`user_mapping`) before applying.
    NeedsReview,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct UserPlan {
    pub archive_id: Uuid,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub action: UserAction,
    /// How the match was found: `override`, `id`, `external_id`, `email` or `username`.
    pub matched_by: Option<String>,
    /// The local account used (match), the id it will be created with, or
    /// the candidate to review.
    pub local_id: Uuid,
    pub local_username: String,
    /// The local account used or to review: its display name and email, to
    /// show next to the archive's (`display_name`, `email`). Accounts to
    /// create show their own name and no email. Plans are for instance
    /// administrators only, who may see emails (as on `GET /users`).
    pub local_display_name: String,
    pub local_email: Option<String>,
    /// The created account will be an administrator.
    pub is_admin: bool,
    /// The created account can sign in (active).
    pub is_active: bool,
    /// The created account keeps its archived password.
    pub has_password: bool,
    /// How the created account signs in (`local`, `ldap`, `oidc`, `saml`).
    pub auth_source: String,
}

impl UserPlan {
    /// A placeholder, or an account that was deactivated in the archive.
    pub(super) fn is_new_and_inactive(&self) -> bool {
        !matches!(self.action, UserAction::Match | UserAction::NeedsReview) && !self.is_active
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Privileges {
    /// Accounts created as administrators.
    pub administrators_created: u64,
    /// Active accounts created that can sign in with an archived password.
    pub password_logins_created: u64,
    /// Active accounts created that sign in through single sign-on.
    pub sso_logins_created: u64,
    /// The instance settings will be replaced.
    pub replaces_settings: bool,
    /// Single sign-on providers added (their secrets must be entered again).
    pub providers_added: u64,
}

/// The last failed apply of an import.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[schema(as = ImportFailure)]
pub struct Failure {
    pub at: DateTime<Utc>,
    pub job_id: Option<Uuid>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// Retrying cannot help without changing options or the archive.
    pub permanent: bool,
    /// The plan that failed (see [`Plan::fingerprint`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

/// What the sealed texts of a stored failure are bound to.
const FAILURE_DOMAIN: &str = "portability.import.failure";

impl Failure {
    /// As it is stored with the upload `import`. What it says and the record can name
    /// people: they are sealed.
    pub(super) fn sealed(&self, key: &SecretKey, import: Uuid) -> serde_json::Result<Value> {
        let mut stored = serde_json::to_value(self)?;
        for (field, text) in [
            ("message", Some(&self.message)),
            ("record", self.record.as_ref()),
        ] {
            if let Some(text) = text {
                stored[field] = sealed_json::seal(key, FAILURE_DOMAIN, import, field, text);
            }
        }
        Ok(stored)
    }

    fn open(key: &SecretKey, import: Uuid, mut stored: Value) -> Option<Self> {
        sealed_json::open_all(key, FAILURE_DOMAIN, Some(import), &mut stored);
        serde_json::from_value(stored).ok()
    }
}

/// The dry-run result.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Plan {
    /// The import id: pass it to `/imports/{id}/apply`.
    pub id: Uuid,
    /// `oxidocket`, `jira_json` or `jira_csv`.
    pub source: String,
    #[schema(value_type = String)]
    pub scope: ScopeKind,
    pub format_version: u32,
    pub oxidocket_version: String,
    /// When the archive was written.
    pub archive_created_at: DateTime<Utc>,
    pub includes_password_hashes: bool,
    /// Records per entity type.
    pub counts: BTreeMap<String, u64>,
    pub projects: Vec<ProjectPlan>,
    /// Personal projects: whose they are, and which are left out.
    pub spaces: Vec<SpacePlan>,
    /// False for a token that does not include personal projects: nothing here says
    /// whether the archive has any. They are imported all the same.
    pub personal_spaces_included: bool,
    pub users: Vec<UserPlan>,
    /// What the import grants: review before applying.
    pub privileges: Privileges,
    /// Blocking problems: fix them with options (or a different archive).
    pub errors: Vec<Finding>,
    /// Notes: what will be skipped, changed or needs attention afterwards.
    pub warnings: Vec<Finding>,
    /// No errors and no failed apply pending: the import can be applied.
    pub ready: bool,
    /// The upload is discarded after this time.
    pub expires_at: DateTime<Utc>,
    /// The apply job, once started.
    pub job_id: Option<Uuid>,
    pub applied_at: Option<DateTime<Utc>>,
    /// Why the last apply failed. While the plan is unchanged it stays
    /// not ready: change the options (or the instance) or pass `retry`.
    pub last_failure: Option<Failure>,
    /// Instance settings the import changes: setting -> `{before, after}`.
    #[schema(value_type = Object)]
    pub settings_changes: serde_json::Map<String, serde_json::Value>,
    /// Identifies this plan's decisions: send it with the apply, so that
    /// nothing else is imported than what was reviewed. An apply that failed
    /// with the same fingerprint is not retried without `retry: true`.
    pub fingerprint: String,
}

/// Said to a token that does not include personal projects, whatever went wrong: the reason
/// could tell that there is one.
pub const ERROR_NOT_SHOWN: &str = "it failed, and this token is not shown why: sign on, or use one that includes personal projects";
/// The same, of what keeps an archive from being imported.
const NOT_SHOWN: &str = "there is an error that this token is not shown: sign on to see it";

/// Whether a finding with this code is about a personal project.
fn is_about_spaces(code: &str) -> bool {
    code.starts_with("space_") || code == "personal_spaces_off"
}

/// Take what tells of personal projects out of the result of an export or import.
pub(crate) fn without_spaces(result: &mut Value) {
    if let Some(result) = result.as_object_mut() {
        result.remove("spaces");
        result.insert("personal_spaces_included".into(), false.into());
    }
    if let Some(counts) = result.get_mut("counts").and_then(Value::as_object_mut) {
        for kind in COUNTED_SPACES {
            counts.remove(kind);
        }
    }
    if let Some(warnings) = result.get_mut("warnings").and_then(Value::as_array_mut) {
        warnings.retain(|w| !w["code"].as_str().is_some_and(is_about_spaces));
    }
}

/// The records of personal projects among those that are counted.
const COUNTED_SPACES: [&str; 2] = ["spaces", "sealed_spaces"];

/// Leave personal projects out of the numbers of records.
pub(super) fn uncount_spaces<T>(counts: &mut BTreeMap<String, T>) {
    counts.retain(|kind, _| !COUNTED_SPACES.contains(&kind.as_str()));
}

impl Plan {
    /// The plan as a token reads it that does not include personal projects.
    #[must_use]
    pub fn without_spaces(mut self) -> Self {
        self.personal_spaces_included = false;
        self.spaces.clear();
        uncount_spaces(&mut self.counts);
        self.warnings.retain(|w| !is_about_spaces(&w.code));
        let all = self.errors.len();
        self.errors.retain(|e| !is_about_spaces(&e.code));
        if self.errors.len() < all {
            self.errors
                .push(Finding::new("not_shown", NOT_SHOWN.to_owned()));
        }
        if let Some(failure) = &mut self.last_failure {
            ERROR_NOT_SHOWN.clone_into(&mut failure.message);
            (failure.file, failure.line, failure.record) = (None, None, None);
        }
        self
    }
}

/// Warnings of what nobody should apply without having read it. The review
/// shows them first (`HIGH` in `ui/src/lib/portability/plan.js`).
const HIGH_RISKS: [&str; 8] = [
    "creates_administrators",
    "creates_password_logins",
    "project_public",
    "provider_review",
    "public_access_on",
    "signup_open",
    "space_other_key",
    "unsafe_previews_on",
];

/// A hash of `text` to keep with the upload `id`. It can name people, so it is
/// keyed, for one purpose and one upload: nobody can find out what it was by
/// trying names, or see that two uploads are alike.
fn kept_hash(key: &SecretKey, id: Uuid, purpose: &str, text: &str) -> String {
    hex::encode(key.mac(purpose, &[id.as_bytes(), text.as_bytes()].concat()))
}

impl Plan {
    /// The high risks that it warns of, each as a hash ([`kept_hash`]). With
    /// another key they are all new: then somebody has to look again.
    pub fn risks(&self, key: &SecretKey) -> Vec<String> {
        let high = |w: &&Finding| HIGH_RISKS.contains(&w.code.as_str());
        let hash = |w: &Finding| {
            let text = format!("{} {}", w.code, w.message);
            kept_hash(key, self.id, "portability.risk.v1", &text)
        };
        self.warnings.iter().filter(high).map(hash).collect()
    }

    /// Refuse to apply it if `reviewed`, a fingerprint, is that of another one.
    pub fn check_reviewed(&self, reviewed: &str) -> ApiResult<()> {
        if self.fingerprint == reviewed {
            return Ok(());
        }
        let settings = |fingerprint: &str| fingerprint.split('-').next().map(str::to_owned);
        let what = if settings(&self.fingerprint) == settings(reviewed) {
            "Something"
        } else {
            "The settings"
        };
        Err(ApiError::conflict(format!(
            "{what} changed since you looked. Review the import again."
        )))
    }
}

/// What [`apply`](super::apply) needs beyond the plan.
#[derive(Debug, Clone, Default)]
pub struct Resolution {
    /// Archive user id -> local user id, for every archive user.
    pub users: HashMap<Uuid, Uuid>,
    /// Archive users to create -> their local id.
    pub creates: HashMap<Uuid, Uuid>,
    /// Archive users created under another username (theirs was taken).
    pub usernames: HashMap<Uuid, String>,
    /// Archive project id -> target key.
    pub keys: HashMap<Uuid, String>,
    /// Archive project id -> the name and colour it gets here (validated).
    pub details: HashMap<Uuid, ProjectDetails>,
    /// The personal projects to import.
    pub spaces: HashSet<Uuid>,
    /// Accounts here that are from an import and not the ones that the spaces of
    /// the archive were sealed for: they get no space, and no share in one.
    pub strangers: HashSet<Uuid>,
    /// Projects and spaces whose ids are regenerated.
    pub remap: HashSet<Uuid>,
    /// Providers to create (ids not configured here yet).
    pub providers: HashSet<Uuid>,
}

#[derive(sqlx::FromRow)]
struct Local {
    id: Uuid,
    is_admin: bool,
    /// The sealed names as stored; opened into `username` and `display_name`
    /// by [`candidates`].
    username_ct: Option<Vec<u8>>,
    display_name_ct: Option<Vec<u8>>,
    #[sqlx(skip)]
    username: String,
    #[sqlx(skip)]
    display_name: String,
    /// The sealed address as stored; opened into `email` by [`candidates`].
    email_ct: Option<Vec<u8>>,
    #[sqlx(skip)]
    email: Option<String>,
    auth_source: String,
    /// The sealed `<provider>:<subject>`; opened into `external_id` by [`candidates`].
    external_id_ct: Option<Vec<u8>>,
    #[sqlx(skip)]
    external_id: Option<String>,
}

/// Metadata the plan reports about the stored upload.
pub struct Upload {
    pub id: Uuid,
    pub source: String,
    pub expires_at: DateTime<Utc>,
    pub job_id: Option<Uuid>,
    pub applied_at: Option<DateTime<Utc>>,
    pub failure: Option<Failure>,
}

impl Upload {
    pub fn of(stored: &super::store::StoredArchive, key: &SecretKey) -> Self {
        Self {
            id: stored.id,
            source: stored.source.clone(),
            expires_at: stored.expires_at,
            job_id: stored.apply_job_id,
            applied_at: stored.applied_at,
            failure: (stored.failure.clone()).and_then(|f| Failure::open(key, stored.id, f)),
        }
    }
}

/// Build the plan for an upload.
#[allow(clippy::too_many_lines)] // one step after the other
pub async fn build(
    conn: &mut PgConnection,
    key: &SecretKey,
    upload: Upload,
    analysis: &Analysis,
    options: &ImportOptions,
) -> ApiResult<(Plan, Resolution)> {
    let scope = analysis.scope();
    let mut errors = analysis.errors.clone();
    let mut warnings = analysis.warnings.clone();
    let mut res = Resolution::default();
    let users = plan_users(
        conn,
        key,
        analysis,
        options,
        &mut res,
        &mut errors,
        &mut warnings,
    )
    .await?;
    let projects = plan_projects(
        conn,
        analysis,
        options,
        &mut res,
        &mut errors,
        &mut warnings,
    )
    .await?;
    let spaces = plan_spaces(
        conn,
        key,
        analysis,
        &users,
        &mut res,
        &mut errors,
        &mut warnings,
    )
    .await?;
    plan_space(conn, analysis, &mut errors, &mut warnings).await?;
    plan_instance(conn, analysis, &mut res, &mut errors, &mut warnings).await?;
    let settings_changes = plan_settings(conn, analysis, &mut errors, &mut warnings).await?;
    plan_outside_refs(conn, analysis, &mut warnings).await?;

    let created: Vec<&UserPlan> = users
        .iter()
        .filter(|u| {
            matches!(
                u.action,
                UserAction::CreateAccount | UserAction::CreatePlaceholder
            )
        })
        .collect();
    let privileges = Privileges {
        administrators_created: created.iter().filter(|u| u.is_admin).count() as u64,
        password_logins_created: created
            .iter()
            .filter(|u| u.is_active && u.has_password)
            .count() as u64,
        sso_logins_created: created
            .iter()
            .filter(|u| u.is_active && u.auth_source != "local")
            .count() as u64,
        replaces_settings: analysis.settings.is_some(),
        providers_added: res.providers.len() as u64,
    };
    warnings.splice(0..0, privilege_notices(&privileges));

    let failure = upload.failure;
    let hash = |purpose: &str, text: &str| kept_hash(key, upload.id, purpose, text);
    let decisions = decisions(
        options,
        &projects,
        &spaces,
        &users,
        &res,
        [&errors, &warnings],
    );
    // The settings apart: a refusal says whether it was them that changed.
    let fingerprint = format!(
        "{}-{}",
        hash(
            "portability.plan.settings.v1",
            &serde_json::json!(settings_changes).to_string()
        ),
        hash("portability.plan.decisions.v1", &decisions.to_string())
    );
    let blocked_by_failure = failure.as_ref().is_some_and(|f| {
        f.permanent && f.fingerprint.as_deref() == Some(fingerprint.as_str()) && !options.retry
    });
    let plan = Plan {
        id: upload.id,
        source: upload.source,
        scope,
        format_version: analysis.manifest.format_version,
        oxidocket_version: analysis.manifest.oxidocket_version.clone(),
        archive_created_at: analysis.manifest.created_at,
        includes_password_hashes: analysis.manifest.includes.password_hashes,
        counts: analysis.counts.clone(),
        projects,
        spaces,
        personal_spaces_included: true,
        users,
        privileges,
        ready: errors.is_empty() && !blocked_by_failure && upload.applied_at.is_none(),
        errors,
        warnings,
        expires_at: upload.expires_at,
        job_id: upload.job_id,
        applied_at: upload.applied_at,
        last_failure: failure,
        settings_changes,
        fingerprint,
    };
    Ok((plan, res))
}

/// Local accounts an archive user could match (or collide with).
async fn candidates(
    conn: &mut PgConnection,
    key: &SecretKey,
    analysis: &Analysis,
    options: &ImportOptions,
) -> ApiResult<Vec<Local>> {
    let records = || analysis.users.iter().map(|u| &u.record);
    let ids: Vec<Uuid> = records()
        .map(|u| u.id)
        .chain(options.user_mapping.values().filter_map(|c| match c {
            UserChoice::Map(id) => Some(*id),
            UserChoice::Create => None,
        }))
        .collect();
    let names: Vec<Vec<u8>> = records()
        .map(|u| users::name::username_index(key, &u.username).to_vec())
        .collect();
    // Emails are found through their blind index (see `users::email`).
    let emails: Vec<Vec<u8>> = records()
        .filter_map(|u| u.email.as_deref())
        .map(|e| email::blind_index(key, e).to_vec())
        .collect();
    let externals: Vec<Vec<u8>> = records()
        .filter_map(|u| u.external_id.as_deref())
        .map(|e| external::blind_index(key, e).to_vec())
        .collect();
    let locals: Vec<Local> = sqlx::query_as(
        "SELECT id, is_admin, username_ct, display_name_ct, email_ct, auth_source, external_id_ct FROM users
          WHERE id = ANY($1) OR username_bidx = ANY($2) OR email_bidx = ANY($3)
             OR external_id_bidx = ANY($4)",
    )
    .persistent(false)
    .bind(&ids)
    .bind(&names)
    .bind(&emails)
    .bind(&externals)
    .fetch_all(&mut *conn)
    .await?;
    locals
        .into_iter()
        .map(|mut l| {
            let names = users::reveal_names(
                key,
                &users::name::SealedNames {
                    id: l.id,
                    username_ct: l.username_ct.take(),
                    display_name_ct: l.display_name_ct.take(),
                    avatar_url_ct: None,
                },
            )?;
            l.username = names.username;
            l.display_name = names.display_name;
            if let Some(ct) = l.email_ct.take() {
                l.email = Some(users::reveal_email(key, l.id, &ct)?);
            }
            if let Some(ct) = l.external_id_ct.take() {
                l.external_id = Some(external::open(key, l.id, &ct).map_err(|e| {
                    ApiError::Internal(anyhow::anyhow!("user {}: stored external id: {e}", l.id))
                })?);
            }
            Ok(l)
        })
        .collect()
}

/// How an archive user signs in ("local" when the archive does not say).
/// What an import grants, as notes that lead the review.
fn privilege_notices(privileges: &Privileges) -> Vec<Finding> {
    let mut notices = Vec::new();
    if privileges.administrators_created > 0 {
        notices.push(Finding::new("creates_administrators", format!(
            "This import creates {} with full control of this instance. Review the people marked as administrators.",
            accounts(privileges.administrators_created, "administrator account")
        )).count(privileges.administrators_created));
    }
    if privileges.password_logins_created > 0 {
        notices.push(
            Finding::new(
                "creates_password_logins",
                format!(
                    "This import creates {} that can sign on with passwords from the archive.",
                    accounts(privileges.password_logins_created, "active account")
                ),
            )
            .count(privileges.password_logins_created),
        );
    }
    if privileges.sso_logins_created > 0 {
        notices.push(
            Finding::new(
                "creates_sso_logins",
                format!(
                    "This import creates {} that sign on through single sign-on.",
                    accounts(privileges.sso_logins_created, "active account")
                ),
            )
            .count(privileges.sso_logins_created),
        );
    }
    if privileges.replaces_settings {
        notices.push(Finding::new("replaces_settings", "This import replaces the instance settings (name, banner, sign-up policy, maintenance mode and more) and whether people can sign on with a password."));
    }
    notices
}

/// "1 active account", "3 active accounts".
fn accounts(n: u64, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn source_of(u: &UserRecord) -> &str {
    u.auth_source.as_deref().unwrap_or("local")
}

enum Found<'a> {
    Match(&'a Local, &'static str),
    Review(&'a Local),
    None,
}

/// Match an archive user to a local account: same id, then the same sign-in
/// identity (auth source and external id), then email, then username. A
/// username alone never matches across auth sources: that needs review.
fn auto_match<'a>(u: &UserRecord, locals: &'a [Local]) -> Found<'a> {
    let lower = |s: &str| s.to_lowercase();
    if let Some(l) = locals.iter().find(|l| l.id == u.id) {
        return Found::Match(l, "id");
    }
    if let (Some(ext), Some(src)) = (&u.external_id, &u.auth_source)
        && let Some(l) = locals
            .iter()
            .find(|l| &l.auth_source == src && l.external_id.as_ref() == Some(ext))
    {
        return Found::Match(l, "external_id");
    }
    if let Some(email) = u.email.as_deref().map(email::normalize)
        && let Some(l) = locals
            .iter()
            .find(|l| l.email.as_deref().map(email::normalize) == Some(email.clone()))
    {
        return Found::Match(l, "email");
    }
    match locals
        .iter()
        .find(|l| lower(&l.username) == lower(&u.username))
    {
        Some(l) if l.auth_source == source_of(u) => Found::Match(l, "username"),
        Some(l) => Found::Review(l),
        None => Found::None,
    }
}

/// Field checks for an account the import would create.
fn field_problems(u: &UserRecord) -> Vec<String> {
    let mut problems = users::username_errors(&u.username);
    problems.extend(users::display_name_errors(&u.display_name));
    if let Some(e) = &u.email {
        problems.extend(
            users::email_errors(e)
                .into_iter()
                .map(|m| format!("email {m}")),
        );
    }
    if let Some(a) = &u.avatar_url {
        problems.extend(
            users::avatar_url_errors(a)
                .into_iter()
                .map(|m| format!("avatar_url {m}")),
        );
    }
    if !matches!(source_of(u), "local" | "ldap" | "saml" | "oidc") {
        problems.push("has an unknown auth_source".into());
    }
    problems
}

/// Whether an automatic match to an administrator needs confirming: in a
/// project archive every one does, whatever it matched on (it would
/// attribute work to an administrator, and an archive can carry any id),
/// and in an instance archive one whose username or email differs from the
/// administrator's does (the id or sign-in identity alone proves nothing).
fn admin_match_needs_review(u: &UserRecord, l: &Local, how: &str, scope: ScopeKind) -> bool {
    let lower = |s: &str| s.to_lowercase();
    let differs = lower(&u.username) != lower(&l.username)
        || u.email
            .as_deref()
            .is_some_and(|e| Some(email::normalize(e)) != l.email.as_deref().map(email::normalize));
    l.is_admin && how != "override" && (differs || scope != ScopeKind::Instance)
}

/// The first of `name-imported`, `name-imported-2`, … that is free here and
/// that no other created user has.
async fn free_username(
    conn: &mut PgConnection,
    key: &SecretKey,
    name: &str,
    taken: &HashSet<String>,
) -> ApiResult<String> {
    for n in 1..=1000u32 {
        let suffix = if n == 1 {
            "-imported".to_owned()
        } else {
            format!("-imported-{n}")
        };
        let stem: String = name
            .chars()
            .take(users::MAX_USERNAME - suffix.len())
            .collect();
        let candidate = format!("{stem}{suffix}");
        let index = users::name::username_index(key, &candidate).to_vec();
        let taken_here = !names::unavailable(&mut *conn, &[index]).await?.is_empty();
        if !taken_here && !taken.contains(&candidate.to_lowercase()) {
            return Ok(candidate);
        }
    }
    Err(ApiError::conflict(format!(
        "no free username like {name}-imported"
    )))
}

fn user_finding(code: &str, u: &UserRecord, field: Option<&str>, message: &str) -> Finding {
    let mut f = Finding::new(
        code,
        format!(
            "users.ndjson ({}): {message}",
            super::format::clip(&u.username)
        ),
    );
    f.file = Some("users.ndjson".into());
    f.record = Some(super::format::clip(&u.username));
    f.field = field.map(str::to_owned);
    f
}

/// Saved filters and boards whose OQL names a project the archive does not
/// carry but this instance has: here the query will search that project,
/// which may be another one than the author meant.
async fn plan_outside_refs(
    conn: &mut PgConnection,
    analysis: &Analysis,
    warnings: &mut Vec<Finding>,
) -> ApiResult<()> {
    for r in &analysis.outside_refs {
        let mut found = Vec::new();
        for name in &r.projects {
            let local: Option<(String, String)> = sqlx::query_as(
                "SELECT key, name FROM projects
                  WHERE kind = 'team' AND (lower(key) = lower($1) OR lower(name) = lower($1))
                  ORDER BY lower(key) = lower($1) DESC, key LIMIT 1",
            )
            .bind(name)
            .fetch_optional(&mut *conn)
            .await?;
            if let Some((key, project)) = local {
                found.push(format!("{name} (here: {key}, {project:?})"));
            }
        }
        if !found.is_empty() {
            let mut f = Finding::new(
                "oql_names_local_project",
                format!(
                    "{} ({} {:?}): its query names {}, which the archive does not carry; here it will search this instance's project of that name: check the query after importing",
                    r.file,
                    r.what,
                    r.name,
                    found.join(", ")
                ),
            );
            f.file = Some(r.file.clone());
            f.line = Some(r.line);
            f.record = Some(r.name.clone());
            f.field = Some(
                if r.what == "board" {
                    "filter_oql"
                } else {
                    "oql"
                }
                .to_owned(),
            );
            warnings.push(f);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)] // one decision per user, with its reasons
async fn plan_users(
    conn: &mut PgConnection,
    key: &SecretKey,
    analysis: &Analysis,
    options: &ImportOptions,
    res: &mut Resolution,
    errors: &mut Vec<Finding>,
    warnings: &mut Vec<Finding>,
) -> ApiResult<Vec<UserPlan>> {
    let lower = |s: &str| s.to_lowercase();
    let locals = candidates(conn, key, analysis, options).await?;
    let by_id: HashMap<Uuid, &Local> = locals.iter().map(|l| (l.id, l)).collect();
    let scope = analysis.scope();
    if let Some(unknown) = options
        .user_mapping
        .keys()
        .find(|k| !analysis.users.iter().any(|u| u.record.id == **k))
    {
        errors.push(Finding::new(
            "unknown_user",
            format!("user_mapping: {unknown} is not a user in the archive"),
        ));
    }

    // Also names of personal spaces, and those on hold.
    let indexes: Vec<Vec<u8>> = (analysis.users.iter())
        .map(|u| users::name::username_index(key, &u.record.username).to_vec())
        .collect();
    let unavailable = names::unavailable(&mut *conn, &indexes).await?;
    let mut plans = Vec::new();
    let mut created_names: HashSet<String> = HashSet::new();
    let mut created_emails: HashSet<String> = HashSet::new();
    for UserSummary {
        record: u,
        has_password,
    } in &analysis.users
    {
        let found = match options.user_mapping.get(&u.id) {
            Some(UserChoice::Create) => Found::None,
            Some(UserChoice::Map(id)) => {
                let Some(l) = by_id.get(id) else {
                    errors.push(user_finding(
                        "unknown_local_user",
                        u,
                        None,
                        &format!("user_mapping names no local user {id}"),
                    ));
                    continue;
                };
                Found::Match(l, "override")
            }
            None => auto_match(u, &locals),
        };
        let base = |action, local: &Local, how: Option<&str>| UserPlan {
            archive_id: u.id,
            username: u.username.clone(),
            display_name: u.display_name.clone(),
            email: u.email.clone(),
            action,
            matched_by: how.map(str::to_owned),
            local_id: local.id,
            local_username: local.username.clone(),
            local_display_name: local.display_name.clone(),
            local_email: local.email.clone(),
            is_admin: false,
            is_active: false,
            has_password: false,
            auth_source: local.auth_source.clone(),
        };
        match found {
            Found::Match(l, how) => {
                if admin_match_needs_review(u, l, how, scope) {
                    errors.push(user_finding("matches_admin", u, None, &format!(
                        "matches the administrator account {} by {how}: confirm with user_mapping (map it to that account, or \"create\" a placeholder instead), since the import would attribute work to an administrator",
                        l.username
                    )));
                }
                if how == "username" {
                    let emails = (
                        u.email.as_deref().map(email::normalize),
                        l.email.as_deref().map(email::normalize),
                    );
                    if let (Some(theirs), Some(ours)) = &emails
                        && theirs != ours
                    {
                        // Same name, another person's email: never guess.
                        errors.push(user_finding("needs_review", u, Some("email"), &format!(
                            "matches the account {} by username, but its email here differs from the archive's; map this user explicitly with user_mapping (to that account or \"create\")",
                            l.username
                        )));
                        plans.push(base(UserAction::NeedsReview, l, Some(how)));
                        continue;
                    }
                    if emails.0.is_none() || emails.1.is_none() {
                        warnings.push(user_finding("matched_by_username", u, Some("username"), &format!(
                            "matched to the account {} by username only: there is no email to confirm it is the same person; check it, or map this user with user_mapping",
                            l.username
                        )));
                    }
                }
                res.users.insert(u.id, l.id);
                plans.push(base(UserAction::Match, l, Some(how)));
                continue;
            }
            Found::Review(l) => {
                errors.push(user_finding("needs_review", u, Some("username"), &format!(
                    "an account named {} exists here but signs on via {}, not {}; map this user explicitly with user_mapping (to that account or \"create\")",
                    l.username, l.auth_source, source_of(u)
                )));
                plans.push(base(UserAction::NeedsReview, l, None));
                continue;
            }
            Found::None => {}
        }
        // Create: the archive's id unless taken, and a free username/email.
        let full = scope == ScopeKind::Instance && u.account.is_some();
        let mut problems = field_problems(u);
        let mut username = u.username.clone();
        let index = users::name::username_index(key, &u.username);
        if unavailable.iter().any(|n| n[..] == index[..])
            || created_names.contains(&lower(&u.username))
        {
            username = free_username(conn, key, &u.username, &created_names).await?;
            res.usernames.insert(u.id, username.clone());
        }
        created_names.insert(lower(&username));
        if full
            && let Some(e) = &u.email
            && (locals
                .iter()
                .any(|l| l.email.as_deref().map(email::normalize) == Some(email::normalize(e)))
                || !created_emails.insert(email::normalize(e)))
        {
            problems
                .push("email is already in use here: map this user to an existing account".into());
        }
        for p in problems {
            errors.push(user_finding("invalid_user", u, None, &p));
        }
        let local_id = if by_id.contains_key(&u.id) {
            Uuid::now_v7()
        } else {
            u.id
        };
        res.users.insert(u.id, local_id);
        res.creates.insert(u.id, local_id);
        let account = u.account.as_ref().filter(|_| full);
        plans.push(UserPlan {
            archive_id: u.id,
            username: u.username.clone(),
            display_name: u.display_name.clone(),
            email: u.email.clone(),
            action: if full {
                UserAction::CreateAccount
            } else {
                UserAction::CreatePlaceholder
            },
            matched_by: None,
            local_id,
            local_username: username,
            local_display_name: u.display_name.clone(),
            local_email: None,
            is_admin: account.is_some_and(|a| a.is_admin),
            is_active: account.is_some_and(|a| a.is_active),
            has_password: full && *has_password,
            auth_source: if full {
                source_of(u).to_owned()
            } else {
                "local".to_owned()
            },
        });
    }
    Ok(plans)
}

/// A warning if people can read something of a project without signing on.
fn opens(p: &super::format::ProjectRecord) -> Option<Finding> {
    let what = match (p.tickets_public, p.pages_public) {
        (false, false) => return None,
        (true, false) => "issues",
        (false, true) => "pages",
        (true, true) => "issues and pages",
    };
    let shown = super::format::clip(&p.key);
    let mut f = Finding::new(
        "project_public",
        format!(
            "project {shown}: its {what} are public. People can read them without signing on, as soon as the instance settings allow that"
        ),
    );
    f.record = Some(shown);
    Some(f)
}

#[allow(clippy::too_many_lines)] // one check after the other
async fn plan_projects(
    conn: &mut PgConnection,
    analysis: &Analysis,
    options: &ImportOptions,
    res: &mut Resolution,
    errors: &mut Vec<Finding>,
    warnings: &mut Vec<Finding>,
) -> ApiResult<Vec<ProjectPlan>> {
    let single = analysis.projects.len() == 1;
    if options.project_key.is_some() && !single {
        errors.push(Finding::new(
            "invalid_option",
            "project_key needs an archive with exactly one project; use project_keys",
        ));
    }
    let mut targets = HashSet::new();
    let mut plans = Vec::new();
    for summary in &analysis.projects {
        let p = &summary.record;
        let key = options
            .project_keys
            .get(&p.key)
            .or(options.project_key.as_ref().filter(|_| single))
            .map_or_else(|| p.key.clone(), |k| k.trim().to_owned());
        // Archive values are echoed back clipped.
        let shown = super::format::clip(&p.key);
        let shown_key = super::format::clip(&key);
        let mut f = |code: &str, msg: String| {
            let mut finding = Finding::new(code, msg);
            finding.record = Some(shown.clone());
            finding.field = Some("key".into());
            errors.push(finding);
        };
        if !valid_key(&key) {
            f(
                "invalid_key",
                format!(
                    "project {shown}: the key {shown_key:?} is invalid (2-10 characters: an uppercase letter, then uppercase letters or digits)"
                ),
            );
        }
        let taken: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)")
                .bind(&key)
                .fetch_one(&mut *conn)
                .await?;
        if taken {
            f(
                "key_taken",
                format!(
                    "project {shown}: the key {shown_key} is already in use here; choose a new key (option project_key or project_keys)"
                ),
            );
        }
        if !targets.insert(key.clone()) {
            f(
                "key_taken",
                format!("two projects would get the key {shown_key}"),
            );
        }
        // Ids are minted per instance: if the project, its types or statuses
        // exist here, this is a copy and every id of it is regenerated.
        let collides: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1)
                 OR EXISTS (SELECT 1 FROM issue_types WHERE id = ANY($2))
                 OR EXISTS (SELECT 1 FROM statuses WHERE id = ANY($3))",
        )
        .persistent(false)
        .bind(p.id)
        .bind(&summary.type_ids)
        .bind(&summary.status_ids)
        .fetch_one(&mut *conn)
        .await?;
        if collides {
            res.remap.insert(p.id);
        }
        res.keys.insert(p.id, key.clone());
        warnings.extend(opens(p));
        let details = plan_details(options.project_details.get(&p.key), &shown, errors);
        res.details.insert(p.id, details.clone());
        plans.push(ProjectPlan {
            archive_key: p.key.clone(),
            key,
            name: p.name.clone(),
            new_name: details.name,
            new_color: details.color,
            issues: summary.issues,
            pages: summary.pages,
            attachment_bytes: summary.attachment_bytes,
            ids_preserved: !collides,
        });
    }
    let in_archive = |k: &String| analysis.projects.iter().any(|p| &p.record.key == k);
    for (option, keys) in [
        (
            "project_keys",
            options.project_keys.keys().collect::<Vec<_>>(),
        ),
        ("project_details", options.project_details.keys().collect()),
    ] {
        if let Some(k) = keys.into_iter().find(|k| !in_archive(k)) {
            errors.push(Finding::new(
                "invalid_option",
                format!(
                    "{option}: {} is not a project in the archive",
                    super::format::clip(k)
                ),
            ));
        }
    }
    Ok(plans)
}

/// A project's name and colour from the options, trimmed and checked with
/// the project rules; problems are findings located at the project.
fn plan_details(
    details: Option<&ProjectDetails>,
    shown: &str,
    errors: &mut Vec<Finding>,
) -> ProjectDetails {
    let Some(d) = details else {
        return ProjectDetails::default();
    };
    let mut problem = |code: &str, field: &str, msg: String| {
        let mut finding = Finding::new(code, msg);
        finding.record = Some(shown.to_owned());
        finding.field = Some(field.into());
        errors.push(finding);
    };
    let name = d.name.as_deref().map(str::trim).map(str::to_owned);
    if let Some(n) = &name {
        let len = n.chars().count();
        if !(1..=80).contains(&len) || n.contains(char::from(0)) {
            problem(
                "invalid_name",
                "name",
                format!("project {shown}: the name must be 1-80 characters"),
            );
        }
    }
    if let Some(c) = &d.color {
        let mut check = crate::work::FieldErrors::default();
        check.color("color", c);
        if check.finish().is_err() {
            problem(
                "invalid_color",
                "color",
                format!("project {shown}: the colour must be a hex colour like #22c55e"),
            );
        }
    }
    ProjectDetails {
        name,
        color: d.color.clone(),
    }
}

/// What the plan's fingerprint covers besides the settings: everything that the
/// review shows and that can change here, also what it says in words, such as that a
/// space gets another name. It names people, so only its keyed hash is kept.
fn decisions(
    options: &ImportOptions,
    projects: &[ProjectPlan],
    spaces: &[SpacePlan],
    users: &[UserPlan],
    res: &Resolution,
    findings: [&[Finding]; 2],
) -> Value {
    // An account whose id is taken here gets another one in each plan.
    let known = |u: &UserPlan| match u.action {
        UserAction::Match | UserAction::NeedsReview => Some(u.local_id),
        _ => Some(u.local_id).filter(|id| *id == u.archive_id),
    };
    // How many tokens are over the maximum changes by itself, as they expire.
    let said = |f: &Finding| {
        let message = (f.code != "tokens_over_maximum").then(|| f.message.clone());
        (f.code.clone(), message)
    };
    let findings = findings.map(|all| all.iter().map(said).collect::<Vec<_>>());
    serde_json::json!({
        "project_key": options.project_key,
        "project_keys": options.project_keys,
        "user_mapping": options.user_mapping,
        "projects": projects.iter().map(|p| (&p.key, &p.new_name, &p.new_color, p.ids_preserved)).collect::<Vec<_>>(),
        "spaces": spaces.iter().map(|s| (&s.owner, s.imported)).collect::<Vec<_>>(),
        "users": users.iter().map(|u| (u.archive_id, u.action, known(u), &u.matched_by, &u.local_username)).collect::<Vec<_>>(),
        "providers": res.providers.iter().collect::<BTreeSet<_>>(),
        "strangers": res.strangers.iter().collect::<BTreeSet<_>>(),
        "findings": findings,
    })
}

/// The space for attachments. A restored instance gets back what it had, also
/// if its projects have more than they may have here.
async fn plan_space(
    conn: &mut PgConnection,
    analysis: &Analysis,
    errors: &mut Vec<Finding>,
    warnings: &mut Vec<Finding>,
) -> ApiResult<()> {
    let stored = settings::load(&mut *conn, Lock::None).await?;
    let most = i64::try_from(stored.settings.max_project_attachments_bytes()).unwrap_or(i64::MAX);
    let projects = (analysis.projects.iter()).map(|p| {
        (
            super::format::clip(&p.record.key),
            "project ",
            p.attachment_bytes,
        )
    });
    // What a sealed space takes is nobody's business but its owner's.
    let restore = analysis.scope() == ScopeKind::Instance;
    let spaces = (analysis.spaces.iter())
        .filter(|_| !restore)
        .map(|s| ("the personal project".to_owned(), "", s.attachment_bytes));
    for (shown, what, bytes) in projects.chain(spaces) {
        if bytes <= most {
            continue;
        }
        let (has, may) = (bytes >> 20, most >> 20);
        let mut f = Finding::new(
            "too_many_attachments",
            format!(
                "{what}{shown}: its attachments take {has} MiB, and a project may have {may} MiB here{}",
                if restore {
                    ". They are imported, but nobody can add more"
                } else {
                    "; an administrator can raise that in the settings"
                }
            ),
        );
        f.record = Some(shown);
        if restore {
            &mut *warnings
        } else {
            &mut *errors
        }
        .push(f);
    }
    Ok(())
}

/// Instance settings: validated by the settings rules (invalid values are
/// errors, never silently reset) and shown as a before/after diff.
async fn plan_settings(
    conn: &mut PgConnection,
    analysis: &Analysis,
    errors: &mut Vec<Finding>,
    warnings: &mut Vec<Finding>,
) -> ApiResult<serde_json::Map<String, serde_json::Value>> {
    let Some(record) = &analysis.settings else {
        return Ok(serde_json::Map::new());
    };
    let current = settings::load(&mut *conn, Lock::None).await?;
    let patch = record.settings.as_object().cloned().unwrap_or_default();
    let restored = match current.settings.patched(&patch) {
        Ok(s) => s,
        Err(crate::error::ApiError::Validation(fields)) => {
            for (field, messages) in fields {
                for m in messages {
                    let mut f = Finding::new(
                        "invalid_setting",
                        format!("instance_settings.ndjson: settings.{field} {m}"),
                    );
                    f.file = Some("instance_settings.ndjson".into());
                    f.line = Some(1);
                    f.field = Some(format!("settings.{field}"));
                    errors.push(f);
                }
            }
            return Ok(serde_json::Map::new());
        }
        Err(e) => return Err(e),
    };
    let mut note = |code: &str, msg: String| warnings.push(Finding::new(code, msg));
    if restored
        .signup
        .as_ref()
        .is_some_and(|p| p.mode == crate::admin::settings::SignupMode::Open)
    {
        note("signup_open", "the archived settings open sign-up: anyone who can reach this instance can create an account".into());
    }
    if restored.unsafe_previews() && !current.settings.unsafe_previews() {
        note("unsafe_previews_on", "the archived settings allow previews of spreadsheets and old Office files: a crafted file can run code in the converter, if there is one".into());
    }
    if restored.public_access_enabled && !current.settings.public_access_enabled {
        note("public_access_on", "the archived settings let project admins open issues and pages to people who are not signed on. What is marked as public in a project here is then public at once".into());
    }
    if let Some(h) = restored.session_ttl_hours
        && h > 24 * 30
    {
        note(
            "long_sessions",
            format!(
                "the archived settings keep sessions for {h} hours ({} days)",
                h / 24
            ),
        );
    }
    if let Some(max) = restored.max_token_lifetime_days
        && current.settings.max_token_lifetime_days != Some(max)
    {
        let over = token_policy::over_limit(&mut *conn, max).await?.tokens;
        if over > 0 {
            let tokens = if over == 1 {
                "1 API token here is".to_owned()
            } else {
                format!("{over} API tokens here are")
            };
            note(
                "tokens_over_maximum",
                format!(
                    "the archived settings limit API tokens to {max} days: {tokens} over that. The import leaves them as they are; to end them, use the maximum token lifetime in the instance settings afterwards"
                ),
            );
        }
    }
    if let Some(banner) = &restored.banner {
        use crate::admin::settings::Severity;
        let severity = match banner.severity {
            Severity::Info => "an info",
            Severity::Warning => "a warning",
            Severity::Critical => "a critical",
        };
        let until = banner
            .expires_at
            .map(|t| format!(" until {}", t.format("%Y-%m-%d %H:%M UTC")))
            .unwrap_or_default();
        note(
            "banner",
            format!(
                "the archived settings show {severity} banner to every user{until}: “{}”",
                super::format::clip(&banner.message)
            ),
        );
    }
    if restored.maintenance.enabled {
        note("maintenance_on", "the archived settings switch maintenance mode on: only administrators can make changes after the import".into());
    }
    Ok(current.settings.diff(&restored))
}

/// Instance-wide parts: providers to add (always disabled, for review), and
/// what an administrator must check before enabling them.
/// Instance-wide parts: providers to add, and what their admins must redo.
async fn plan_instance(
    conn: &mut PgConnection,
    analysis: &Analysis,
    res: &mut Resolution,
    errors: &mut Vec<Finding>,
    warnings: &mut Vec<Finding>,
) -> ApiResult<()> {
    use crate::sso::{ProviderConfig, ProviderKind};
    for p in &analysis.providers {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM auth_providers WHERE id = $1 OR lower(name) = lower($2))",
        )
        .bind(p.id)
        .bind(&p.name)
        .fetch_one(&mut *conn)
        .await?;
        if exists {
            warnings.push(Finding::new(
                "provider_skipped",
                format!(
                    "single sign-on provider {:?} is already configured here and is left unchanged",
                    p.name
                ),
            ));
            continue;
        }
        let kind = match p.kind.as_str() {
            "ldap" => ProviderKind::Ldap,
            "oidc" => ProviderKind::Oidc,
            _ => ProviderKind::Saml,
        };
        let config = match ProviderConfig::parse(kind, p.config.clone()) {
            Ok(c) => c,
            Err(e) => {
                let mut f = Finding::new(
                    "invalid_provider",
                    format!(
                        "auth_providers.ndjson ({}): {}",
                        super::format::clip(&p.name),
                        super::apply::describe(&e)
                    ),
                );
                f.file = Some("auth_providers.ndjson".into());
                f.record = Some(super::format::clip(&p.name));
                errors.push(f);
                continue;
            }
        };
        res.providers.insert(p.id);
        let name = &p.name;
        let mut risks = Vec::new();
        let mapping = config.mapping();
        if !mapping.admin_groups.is_empty() {
            risks.push(format!(
                "grants administrator rights to members of {}",
                mapping.admin_groups.join(", ")
            ));
        }
        if mapping.auto_create {
            risks.push("creates an account for anyone who signs on through it".to_owned());
        }
        let secret = match &config {
            ProviderConfig::Ldap(c) if c.bind_dn.is_some() => Some("its bind password again"),
            ProviderConfig::Oidc(_) => {
                Some("its client secret again, if the identity provider requires one")
            }
            ProviderConfig::Saml(c) if c.sign_requests => {
                Some("its SP private key again (requests are signed)")
            }
            _ => None,
        };
        let mut message = format!(
            "single sign-on provider {name:?} ({}) is imported disabled: review it under Admin → Authentication before enabling it",
            p.kind
        );
        if !risks.is_empty() {
            message = format!("{message}; it {}", risks.join(" and "));
        }
        if let Some(secret) = secret {
            message = format!("{message}; enter {secret} (secrets are never exported)");
        }
        let mut f = Finding::new(
            if risks.is_empty() {
                "provider_disabled"
            } else {
                "provider_review"
            },
            message,
        );
        f.record = Some(super::format::clip(name));
        warnings.push(f);
    }
    if analysis
        .settings
        .as_ref()
        .is_some_and(|s| !s.local_login_enabled)
    {
        warnings.push(Finding::new(
            "local_login_kept",
            "username/password sign-on was switched off in the archive; it stays on here, because the single sign-on providers arrive without their secrets. Enter the secrets, check that SSO sign-on works, then switch local login off under Admin → Authentication (OXIDOCKET_FORCE_LOCAL_LOGIN=1 is the emergency override if you lock yourself out)",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_review_shows_every_high_risk_first() {
        let ui = include_str!("../../../../ui/src/lib/portability/plan.js");
        let high = ui.lines().find(|l| l.starts_with("const HIGH = ")).unwrap();
        for code in HIGH_RISKS {
            assert!(high.contains(&format!("'{code}'")), "{code}");
        }
    }

    /// Everything that [`decisions`] is made of.
    struct Seen {
        options: ImportOptions,
        project: ProjectPlan,
        space: SpacePlan,
        user: UserPlan,
        res: Resolution,
        error: Finding,
        warning: Finding,
    }

    const ARCHIVED: Uuid = Uuid::from_u128(1);
    const LOCAL: Uuid = Uuid::from_u128(2);
    const OTHER: Uuid = Uuid::from_u128(3);

    /// The hashed text after `change`. The person is matched to an account here.
    fn hashed(change: impl FnOnce(&mut Seen)) -> String {
        let mut seen = Seen {
            options: ImportOptions::default(),
            project: ProjectPlan {
                archive_key: "OXI".into(),
                key: "OXI".into(),
                name: "Oxi".into(),
                new_name: None,
                new_color: None,
                issues: 0,
                pages: 0,
                attachment_bytes: 0,
                ids_preserved: true,
            },
            space: SpacePlan {
                owner: Some("ada".into()),
                imported: true,
            },
            user: UserPlan {
                archive_id: ARCHIVED,
                username: "ada".into(),
                display_name: "Ada".into(),
                email: None,
                action: UserAction::Match,
                matched_by: Some("username".into()),
                local_id: LOCAL,
                local_username: "ada".into(),
                local_display_name: "Ada".into(),
                local_email: None,
                is_admin: false,
                is_active: true,
                has_password: false,
                auth_source: "local".into(),
            },
            res: Resolution::default(),
            error: Finding::new("an_error", "an error"),
            warning: Finding::new("a_warning", "a warning"),
        };
        change(&mut seen);
        decisions(
            &seen.options,
            &[seen.project],
            &[seen.space],
            &[seen.user],
            &seen.res,
            [&[seen.error], &[seen.warning]],
        )
        .to_string()
    }

    #[test]
    fn the_fingerprint_covers_each_thing_that_the_review_shows() {
        type Change = fn(&mut Seen);
        let changes: [(&str, Change); 21] = [
            ("option project_key", |s| {
                s.options.project_key = Some("NEW".into());
            }),
            ("option project_keys", |s| {
                s.options.project_keys.insert("OXI".into(), "NEW".into());
            }),
            ("option user_mapping", |s| {
                s.options.user_mapping.insert(ARCHIVED, UserChoice::Create);
            }),
            ("key of a project", |s| s.project.key = "NEW".into()),
            ("name of a project", |s| {
                s.project.new_name = Some("New".into());
            }),
            ("color of a project", |s| {
                s.project.new_color = Some("#22c55e".into());
            }),
            ("ids of a project", |s| s.project.ids_preserved = false),
            ("owner of a space", |s| s.space.owner = None),
            ("a space left out", |s| s.space.imported = false),
            ("who it is", |s| s.user.archive_id = OTHER),
            ("what happens to them", |s| {
                s.user.action = UserAction::NeedsReview;
            }),
            ("their account here", |s| s.user.local_id = OTHER),
            ("how it was found", |s| {
                s.user.matched_by = Some("email".into());
            }),
            ("its name", |s| {
                s.user.local_username = "ada-imported".into();
            }),
            ("a provider", |s| {
                s.res.providers.insert(OTHER);
            }),
            ("whose shares are dropped", |s| {
                s.res.strangers.insert(OTHER);
            }),
            ("code of an error", |s| s.error.code = "other".into()),
            ("text of an error", |s| s.error.message = "other".into()),
            ("code of a warning", |s| s.warning.code = "other".into()),
            ("text of a warning", |s| s.warning.message = "other".into()),
            ("an error is a warning", |s| {
                std::mem::swap(&mut s.error, &mut s.warning);
            }),
        ];
        let before = hashed(|_| ());
        for (what, change) in changes {
            assert_ne!(hashed(change), before, "{what}");
        }
    }

    #[test]
    fn the_fingerprint_leaves_out_what_changes_by_itself() {
        let with = |action: UserAction, id: Uuid| {
            hashed(|s| {
                s.user.action = action;
                s.user.local_id = id;
            })
        };
        // The id of a new account, if it cannot keep its own.
        let new = UserAction::CreateAccount;
        assert_eq!(with(new, LOCAL), with(new, OTHER));
        assert_ne!(with(new, ARCHIVED), with(new, OTHER));
        // An account that somebody still has to confirm is not a new one.
        let review = UserAction::NeedsReview;
        assert_ne!(with(review, LOCAL), with(review, OTHER));
        // Tokens expire.
        let tokens = |text: &str| hashed(|s| s.warning = Finding::new("tokens_over_maximum", text));
        assert_eq!(tokens("2 tokens"), tokens("1 token"));
    }
}
