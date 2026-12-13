// SPDX-License-Identifier: MPL-2.0

//! The OQL field and function tables: the single source of truth for the
//! compiler (allow-listed SQL), error hints, autocomplete and the docs.
//!
//! Every SQL fragment here is a static string that refers to the aliases of
//! the search query (`i` issue, `p` project, `s` status, `t` type, `a`
//! assignee, `r` reporter). User input never becomes SQL text.

use super::{ext, parser::Op};

/// How a field is matched and which values it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Project,
    Key,
    Status,
    Category,
    IssueType,
    Priority,
    /// A user column with the alias of its joined `users` row.
    User {
        column: &'static str,
        alias: &'static str,
    },
    Watcher,
    Label,
    Parent,
    /// Words in the issue's comments.
    Comment,
    /// Words searched in these text columns.
    Text {
        columns: &'static [&'static str],
    },
    /// `timestamptz` column.
    Instant {
        column: &'static str,
    },
    /// `date` column.
    Day {
        column: &'static str,
    },
    Number {
        column: &'static str,
    },
    /// Only usable in `ORDER BY` (e.g. `rank`).
    SortOnly,
    /// Contributed by another module through [`ext`].
    Ext(&'static ext::ExtField),
}

/// Type of a sort-key component (how cursor values are encoded and bound).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortType {
    Text,
    Int,
    Float,
    Timestamp,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortPart {
    pub sql: &'static str,
    pub ty: SortType,
    pub nullable: bool,
}

const fn part(sql: &'static str, ty: SortType, nullable: bool) -> SortPart {
    SortPart { sql, ty, nullable }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub doc: &'static str,
    pub kind: Kind,
    /// May be empty (`IS EMPTY` allowed).
    pub nullable: bool,
    /// Sort-key components for `ORDER BY` (empty: not sortable).
    pub sort: &'static [SortPart],
}

/// Statuses sort by workflow category (to do, in progress, done), then name.
pub const CATEGORY_ORDINAL: &str =
    "array_position(ARRAY['todo','in_progress','done']::text[], s.category)";
pub const PRIORITY_ORDINAL: &str =
    "array_position(ARRAY['lowest','low','medium','high','highest']::text[], i.priority)";

/// Category values (as stored) and priorities, lowest first.
pub const CATEGORIES: &[&str] = &["todo", "in_progress", "done"];
pub const PRIORITIES: &[&str] = &["lowest", "low", "medium", "high", "highest"];

