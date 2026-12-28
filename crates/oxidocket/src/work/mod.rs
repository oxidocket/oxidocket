// SPDX-License-Identifier: MPL-2.0

//! Work tracking domain: projects, members, issue types, workflows, issues,
//! comments, links, watchers and history.
//!
//! These functions take a transaction and the acting user's id and never look
//! at HTTP, so other features (import/export, boards, automation) can reuse
//! them. Authorization is the caller's job (see [`access`]); the domain layer
//! enforces data invariants: validation, same-project references, hierarchy,
//! workflow transitions, history and realtime events.

pub mod access;
pub mod comments;
pub mod history;
pub mod hooks;
pub mod import;
pub mod issue_types;
pub mod issues;
pub mod links;
pub mod markdown_refs;
pub mod members;
pub mod projects;
pub mod rank;
pub mod statuses;
pub mod watchers;

use std::collections::BTreeMap;

use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    coord::events::{Event, Events},
    error::{ApiError, ApiResult},
};

/// `title` without characters that nobody sees and that make it read as
/// something else, or as the same as another; empty when nothing is left to
/// see. The joiners stay: some languages and emoji need them. The UI has the
/// same rule (`cleanTitle` in ui/src/lib/text.js); tests/fixtures/titles.json
/// holds the vectors for both.
fn clean_title(title: &str) -> String {
    let mut shown = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(c) = rest.chars().next() {
        let flag = FLAGS.iter().find(|flag| rest.starts_with(**flag));
        let (now, later) = rest.split_at(flag.map_or(c.len_utf8(), |flag| flag.len()));
        if flag.is_some() || !is_hidden(c) {
            shown.push_str(now);
        }
        rest = later;
    }
    if shown.chars().all(is_blank) {
        return String::new();
    }
    shown.trim().to_owned()
}

/// England, Scotland and Wales: a black flag, and tags that say which. Only
/// these: other tags could hide any text.
pub(crate) const FLAGS: [&str; 3] = [
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}",
];

/// Soft hyphens, zero-width spaces, directional controls, byte order marks and tags.
const fn is_hidden(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// Spaces, and letters and marks that look like one or like nothing.
fn is_blank(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '\u{34F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
            | '\u{200C}' | '\u{200D}' | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FFA0}' | '\u{E0100}'..='\u{E01EF}')
}

/// Collects field validation errors and turns them into a 422.
#[derive(Debug, Default)]
pub struct FieldErrors(BTreeMap<String, Vec<String>>);

impl FieldErrors {
    pub fn add(&mut self, field: &str, message: impl Into<String>) {
        self.0
            .entry(field.to_owned())
            .or_default()
            .push(message.into());
    }

    /// Reject NUL characters, which Postgres text cannot store.
    pub fn no_nul(&mut self, field: &str, value: &str) {
        if value.contains('\0') {
            self.add(field, "must not contain NUL characters");
        }
    }

    /// Validate a trimmed, length-bounded text field; returns the trimmed value.
    pub fn text(&mut self, field: &str, value: &str, min: usize, max: usize) -> String {
        self.no_nul(field, value);
        let v = value.trim();
        let len = v.chars().count();
        if len < min {
            self.add(
                field,
                if min == 1 {
                    "is required".to_owned()
                } else {
                    format!("must be at least {min} characters")
                },
            );
        } else if len > max {
            self.add(field, format!("must be at most {max} characters"));
        }
        v.to_owned()
    }

    /// A title (of an issue or a page): one that a reader can see, without
    /// hidden characters. See [`clean_title`].
    pub fn title(&mut self, field: &str, value: &str, max: usize) -> String {
        self.text(field, &clean_title(value), 1, max)
    }

    /// `#rrggbb` colours.
    pub fn color(&mut self, field: &str, value: &str) {
        let ok = value.len() == 7
            && value.starts_with('#')
            && value[1..].chars().all(|c| c.is_ascii_hexdigit());
        if !ok {
            self.add(field, "must be a hex colour like #22c55e");
        }
    }

    /// Icon names: lowercase letters, digits and dashes.
    pub fn icon(&mut self, field: &str, value: &str) {
        let ok = (1..=40).contains(&value.len())
            && value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !ok {
            self.add(field, "must be 1-40 lowercase letters, digits or dashes");
        }
    }

    pub fn contains(&self, field: &str) -> bool {
        self.0.contains_key(field)
    }

    pub fn finish(self) -> ApiResult<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.0))
        }
    }
}

/// Whether `id` is an existing, active user (leads, members, assignees).
pub async fn is_active_user(conn: &mut PgConnection, id: Uuid) -> ApiResult<bool> {
    let active: Option<bool> = sqlx::query_scalar("SELECT is_active FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(active.unwrap_or(false))
}

pub fn project_topic(project_id: Uuid) -> String {
    format!("project:{project_id}")
}

pub fn issue_topic(issue_id: Uuid) -> String {
    format!("issue:{issue_id}")
}

/// Publish a project-scoped event (delivered on commit).
pub async fn publish_project(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    kind: &str,
    data: Value,
) -> ApiResult<()> {
    events
        .publish(
            &mut *conn,
            &Event::new(project_topic(project_id), kind, data),
        )
        .await?;
    Ok(())
}

/// Publish an issue event on both the issue's and its project's topics.
pub async fn publish_issue(
    conn: &mut PgConnection,
    events: &Events,
    project_id: Uuid,
    issue_id: Uuid,
    kind: &str,
    data: Value,
) -> ApiResult<()> {
    publish_item(conn, events, issue_topic(issue_id), project_id, kind, data).await
}

/// Publish an event about something in a project on both its own and the
/// project's topics, as one change with one `id` (clients following both see
/// it once).
pub async fn publish_item(
    conn: &mut PgConnection,
    events: &Events,
    topic: String,
    project_id: Uuid,
    kind: &str,
    data: Value,
) -> ApiResult<()> {
    let event = Event::new(topic, kind, data);
    events.publish(&mut *conn, &event).await?;
    events
        .publish(&mut *conn, &event.on_topic(project_topic(project_id)))
        .await?;
    Ok(())
}

/// Take the per-project write lock. Serialises key allocation, ranking,
/// hierarchy changes, members and last-admin checks within one project. Before
/// anything else of the project; the order is in docs/ARCHITECTURE.md (Database).
pub async fn lock_project(conn: &mut PgConnection, project_id: Uuid) -> ApiResult<()> {
    sqlx::query("SELECT 1 FROM projects WHERE id = $1 FOR NO KEY UPDATE")
        .bind(project_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{FieldErrors, clean_title};

    /// The vectors that the UI tests, too (ui/src/lib/text.test.js).
    #[test]
    fn titles() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/titles.json")).unwrap();
        for case in cases {
            let title = case["title"].as_str().unwrap();
            assert_eq!(clean_title(title), case["clean"], "{title:?}");
        }
    }

    #[test]
    fn a_title_that_nobody_can_see_is_none() {
        let mut errors = FieldErrors::default();
        assert_eq!(errors.title("title", " a\u{200B}b ", 2), "ab");
        assert!(errors.0.is_empty());
        errors.title("title", "\u{2800}\u{200E}", 5);
        assert_eq!(errors.0["title"], ["is required"]);
    }
}
