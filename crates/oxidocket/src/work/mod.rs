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
