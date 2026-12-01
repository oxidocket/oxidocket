//! The dry run: check an archive against this instance and say exactly what
//! an import would do (counts, conflicts, user mapping) without writing.
//! [`apply`](super::apply) recomputes the plan inside its transaction and
//! refuses to run while it has errors.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    archive::Archive,
    format::{Dataset, ScopeKind, UserRecord},
};
use crate::{error::ApiResult, users, work::projects::valid_key};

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
    /// New key for the project of a project archive (e.g. when its key is taken).
    #[serde(default)]
    pub project_key: Option<String>,
    /// New keys by archive key, for archives with several projects.
    #[serde(default)]
    pub project_keys: BTreeMap<String, String>,
    /// Overrides by archive user id: a local user id, or `"create"`.
    #[serde(default)]
    #[schema(value_type = BTreeMap<String, String>)]
    pub user_mapping: BTreeMap<Uuid, UserChoice>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ProjectPlan {
    pub archive_key: String,
    /// The key the project will have here.
    pub key: String,
    pub name: String,
    pub issues: u64,
    /// `true` when the archive's ids are kept; `false` when some already
    /// exist here (e.g. re-importing into the source instance) and every id
    /// of the project is regenerated.
    pub ids_preserved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UserAction {
    /// Use an existing account.
    Match,
    /// Create an inactive placeholder (no password; an admin can activate it).
    CreatePlaceholder,
    /// Restore the full account from a full-instance archive.
    CreateAccount,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct UserPlan {
    pub archive_id: Uuid,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub action: UserAction,
    /// How the match was found: `override`, `id`, `external_id`, `username` or `email`.
    pub matched_by: Option<String>,
    /// The local account used (match) or the id it will be created with.
    pub local_id: Uuid,
    pub local_username: String,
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
    pub users: Vec<UserPlan>,
    pub warnings: Vec<String>,
    /// Blocking problems: fix them with options (or a different archive).
    pub errors: Vec<String>,
    /// No errors: the import can be applied.
    pub ready: bool,
    /// The upload is discarded after this time.
    pub expires_at: DateTime<Utc>,
    /// The apply job, once started.
    pub job_id: Option<Uuid>,
    pub applied_at: Option<DateTime<Utc>>,
}

/// What [`apply`](super::apply) needs beyond the plan.
#[derive(Debug, Clone, Default)]
pub struct Resolution {
    /// Archive user id -> local user id, for every archive user.
    pub users: HashMap<Uuid, Uuid>,
    /// Archive users to create, with their local id.
    pub creates: Vec<(UserRecord, Uuid)>,
    /// Archive project id -> target key.
    pub keys: HashMap<Uuid, String>,
    /// Projects whose ids are regenerated.
    pub remap: HashSet<Uuid>,
}

#[derive(sqlx::FromRow)]
struct Local {
    id: Uuid,
    username: String,
    email: Option<String>,
    auth_source: String,
    external_id: Option<String>,
}

/// Metadata the plan reports about the stored upload.
pub struct Upload {
    pub id: Uuid,
    pub source: String,
    pub expires_at: DateTime<Utc>,
    pub job_id: Option<Uuid>,
    pub applied_at: Option<DateTime<Utc>>,
}

/// Build the plan. `expected` is the scope the endpoint accepts.
pub async fn build(
    conn: &mut PgConnection,
    upload: Upload,
    archive: &Archive,
    expected: ScopeKind,
    options: &ImportOptions,
) -> ApiResult<(Plan, Resolution)> {
    let ds = &archive.dataset;
    let mut errors = Vec::new();
    let scope = archive.manifest.scope.kind;
    if scope != expected {
        errors.push(match expected {
            ScopeKind::Project => {
                "this is a full-instance archive: import it with POST /admin/import".to_owned()
            }
            ScopeKind::Instance => {
                "this is a project archive: import it with POST /projects/import".to_owned()
            }
        });
    }
    if scope == ScopeKind::Project && ds.projects.len() != 1 {
        errors.push(format!(
            "a project archive must hold exactly one project, not {}",
            ds.projects.len()
        ));
    }
    errors.extend(integrity_errors(ds));

    let mut res = Resolution::default();
    let users = plan_users(conn, ds, scope, options, &mut res, &mut errors).await?;
    let projects = plan_projects(conn, ds, options, &mut res, &mut errors).await?;

    let plan = Plan {
        id: upload.id,
        source: upload.source,
        scope,
        format_version: archive.manifest.format_version,
        oxidocket_version: archive.manifest.oxidocket_version.clone(),
        archive_created_at: archive.manifest.created_at,
        includes_password_hashes: archive.manifest.includes.password_hashes,
        counts: ds.counts(),
        projects,
        users,
        warnings: archive.warnings.clone(),
        ready: errors.is_empty(),
        errors,
        expires_at: upload.expires_at,
        job_id: upload.job_id,
        applied_at: upload.applied_at,
    };
    Ok((plan, res))
}

/// Match an archive user to a local account: same id, then external
/// (SSO) id, then username, then email.
fn auto_match<'a>(u: &UserRecord, locals: &'a [Local]) -> Option<(&'a Local, &'static str)> {
    let lower = |s: &str| s.to_lowercase();
    locals
        .iter()
        .find(|l| l.id == u.id)
        .map(|l| (l, "id"))
        .or_else(|| {
            let ext = u.external_id.as_ref()?;
            locals
                .iter()
                .find(|l| l.auth_source == u.auth_source && l.external_id.as_ref() == Some(ext))
                .map(|l| (l, "external_id"))
        })
        .or_else(|| {
            locals
                .iter()
                .find(|l| lower(&l.username) == lower(&u.username))
                .map(|l| (l, "username"))
        })
        .or_else(|| {
            let email = lower(u.email.as_deref()?);
            locals
                .iter()
                .find(|l| l.email.as_deref().map(lower) == Some(email.clone()))
                .map(|l| (l, "email"))
        })
}

/// Field checks for an account the import would create.
fn field_problems(u: &UserRecord) -> Vec<String> {
    let mut problems = users::username_errors(&u.username);
    problems.extend(users::display_name_errors(&u.display_name));
    if let Some(e) = &u.email {
        problems.extend(users::email_errors(e));
    }
    if let Some(a) = &u.avatar_url {
        problems.extend(users::avatar_url_errors(a));
    }
    if !matches!(u.auth_source.as_str(), "local" | "ldap" | "saml" | "oidc") {
        problems.push("has an unknown auth_source".into());
    }
    if u.account
        .as_ref()
        .and_then(|a| a.password_hash.as_deref())
        .is_some_and(|h| !h.starts_with("$argon2"))
    {
        problems.push("has a password hash that is not an Argon2 PHC string".into());
    }
    problems
}

/// Local accounts an archive user could match (or collide with).
async fn candidates(
    conn: &mut PgConnection,
    ds: &Dataset,
    options: &ImportOptions,
) -> ApiResult<Vec<Local>> {
    let lower = |s: &str| s.to_lowercase();
    let ids: Vec<Uuid> = ds
        .users
        .iter()
        .map(|u| u.id)
        .chain(options.user_mapping.values().filter_map(|c| match c {
            UserChoice::Map(id) => Some(*id),
            UserChoice::Create => None,
        }))
        .collect();
    let names: Vec<String> = ds.users.iter().map(|u| lower(&u.username)).collect();
    let emails: Vec<String> = ds
        .users
        .iter()
        .filter_map(|u| u.email.as_deref().map(lower))
        .collect();
    let externals: Vec<String> = ds
        .users
        .iter()
        .filter_map(|u| u.external_id.clone())
        .collect();
    Ok(sqlx::query_as(
        "SELECT id, username, email, auth_source, external_id FROM users
          WHERE id = ANY($1) OR lower(username) = ANY($2) OR lower(email) = ANY($3)
             OR external_id = ANY($4)",
    )
    .bind(&ids)
    .bind(&names)
    .bind(&emails)
    .bind(&externals)
    .fetch_all(&mut *conn)
    .await?)
}

async fn plan_users(
    conn: &mut PgConnection,
    ds: &Dataset,
    scope: ScopeKind,
    options: &ImportOptions,
    res: &mut Resolution,
    errors: &mut Vec<String>,
) -> ApiResult<Vec<UserPlan>> {
    let lower = |s: &str| s.to_lowercase();
    let locals = candidates(conn, ds, options).await?;
    let by_id: HashMap<Uuid, &Local> = locals.iter().map(|l| (l.id, l)).collect();

    if let Some(unknown) = options
        .user_mapping
        .keys()
        .find(|k| !ds.users.iter().any(|u| u.id == **k))
    {
        errors.push(format!(
            "user_mapping: {unknown} is not a user in the archive"
        ));
    }

    let mut plans = Vec::new();
    let mut created_names: HashSet<String> = HashSet::new();
    let mut created_emails: HashSet<String> = HashSet::new();
    for u in &ds.users {
        let found: Option<(&Local, &str)> = match options.user_mapping.get(&u.id) {
            Some(UserChoice::Create) => None,
            Some(UserChoice::Map(id)) => {
                if let Some(l) = by_id.get(id) {
                    Some((l, "override"))
                } else {
                    errors.push(format!(
                        "user_mapping: no local user {id} (for {})",
                        u.username
                    ));
                    continue;
                }
            }
            None => auto_match(u, &locals),
        };
        if let Some((l, how)) = found {
            res.users.insert(u.id, l.id);
            plans.push(UserPlan {
                archive_id: u.id,
                username: u.username.clone(),
                display_name: u.display_name.clone(),
                email: u.email.clone(),
                action: UserAction::Match,
                matched_by: Some(how.to_owned()),
                local_id: l.id,
                local_username: l.username.clone(),
            });
            continue;
        }
        // Create: the archive's id unless taken, and a free username/email.
        let mut problems = field_problems(u);
        let taken_name = locals
            .iter()
            .any(|l| lower(&l.username) == lower(&u.username));
        if taken_name || !created_names.insert(lower(&u.username)) {
            problems.push(
                "username is already taken here: map this user to an existing account".into(),
            );
        }
        if let Some(e) = &u.email
            && (locals
                .iter()
                .any(|l| l.email.as_deref().map(lower) == Some(lower(e)))
                || !created_emails.insert(lower(e)))
        {
            problems
                .push("email is already in use here: map this user to an existing account".into());
        }
        for p in problems {
            errors.push(format!("user {}: {p}", u.username));
        }
        let local_id = if by_id.contains_key(&u.id) {
            Uuid::now_v7()
        } else {
            u.id
        };
        res.users.insert(u.id, local_id);
        res.creates.push((u.clone(), local_id));
        let full = scope == ScopeKind::Instance && u.account.is_some();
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
            local_username: u.username.clone(),
        });
    }
    Ok(plans)
}

