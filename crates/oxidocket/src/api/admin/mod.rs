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

/// OpenAPI modifier: every write operation can answer 503 in maintenance
/// mode (see `admin::maintenance`), except the exempt sign-in flows.
pub struct MaintenanceResponses;

impl utoipa::Modify for MaintenanceResponses {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::{
            ContentBuilder, Ref, ResponseBuilder, header::HeaderBuilder, schema::Type,
        };
        let response = ResponseBuilder::new()
            .description("Maintenance mode: only administrators can make changes; retry later")
            .content(
                "application/problem+json",
                ContentBuilder::new()
                    .schema(Some(Ref::from_schema_name("Problem")))
                    .build(),
            )
            .header(
                "Retry-After",
                HeaderBuilder::new()
                    .schema(Some(
                        utoipa::openapi::ObjectBuilder::new().schema_type(Type::Integer),
                    ))
                    .description(Some("Seconds until the expected end of maintenance"))
                    .build(),
            )
            .build();
        for (path, item) in &mut openapi.paths.paths {
            if crate::admin::maintenance::is_exempt(path) {
                continue;
            }
            for op in [
                &mut item.post,
                &mut item.put,
                &mut item.patch,
                &mut item.delete,
            ]
            .into_iter()
            .flatten()
            {
                op.responses
                    .responses
                    .entry("503".to_owned())
                    .or_insert_with(|| response.clone().into());
            }
        }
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
