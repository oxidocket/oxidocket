// SPDX-License-Identifier: MPL-2.0

//! Extension point: other modules contribute OQL fields and functions here,
//! without touching the parser or compiler.
//!
//! [`FIELDS`] holds the agile module's `sprint` field (with `currentSprint()`,
//! `openSprints()`, `futureSprints()` and `closedSprints()`); it is the model
//! for further contributions.
//!
//! **Contributions describe data, the search builds the SQL.** A field names
//! the rows related to an issue ([`ExtSource`]: a `FROM` clause, how it links
//! to the issue `i`, and the column holding each row's project) and the
//! conditions to test on them. The compiler always generates
//!
//! ```text
//! EXISTS (SELECT 1 FROM <from> WHERE <link> AND <project> = ANY(<visible>)
//!           AND CASE WHEN <project> = ANY(<visible>)
//!                    THEN (<filter>) AND (<condition>) ELSE false END)
//! ```
//!
//! so related rows of hidden projects are skipped before any of their
//! content is compared (see `search::guard::visible_first`), whatever plan
//! Postgres picks. Autocomplete values ([`ExtSuggest`]) are generated the same
//! way. A contribution cannot opt out of this.
//!
//! Rules for the static fragments: they are SQL text written by OxiDocket
//! developers, never user input; values reach them only through the
//! placeholders `{id}` (a bound `uuid`), `{name}` (a bound `text`) and
//! `{user}` (the caller), which the compiler replaces with bound parameters.

use super::fields::{Field, Kind};

/// Rows related to an issue, e.g. its sprint memberships.
#[derive(Debug, PartialEq, Eq)]
pub struct ExtSource {
    /// Tables and joins, e.g. `sprint_issues si JOIN sprints sp ON sp.id = si.sprint_id`.
    pub from: &'static str,
    /// How a row belongs to the issue `i`, e.g. `si.issue_id = i.id`.
    pub link: &'static str,
    /// The column holding the row's project, e.g. `si.project_id`.
    pub project: &'static str,
    /// Further content conditions every row of this source must meet
    /// (evaluated inside the visibility guard).
    pub filter: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExtField {
    /// Where the field's values live (OR-ed together).
    pub sources: &'static [ExtSource],
    /// Condition for `field = <uuid>`; `{id}` becomes a bound `uuid`.
    pub by_id: &'static str,
    /// Condition for `field = <name>`; `{name}` becomes a bound `text`.
    pub by_name: &'static str,
    /// `field IS EMPTY`: no related row meets this condition.
    pub empty: &'static str,
    /// Functions usable as values of this field.
    pub functions: &'static [ExtFunction],
    /// Autocomplete values.
    pub suggest: Option<ExtSuggest>,
    /// The values live in rows other than the issue's own (another table),
    /// which can change without the issue changing: such a field cannot
    /// scope a board with hard WIP limits (see `Field::depends_on_related_rows`).
    pub related_rows: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExtFunction {
    pub name: &'static str,
    pub doc: &'static str,
    /// Condition for `field = name()`; `{user}` becomes the caller's id.
    pub condition: &'static str,
}

/// Autocomplete values: `SELECT <label>, <detail> FROM <from>`, restricted to
/// visible projects by `<project>` and matched on `<label>` inside the guard.
#[derive(Debug, PartialEq, Eq)]
pub struct ExtSuggest {
    pub from: &'static str,
    pub project: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    /// Extra ordering after "starts with what was typed", e.g. `sp.number DESC`.
    pub order: &'static str,
}

/// The agile module's sprints: an issue is in at most one open (future or
/// active) sprint (`sprint_issues`); closed sprints keep their issues in
/// `snapshot`.
static SPRINT: ExtField = ExtField {
    sources: &[
        ExtSource {
            from: "sprint_issues si JOIN sprints sp ON sp.id = si.sprint_id",
            link: "si.issue_id = i.id",
            project: "si.project_id",
            filter: "true",
        },
        ExtSource {
            from: "sprints sp",
            link: "sp.project_id = i.project_id AND sp.state = 'closed'",
            project: "sp.project_id",
            filter: "(sp.snapshot -> 'completed' ? i.id::text OR sp.snapshot -> 'incomplete' ? i.id::text)",
        },
    ],
    by_id: "sp.id = {id}",
    by_name: "lower(sp.name) = lower({name})",
    empty: "sp.state <> 'closed'",
    functions: &[
        ExtFunction {
            name: "currentSprint",
            doc: "The active sprint of the issue's project",
            condition: "sp.state = 'active'",
        },
        ExtFunction {
            name: "openSprints",
            doc: "Active and future sprints",
            condition: "sp.state IN ('active', 'future')",
        },
        ExtFunction {
            name: "futureSprints",
            doc: "Sprints not started yet",
            condition: "sp.state = 'future'",
        },
        ExtFunction {
            name: "closedSprints",
            doc: "Completed sprints (the issues they had when completed)",
            condition: "sp.state = 'closed'",
        },
    ],
    suggest: Some(ExtSuggest {
        from: "sprints sp JOIN projects sprint_project ON sprint_project.id = sp.project_id",
        project: "sp.project_id",
        label: "sp.name",
        detail: "sprint_project.key || ', ' || sp.state",
        order: "sp.state = 'active' DESC, sp.state = 'future' DESC, sp.started_at DESC NULLS FIRST, sp.number DESC",
    }),
    related_rows: true,
};

/// Contributed fields (see the module docs).
pub static FIELDS: &[Field] = &[Field {
    name: "sprint",
    aliases: &["sprints"],
    doc: "Sprint name or id, e.g. `sprint = currentSprint()` or `sprint IN openSprints()`",
    kind: Kind::Ext(&SPRINT),
    nullable: true,
    sort: &[],
}];

/// Functions OxiDocket reserves (for modules that are not available yet) or
/// that JQL users will try, with the message shown when a query uses one.
pub const PLANNED: &[(&str, &str)] = &[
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
