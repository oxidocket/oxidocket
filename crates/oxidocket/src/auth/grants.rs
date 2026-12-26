// SPDX-License-Identifier: MPL-2.0

//! MCP grants: what an API key may do on the `/mcp` endpoint.
//!
//! A grant is stored on the key (`api_tokens.mcp_grants`) and is independent
//! of the REST scopes: grants open nothing on REST, scopes open nothing on
//! MCP. [`Grant::SpacesInclude`] opens nothing by itself: it is how far the whole
//! key reaches, on both (see `super::Reach`). A grant is only ever *half* of the
//! permission: the key's owner must also hold the right in the project, every
//! time (see `crate::mcp`).
//!
//! MCP tools reach the data through the ordinary REST handlers, dispatched
//! in-process, so there is one authorization path. Such a request carries an
//! [`McpGrant`] extension. It can only be created inside this crate, and the
//! normal `authenticate` honours it only for the exact (method, route) pairs
//! in [`ROUTES`] that the grant covers, after re-validating the bearer token.

use axum::http::Method;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// The scope stored on a key that has MCP grants and no REST scopes. It is
/// not a scope a client can request. A key whose scopes are only this one is
/// refused on every REST route, safe methods included.
pub const MCP_ONLY_SCOPE: &str = "mcp";

/// Whether a key's stored scopes mean "this key is for `/mcp` only".
pub fn is_mcp_only(scopes: &[String]) -> bool {
    !scopes.is_empty() && scopes.iter().all(|s| s == MCP_ONLY_SCOPE)
}

/// One operation of the closed enum a key can be granted on `/mcp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub enum Grant {
    /// Search issues (OQL or text).
    #[serde(rename = "issues.search")]
    IssuesSearch,
    /// Read an issue and its comments.
    #[serde(rename = "issues.read")]
    IssuesRead,
    /// Create issues.
    #[serde(rename = "issues.create")]
    IssuesCreate,
    /// Edit issues, move them through the workflow and comment on them.
    #[serde(rename = "issues.update")]
    IssuesUpdate,
    /// Delete issues.
    #[serde(rename = "issues.delete")]
    IssuesDelete,
    /// Find users by name or email (fragments of an email: administrators only).
    #[serde(rename = "users.find")]
    UsersFind,
    /// Search pages.
    #[serde(rename = "pages.search")]
    PagesSearch,
    /// List and read pages.
    #[serde(rename = "pages.read")]
    PagesRead,
    /// Create pages.
    #[serde(rename = "pages.create")]
    PagesCreate,
    /// Edit pages and move them within their project.
    #[serde(rename = "pages.update")]
    PagesUpdate,
    /// Move pages to the trash.
    #[serde(rename = "pages.delete")]
    PagesDelete,
    /// No tool of its own: all that the key may do, on REST as well, also covers
    /// personal spaces. Without it, a key does not learn that they exist.
    #[serde(rename = "spaces.include")]
    SpacesInclude,
}

impl Grant {
    pub const ALL: [Self; 12] = [
        Self::IssuesSearch,
        Self::IssuesRead,
        Self::IssuesCreate,
        Self::IssuesUpdate,
        Self::IssuesDelete,
        Self::UsersFind,
        Self::PagesSearch,
        Self::PagesRead,
        Self::PagesCreate,
        Self::PagesUpdate,
        Self::PagesDelete,
        Self::SpacesInclude,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IssuesSearch => "issues.search",
            Self::IssuesRead => "issues.read",
            Self::IssuesCreate => "issues.create",
            Self::IssuesUpdate => "issues.update",
            Self::IssuesDelete => "issues.delete",
            Self::UsersFind => "users.find",
            Self::PagesSearch => "pages.search",
            Self::PagesRead => "pages.read",
            Self::PagesCreate => "pages.create",
            Self::PagesUpdate => "pages.update",
            Self::PagesDelete => "pages.delete",
            Self::SpacesInclude => "spaces.include",
        }
    }

    /// Opens a tool for pages, which [`Self::SpacesInclude`] can widen.
    pub const fn is_for_pages(self) -> bool {
        matches!(
            self,
            Self::PagesSearch
                | Self::PagesRead
                | Self::PagesCreate
                | Self::PagesUpdate
                | Self::PagesDelete
        )
    }

    /// Works only along with [`Self::PagesRead`]: what a change returns shows the
    /// page, and nobody should delete what they cannot read.
    pub const fn needs_reading(self) -> bool {
        matches!(self, Self::PagesUpdate | Self::PagesDelete)
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.as_str() == s)
    }
}

