//! Leave Jira: convert a Jira project export into an OxiDocket dataset, which
//! then goes through the normal dry run and apply.
//!
//! Accepted inputs:
//! * **JSON**: the Jira REST API search response
//!   (`GET /rest/api/2/search?jql=project=KEY&fields=*all&expand=names,changelog`),
//!   one page or an array of pages (or a bare array of issues). API v2 returns
//!   descriptions and comments as wiki markup, which is converted to Markdown.
//! * **CSV**: Jira's "Export Excel CSV (all fields)". Repeated headers
//!   (`Labels`, `Comment`, link columns) are read by position.
//!
//! Mapping: issue types (sub-task level -1, epic level 1), statuses into the
//! three categories, priorities (Blocker/Critical/Major/Minor/Trivial too),
//! wiki markup to Markdown, comments, links (blocks, duplicates, everything
//! else relates), parents and epic links, labels, story points, rank order,
//! status/priority/summary history (JSON changelog), and users by email
//! (the CSV has no emails: users are matched by username there).

mod csv;
mod json;
pub mod wiki;

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use super::format::{
    CommentRecord, Dataset, FormatError, HistoryRecord, IssueRecord, IssueTypeRecord, LinkKind,
    LinkRecord, MemberRecord, ProjectRecord, StatusRecord, UserRecord,
};
use crate::{
    auth::authz::ProjectRole,
    work::{issues::Priority, projects::Visibility, rank, statuses::StatusCategory},
};

pub use self::{csv::parse as parse_csv, json::parse as parse_json};

/// A person as Jira shows them.
#[derive(Debug, Clone, Default)]
pub struct JiraUser {
    pub email: Option<String>,
    pub display_name: Option<String>,
    /// accountId (Cloud), name or key (Server).
    pub account: Option<String>,
}

#[derive(Debug, Clone)]
pub struct JiraComment {
    pub author: Option<JiraUser>,
    pub body: String,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

/// A link as seen from one issue: `outward` means "this issue <verb> other".
#[derive(Debug, Clone)]
pub struct JiraLink {
    pub type_name: String,
    pub outward: bool,
    pub other_key: String,
}

#[derive(Debug, Clone)]
pub struct JiraChange {
    pub author: Option<JiraUser>,
    pub at: DateTime<Utc>,
    pub field: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// One issue, normalised from either input format.
#[derive(Debug, Clone)]
pub struct JiraIssue {
    pub key: String,
    pub project_key: String,
    pub project_name: Option<String>,
    pub summary: String,
    /// Wiki markup.
    pub description: String,
    pub type_name: String,
    pub subtask: bool,
    pub hierarchy_level: Option<i64>,
    pub status: String,
    /// `new` | `indeterminate` | `done` (Jira's status category keys).
    pub status_category: Option<String>,
    pub priority: Option<String>,
    pub assignee: Option<JiraUser>,
    pub reporter: Option<JiraUser>,
    pub labels: Vec<String>,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub resolved: Option<DateTime<Utc>>,
    pub due: Option<NaiveDate>,
    /// Parent or epic link key.
    pub parent_key: Option<String>,
    pub links: Vec<JiraLink>,
    pub comments: Vec<JiraComment>,
    pub changes: Vec<JiraChange>,
    /// `LexoRank`: sorts as a string.
    pub rank: Option<String>,
    pub story_points: Option<f64>,
}

/// Jira timestamps: `2024-05-23T14:47:28.599+0000` (REST), RFC 3339, or the
/// CSV default `23/May/24 2:47 PM` (read as UTC).
pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z") {
        return Some(t.with_timezone(&Utc));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    [
        "%d/%b/%y %I:%M %p",
        "%d/%b/%Y %I:%M %p",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
    ]
    .iter()
    .find_map(|f| chrono::NaiveDateTime::parse_from_str(s, f).ok())
    .map(|t| t.and_utc())
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .or_else(|| NaiveDate::parse_from_str(s, "%d/%b/%y").ok())
        .or_else(|| parse_time(s).map(|t| t.date_naive()))
}

fn number_of(key: &str) -> Option<i64> {
    key.rsplit_once('-')?.1.parse().ok().filter(|n| *n > 0)
}

/// Jira allows keys OxiDocket does not (`AB_C`, long keys): keep what fits.
fn sanitize_key(key: &str) -> String {
    let mut k: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .skip_while(char::is_ascii_digit)
        .take(10)
        .collect();
    while k.len() < 2 {
        k.push('X');
    }
    k
}

fn priority(name: Option<&str>) -> Priority {
    match name.map(str::to_lowercase).as_deref() {
        Some("highest" | "blocker") => Priority::Highest,
        Some("high" | "critical") => Priority::High,
        Some("low" | "minor") => Priority::Low,
        Some("lowest" | "trivial") => Priority::Lowest,
        _ => Priority::Medium,
    }
}

fn category(key: Option<&str>, name: &str) -> StatusCategory {
    match key {
        Some("new") => StatusCategory::Todo,
        Some("indeterminate") => StatusCategory::InProgress,
        Some("done") => StatusCategory::Done,
        _ => match name.to_lowercase().as_str() {
            "done" | "closed" | "resolved" | "complete" | "completed" | "won't do" => {
                StatusCategory::Done
            }
            "to do" | "todo" | "open" | "backlog" | "new" | "selected for development" => {
                StatusCategory::Todo
            }
            _ => StatusCategory::InProgress,
        },
    }
}

fn type_style(name: &str, level: i16) -> (&'static str, &'static str) {
    match (name.to_lowercase().as_str(), level) {
        (_, 1) | ("epic", _) => ("bolt", "#a855f7"),
        (_, -1) => ("subtask", "#64748b"),
        ("story", _) => ("bookmark", "#22c55e"),
        ("bug", _) => ("bug", "#ef4444"),
        ("task", _) => ("check-square", "#3b82f6"),
        _ => ("circle", "#0ea5e9"),
    }
}

fn link_kind(type_name: &str) -> LinkKind {
    match type_name.to_lowercase().as_str() {
        "blocks" | "blocker" => LinkKind::Blocks,
        "duplicate" | "duplicates" => LinkKind::Duplicates,
        _ => LinkKind::Relates,
    }
}

fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Builds users with unique, valid usernames, keyed by email or name.
#[derive(Default)]
struct People {
    users: Vec<UserRecord>,
    by_key: HashMap<String, Uuid>,
    names: HashSet<String>,
}

impl People {
    fn identity(u: &JiraUser) -> Option<String> {
        u.email
            .as_deref()
            .map(str::to_lowercase)
            .or_else(|| u.account.clone().map(|a| format!("account:{a}")))
            .or_else(|| u.display_name.clone().map(|n| format!("name:{n}")))
    }

