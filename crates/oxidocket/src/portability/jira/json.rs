//! Jira REST API search responses (API v2: wiki markup bodies).

use serde_json::Value;

use super::{JiraChange, JiraComment, JiraIssue, JiraLink, JiraUser, parse_date, parse_time};
use crate::portability::format::FormatError;

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned).filter(|x| !x.is_empty())
}

fn user(v: &Value) -> Option<JiraUser> {
    if !v.is_object() {
        return None;
    }
    let u = JiraUser {
        email: s(&v["emailAddress"]),
        display_name: s(&v["displayName"]),
        account: s(&v["accountId"])
            .or_else(|| s(&v["name"]))
            .or_else(|| s(&v["key"])),
    };
    (u.email.is_some() || u.display_name.is_some() || u.account.is_some()).then_some(u)
}

/// The custom field id whose display name (from `names`) is one of `wanted`.
fn field_named<'a>(names: &'a Value, wanted: &[&str]) -> Option<&'a str> {
    names
        .as_object()?
        .iter()
        .find(|(_, n)| {
            n.as_str()
                .is_some_and(|n| wanted.iter().any(|w| n.eq_ignore_ascii_case(w)))
        })
        .map(|(id, _)| id.as_str())
}

/// Accept one search page, an array of pages, or a bare array of issues.
fn pages(root: &Value) -> Vec<&Value> {
    match root {
        Value::Array(items) if items.iter().all(|i| i.get("issues").is_some()) => {
            items.iter().collect()
        }
        _ => vec![root],
    }
}

pub fn parse(bytes: &[u8]) -> Result<Vec<JiraIssue>, FormatError> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|e| FormatError::new(format!("the Jira export is not valid JSON: {e}")))?;
    let mut out = Vec::new();
    for page in pages(&root) {
        let names = &page["names"];
        let issues = match page {
            Value::Array(items) => items.as_slice(),
            _ => page["issues"]
                .as_array()
                .map(Vec::as_slice)
                .ok_or_else(|| {
                    FormatError::new(
                        "the Jira export has no \"issues\" array (expected a REST search response)",
                    )
                })?,
        };
        for raw in issues {
            out.push(issue(raw, names)?);
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_lines)] // one linear mapping, clearer in one place
fn issue(raw: &Value, names: &Value) -> Result<JiraIssue, FormatError> {
    let key = s(&raw["key"]).ok_or_else(|| FormatError::new("a Jira issue has no key"))?;
    let f = &raw["fields"];
    let time = |v: &Value, what: &str| -> Result<_, FormatError> {
        s(v).and_then(|t| parse_time(&t))
            .ok_or_else(|| FormatError::new(format!("{key}: missing or unreadable {what} time")))
    };
    let created = time(&f["created"], "created")?;
    let updated = s(&f["updated"])
        .and_then(|t| parse_time(&t))
        .unwrap_or(created);
    let custom = |wanted: &[&str]| field_named(names, wanted).map(|id| &f[id]);

    let parent_key = s(&f["parent"]["key"])
        .or_else(|| custom(&["Epic Link"]).and_then(s))
        .or_else(|| f["customfield_10014"].as_str().map(str::to_owned));
    let links = f["issuelinks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let type_name = s(&l["type"]["name"]).unwrap_or_else(|| "Relates".into());
            if let Some(k) = s(&l["outwardIssue"]["key"]) {
                Some(JiraLink {
                    type_name,
                    outward: true,
                    other_key: k,
                })
            } else {
                s(&l["inwardIssue"]["key"]).map(|k| JiraLink {
                    type_name,
                    outward: false,
                    other_key: k,
                })
            }
        })
        .collect();
    let comments = f["comment"]["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let created = s(&c["created"]).and_then(|t| parse_time(&t))?;
            Some(JiraComment {
                author: user(&c["author"]),
                body: s(&c["body"]).unwrap_or_default(),
                created,
                updated: s(&c["updated"])
                    .and_then(|t| parse_time(&t))
                    .unwrap_or(created),
            })
        })
        .collect();
    let changes = raw["changelog"]["histories"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|h| {
            let at = s(&h["created"]).and_then(|t| parse_time(&t));
            let author = user(&h["author"]);
            h["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |item| {
                    let field = s(&item["field"])?.to_lowercase();
                    if !matches!(field.as_str(), "status" | "priority" | "summary") {
                        return None;
                    }
                    Some(JiraChange {
                        author: author.clone(),
                        at: at?,
                        field,
                        from: s(&item["fromString"]),
                        to: s(&item["toString"]),
                    })
                })
        })
        .collect();

    Ok(JiraIssue {
        project_key: s(&f["project"]["key"])
            .or_else(|| key.rsplit_once('-').map(|(p, _)| p.to_owned()))
            .unwrap_or_default(),
        project_name: s(&f["project"]["name"]),
        summary: s(&f["summary"]).unwrap_or_default(),
        description: s(&f["description"]).unwrap_or_default(),
        type_name: s(&f["issuetype"]["name"]).unwrap_or_else(|| "Task".into()),
        subtask: f["issuetype"]["subtask"].as_bool().unwrap_or(false),
        hierarchy_level: f["issuetype"]["hierarchyLevel"].as_i64(),
        status: s(&f["status"]["name"]).unwrap_or_else(|| "To Do".into()),
        status_category: s(&f["status"]["statusCategory"]["key"]),
        priority: s(&f["priority"]["name"]),
        assignee: user(&f["assignee"]),
        reporter: user(&f["reporter"]).or_else(|| user(&f["creator"])),
        labels: f["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(s)
            .collect(),
        created,
        updated,
        resolved: s(&f["resolutiondate"]).and_then(|t| parse_time(&t)),
        due: s(&f["duedate"]).and_then(|d| parse_date(&d)),
        parent_key,
        links,
        comments,
        changes,
        rank: custom(&["Rank"]).and_then(s),
        story_points: custom(&["Story Points", "Story point estimate"]).and_then(Value::as_f64),
        key,
    })
}