/// A REST route a grant may reach, in-process. `template` is the full
/// matched route template, exactly as axum reports it.
pub struct Route {
    pub method: Method,
    pub template: &'static str,
    pub grants: &'static [Grant],
}

use Grant::{
    IssuesCreate, IssuesDelete, IssuesRead, IssuesSearch, IssuesUpdate, PagesCreate, PagesDelete,
    PagesRead, PagesSearch, PagesUpdate,
};

/// The GET form of the search: a read, so it keeps working in maintenance mode.
pub const SEARCH_ISSUES: Route = Route {
    method: Method::GET,
    template: "/api/v1/search/issues",
    grants: &[IssuesSearch],
};
/// Also under `issues.update`: an update returns the whole issue, and
/// resolving a status name needs the issue's project.
pub const GET_ISSUE: Route = Route {
    method: Method::GET,
    template: "/api/v1/issues/{issue_key}",
    grants: &[IssuesRead, IssuesUpdate],
};
pub const LIST_COMMENTS: Route = Route {
    method: Method::GET,
    template: "/api/v1/issues/{issue_key}/comments",
    grants: &[IssuesRead],
};
pub const CREATE_ISSUE: Route = Route {
    method: Method::POST,
    template: "/api/v1/projects/{key}/issues",
    grants: &[IssuesCreate],
};
/// Name lookups for the type and status of an issue being created or changed.
pub const LIST_ISSUE_TYPES: Route = Route {
    method: Method::GET,
    template: "/api/v1/projects/{key}/issue-types",
    grants: &[IssuesCreate, IssuesUpdate],
};
pub const LIST_STATUSES: Route = Route {
    method: Method::GET,
    template: "/api/v1/projects/{key}/statuses",
    grants: &[IssuesCreate, IssuesUpdate],
};
pub const UPDATE_ISSUE: Route = Route {
    method: Method::PATCH,
    template: "/api/v1/issues/{issue_key}",
    grants: &[IssuesUpdate],
};
pub const CREATE_COMMENT: Route = Route {
    method: Method::POST,
    template: "/api/v1/issues/{issue_key}/comments",
    grants: &[IssuesUpdate],
};
pub const DELETE_ISSUE: Route = Route {
    method: Method::DELETE,
    template: "/api/v1/issues/{issue_key}",
    grants: &[IssuesDelete],
};

/// Pages only. The quick search and the lists of links (backlinks, references)
/// show tickets as well, so no grant reaches them.
pub const SEARCH_PAGES: Route = Route {
    method: Method::GET,
    template: "/api/v1/search/pages",
    grants: &[PagesSearch],
};
pub const LIST_TOP_PAGES: Route = Route {
    method: Method::GET,
    template: "/api/v1/projects/{key}/pages/top",
    grants: &[PagesRead],
};
pub const LIST_CHILD_PAGES: Route = Route {
    method: Method::GET,
    template: "/api/v1/pages/{page}/children",
    grants: &[PagesRead],
};
pub const GET_PAGE: Route = Route {
    method: Method::GET,
    template: "/api/v1/pages/{page}",
    grants: &[PagesRead],
};
pub const RESOLVE_PAGE: Route = Route {
    method: Method::GET,
    template: "/api/v1/pages/resolve",
    grants: &[PagesRead],
};
pub const CREATE_PAGE: Route = Route {
    method: Method::POST,
    template: "/api/v1/projects/{key}/pages",
    grants: &[PagesCreate],
};
pub const UPDATE_PAGE: Route = Route {
    method: Method::PATCH,
    template: "/api/v1/pages/{page}",
    grants: &[PagesUpdate],
};
/// Within its project: the handler refuses another one to a tool.
pub const MOVE_PAGE: Route = Route {
    method: Method::POST,
    template: "/api/v1/pages/{page}/move",
    grants: &[PagesUpdate],
};
/// To the trash: the handler refuses to delete for good to a tool.
pub const DELETE_PAGE: Route = Route {
    method: Method::DELETE,
    template: "/api/v1/pages/{page}",
    grants: &[PagesDelete],
};

