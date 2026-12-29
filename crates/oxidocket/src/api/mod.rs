// SPDX-License-Identifier: MPL-2.0

//! The public HTTP API. **Every** feature is reachable here; the web UI uses
//! nothing else. All `/api/v1` routes are registered with `utoipa_axum::routes!`,
//! which puts them in the OpenAPI document automatically (served at
//! `/api/v1/openapi.json`, browsable at `/api/docs`).
//!
//! Adding a feature: create `api/<feature>.rs` (or a directory) exposing
//! `pub fn router() -> OpenApiRouter<AppState>`, then add ONE `.merge(...)`
//! line in [`v1`].

pub mod admin;
pub mod agile;
pub mod attachments;
pub mod auth;
pub mod body;
pub mod comments;
pub mod conditional;
pub mod events;
pub mod issue_types;
pub mod issues;
pub mod jobs;
pub mod links;
pub mod me;
pub mod meta;
pub mod notifications;
pub mod pages;
pub mod pagination;
pub mod portability;
pub mod projects;
pub mod public;
pub mod search;
pub(crate) mod secrets;
pub mod serde_util;
pub mod spaces;
pub mod sso;
pub mod text_links;
pub mod users;
pub mod workflows;

use utoipa::{
    Modify, OpenApi,
    openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme},
};
use utoipa_axum::router::OpenApiRouter;

use crate::{error::Problem, state::AppState};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "OxiDocket API",
        description = "Everything OxiDocket can do, over HTTP. Authenticate with a personal access token (`Authorization: Bearer odk_...`) or a browser session cookie. Administrator operations (`x-oxidocket-admin`) also accept the operator's master admin API key, except those that need a user account (403). AI agents can use the MCP endpoint at `/mcp` (see docs/mcp.md).",
        license(name = "MPL-2.0"),
    ),
    modifiers(&Security),
    components(schemas(Problem)),
    security(("token" = []), ("session" = [])),
)]
pub struct ApiDoc;

struct Security;

impl Modify for Security {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("odk_...")
                    .build(),
            ),
        );
        components.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(
                crate::auth::SESSION_COOKIE,
            ))),
        );
    }
}

/// Version 1 of the API. One `.merge` per feature module.
fn v1() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(meta::router())
        .merge(jobs::router())
        .merge(admin::router())
        .merge(agile::router())
        .merge(attachments::router())
        .merge(auth::router())
        .merge(comments::router())
        .merge(events::router())
        .merge(issue_types::router())
        .merge(issues::router())
        .merge(links::router())
        .merge(me::router())
        .merge(notifications::router())
        .merge(text_links::router())
        .merge(pages::router())
        .merge(portability::router())
        .merge(projects::router())
        .merge(public::router())
        .merge(search::router())
        .merge(spaces::router())
        .merge(sso::router())
        .merge(users::router())
        .merge(workflows::router())
    // FEATURE ROUTERS (keep one per line, alphabetical, to minimise merge conflicts)
}

pub fn router() -> OpenApiRouter<AppState> {
    let mut router = OpenApiRouter::with_openapi(ApiDoc::openapi()).nest("/api/v1", v1());
    // Needs the finished paths, so it runs after routing, not as a derive modifier.
    Modify::modify(&admin::MaintenanceResponses, router.get_openapi_mut());
    router
}

/// The full OpenAPI document (also used by `oxidocket openapi`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    router().split_for_parts().1
}
