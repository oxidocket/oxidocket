// SPDX-License-Identifier: MPL-2.0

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
mod audit_text;
mod jobs;
mod pi;
mod sessions;
mod settings;
mod system;

use serde_json::Value;
use utoipa_axum::router::OpenApiRouter;

pub use super::pagination::CountedPage;
use crate::{auth::AdminUser, state::AppState};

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
/// mode (see `admin::maintenance`), except the exempt sign-on flows.
pub struct MaintenanceResponses;

impl utoipa::Modify for MaintenanceResponses {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use axum::http::Method;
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
            for (method, op) in [
                (Method::POST, &mut item.post),
                (Method::PUT, &mut item.put),
                (Method::PATCH, &mut item.patch),
                (Method::DELETE, &mut item.delete),
            ] {
                let Some(op) = op else { continue };
                if crate::admin::maintenance::is_exempt(&method, path) {
                    continue;
                }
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
        .merge(pi::router())
}
