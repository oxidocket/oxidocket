//! Server metadata: version and capabilities, for clients and the UI.

use axum::Json;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::state::AppState;

#[derive(Serialize, ToSchema)]
pub struct Meta {
    pub name: &'static str,
    pub version: &'static str,
    pub api_version: &'static str,
}

/// Server name and version. Public.
#[utoipa::path(
    get, path = "/meta", tag = "meta", operation_id = "getMeta",
    security(()),
    responses((status = 200, body = Meta))
)]
async fn get_meta() -> Json<Meta> {
    Json(Meta {
        name: "OxiDocket",
        version: env!("CARGO_PKG_VERSION"),
        api_version: "v1",
    })
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_meta))
}