    fn username_base(u: &JiraUser) -> String {
        let raw = u
            .email
            .as_deref()
            .and_then(|e| e.split('@').next())
            .or(u.display_name.as_deref())
            .or(u.account.as_deref().filter(|a| a.len() <= 40))
            .unwrap_or("user");
        let mut base: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c.to_ascii_lowercase()
                } else {
                    '.'
                }
            })
            .collect::<String>()
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .chars()
            .take(56)
            .collect();
        if base.len() < 2 {
            base = format!("user{base}");
        }
        base
    }

    fn get(&mut self, u: Option<&JiraUser>) -> Option<Uuid> {
        let u = u?;
        let key = Self::identity(u)?;
        if let Some(id) = self.by_key.get(&key) {
            return Some(*id);
        }
        let base = Self::username_base(u);
        let mut username = base.clone();
        let mut n = 2;
        while !self.names.insert(username.clone()) {
            username = format!("{base}{n}");
            n += 1;
        }
        let id = Uuid::now_v7();
        let display_name = u
            .display_name
            .clone()
            .filter(|d| !d.trim().is_empty())
            .map_or_else(|| username.clone(), |d| truncate(d.trim(), 100));
        self.users.push(UserRecord {
            id,
            username,
            display_name,
            email: u
                .email
                .clone()
                .filter(|e| crate::users::email_errors(e).is_empty()),
            avatar_url: None,
            auth_source: "local".to_owned(),
            external_id: None,
            account: None,
        });
        self.by_key.insert(key, id);
        Some(id)
    }
}

