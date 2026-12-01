//! Administration API (`/admin/*`, administrators only) plus the public
//! `GET /instance` branding endpoint.
//!
//! Conventions shared by the admin consoles, so the UI can treat every list
//! the same way:
//! * Lists take `?limit&cursor` and return `{items, next_cursor, total}`;
//!   `total` counts every row matching the filters (omitted only for the
//!   audit log, which can be very large).
//! * Ordering is newest first with a unique tiebreaker, so pages are stable.
//! * Anything an administrator may need to act on carries a human `hint`.
//! * Every change is audited in the same transaction.

mod audit;
mod jobs;
mod sessions;
mod settings;
mod system;

use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;

use super::pagination::Page;
use crate::{auth::AdminUser, state::AppState};

/// A page of results plus the number of rows matching the filters.
#[derive(Debug, Serialize, ToSchema)]
pub struct CountedPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    /// Rows matching the filters across all pages.
    pub total: i64,
}

impl<T> CountedPage<T> {
    fn new(page: Page<T>, total: i64) -> Self {
        Self {
            items: page.items,
            next_cursor: page.next_cursor,
            total,
        }
    }
}

/// An audit entry for an administrator's action.
fn admin_entry<'a>(
    admin: &AdminUser,
    action: &'a str,
    target_type: &'a str,
    target_id: &impl ToString,
    data: Value,
) -> crate::audit::Entry<'a> {
    crate::audit::Entry {
        actor_id: Some(admin.id),
        action,
        target_type,
        target_id: target_id.to_string(),
        project_id: None,
        data,
    }
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(settings::router())
        .merge(audit::router())
        .merge(jobs::router())
        .merge(system::router())
        .merge(sessions::router())
}
