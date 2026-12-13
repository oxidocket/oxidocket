// SPDX-License-Identifier: MPL-2.0

//! Jira REST API search responses (API v2 wiki markup or v3 ADF bodies).

use serde_json::Value;

use super::{Body, Ctx, JiraChange, JiraComment, JiraIssue, JiraLink, JiraUser, adf};
use crate::portability::format::{FormatError, clip};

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

/// A rich-text field: wiki markup (v2) or an ADF document (v3).
fn body(v: &Value) -> Body {
    if adf::is_adf(v) {
        Body::Adf(v.clone())
    } else {
        Body::Wiki(s(v).unwrap_or_default())
    }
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

pub fn parse(bytes: &[u8], ctx: &mut Ctx<'_>) -> Result<Vec<JiraIssue>, FormatError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|e| {
        FormatError::new(format!(
            "the Jira export is not valid JSON: {}",
            clip(&e.to_string())
        ))
    })?;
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
            out.push(issue(raw, names, ctx)?);
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_lines)] // one field after another
fn issue(raw: &Value, names: &Value, ctx: &mut Ctx<'_>) -> Result<JiraIssue, FormatError> {
    let key = s(&raw["key"]).ok_or_else(|| FormatError::new("a Jira issue has no key"))?;
    let f = &raw["fields"];
    let created = ctx
        .time(&key, "created", f["created"].as_str())
        .ok_or_else(|| {
            FormatError::new(format!(
                "{key}: missing or unreadable created time {:?} (set date_format/locale)",
                clip(f["created"].as_str().unwrap_or_default())
            ))
        })?;
    let updated = ctx
        .time(&key, "updated", f["updated"].as_str())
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
    let mut comments = Vec::new();
    for c in f["comment"]["comments"].as_array().into_iter().flatten() {
        let Some(created) = ctx.time(&key, "comment created", c["created"].as_str()) else {
            if c["created"].as_str().is_none() {
                ctx.dropped(&key, "a comment without a date");
            }
            continue;
        };
        comments.push(JiraComment {
            author: user(&c["author"]),
            body: body(&c["body"]),
            created,
            updated: ctx
                .time(&key, "comment updated", c["updated"].as_str())
                .unwrap_or(created),
        });
    }
    let mut changes = Vec::new();
    for h in raw["changelog"]["histories"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let author = user(&h["author"]);
        let at = ctx.time(&key, "history entry", h["created"].as_str());
        for item in h["items"].as_array().into_iter().flatten() {
            let Some(field) = s(&item["field"]).map(|f| f.to_lowercase()) else {
                continue;
            };
            if !matches!(field.as_str(), "status" | "priority" | "summary") {
                continue;
            }
            let Some(at) = at else { continue };
            changes.push(JiraChange {
                author: author.clone(),
                at,
                field,
                from: s(&item["fromString"]),
                to: s(&item["toString"]),
            });
        }
    }
    let due = ctx.date(&key, "due date", f["duedate"].as_str());
    let resolved = ctx.time(&key, "resolution date", f["resolutiondate"].as_str());

    Ok(JiraIssue {
        project_key: s(&f["project"]["key"])
            .or_else(|| key.rsplit_once('-').map(|(p, _)| p.to_owned()))
            .unwrap_or_default(),
        project_name: s(&f["project"]["name"]),
        summary: s(&f["summary"]).unwrap_or_default(),
        description: body(&f["description"]),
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
        resolved,
        due,
        parent_key,
        links,
        comments,
        changes,
        rank: custom(&["Rank"]).and_then(s),
        story_points: custom(&["Story Points", "Story point estimate"]).and_then(Value::as_f64),
        key,
    })
}