/// Convert parsed Jira issues (one project) into a dataset.
#[allow(clippy::too_many_lines)]
pub fn to_dataset(mut issues: Vec<JiraIssue>) -> Result<(Dataset, Vec<String>), FormatError> {
    let mut warnings = Vec::new();
    if issues.is_empty() {
        return Err(FormatError::new("the Jira export contains no issues"));
    }
    let keys: HashSet<&str> = issues.iter().map(|i| i.project_key.as_str()).collect();
    if keys.len() > 1 {
        return Err(FormatError::new(format!(
            "the Jira export holds several projects ({}); export one project at a time",
            keys.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    let jira_key = issues[0].project_key.clone();
    let key = sanitize_key(&jira_key);
    if key != jira_key {
        warnings.push(format!(
            "the Jira key {jira_key} is not a valid OxiDocket key; using {key}"
        ));
    }
    issues.retain(|i| {
        let ok = number_of(&i.key).is_some();
        if !ok {
            warnings.push(format!(
                "issue {} has no number in its key and was skipped",
                i.key
            ));
        }
        ok
    });
    issues.sort_by_key(|i| number_of(&i.key));

    let project_id = Uuid::now_v7();
    let mut ds = Dataset::default();
    let mut people = People::default();

    // Issue types and statuses in order of first appearance.
    let mut type_ids: BTreeMap<String, (Uuid, i16)> = BTreeMap::new();
    let mut status_ids: HashMap<String, Uuid> = HashMap::new();
    let created_min = issues
        .iter()
        .map(|i| i.created)
        .min()
        .unwrap_or_else(Utc::now);
    for i in &issues {
        if !type_ids.contains_key(&i.type_name) {
            let level: i16 = if i.subtask {
                -1
            } else {
                i16::from(i.hierarchy_level == Some(1) || i.type_name.eq_ignore_ascii_case("epic"))
            };
            let (icon, color) = type_style(&i.type_name, level);
            let id = Uuid::now_v7();
            type_ids.insert(i.type_name.clone(), (id, level));
            ds.issue_types.push(IssueTypeRecord {
                id,
                project_id,
                name: truncate(&i.type_name, 60),
                description: String::new(),
                icon: icon.to_owned(),
                color: color.to_owned(),
                level,
                position: i32::try_from(ds.issue_types.len()).unwrap_or(i32::MAX),
                created_at: created_min,
            });
        }
        if !status_ids.contains_key(&i.status) {
            let id = Uuid::now_v7();
            status_ids.insert(i.status.clone(), id);
            let cat = category(i.status_category.as_deref(), &i.status);
            ds.statuses.push(StatusRecord {
                id,
                project_id,
                name: truncate(&i.status, 40),
                category: cat,
                color: match cat {
                    StatusCategory::Todo => "#64748b",
                    StatusCategory::InProgress => "#3b82f6",
                    StatusCategory::Done => "#22c55e",
                }
                .to_owned(),
                position: 0,
                created_at: created_min,
            });
        }
    }
    // Board order: to do, in progress, done; first appearance within each.
    ds.statuses.sort_by_key(|s| match s.category {
        StatusCategory::Todo => 0,
        StatusCategory::InProgress => 1,
        StatusCategory::Done => 2,
    });
    for (pos, s) in (0..).zip(ds.statuses.iter_mut()) {
        s.position = pos;
    }
    let status_cat: HashMap<Uuid, StatusCategory> =
        ds.statuses.iter().map(|s| (s.id, s.category)).collect();

    // Ranks follow Jira's rank (LexoRank sorts as a string), then the number.
    let mut order: Vec<usize> = (0..issues.len()).collect();
    order.sort_by(|a, b| {
        let (x, y) = (&issues[*a], &issues[*b]);
        (x.rank.is_none(), &x.rank, number_of(&x.key)).cmp(&(
            y.rank.is_none(),
            &y.rank,
            number_of(&y.key),
        ))
    });
    let spread = rank::spread(issues.len());
    let mut ranks = vec![String::new(); issues.len()];
    for (r, idx) in spread.into_iter().zip(order) {
        ranks[idx] = r;
    }

    let ids: HashMap<String, Uuid> = issues
        .iter()
        .map(|i| (i.key.clone(), Uuid::now_v7()))
        .collect();
    let levels: HashMap<&str, i16> = issues
        .iter()
        .map(|i| (i.key.as_str(), type_ids[&i.type_name].1))
        .collect();
    let mut link_set = HashSet::new();
    for (idx, i) in issues.iter().enumerate() {
        let id = ids[&i.key];
        let status_id = status_ids[&i.status];
        let done = status_cat[&status_id] == StatusCategory::Done;
        let parent_id = i.parent_key.as_ref().and_then(|p| {
            let Some(pid) = ids.get(p) else {
                warnings.push(format!(
                    "{}: parent {p} is not in the export; dropped",
                    i.key
                ));
                return None;
            };
            if levels[p.as_str()] <= levels[i.key.as_str()] {
                warnings.push(format!(
                    "{}: parent {p} is not higher in the hierarchy; dropped",
                    i.key
                ));
                return None;
            }
            Some(*pid)
        });
        let mut labels: Vec<String> = Vec::new();
        for l in &i.labels {
            let l = l.trim();
            if !l.is_empty()
                && l.chars().count() <= 50
                && !l.contains([',', ' '])
                && !labels.iter().any(|x| x == l)
            {
                labels.push(l.to_owned());
            }
        }
        labels.truncate(30);
        let summary = truncate(i.summary.trim(), 255);
        ds.issues.push(IssueRecord {
            id,
            project_id,
            number: number_of(&i.key).unwrap_or_default(),
            type_id: type_ids[&i.type_name].0,
            status_id,
            summary: if summary.is_empty() {
                "(no summary)".to_owned()
            } else {
                summary
            },
            description: truncate(&wiki::to_markdown(&i.description), 100_000),
            priority: priority(i.priority.as_deref()),
            assignee_id: people.get(i.assignee.as_ref()),
            reporter_id: people.get(i.reporter.as_ref()),
            labels,
            due_date: i.due,
            estimate: i
                .story_points
                .filter(|p| p.is_finite() && (0.0..=100_000.0).contains(p)),
            parent_id,
            rank: ranks[idx].clone(),
            created_at: i.created,
            updated_at: i.updated.max(i.created),
            resolved_at: i.resolved.or(done.then_some(i.updated)),
        });
        for c in &i.comments {
            let body = truncate(wiki::to_markdown(&c.body).trim(), 50_000);
            if body.is_empty() {
                continue;
            }
            ds.comments.push(CommentRecord {
                id: Uuid::now_v7(),
                issue_id: id,
                author_id: people.get(c.author.as_ref()),
                body,
                created_at: c.created,
                updated_at: c.updated.max(c.created),
            });
        }
        for l in &i.links {
            let Some(other) = ids.get(&l.other_key) else {
                warnings.push(format!(
                    "{}: link to {} (outside the export) dropped",
                    i.key, l.other_key
                ));
                continue;
            };
            let kind = link_kind(&l.type_name);
            let (mut source, mut target) = if l.outward {
                (id, *other)
            } else {
                (*other, id)
            };
            if kind == LinkKind::Relates && source > target {
                std::mem::swap(&mut source, &mut target);
            }
            if source != target && link_set.insert((kind, source, target)) {
                ds.links.push(LinkRecord {
                    id: Uuid::now_v7(),
                    source_id: source,
                    target_id: target,
                    kind,
                    created_by: None,
                    created_at: i.created,
                });
            }
        }
        for ch in &i.changes {
            let value = |v: &Option<String>| -> Value {
                match (ch.field.as_str(), v) {
                    (_, None) => Value::Null,
                    ("priority", Some(p)) => json!(priority(Some(p))),
                    ("status", Some(s)) => json!({ "name": s }),
                    (_, Some(s)) => json!(s),
                }
            };
            ds.history.push(HistoryRecord {
                issue_id: id,
                actor_id: people.get(ch.author.as_ref()),
                at: ch.at,
                field: ch.field.clone(),
                old_value: Some(value(&ch.from)),
                new_value: Some(value(&ch.to)),
            });
        }
    }

    let issue_seq = ds.issues.iter().map(|i| i.number).max().unwrap_or(0);
    let name = issues
        .iter()
        .find_map(|i| i.project_name.clone())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| key.clone());
    ds.projects.push(ProjectRecord {
        id: project_id,
        key,
        name: truncate(name.trim(), 80),
        description: format!("Imported from Jira project {jira_key}."),
        lead_id: None,
        visibility: Visibility::Private,
        color: None,
        icon: None,
        is_archived: false,
        transitions_restricted: false,
        issue_seq,
        created_by: None,
        created_at: created_min,
        updated_at: issues
            .iter()
            .map(|i| i.updated)
            .max()
            .unwrap_or(created_min),
    });
    ds.members = people
        .users
        .iter()
        .map(|u| MemberRecord {
            project_id,
            user_id: u.id,
            role: ProjectRole::Member,
            added_at: created_min,
        })
        .collect();
    ds.users = people.users;
    Ok((ds, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_priorities_categories_and_keys() {
        assert_eq!(priority(Some("Blocker")), Priority::Highest);
        assert_eq!(priority(Some("Major")), Priority::Medium);
        assert_eq!(priority(None), Priority::Medium);
        assert_eq!(
            category(Some("indeterminate"), "Doing"),
            StatusCategory::InProgress
        );
        assert_eq!(category(None, "Closed"), StatusCategory::Done);
        assert_eq!(sanitize_key("AB_C"), "ABC");
        assert_eq!(sanitize_key("1x"), "XX");
        assert_eq!(number_of("ABC-12"), Some(12));
        assert_eq!(number_of("ABC"), None);
    }

    #[test]
    fn parses_jira_times() {
        let t = parse_time("2024-05-23T14:47:28.599+0200").unwrap();
        assert_eq!(t.to_rfc3339(), "2024-05-23T12:47:28.599+00:00");
        assert_eq!(
            parse_time("23/May/24 2:47 PM").unwrap().to_rfc3339(),
            "2024-05-23T14:47:00+00:00"
        );
        assert_eq!(parse_date("2024-06-01").unwrap().to_string(), "2024-06-01");
        assert!(parse_time("yesterday").is_none());
    }
}
