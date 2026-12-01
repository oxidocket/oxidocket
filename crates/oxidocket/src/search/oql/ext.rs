//! Extension point: other modules contribute OQL fields and functions here,
//! without touching the parser or compiler.
//!
//! The agile module is expected to add a `sprint` field together with the
//! `currentSprint()` function, along these lines (one entry in [`FIELDS`]):
//!
//! ```ignore
//! Field {
//!     name: "sprint",
//!     aliases: &[],
//!     doc: "Sprint name or id, e.g. `sprint = currentSprint()`",
//!     kind: Kind::Ext(&ExtField {
//!         by_id: "EXISTS (SELECT 1 FROM sprint_issues si WHERE si.issue_id = i.id AND si.sprint_id = {id})",
//!         by_name: "EXISTS (SELECT 1 FROM sprint_issues si JOIN sprints sp ON sp.id = si.sprint_id
//!                   WHERE si.issue_id = i.id AND lower(sp.name) = lower({name}))",
//!         empty: "NOT EXISTS (SELECT 1 FROM sprint_issues si WHERE si.issue_id = i.id)",
//!         functions: &[ExtFunction {
//!             name: "currentSprint",
//!             doc: "The active sprint of the issue's project",
//!             sql: "EXISTS (SELECT 1 FROM sprint_issues si JOIN sprints sp ON sp.id = si.sprint_id
//!                   WHERE si.issue_id = i.id AND sp.state = 'active')",
//!         }],
//!         suggest: Some("SELECT DISTINCT sp.name, p.key FROM sprints sp JOIN projects p ON p.id = sp.project_id
//!                        WHERE project_role_of($1, p.id) IS NOT NULL AND sp.name ILIKE $2 LIMIT 20"),
//!     }),
//!     nullable: true,
//!     sort: &[],
//! }
//! ```
//! and remove `currentSprint` from [`PLANNED`].
//!
//! Rules for contributed SQL: it is static text, may refer to the issue alias
//! `i` (and `p`, the issue's project), and gets user input only through the
//! placeholders below, which the compiler replaces with bound parameters.
//! Authorization is applied by the search query around it.

use super::fields::Field;

#[derive(Debug, PartialEq, Eq)]
pub struct ExtField {
    /// Predicate for `field = <uuid>`; `{id}` becomes a bound `uuid`.
    pub by_id: &'static str,
    /// Predicate for `field = <name>`; `{name}` becomes a bound `text`.
    pub by_name: &'static str,
    /// Predicate for `field IS EMPTY`.
    pub empty: &'static str,
    /// Functions usable as values of this field.
    pub functions: &'static [ExtFunction],
    /// Autocomplete values: a query returning `(label text, detail text)`
    /// rows, given `$1` = the caller's id and `$2` = an ILIKE pattern. It
    /// must only return values from projects visible to `$1`.
    pub suggest: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExtFunction {
    pub name: &'static str,
    pub doc: &'static str,
    /// Predicate for `field = name()`; `{user}` becomes the caller's id.
    pub sql: &'static str,
}

/// Contributed fields (see the module docs).
pub static FIELDS: &[Field] = &[];

/// Functions OxiDocket reserves (for modules that are not available yet) or
/// that JQL users will try, with the message shown when a query uses one.
pub const PLANNED: &[(&str, &str)] = &[
    (
        "currentSprint",
        "currentSprint() needs sprints, which are not available on this server yet",
    ),
    ("openSprints", "openSprints() is not supported yet"),
    ("closedSprints", "closedSprints() is not supported yet"),
    ("futureSprints", "futureSprints() is not supported yet"),
    (
        "standardIssueTypes",
        "standardIssueTypes() is not supported yet; list the types, e.g. type IN (Story, Task, Bug)",
    ),
    (
        "subTaskIssueTypes",
        "subTaskIssueTypes() is not supported yet; use type = Sub-task or parent IS NOT EMPTY",
    ),
    ("linkedIssues", "linkedIssues() is not supported yet"),
    (
        "membersOf",
        "membersOf() is not supported yet; list the users",
    ),
    (
        "watchedIssues",
        "watchedIssues() is not supported; use watcher = me()",
    ),
    (
        "votedIssues",
        "votedIssues() is not supported; OxiDocket has no votes",
    ),
    ("issueHistory", "issueHistory() is not supported yet"),
    ("updatedBy", "updatedBy() is not supported yet"),
    ("lastLogin", "lastLogin() is not supported yet"),
];