pub static BUILTIN: &[Field] = &[
    Field {
        name: "project",
        aliases: &[],
        doc: "Project key or name, e.g. `project = OXI`",
        kind: Kind::Project,
        nullable: false,
        sort: &[part("p.key", SortType::Text, false)],
    },
    Field {
        name: "key",
        aliases: &["issue", "issuekey", "id"],
        doc: "Issue key, e.g. `key = OXI-12`; `>`/`<` compare numbers within a project",
        kind: Kind::Key,
        nullable: false,
        sort: &[
            part("p.key", SortType::Text, false),
            part("i.number", SortType::Int, false),
        ],
    },
    Field {
        name: "status",
        aliases: &[],
        doc: "Status name, e.g. `status = \"In Progress\"`",
        kind: Kind::Status,
        nullable: false,
        sort: &[
            part(CATEGORY_ORDINAL, SortType::Int, false),
            part("s.name", SortType::Text, false),
        ],
    },
    Field {
        name: "category",
        aliases: &["statuscategory"],
        doc: "Status category: `todo`, `in_progress` or `done`",
        kind: Kind::Category,
        nullable: false,
        sort: &[part(CATEGORY_ORDINAL, SortType::Int, false)],
    },
    Field {
        name: "type",
        aliases: &["issuetype"],
        doc: "Issue type name, e.g. `type = Bug`",
        kind: Kind::IssueType,
        nullable: false,
        sort: &[part("t.name", SortType::Text, false)],
    },
    Field {
        name: "priority",
        aliases: &[],
        doc: "`lowest`, `low`, `medium`, `high` or `highest`; compare with `>=` etc.",
        kind: Kind::Priority,
        nullable: false,
        sort: &[part(PRIORITY_ORDINAL, SortType::Int, false)],
    },
    Field {
        name: "assignee",
        aliases: &[],
        doc: "Username, user id or `me()`; `IS EMPTY` for unassigned",
        kind: Kind::User {
            column: "i.assignee_id",
            alias: "a",
        },
        nullable: true,
        sort: &[part("an.rank", SortType::Int, true)],
    },
    Field {
        name: "reporter",
        aliases: &["creator"],
        doc: "Username, user id or `me()`",
        kind: Kind::User {
            column: "i.reporter_id",
            alias: "r",
        },
        nullable: true,
        sort: &[part("rn.rank", SortType::Int, true)],
    },
    Field {
        name: "watcher",
        aliases: &["watchers"],
        doc: "Issues watched by a user, e.g. `watcher = me()`",
        kind: Kind::Watcher,
        nullable: true,
        sort: &[],
    },
    Field {
        name: "label",
        aliases: &["labels"],
        doc: "Label (exact; `~` for part of a label)",
        kind: Kind::Label,
        nullable: true,
        sort: &[],
    },
    Field {
        name: "parent",
        aliases: &["epic"],
        doc: "Parent issue key, e.g. `parent = OXI-1`",
        kind: Kind::Parent,
        nullable: true,
        sort: &[],
    },
    Field {
        name: "text",
        aliases: &[],
        doc: "Words in the summary or description: `text ~ \"login timeout\"` (or just `\"login timeout\"`)",
        kind: Kind::Text {
            columns: &["i.summary", "i.description"],
        },
        nullable: false,
        sort: &[],
    },
    Field {
        name: "comment",
        aliases: &["comments"],
        doc: "Words in the issue's comments, e.g. `comment ~ \"needs review\"`",
        kind: Kind::Comment,
        nullable: false,
        sort: &[],
    },
    Field {
        name: "summary",
        aliases: &["title"],
        doc: "Words in the summary",
        kind: Kind::Text {
            columns: &["i.summary"],
        },
        nullable: false,
        // Ordered by the text with each address redacted: a sort key (and so a
        // page cursor) never holds a reference (`crate::pi`).
        sort: &[part(
            "regexp_replace(i.summary, '\u{E000}[\u{E010}-\u{E01F}]{32}\u{E001}', '[email]', 'g')",
            SortType::Text,
            false,
        )],
    },
    Field {
        name: "description",
        aliases: &[],
        doc: "Words in the description; `IS EMPTY` when there is none",
        kind: Kind::Text {
            columns: &["i.description"],
        },
        nullable: true,
        sort: &[],
    },
    Field {
        name: "created",
        aliases: &["createddate"],
        doc: "When the issue was created, e.g. `created >= -7d`",
        kind: Kind::Instant {
            column: "i.created_at",
        },
        nullable: false,
        sort: &[part("i.created_at", SortType::Timestamp, false)],
    },
    Field {
        name: "updated",
        aliases: &["updateddate"],
        doc: "When the issue last changed",
        kind: Kind::Instant {
            column: "i.updated_at",
        },
        nullable: false,
        sort: &[part("i.updated_at", SortType::Timestamp, false)],
    },
    Field {
        name: "resolved",
        aliases: &["resolutiondate"],
        doc: "When the issue entered a done status; `IS EMPTY` while unresolved",
        kind: Kind::Instant {
            column: "i.resolved_at",
        },
        nullable: true,
        sort: &[part("i.resolved_at", SortType::Timestamp, true)],
    },
    Field {
        name: "due",
        aliases: &["duedate"],
        doc: "Due date, e.g. `due < endOfWeek()`",
        kind: Kind::Day {
            column: "i.due_date",
        },
        nullable: true,
        sort: &[part("i.due_date", SortType::Date, true)],
    },
    Field {
        name: "estimate",
        aliases: &["points", "storypoints"],
        doc: "Story points, e.g. `estimate >= 5`",
        kind: Kind::Number {
            column: "i.estimate",
        },
        nullable: true,
        sort: &[part("i.estimate", SortType::Float, true)],
    },
    Field {
        name: "rank",
        aliases: &[],
        doc: "Backlog order (sort only): `ORDER BY rank`",
        kind: Kind::SortOnly,
        nullable: false,
        sort: &[part("i.rank", SortType::Text, false)],
    },
];

/// Every field: built-in ones, then those contributed through [`ext`].
pub fn all() -> impl Iterator<Item = &'static Field> {
    BUILTIN.iter().chain(ext::FIELDS.iter())
}

/// Look up a field by name or alias (case-insensitive).
pub fn find(name: &str) -> Option<&'static Field> {
    all().find(|f| {
        f.name.eq_ignore_ascii_case(name) || f.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
    })
}

impl Field {
    /// Whether the field can be used in conditions (`rank` is sort-only).
    pub fn filterable(&self) -> bool {
        !matches!(self.kind, Kind::SortOnly)
    }

    /// The operators this field accepts, in the order autocomplete offers them.
    pub fn operators(&self) -> Vec<Op> {
        use Op::{Contains, Eq, Ge, Gt, In, IsEmpty, IsNotEmpty, Le, Lt, Ne, NotContains, NotIn};
        let mut ops: Vec<Op> = match self.kind {
            Kind::Project | Kind::Status | Kind::IssueType | Kind::User { .. } | Kind::Label => {
                vec![Eq, Ne, In, NotIn, Contains, NotContains]
            }
            Kind::Category | Kind::Watcher | Kind::Parent | Kind::Ext(_) => vec![Eq, Ne, In, NotIn],
            Kind::Priority | Kind::Key | Kind::Number { .. } => {
                vec![Eq, Ne, In, NotIn, Gt, Ge, Lt, Le]
            }
            Kind::Text { .. } | Kind::Comment => vec![Contains, NotContains],
            Kind::Instant { .. } | Kind::Day { .. } => vec![Eq, Ne, Gt, Ge, Lt, Le],
            Kind::SortOnly => Vec::new(),
        };
        if self.nullable {
            ops.extend([IsEmpty, IsNotEmpty]);
        }
        ops
    }

