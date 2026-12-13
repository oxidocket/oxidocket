// SPDX-License-Identifier: MPL-2.0

//! Agile HTTP API: boards, card moves, sprints, backlog and reports.
//!
//! Roles: viewers read everything; members move and rank cards and manage
//! sprint scope; project admins configure boards, run the sprint lifecycle
//! and may override WIP limits.

mod boards;
mod reports;
mod sprints;

use utoipa_axum::router::OpenApiRouter;

use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(boards::router())
        .merge(sprints::router())
        .merge(reports::router())
}