/// Every route any grant may reach. Nothing else is reachable with a grant.
pub const ROUTES: [&Route; 18] = [
    &SEARCH_ISSUES,
    &GET_ISSUE,
    &LIST_COMMENTS,
    &CREATE_ISSUE,
    &LIST_ISSUE_TYPES,
    &LIST_STATUSES,
    &UPDATE_ISSUE,
    &CREATE_COMMENT,
    &DELETE_ISSUE,
    &SEARCH_PAGES,
    &LIST_TOP_PAGES,
    &LIST_CHILD_PAGES,
    &GET_PAGE,
    &RESOLVE_PAGE,
    &CREATE_PAGE,
    &UPDATE_PAGE,
    &MOVE_PAGE,
    &DELETE_PAGE,
];

impl Grant {
    /// Does this grant cover `method` on the matched route `template`?
    pub fn permits(self, method: &Method, template: &str) -> bool {
        ROUTES
            .iter()
            .any(|r| r.method == *method && r.template == template && r.grants.contains(&self))
    }
}

/// Request extension on an in-process MCP request: "the bearer token with
/// this id was granted `grant`". It is **not** trusted by itself: `authenticate`
/// re-validates the token, checks that it still holds the grant and that the
/// route is one the grant covers. The fields are private and the constructor
/// is crate-private, so nothing outside `crate::mcp` can mint one (an HTTP
/// client can only send headers).
#[derive(Debug, Clone, Copy)]
pub struct McpGrant {
    token_id: Uuid,
    grant: Grant,
}

impl McpGrant {
    pub(crate) fn new(token_id: Uuid, grant: Grant) -> Self {
        Self { token_id, grant }
    }

    /// For tests that send requests to the router directly, to check that
    /// `authenticate` honours the extension only as documented. Not compiled
    /// into the server.
    #[cfg(feature = "testing")]
    pub fn for_tests(token_id: Uuid, grant: Grant) -> Self {
        Self::new(token_id, grant)
    }

    pub(super) fn token_id(&self) -> Uuid {
        self.token_id
    }

