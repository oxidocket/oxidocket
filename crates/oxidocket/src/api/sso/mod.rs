// SPDX-License-Identifier: MPL-2.0

//! Single sign-on HTTP API.
//!
//! * `admin`: `/admin/auth-providers` CRUD + connectivity test, and
//!   `/admin/auth-settings` (local login switch). Administrators only.
//! * `identities`: link/unlink a user's external identity (administrators).
//! * `login`: the public login flows (`/auth/providers`, LDAP, OIDC, SAML),
//!   all ending in `api::auth::finish_login`.
//!
//! The protocol work lives in [`crate::sso`].

mod admin;
mod confirm;
mod identities;
mod login;

use utoipa_axum::router::OpenApiRouter;

use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(admin::router())
        .merge(identities::router())
        .merge(login::router())
}