async fn plan_projects(
    conn: &mut PgConnection,
    ds: &Dataset,
    options: &ImportOptions,
    res: &mut Resolution,
    errors: &mut Vec<String>,
) -> ApiResult<Vec<ProjectPlan>> {
    if options.project_key.is_some() && ds.projects.len() != 1 {
        errors
            .push("project_key needs an archive with exactly one project; use project_keys".into());
    }
    let mut targets = HashSet::new();
    let mut plans = Vec::new();
    for p in &ds.projects {
        let key = options
            .project_keys
            .get(&p.key)
            .or(options
                .project_key
                .as_ref()
                .filter(|_| ds.projects.len() == 1))
            .map_or_else(|| p.key.clone(), |k| k.trim().to_owned());
        if !valid_key(&key) {
            errors.push(format!(
                "project {}: key {key:?} is invalid (2-10 characters: an uppercase letter, then uppercase letters or digits)",
                p.key
            ));
        }
        let taken: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)")
                .bind(&key)
                .fetch_one(&mut *conn)
                .await?;
        if taken {
            errors.push(format!(
                "project {}: the key {key} is already in use here; choose a new key (option project_key or project_keys)",
                p.key
            ));
        }
        if !targets.insert(key.clone()) {
            errors.push(format!("two projects would get the key {key}"));
        }
        let collides = ids_exist(conn, ds, p.id).await?;
        if collides {
            res.remap.insert(p.id);
        }
        res.keys.insert(p.id, key.clone());
        plans.push(ProjectPlan {
            archive_key: p.key.clone(),
            key,
            name: p.name.clone(),
            issues: ds.issues.iter().filter(|i| i.project_id == p.id).count() as u64,
            ids_preserved: !collides,
        });
    }
    if let Some(k) = options
        .project_keys
        .keys()
        .find(|k| !ds.projects.iter().any(|p| &p.key == *k))
    {
        errors.push(format!("project_keys: {k} is not a project in the archive"));
    }
    Ok(plans)
}