    /// Whether the field's values live in rows other than the issue's own
    /// (comments, watchers, contributed fields such as sprints): they can
    /// change without any change to the issue.
    pub fn depends_on_related_rows(&self) -> bool {
        match self.kind {
            Kind::Comment | Kind::Watcher => true,
            Kind::Ext(e) => e.related_rows,
            _ => false,
        }
    }

    /// Whether values of this field are users (for `me()` and suggestions).
    pub fn takes_users(&self) -> bool {
        matches!(self.kind, Kind::User { .. } | Kind::Watcher)
    }

    /// Whether values are dates or times.
    pub fn takes_dates(&self) -> bool {
        matches!(self.kind, Kind::Instant { .. } | Kind::Day { .. })
    }
}

/// What a built-in function produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    User,
    Time,
}

#[derive(Debug)]
pub struct Function {
    pub name: &'static str,
    /// Shown by autocomplete, e.g. `startOfWeek()`; `[offset]` arguments are optional.
    pub signature: &'static str,
    pub doc: &'static str,
    pub returns: Returns,
}

pub static FUNCTIONS: &[Function] = &[
    Function {
        name: "me",
        signature: "me()",
        doc: "You (whoever runs the query)",
        returns: Returns::User,
    },
    Function {
        name: "currentUser",
        signature: "currentUser()",
        doc: "Same as me()",
        returns: Returns::User,
    },
    Function {
        name: "now",
        signature: "now()",
        doc: "The current time",
        returns: Returns::Time,
    },
    Function {
        name: "today",
        signature: "today()",
        doc: "Today (a whole day, UTC)",
        returns: Returns::Time,
    },
    Function {
        name: "startOfDay",
        signature: "startOfDay([offset])",
        doc: "Midnight today (UTC), optionally shifted, e.g. startOfDay(-1d)",
        returns: Returns::Time,
    },
    Function {
        name: "startOfWeek",
        signature: "startOfWeek([offset])",
        doc: "Monday 00:00 of this week (UTC)",
        returns: Returns::Time,
    },
    Function {
        name: "startOfMonth",
        signature: "startOfMonth([offset])",
        doc: "The first day of this month",
        returns: Returns::Time,
    },
    Function {
        name: "startOfYear",
        signature: "startOfYear([offset])",
        doc: "January 1st of this year",
        returns: Returns::Time,
    },
    Function {
        name: "endOfDay",
        signature: "endOfDay([offset])",
        doc: "The last moment of today",
        returns: Returns::Time,
    },
    Function {
        name: "endOfWeek",
        signature: "endOfWeek([offset])",
        doc: "The last moment of Sunday this week",
        returns: Returns::Time,
    },
    Function {
        name: "endOfMonth",
        signature: "endOfMonth([offset])",
        doc: "The last moment of this month",
        returns: Returns::Time,
    },
    Function {
        name: "endOfYear",
        signature: "endOfYear([offset])",
        doc: "The last moment of this year",
        returns: Returns::Time,
    },
];

/// Every function name, built-in and contributed, for hints.
pub fn function_names() -> impl Iterator<Item = &'static str> {
    FUNCTIONS
        .iter()
        .map(|f| f.name)
        .chain(ext::FIELDS.iter().flat_map(|f| match f.kind {
            Kind::Ext(e) => e.functions.iter().map(|x| x.name).collect::<Vec<_>>(),
            _ => Vec::new(),
        }))
        .chain(ext::PLANNED.iter().map(|(name, _)| *name))
}

pub fn find_function(name: &str) -> Option<&'static Function> {
    FUNCTIONS.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

/// Field names and aliases, for "did you mean" hints.
pub fn names() -> impl Iterator<Item = &'static str> {
    all().flat_map(|f| std::iter::once(f.name).chain(f.aliases.iter().copied()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_on_related_rows_are_flagged() {
        let related: Vec<&str> = all()
            .filter(|f| f.depends_on_related_rows())
            .map(|f| f.name)
            .collect();
        assert_eq!(related, ["watcher", "comment", "sprint"]);
    }

    #[test]
    fn every_requested_field_exists() {
        for name in [
            "project", "key", "status", "category", "type", "priority", "assignee", "reporter",
            "label", "parent", "text", "created", "updated", "resolved", "due", "estimate",
            "watcher",
        ] {
            assert!(find(name).is_some_and(Field::filterable), "{name}");
        }
        assert_eq!(find("IssueType").map(|f| f.name), Some("type"));
        assert!(find("nope").is_none());
    }

    #[test]
    fn names_are_unique() {
        let mut all: Vec<String> = names().map(str::to_lowercase).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }

    #[test]
    fn empty_operators_only_for_nullable_fields() {
        assert!(find("assignee").unwrap().operators().contains(&Op::IsEmpty));
        assert!(!find("status").unwrap().operators().contains(&Op::IsEmpty));
        assert_eq!(find("rank").unwrap().operators(), Vec::<Op>::new());
    }
}
