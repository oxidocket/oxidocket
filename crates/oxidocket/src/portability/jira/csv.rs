// SPDX-License-Identifier: MPL-2.0

//! Jira "Export Excel CSV (all fields)". Multi-valued fields repeat their
//! header (`Labels,Labels`, `Comment,Comment`), so columns are read by
//! position. Comments look like `23/May/24 2:47 PM;<account id>;<body>`.
//! The CSV carries no email addresses: people are identified by name.

use super::{Body, Ctx, JiraComment, JiraIssue, JiraLink, JiraUser};
use crate::portability::format::FormatError;

struct Columns(Vec<String>);

impl Columns {
    fn all<'r>(&self, row: &'r csv::StringRecord, name: &str) -> Vec<&'r str> {
        self.0
            .iter()
            .zip(row.iter())
            .filter(|(h, v)| h.eq_ignore_ascii_case(name) && !v.trim().is_empty())
            .map(|(_, v)| v.trim())
            .collect()
    }

    fn first<'r>(&self, row: &'r csv::StringRecord, names: &[&str]) -> Option<&'r str> {
        names
            .iter()
            .find_map(|n| self.all(row, n).into_iter().next())
    }

    /// `(link type, outward?, key)` from `Outward issue link (Blocks)` columns.
    fn links(&self, row: &csv::StringRecord) -> Vec<JiraLink> {
        self.0
            .iter()
            .zip(row.iter())
            .filter_map(|(h, v)| {
                let v = v.trim();
                if v.is_empty() {
                    return None;
                }
                let (outward, rest) = if let Some(r) = h.strip_prefix("Outward issue link (") {
                    (true, r)
                } else {
                    (false, h.strip_prefix("Inward issue link (")?)
                };
                Some(JiraLink {
                    type_name: rest.trim_end_matches(')').to_owned(),
                    outward,
                    other_key: v.to_owned(),
                })
            })
            .collect()
    }
}

fn person(name: Option<&str>, id: Option<&str>) -> Option<JiraUser> {
    if name.is_none() && id.is_none() {
        return None;
    }
    Some(JiraUser {
        email: None,
        display_name: name.map(str::to_owned),
        account: id.or(name).map(str::to_owned),
    })
}

#[allow(clippy::too_many_lines)] // one linear mapping, clearer in one place
pub fn parse(bytes: &[u8], ctx: &mut Ctx<'_>) -> Result<Vec<JiraIssue>, FormatError> {
    let bad = |e: csv::Error| FormatError::new(format!("the Jira CSV could not be read: {e}"));
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
    let cols = Columns(
        reader
            .headers()
            .map_err(bad)?
            .iter()
            .map(|h| h.trim().to_owned())
            .collect(),
    );
    if !cols.0.iter().any(|h| h == "Issue key") || !cols.0.iter().any(|h| h == "Summary") {
        return Err(FormatError::new(
            "this is not a Jira CSV export (expected \"Issue key\" and \"Summary\" columns)",
        ));
    }
    let mut rows = Vec::new();
    for record in reader.records() {
        rows.push(record.map_err(bad)?);
    }
    // Parents may be given by numeric issue id.
    let id_to_key: std::collections::HashMap<String, String> = rows
        .iter()
        .filter_map(|r| {
            Some((
                cols.first(r, &["Issue id"])?.to_owned(),
                cols.first(r, &["Issue key"])?.to_owned(),
            ))
        })
        .collect();

    let mut out = Vec::new();
    for r in &rows {
        let key = cols.first(r, &["Issue key"]).unwrap_or_default().to_owned();
        let created = ctx
            .time(&key, "Created", cols.first(r, &["Created"]))
            .ok_or_else(|| {
                FormatError::new(format!(
                    "{key}: missing or unreadable Created time {:?} (set date_format/locale)",
                    crate::portability::format::clip(
                        cols.first(r, &["Created"]).unwrap_or_default()
                    )
                ))
            })?;
        let updated = ctx
            .time(&key, "Updated", cols.first(r, &["Updated"]))
            .unwrap_or(created);
        let resolved = ctx.time(&key, "Resolved", cols.first(r, &["Resolved"]));
        let due = ctx.date(&key, "Due date", cols.first(r, &["Due date", "Due Date"]));
        let parent_key = cols
            .first(
                r,
                &[
                    "Parent key",
                    "Parent",
                    "Parent id",
                    "Custom field (Epic Link)",
                ],
            )
            .map(|p| id_to_key.get(p).cloned().unwrap_or_else(|| p.to_owned()));
        let mut comments = Vec::new();
        for c in cols.all(r, "Comment") {
            let mut parts = c.splitn(3, ';');
            let (Some(when), Some(who), Some(body)) = (parts.next(), parts.next(), parts.next())
            else {
                ctx.dropped(
                    &key,
                    &format!(
                        "a comment without the \"date;author;text\" layout: {:?}",
                        crate::portability::format::clip(c)
                    ),
                );
                continue;
            };
            let Some(at) = ctx.time(&key, "comment date", Some(when)) else {
                continue;
            };
            comments.push(JiraComment {
                author: person(None, Some(who)),
                body: Body::Wiki(body.to_owned()),
                created: at,
                updated: at,
            });
        }
        out.push(JiraIssue {
            project_key: cols
                .first(r, &["Project key"])
                .map(str::to_owned)
                .or_else(|| key.rsplit_once('-').map(|(p, _)| p.to_owned()))
                .unwrap_or_default(),
            project_name: cols.first(r, &["Project name"]).map(str::to_owned),
            summary: cols.first(r, &["Summary"]).unwrap_or_default().to_owned(),
            description: Body::Wiki(
                cols.first(r, &["Description"])
                    .unwrap_or_default()
                    .to_owned(),
            ),
            type_name: cols.first(r, &["Issue Type"]).unwrap_or("Task").to_owned(),
            subtask: cols.first(r, &["Issue Type"]).is_some_and(|t| {
                t.eq_ignore_ascii_case("sub-task") || t.eq_ignore_ascii_case("subtask")
            }),
            hierarchy_level: None,
            status: cols.first(r, &["Status"]).unwrap_or("To Do").to_owned(),
            status_category: cols.first(r, &["Status Category"]).map(|c| {
                match c.to_lowercase().as_str() {
                    "to do" => "new",
                    "in progress" => "indeterminate",
                    "done" => "done",
                    _ => "",
                }
                .to_owned()
            }),
            priority: cols.first(r, &["Priority"]).map(str::to_owned),
            assignee: person(
                cols.first(r, &["Assignee"]),
                cols.first(r, &["Assignee Id"]),
            ),
            reporter: person(
                cols.first(r, &["Reporter"]),
                cols.first(r, &["Reporter Id"]),
            ),
            labels: cols
                .all(r, "Labels")
                .into_iter()
                .map(str::to_owned)
                .collect(),
            created,
            updated,
            resolved,
            due,
            parent_key,
            links: cols.links(r),
            comments,
            changes: Vec::new(),
            rank: cols.first(r, &["Custom field (Rank)"]).map(str::to_owned),
            story_points: cols
                .first(
                    r,
                    &[
                        "Custom field (Story Points)",
                        "Custom field (Story point estimate)",
                    ],
                )
                .and_then(|p| p.parse().ok()),
            key,
        });
    }
    Ok(out)
}