/// Whether any id of a project's records already exists here.
async fn ids_exist(conn: &mut PgConnection, ds: &Dataset, project: Uuid) -> ApiResult<bool> {
    let issues: Vec<Uuid> = ds
        .issues
        .iter()
        .filter(|i| i.project_id == project)
        .map(|i| i.id)
        .collect();
    let issue_set: HashSet<Uuid> = issues.iter().copied().collect();
    let types: Vec<Uuid> = ds
        .issue_types
        .iter()
        .filter(|t| t.project_id == project)
        .map(|t| t.id)
        .collect();
    let statuses: Vec<Uuid> = ds
        .statuses
        .iter()
        .filter(|s| s.project_id == project)
        .map(|s| s.id)
        .collect();
    let comments: Vec<Uuid> = ds
        .comments
        .iter()
        .filter(|c| issue_set.contains(&c.issue_id))
        .map(|c| c.id)
        .collect();
    let links: Vec<Uuid> = ds
        .links
        .iter()
        .filter(|l| issue_set.contains(&l.source_id))
        .map(|l| l.id)
        .collect();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1)
             OR EXISTS (SELECT 1 FROM issues WHERE id = ANY($2))
             OR EXISTS (SELECT 1 FROM issue_types WHERE id = ANY($3))
             OR EXISTS (SELECT 1 FROM statuses WHERE id = ANY($4))
             OR EXISTS (SELECT 1 FROM comments WHERE id = ANY($5))
             OR EXISTS (SELECT 1 FROM issue_links WHERE id = ANY($6))",
    )
    .bind(project)
    .bind(&issues)
    .bind(&types)
    .bind(&statuses)
    .bind(&comments)
    .bind(&links)
    .fetch_one(&mut *conn)
    .await?)
}