    pub(super) fn grant(&self) -> Grant {
        self.grant
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_round_trip_and_the_enum_is_closed() {
        for g in Grant::ALL {
            assert_eq!(Grant::parse(g.as_str()), Some(g));
            assert_eq!(
                serde_json::to_value(g).unwrap(),
                serde_json::json!(g.as_str())
            );
        }
        assert_eq!(Grant::parse("issues.*"), None);
        assert_eq!(Grant::parse("admin"), None);
        assert_eq!(Grant::parse(""), None);
    }

    #[test]
    fn a_grant_covers_only_its_own_routes() {
        let del = Grant::IssuesDelete;
        assert!(del.permits(&Method::DELETE, "/api/v1/issues/{issue_key}"));
        assert!(!Grant::IssuesSearch.permits(&Method::POST, "/api/v1/search/issues"));
        assert!(!del.permits(&Method::PATCH, "/api/v1/issues/{issue_key}"));
        assert!(!del.permits(&Method::GET, "/api/v1/issues/{issue_key}"));
        assert!(!del.permits(&Method::DELETE, "/api/v1/projects/{key}"));
        let read = Grant::IssuesRead;
        assert!(read.permits(&Method::GET, "/api/v1/issues/{issue_key}/comments"));
        assert!(!read.permits(&Method::POST, "/api/v1/issues/{issue_key}/comments"));
        // No grant reaches anything outside the table, e.g. the admin APIs.
        for g in Grant::ALL {
            assert!(!g.permits(&Method::GET, "/api/v1/users"));
            assert!(!g.permits(&Method::GET, "/api/v1/admin/users/{id}/tokens"));
            assert!(!g.permits(&Method::POST, "/api/v1/me/tokens"));
        }
    }

    /// The whole table, written out: what each grant may reach over REST.
    /// Changing it is a security decision, so it must change here too.
    #[test]
    fn the_complete_map_of_what_each_grant_may_reach() {
        const PAGE: &str = "/api/v1/pages/{page}";
        const ISSUE: &str = "/api/v1/issues/{issue_key}";
        const TYPES: &str = "/api/v1/projects/{key}/issue-types";
        const STATUSES: &str = "/api/v1/projects/{key}/statuses";
        let reach = |g: Grant| {
            let mut v: Vec<(String, &str)> = ROUTES
                .iter()
                .filter(|r| r.grants.contains(&g))
                .map(|r| (r.method.to_string(), r.template))
                .collect();
            v.sort_unstable();
            v
        };
        let want = |mut v: Vec<(&str, &'static str)>| {
            v.sort_unstable();
            v.into_iter()
                .map(|(m, t)| (m.to_owned(), t))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            reach(Grant::IssuesSearch),
            want(vec![("GET", "/api/v1/search/issues")])
        );
        assert_eq!(
            reach(Grant::IssuesRead),
            want(vec![
                ("GET", ISSUE),
                ("GET", "/api/v1/issues/{issue_key}/comments")
            ])
        );
        assert_eq!(
            reach(Grant::IssuesCreate),
            want(vec![
                ("POST", "/api/v1/projects/{key}/issues"),
                ("GET", TYPES),
                ("GET", STATUSES)
            ])
        );
        assert_eq!(
            reach(Grant::IssuesUpdate),
            want(vec![
                ("GET", ISSUE),
                ("PATCH", ISSUE),
                ("POST", "/api/v1/issues/{issue_key}/comments"),
                ("GET", TYPES),
                ("GET", STATUSES)
            ])
        );
        assert_eq!(reach(Grant::IssuesDelete), want(vec![("DELETE", ISSUE)]));
        // `find_users` never calls REST: the resolver runs in-process.
        assert_eq!(reach(Grant::UsersFind), want(vec![]));
        assert_eq!(
            reach(Grant::PagesSearch),
            want(vec![("GET", "/api/v1/search/pages")])
        );
        assert_eq!(
            reach(Grant::PagesRead),
            want(vec![
                ("GET", PAGE),
                ("GET", "/api/v1/pages/resolve"),
                ("GET", "/api/v1/pages/{page}/children"),
                ("GET", "/api/v1/projects/{key}/pages/top")
            ])
        );
        assert_eq!(
            reach(Grant::PagesCreate),
            want(vec![("POST", "/api/v1/projects/{key}/pages")])
        );
        assert_eq!(
            reach(Grant::PagesUpdate),
            want(vec![("PATCH", PAGE), ("POST", "/api/v1/pages/{page}/move")])
        );
        assert_eq!(reach(Grant::PagesDelete), want(vec![("DELETE", PAGE)]));
        // It widens the others and reaches nothing by itself.
        assert_eq!(reach(Grant::SpacesInclude), want(vec![]));
        // And `permits` agrees with the table for every route and method.
        for r in ROUTES {
            for g in Grant::ALL {
                assert_eq!(g.permits(&r.method, r.template), r.grants.contains(&g));
            }
        }
    }

    #[test]
    fn mcp_only_scopes() {
        assert!(is_mcp_only(&["mcp".to_owned()]));
        assert!(!is_mcp_only(&[]));
        assert!(!is_mcp_only(&["read".to_owned()]));
        assert!(!is_mcp_only(&["read".to_owned(), "mcp".to_owned()]));
    }
}
