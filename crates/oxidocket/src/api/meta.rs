// SPDX-License-Identifier: MPL-2.0

//! Server metadata: version and capabilities, for clients and the UI.

use axum::{Json, extract::State};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::state::AppState;

#[derive(Serialize, ToSchema)]
pub struct Meta {
    pub name: &'static str,
    pub version: &'static str,
    pub api_version: &'static str,
    /// Base URL of this release's documentation (`OXIDOCKET_DOCS_URL`), ending
    /// in `/`. Join relative doc paths such as a health check's `docs`
    /// (`operations.md#upgrading`) onto it. `null`: no documentation links.
    pub docs_url: Option<String>,
}

/// Server name, version and documentation base URL. Public.
#[utoipa::path(
    get, path = "/meta", tag = "meta", operation_id = "getMeta",
    security(()),
    responses((status = 200, body = Meta))
)]
async fn get_meta(State(state): State<AppState>) -> Json<Meta> {
    Json(Meta {
        name: "OxiDocket",
        version: env!("CARGO_PKG_VERSION"),
        api_version: "v1",
        docs_url: state.config.docs_url.clone(),
    })
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_meta))
}