/// Referential integrity inside the archive: every reference resolves to a
/// record of the right project, and ids are unique.
#[allow(clippy::too_many_lines)] // one linear mapping, clearer in one place
pub fn integrity_errors(ds: &Dataset) -> Vec<String> {
    let mut errors = Vec::new();
    let mut dup = |what: &str, ids: Vec<Uuid>| {
        let mut seen = HashSet::new();
        if let Some(id) = ids.into_iter().find(|id| !seen.insert(*id)) {
            errors.push(format!("{what} {id} appears twice"));
        }
    };
    dup("user", ds.users.iter().map(|u| u.id).collect());
    dup("project", ds.projects.iter().map(|p| p.id).collect());
    dup("issue type", ds.issue_types.iter().map(|t| t.id).collect());
    dup("status", ds.statuses.iter().map(|s| s.id).collect());
    dup("issue", ds.issues.iter().map(|i| i.id).collect());
    dup("comment", ds.comments.iter().map(|c| c.id).collect());
    dup("link", ds.links.iter().map(|l| l.id).collect());

    // Names are unique per project regardless of case (as the database
    // enforces): catch it in the dry run rather than at apply.
    let mut names = HashSet::new();
    let types = ds
        .issue_types
        .iter()
        .map(|t| ("issue type", t.project_id, &t.name));
    let statuses = ds
        .statuses
        .iter()
        .map(|s| ("status", s.project_id, &s.name));
    for (what, project, name) in types.chain(statuses) {
        if !names.insert((what, project, name.trim().to_lowercase())) {
            errors.push(format!("two {what}s of a project are named {name:?}"));
        }
    }
    let users: HashSet<Uuid> = ds.users.iter().map(|u| u.id).collect();
    let projects: HashSet<Uuid> = ds.projects.iter().map(|p| p.id).collect();
    let types: HashMap<Uuid, Uuid> = ds
        .issue_types
        .iter()
        .map(|t| (t.id, t.project_id))
        .collect();
    let statuses: HashMap<Uuid, Uuid> = ds.statuses.iter().map(|s| (s.id, s.project_id)).collect();
    let issues: HashMap<Uuid, Uuid> = ds.issues.iter().map(|i| (i.id, i.project_id)).collect();

    let check_user = |what: &str, id: Option<Uuid>, errors: &mut Vec<String>| {
        if let Some(id) = id
            && !users.contains(&id)
        {
            errors.push(format!(
                "{what} refers to user {id}, which is not in users.ndjson"
            ));
        }
    };
    for p in &ds.projects {
        check_user(&format!("project {}", p.key), p.lead_id, &mut errors);
        check_user(&format!("project {}", p.key), p.created_by, &mut errors);
    }
    let in_project = |what: &str, project: Uuid, errors: &mut Vec<String>| {
        if !projects.contains(&project) {
            errors.push(format!(
                "{what} refers to project {project}, which is not in projects.ndjson"
            ));
        }
    };
    for m in &ds.members {
        in_project("a membership", m.project_id, &mut errors);
        check_user("a membership", Some(m.user_id), &mut errors);
    }
    for t in &ds.issue_types {
        in_project(&format!("issue type {}", t.name), t.project_id, &mut errors);
    }
    for s in &ds.statuses {
        in_project(&format!("status {}", s.name), s.project_id, &mut errors);
    }
    for t in &ds.transitions {
        if statuses.get(&t.from_status_id) != Some(&t.project_id)
            || statuses.get(&t.to_status_id) != Some(&t.project_id)
        {
            errors.push(format!(
                "a transition of project {} refers to an unknown status",
                t.project_id
            ));
        }
    }
    for i in &ds.issues {
        let what = format!("issue {} #{}", i.id, i.number);
        in_project(&what, i.project_id, &mut errors);
        if types.get(&i.type_id) != Some(&i.project_id) {
            errors.push(format!("{what} has an issue type outside its project"));
        }
        if statuses.get(&i.status_id) != Some(&i.project_id) {
            errors.push(format!("{what} has a status outside its project"));
        }
        if let Some(parent) = i.parent_id
            && issues.get(&parent) != Some(&i.project_id)
        {
            errors.push(format!("{what} has a parent outside its project"));
        }
        if !crate::work::rank::is_valid(&i.rank) {
            errors.push(format!("{what} has an invalid rank"));
        }
        check_user(&what, i.assignee_id, &mut errors);
        check_user(&what, i.reporter_id, &mut errors);
    }
    let mut ranks = HashSet::new();
    let mut numbers = HashSet::new();
    for i in &ds.issues {
        if !ranks.insert((i.project_id, i.rank.as_str())) {
            errors.push(format!("two issues share the rank {}", i.rank));
        }
        if !numbers.insert((i.project_id, i.number)) {
            errors.push(format!("two issues share the number {}", i.number));
        }
    }
    let on_issue = |what: &str, id: Uuid, errors: &mut Vec<String>| {
        if !issues.contains_key(&id) {
            errors.push(format!(
                "{what} refers to issue {id}, which is not in issues.ndjson"
            ));
        }
    };
    for c in &ds.comments {
        on_issue("a comment", c.issue_id, &mut errors);
        check_user("a comment", c.author_id, &mut errors);
    }
    for l in &ds.links {
        on_issue("a link", l.source_id, &mut errors);
        on_issue("a link", l.target_id, &mut errors);
        check_user("a link", l.created_by, &mut errors);
    }
    for w in &ds.watchers {
        on_issue("a watcher", w.issue_id, &mut errors);
        check_user("a watcher", Some(w.user_id), &mut errors);
    }
    for h in &ds.history {
        on_issue("a history entry", h.issue_id, &mut errors);
        check_user("a history entry", h.actor_id, &mut errors);
    }
    // Cap the list: one bad reference tends to repeat thousands of times.
    let total = errors.len();
    if total > 50 {
        errors.truncate(50);
        errors.push(format!("... and {} more problems", total - 50));
    }
    errors
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::{portability::format::StatusRecord, work::statuses::StatusCategory};

    fn status(project: Uuid, name: &str) -> StatusRecord {
        StatusRecord {
            id: Uuid::now_v7(),
            project_id: project,
            name: name.into(),
            category: StatusCategory::Todo,
            color: "#000000".into(),
            position: 0,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn integrity_catches_dangling_references_and_duplicate_names() {
        let project = Uuid::now_v7();
        let ds = Dataset {
            statuses: vec![status(project, "Done"), status(project, "done ")],
            ..Dataset::default()
        };
        let errors = integrity_errors(&ds);
        assert!(errors.iter().any(|e| e.contains("named")), "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("not in projects.ndjson")),
            "{errors:?}"
        );
    }
}
