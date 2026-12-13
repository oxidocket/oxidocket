// SPDX-License-Identifier: MPL-2.0

//! Compile a parsed query into a SQL predicate over the search aliases (see
//! [`super::fields`]) plus an ordered list of sort keys.
//!
//! Safety: SQL text only ever comes from the static fragments of the field
//! tables and from this file; every value from the query is a bound
//! parameter ([`Sql::bind`]). Fields and functions are allow-listed.
//! Every predicate is two-valued (never NULL), so `NOT` and `!=` behave
//! intuitively: `assignee != alice` includes unassigned issues.
//!
//! Compilation needs no database: unknown names (a status that does not
//! exist, a project you cannot see) simply match nothing, so neither
//! validation nor errors can reveal what exists.

use std::sync::Arc;

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, Utc};
use uuid::Uuid;

use super::{
    OqlError,
    dates::{self, Period, When},
    ext::ExtField,
    fields::{self, CATEGORIES, Field, Kind, PRIORITIES, PRIORITY_ORDINAL, Returns, SortPart},
    parser::{
        Clause, Expr, Op, Operand, Query, SortKey, Value, ValueKind, field_error, op_error,
        value_error,
    },
};
use crate::{
    crypto::SecretKey,
    users::{directory::Snapshot, name},
    work::access::parse_issue_key,
};

/// The caller and the clock a query is evaluated against, and what it needs
/// to name people: the instance key (blind indexes of usernames, decrypting
/// the people on a result page) and, once loaded, the per-pod directory of
/// decrypted names (see [`Plan::needs_people`]).
#[derive(Debug, Clone)]
pub struct Ctx {
    pub user_id: Uuid,
    pub now: DateTime<Utc>,
    pub key: SecretKey,
    pub people: Option<Arc<Snapshot>>,
}

impl Ctx {
    /// A context for `user_id` now, without the directory.
    pub fn new(user_id: Uuid, key: &SecretKey) -> Self {
        Self {
            user_id,
            now: Utc::now(),
            key: key.clone(),
            people: None,
        }
    }

    /// The same context with the directory of people loaded.
    #[must_use]
    pub fn with_people(mut self, people: Arc<Snapshot>) -> Self {
        self.people = Some(people);
        self
    }
}

/// A bound parameter value.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Uuid(Uuid),
    Text(String),
    Int(i64),
    Float(f64),
    Timestamp(DateTime<Utc>),
    Date(NaiveDate),
    UuidArray(Vec<Uuid>),
    TextArray(Vec<String>),
    IntArray(Vec<i32>),
    Bytes(Vec<u8>),
}

impl Param {
    pub fn cast(&self) -> &'static str {
        match self {
            Self::Uuid(_) => "uuid",
            Self::UuidArray(_) => "uuid[]",
            Self::TextArray(_) => "text[]",
            Self::IntArray(_) => "int4[]",
            Self::Bytes(_) => "bytea",
            Self::Text(_) => "text",
            Self::Int(_) => "int8",
            Self::Float(_) => "float8",
            Self::Timestamp(_) => "timestamptz",
            Self::Date(_) => "date",
        }
    }
}

/// SQL under construction: static text plus bound parameters. `$1` is
/// always the caller's id (used for authorization and `me()`).
#[derive(Debug, Clone)]
pub struct Sql {
    pub params: Vec<Param>,
    /// The instance key, to find addresses in text through their blind
    /// index (`crate::pi::search`): without it, text search is plain `ILIKE`.
    pub key: Option<SecretKey>,
    /// The placeholder of the visible project ids, once bound ([`Sql::visible`]).
    pub visible_projects: Option<String>,
    /// The placeholders of the people ranked by display name, once bound
    /// ([`Sql::rank_people`]): what `ORDER BY assignee` sorts by.
    pub people_ranks: Option<(String, String)>,
    /// Look an address up row by row (a short list of candidates) rather than
    /// as one set joined to the rows ([`crate::pi::search::Lookup`]).
    pub address_by_row: bool,
}

/// Stands for the visible project ids in compiled SQL until they are bound
/// ([`Sql::resolve`]); it never comes from user input.
pub const VISIBLE_PROJECTS: &str = "{{visible_projects}}";

/// Stand for the bound people ids and their display-name ranks in compiled SQL
/// ([`Sql::resolve`]); they never come from user input.
pub const RANK_IDS: &str = "{{rank_ids}}";
pub const RANK_VALUES: &str = "{{rank_values}}";

/// The placeholder of the caller's id.
pub const USER: &str = "$1::uuid";

impl Sql {
    pub fn new(user_id: Uuid) -> Self {
        Self {
            params: vec![Param::Uuid(user_id)],
            key: None,
            visible_projects: None,
            people_ranks: None,
            address_by_row: false,
        }
    }

    /// The same, able to search for addresses written in text.
    #[must_use]
    pub fn with_key(mut self, key: &SecretKey) -> Self {
        self.key = Some(key.clone());
        self
    }

    /// Bind a value; returns its typed placeholder, e.g. `$3::text`.
    pub fn bind(&mut self, p: Param) -> String {
        let cast = p.cast();
        self.params.push(p);
        format!("${}::{cast}", self.params.len())
    }

    pub fn bind_text(&mut self, s: impl Into<String>) -> String {
        self.bind(Param::Text(s.into()))
    }

    /// Bind an ILIKE pattern matching `s` anywhere.
    pub fn bind_contains(&mut self, s: &str) -> String {
        self.bind_text(crate::work::issues::like_pattern(s))
    }

    /// Authorization: the issue `i` is in one of these (visible) projects.
    pub fn visible(&mut self, projects: Vec<Uuid>) -> String {
        let ids = self.bind(Param::UuidArray(projects));
        self.visible_projects = Some(ids.clone());
        format!("i.project_id = ANY({ids})")
    }

    /// Bind everyone's id with their rank by display name, for the joins
    /// that sort by a person (see [`Snapshot::display_ranks`]).
    pub fn rank_people(&mut self, people: Option<&Snapshot>) {
        if self.people_ranks.is_some() {
            return;
        }
        let (ids, ranks) = people.map_or((Vec::new(), Vec::new()), |p| {
            let r = p.display_ranks();
            (r.ids.clone(), r.ranks.clone())
        });
        let ids = self.bind(Param::UuidArray(ids));
        let ranks = self.bind(Param::IntArray(ranks));
        self.people_ranks = Some((ids, ranks));
    }

    /// How many people's ranks are bound (for tests of the restriction).
    pub fn ranked_people(&self) -> usize {
        let Some((ids, _)) = &self.people_ranks else {
            return 0;
        };
        let at = ids
            .trim_start_matches('$')
            .split(':')
            .next()
            .and_then(|n| n.parse::<usize>().ok());
        match at.and_then(|n| self.params.get(n.checked_sub(1)?)) {
            Some(Param::UuidArray(v)) => v.len(),
            _ => 0,
        }
    }

    /// Keep the bound ranks of `wanted` people only: a search that sorts by a
    /// person needs the ranks of the people in its results, not of everyone
    /// (the cost would grow with the number of users, not of results).
    pub fn restrict_ranks(&mut self, people: &Snapshot, wanted: &std::collections::HashSet<Uuid>) {
        let Some((ids, ranks)) = &self.people_ranks else {
            return;
        };
        let at = |placeholder: &str| {
            placeholder
                .trim_start_matches('$')
                .split(':')
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
        };
        let (Some(ids_at), Some(ranks_at)) = (at(ids), at(ranks)) else {
            return;
        };
        let all = people.display_ranks();
        if wanted.is_empty() {
            self.params[ids_at] = Param::UuidArray(Vec::new());
            self.params[ranks_at] = Param::IntArray(Vec::new());
            return;
        }
        let (mut keep_ids, mut keep_ranks) = (Vec::new(), Vec::new());
        for (id, rank) in all.ids.iter().zip(&all.ranks) {
            if wanted.contains(id) {
                keep_ids.push(*id);
                keep_ranks.push(*rank);
            }
        }
        self.params[ids_at] = Param::UuidArray(keep_ids);
        self.params[ranks_at] = Param::IntArray(keep_ranks);
    }

    /// Replace [`VISIBLE_PROJECTS`] in compiled SQL by the bound ids (an
    /// empty list if none were bound), and the rank placeholders by theirs.
    pub fn resolve(&self, text: &str) -> String {
        let (ids, ranks) = self
            .people_ranks
            .as_ref()
            .map_or(("'{}'::uuid[]", "'{}'::int4[]"), |(i, r)| {
                (i.as_str(), r.as_str())
            });
        text.replace(
            VISIBLE_PROJECTS,
            self.visible_projects.as_deref().unwrap_or("'{}'::uuid[]"),
        )
        .replace(RANK_IDS, ids)
        .replace(RANK_VALUES, ranks)
    }
}

/// The most a query may cost (see [`Compiler::charge`]): roughly, how many
/// unindexed pattern matches per issue it needs.
pub const MAX_COST: u32 = 250;

/// One component of the effective sort order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderPart {
    pub part: SortPart,
    pub descending: bool,
}

/// A compiled query: a predicate (`None` matches everything) and the order.
#[derive(Debug, Clone)]
pub struct Plan {
    pub predicate: Option<String>,
    pub order: Vec<OrderPart>,
    /// Identifies the order, so cursors from another order are rejected.
    pub order_id: String,
    /// Things that work but may not mean what was intended (e.g. a stripped `*`).
    pub warnings: Vec<OqlError>,
    /// The query's cost (at most [`MAX_COST`]).
    pub cost: u32,
    /// Fields used whose values live in related rows (see
    /// `Field::depends_on_related_rows`), in order of first use.
    pub related_fields: Vec<&'static str>,
    /// Projects, statuses and issue types named in the query (not ids, not
    /// `~`): checked against the caller's projects by `search::names`.
    pub names: Vec<NameRef>,
    /// The query matches or sorts people by name, which needs the directory
    /// of decrypted names ([`Ctx::people`]): compile again with it loaded
    /// before running the query.
    pub needs_people: bool,
}

/// What a name in a query refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameKind {
    Project,
    Status,
    IssueType,
}

impl NameKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Status => "status",
            Self::IssueType => "type",
        }
    }
}

/// A name as written in the query, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRef {
    pub kind: NameKind,
    pub value: String,
    /// Character offset and length of the value in the query.
    pub position: usize,
    pub length: usize,
}

/// Default when a query has no `ORDER BY`: newest first.
const DEFAULT_ORDER: &str = "created DESC";

pub fn compile(q: &Query, ctx: &Ctx, sql: &mut Sql) -> Result<Plan, OqlError> {
    let mut c = Compiler {
        ctx,
        sql,
        cost: 0,
        warnings: Vec::new(),
        related_fields: Vec::new(),
        names: Vec::new(),
        needs_people: false,
    };
    let predicate = q.filter.as_ref().map(|e| c.expr(e)).transpose()?;
    let (order, order_id) = if q.order.is_empty() {
        let default = super::parser::parse(&format!("ORDER BY {DEFAULT_ORDER}"))?;
        order(&default.order)?
    } else {
        order(&q.order)?
    };
    if order
        .iter()
        .any(|o| o.part.sql.starts_with("an.") || o.part.sql.starts_with("rn."))
    {
        c.needs_people = true;
        c.sql.rank_people(ctx.people.as_deref());
    }
    Ok(Plan {
        predicate,
        order,
        order_id,
        warnings: c.warnings,
        cost: c.cost,
        related_fields: c.related_fields,
        names: c.names,
        needs_people: c.needs_people,
    })
}

/// Parse and compile in one step (what validation does).
pub fn check(oql: &str, ctx: &Ctx) -> Result<(Plan, Sql), OqlError> {
    let q = super::parser::parse(oql)?;
    let mut sql = Sql::new(ctx.user_id).with_key(&ctx.key);
    let plan = compile(&q, ctx, &mut sql)?;
    Ok((plan, sql))
}

fn order(keys: &[SortKey]) -> Result<(Vec<OrderPart>, String), OqlError> {
    let mut parts = Vec::new();
    let mut ids = Vec::new();
    for k in keys {
        let field = fields::find(&k.field.value).ok_or_else(|| unknown_field(&k.field))?;
        if field.sort.is_empty() {
            return Err(
                field_error(&k.field, format!("cannot sort by `{}`", field.name)).hint(format!(
                    "sortable fields: {}",
                    fields::all()
                        .filter(|f| !f.sort.is_empty())
                        .map(|f| f.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            );
        }
        ids.push(format!(
            "{}:{}",
            field.name,
            if k.descending { "d" } else { "a" }
        ));
        parts.extend(field.sort.iter().map(|&part| OrderPart {
            part,
            descending: k.descending,
        }));
    }
    Ok((parts, ids.join(",")))
}

/// JQL fields people will try, with what to use instead.
const JQL_FIELDS: &[(&str, &str)] = &[
    (
        "resolution",
        "use `resolved IS EMPTY` for unresolved issues, or `resolved IS NOT EMPTY`",
    ),
    ("fixversion", "versions are not supported yet"),
    ("affectedversion", "versions are not supported yet"),
    (
        "component",
        "components are not supported yet; labels may help",
    ),
    (
        "components",
        "components are not supported yet; labels may help",
    ),
    ("issuelinktype", "issue links cannot be searched yet"),
];

fn unknown_field(f: &super::parser::Spanned<String>) -> OqlError {
    let err = field_error(f, format!("unknown field `{}`", f.value));
    match JQL_FIELDS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&f.value))
    {
        Some((_, hint)) => err.hint(*hint),
        None => err.did_you_mean(&f.value, fields::names()),
    }
}

struct Compiler<'a> {
    ctx: &'a Ctx,
    sql: &'a mut Sql,
    cost: u32,
    warnings: Vec<OqlError>,
    related_fields: Vec<&'static str>,
    names: Vec<NameRef>,
    needs_people: bool,
}

/// What a predicate costs, roughly in milliseconds of database time on
/// 50,000 issues (measured with `scripts/search_bench.rb` and the validator's
/// budget probe): each word searched costs 12 in summaries, 36 in
/// descriptions and 26 in comments (further words of the same search a
/// quarter of that); `label ~` 50 (it unnests every label
/// array); user, watcher, parent and contributed matches 2; `~` on names 2;
/// anything else 1. With [`MAX_COST`] = 250 the most expensive accepted query
/// takes about a quarter of a second.
fn cost_of(field: &Field, op: Op, v: &Value) -> u32 {
    let contains = matches!(op, Op::Contains);
    let words = || {
        v.text()
            .map_or(1, |t| t.split_whitespace().take(MAX_WORDS).count().max(1))
    };
    // Every word must match, so later words only check rows the first kept:
    // they cost a quarter of the first.
    let per_word = |w: u32| {
        let extra = u32::try_from(words().saturating_sub(1)).unwrap_or(u32::MAX);
        w.saturating_add(extra.saturating_mul(w) / 4)
    };
    match field.kind {
        Kind::Text { columns } => per_word(
            columns
                .iter()
                .map(|c| if *c == "i.summary" { 12 } else { 36 })
                .sum(),
        ),
        Kind::Comment => per_word(26),
        Kind::Label if contains => 50,
        Kind::Watcher | Kind::Parent | Kind::Ext(_) | Kind::User { .. } => 2,
        _ if contains => 2,
        _ => 1,
    }
}

fn join(terms: Vec<String>, op: &str) -> String {
    if terms.len() == 1 {
        terms.into_iter().next().unwrap_or_default()
    } else {
        format!("({})", terms.join(op))
    }
}

fn not(pred: &str) -> String {
    format!("(NOT {pred})")
}

/// A predicate on a nullable column that is false (not NULL) when it is NULL.
fn guarded(column: &str, pred: &str) -> String {
    format!("({column} IS NOT NULL AND {pred})")
}

fn sql_op(op: Op) -> &'static str {
    match op {
        Op::Gt => ">",
        Op::Ge => ">=",
        Op::Lt => "<",
        Op::Le => "<=",
        _ => "=",
    }
}

impl Compiler<'_> {
    fn expr(&mut self, e: &Expr) -> Result<String, OqlError> {
        Ok(match e {
            Expr::And(terms) => join(
                terms
                    .iter()
                    .map(|t| self.expr(t))
                    .collect::<Result<_, _>>()?,
                " AND ",
            ),
            Expr::Or(terms) => join(
                terms
                    .iter()
                    .map(|t| self.expr(t))
                    .collect::<Result<_, _>>()?,
                " OR ",
            ),
            Expr::Not(inner) => format!("(NOT {})", self.expr(inner)?),
            Expr::Clause(c) => self.clause(c)?,
        })
    }

    fn clause(&mut self, c: &Clause) -> Result<String, OqlError> {
        // An unsupported JQL function says so, whatever the field
        // (`sprint IN openSprints()` reports the function, not the field).
        let values: &[Value] = match &c.operand {
            Operand::One(v) => std::slice::from_ref(v),
            Operand::List(vs) => vs,
            Operand::None => &[],
        };
        for v in values {
            if let ValueKind::Call { name, .. } = &v.kind
                && let Some((_, message)) = super::ext::PLANNED
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
            {
                return Err(value_error(v, *message));
            }
        }
        let field = fields::find(&c.field.value).ok_or_else(|| unknown_field(&c.field))?;
        if field.depends_on_related_rows() && !self.related_fields.contains(&field.name) {
            self.related_fields.push(field.name);
        }
        if !field.filterable() {
            return Err(field_error(
                &c.field,
                format!("`{}` can only be used in ORDER BY", field.name),
            ));
        }
        let mut op = c.op.value;
        // `= EMPTY` / `!= EMPTY` are spellings of IS [NOT] EMPTY.
        if let Operand::One(Value {
            kind: ValueKind::Empty,
            ..
        }) = &c.operand
        {
            op = match op {
                Op::Eq => Op::IsEmpty,
                Op::Ne => Op::IsNotEmpty,
                _ => op,
            };
        }
        let allowed = field.operators();
        if !allowed.contains(&op) {
            let err = op_error(
                &c.op,
                format!("`{}` does not support `{}`", field.name, op.as_str()),
            );
            return Err(
                if matches!(op, Op::IsEmpty | Op::IsNotEmpty) && !field.nullable {
                    err.hint(format!("{} always has a value", field.name))
                } else {
                    err.hint(format!(
                        "use one of: {}",
                        allowed
                            .iter()
                            .map(|o| o.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                },
            );
        }
        let empty = |_: &mut Self| empty_sql(field);
        Ok(match (op, &c.operand) {
            (Op::IsEmpty, _) => empty(self),
            (Op::IsNotEmpty, _) => not(&empty(self)),
            (Op::In | Op::NotIn, Operand::List(values)) => {
                let terms = values
                    .iter()
                    .map(|v| match v.kind {
                        ValueKind::Empty if field.nullable => Ok(empty(self)),
                        _ => self.predicate(field, Op::Eq, v),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let any = join(terms, " OR ");
                if op == Op::NotIn { not(&any) } else { any }
            }
            (Op::Ne, Operand::One(v)) => not(&self.predicate(field, Op::Eq, v)?),
            (Op::NotContains, Operand::One(v)) => not(&self.predicate(field, Op::Contains, v)?),
            (_, Operand::One(v)) => self.predicate(field, op, v)?,
            _ => return Err(op_error(&c.op, "this operator needs a value")),
        })
    }

    /// The positive predicate for `field <op> value`, op one of = ~ > >= < <=.
    fn predicate(&mut self, field: &Field, op: Op, v: &Value) -> Result<String, OqlError> {
        if matches!(v.kind, ValueKind::Empty) {
            return Err(
                value_error(v, format!("`{}` cannot be compared with EMPTY", field.name))
                    .hint(format!("{} always has a value", field.name)),
            );
        }
        let stripped = self.strip_wildcard(op, v);
        let v = stripped.as_ref().unwrap_or(v);
        self.charge(field, op, v)?;
        match field.kind {
            Kind::Comment => {
                let text = literal(field, v)?;
                let words = text_match(self.sql, &["c.body"], &text).ok_or_else(|| {
                    value_error(v, "give some words to search for")
                        .hint("e.g. comment ~ \"needs review\"")
                })?;
                // Comments are only ever compared for issues of visible
                // projects, also when Postgres runs this as one hashed
                // subquery over all comments (see `guard::visible_first`).
                Ok(format!(
                    "EXISTS (SELECT 1 FROM comments c JOIN issues ci ON ci.id = c.issue_id
                       WHERE c.issue_id = i.id AND ci.project_id = ANY({VISIBLE_PROJECTS})
                         AND CASE WHEN ci.project_id = ANY({VISIBLE_PROJECTS}) THEN {words} ELSE false END)"
                ))
            }
            Kind::Project => self.named(
                (field, NameKind::Project),
                op,
                v,
                "i.project_id",
                &["p.key", "p.name"],
                |sql, text| {
                    let key = sql.bind_text(text.to_uppercase());
                    let name = sql.bind_text(text);
                    format!("(p.key = {key} OR lower(p.name) = lower({name}))")
                },
            ),
            Kind::Status => self.named(
                (field, NameKind::Status),
                op,
                v,
                "i.status_id",
                &["s.name"],
                |sql, text| format!("lower(s.name) = lower({})", sql.bind_text(text)),
            ),
            Kind::IssueType => self.named(
                (field, NameKind::IssueType),
                op,
                v,
                "i.type_id",
                &["t.name"],
                |sql, text| format!("lower(t.name) = lower({})", sql.bind_text(text)),
            ),
            Kind::Category => {
                let category = choice(field, v, CATEGORIES)?;
                Ok(format!(
                    "s.category = {}",
                    self.sql.bind_text(CATEGORIES[category])
                ))
            }
            Kind::Priority => {
                let index = choice(field, v, PRIORITIES)?;
                Ok(if op == Op::Eq {
                    format!("i.priority = {}", self.sql.bind_text(PRIORITIES[index]))
                } else {
                    let ordinal = self
                        .sql
                        .bind(Param::Int(i64::try_from(index).unwrap_or(0) + 1));
                    format!("{PRIORITY_ORDINAL} {} {ordinal}", sql_op(op))
                })
            }
            Kind::Instant { .. } | Kind::Day { .. } | Kind::Number { .. } => {
                self.range(field, op, v)
            }
            Kind::Key => {
                let text = literal(field, v)?;
                if op == Op::Eq
                    && let Ok(id) = Uuid::try_parse(&text)
                {
                    return Ok(format!("i.id = {}", self.sql.bind(Param::Uuid(id))));
                }
                let (key, number) = self.issue_key(v, &text)?;
                Ok(format!(
                    "(p.key = {key} AND i.number {} {number})",
                    sql_op(op)
                ))
            }
            Kind::User { .. } | Kind::Watcher | Kind::Label | Kind::Parent => {
                self.relation(field, op, v)
            }
            Kind::Text { columns } => {
                let text = literal(field, v)?;
                text_match(self.sql, columns, &text).ok_or_else(|| {
                    value_error(v, "give some words to search for")
                        .hint("e.g. text ~ \"login timeout\"")
                })
            }
            Kind::Ext(e) => self.ext(field, e, v),
            Kind::SortOnly => Err(value_error(v, "not filterable")),
        }
    }

    /// JQL habit: `summary ~ "log*"`. `~` already matches anywhere, so a
    /// trailing `*` is dropped (with a warning) rather than matched literally.
    fn strip_wildcard(&mut self, op: Op, v: &Value) -> Option<Value> {
        let (ValueKind::Quoted(s) | ValueKind::Word(s)) = &v.kind else {
            return None;
        };
        if op != Op::Contains || !s.ends_with('*') || s.trim_end_matches('*').trim().is_empty() {
            return None;
        }
        self.warnings.push(
            value_error(v, "`*` is not a wildcard here, so it was ignored")
                .hint("`~` already matches text anywhere: `summary ~ log` finds \"login\""),
        );
        let s = s.trim_end_matches('*').to_owned();
        Some(Value {
            kind: if matches!(v.kind, ValueKind::Word(_)) {
                ValueKind::Word(s)
            } else {
                ValueKind::Quoted(s)
            },
            ..v.clone()
        })
    }

    /// Add a predicate's cost; fails once the query exceeds [`MAX_COST`].
    fn charge(&mut self, field: &Field, op: Op, v: &Value) -> Result<(), OqlError> {
        self.cost = self.cost.saturating_add(cost_of(field, op, v));
        if self.cost > MAX_COST {
            return Err(value_error(v, "this query is too expensive to run").hint(
                "use fewer conditions, especially `~` text searches: OR-ing many of them is what makes a query expensive",
            ));
        }
        Ok(())
    }

    /// Users, watchers, labels and parents.
    fn relation(&mut self, field: &Field, op: Op, v: &Value) -> Result<String, OqlError> {
        match field.kind {
            Kind::User { column, alias } => {
                if op == Op::Contains {
                    // Names are encrypted: the directory finds who matches.
                    let text = literal(field, v)?;
                    let ids = self.people_matching(|p| Ok(p.ids_matching_names(&text)))?;
                    let ids = self.sql.bind(Param::UuidArray(ids));
                    let _ = alias;
                    return Ok(guarded(column, &format!("{column} = ANY({ids})")));
                }
                Ok(guarded(column, &self.user_is(field, column, v)?))
            }
            Kind::Watcher => {
                let matches = self.user_is(field, "w.user_id", v)?;
                Ok(format!(
                    "EXISTS (SELECT 1 FROM issue_watchers w WHERE w.issue_id = i.id AND {matches})"
                ))
            }
            Kind::Label => {
                let text = literal(field, v)?;
                Ok(if op == Op::Contains {
                    let pattern = self.sql.bind_contains(&text);
                    format!(
                        "EXISTS (SELECT 1 FROM unnest(i.labels) l(v) WHERE l.v ILIKE {pattern})"
                    )
                } else {
                    format!("i.labels @> ARRAY[{}]", self.sql.bind_text(text))
                })
            }
            Kind::Parent => {
                let text = literal(field, v)?;
                if let Ok(id) = Uuid::try_parse(&text) {
                    return Ok(guarded(
                        "i.parent_id",
                        &format!("i.parent_id = {}", self.sql.bind(Param::Uuid(id))),
                    ));
                }
                let (key, number) = self.issue_key(v, &text)?;
                Ok(guarded(
                    "i.parent_id",
                    &format!(
                        "p.key = {key} AND i.parent_id IN (SELECT x.id FROM issues x WHERE x.project_id = i.project_id AND x.number = {number})"
                    ),
                ))
            }
            _ => Err(value_error(v, "not a relation field")),
        }
    }

    /// Dates, times and numbers, which compare with `=`, `>`, `<=` etc.
    fn range(&mut self, field: &Field, op: Op, v: &Value) -> Result<String, OqlError> {
        let (column, pred) = match field.kind {
            Kind::Instant { column } => {
                let when = self.time(field, v)?;
                (column, instant_predicate(self.sql, column, op, when))
            }
            Kind::Day { column } => {
                let (op, day) = day_comparison(op, self.time(field, v)?);
                (
                    column,
                    format!(
                        "{column} {} {}",
                        sql_op(op),
                        self.sql.bind(Param::Date(day))
                    ),
                )
            }
            Kind::Number { column } => {
                let text = literal(field, v)?;
                let n: f64 = text
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n: &f64| n.is_finite())
                    .ok_or_else(|| {
                        value_error(v, format!("{text:?} is not a number"))
                            .hint("e.g. estimate >= 3")
                    })?;
                (
                    column,
                    format!("{column} {} {}", sql_op(op), self.sql.bind(Param::Float(n))),
                )
            }
            _ => return Err(value_error(v, "not a range field")),
        };
        Ok(if field.nullable {
            guarded(column, &pred)
        } else {
            pred
        })
    }

    /// Fields matched by name or id, with `~` searching the given columns.
    fn named(
        &mut self,
        (field, kind): (&Field, NameKind),
        op: Op,
        v: &Value,
        id_column: &str,
        search: &[&str],
        by_name: impl FnOnce(&mut Sql, String) -> String,
    ) -> Result<String, OqlError> {
        let text = literal(field, v)?;
        if op == Op::Contains {
            let pattern = self.sql.bind_contains(&text);
            return Ok(join(
                search
                    .iter()
                    .map(|c| format!("{c} ILIKE {pattern}"))
                    .collect(),
                " OR ",
            ));
        }
        if let Ok(id) = Uuid::try_parse(&text) {
            return Ok(format!("{id_column} = {}", self.sql.bind(Param::Uuid(id))));
        }
        self.names.push(NameRef {
            kind,
            value: text.clone(),
            position: v.start,
            length: v.end - v.start,
        });
        Ok(by_name(self.sql, text))
    }

    /// Bind the project key and number of an issue key like `OXI-12`.
    fn issue_key(&mut self, v: &Value, text: &str) -> Result<(String, String), OqlError> {
        let (key, number) = parse_issue_key(text).ok_or_else(|| {
            value_error(v, format!("{text:?} is not an issue key"))
                .hint("issue keys look like OXI-12")
        })?;
        Ok((self.sql.bind_text(key), self.sql.bind(Param::Int(number))))
    }

    /// Check a call to a known function: argument count and return type.
    fn function(
        field: &Field,
        v: &Value,
        wants: Returns,
    ) -> Result<Option<(&'static fields::Function, Vec<Value>)>, OqlError> {
        let ValueKind::Call { name, args } = &v.kind else {
            return Ok(None);
        };
        match fields::find_function(name) {
            Some(f) if f.returns == wants => {
                let max_args = usize::from(f.signature.contains('['));
                if args.len() > max_args {
                    return Err(value_error(
                        v,
                        format!(
                            "{}() takes {}",
                            f.name,
                            if max_args == 0 {
                                "no arguments".to_owned()
                            } else {
                                "at most one argument, an offset like -1w".to_owned()
                            }
                        ),
                    ));
                }
                Ok(Some((f, args.clone())))
            }
            _ => Err(misplaced_call(field, v, name)),
        }
    }

    /// `column` is the user given by `v` (`me()`, a user id, a username or display name).
    fn user_is(&mut self, field: &Field, column: &str, v: &Value) -> Result<String, OqlError> {
        if Self::function(field, v, Returns::User)?.is_some() {
            return Ok(format!("{column} = {USER}"));
        }
        let text = literal(field, v)?;
        if let Ok(id) = Uuid::try_parse(&text) {
            return Ok(format!("{column} = {}", self.sql.bind(Param::Uuid(id))));
        }
        // A username through its blind index, a display name through the directory.
        let bidx = self.sql.bind(Param::Bytes(
            name::username_index(&self.ctx.key, &text).to_vec(),
        ));
        let ids = self.people_matching(|p| Ok(p.ids_with_display_name(&text)))?;
        let ids = self.sql.bind(Param::UuidArray(ids));
        Ok(format!(
            "({column} IN (SELECT u.id FROM users u WHERE u.username_bidx = {bidx}) OR {column} = ANY({ids}))"
        ))
    }

    /// What `find` makes of the directory of people: nothing, and a note that
    /// the query needs it, while it is not loaded (see [`Plan::needs_people`]).
    fn people_matching(
        &mut self,
        find: impl FnOnce(&Snapshot) -> Result<Vec<Uuid>, OqlError>,
    ) -> Result<Vec<Uuid>, OqlError> {
        if let Some(people) = self.ctx.people.as_deref() {
            find(people)
        } else {
            self.needs_people = true;
            Ok(Vec::new())
        }
    }

    /// A date or time value, within years 1 to 9999 (what the database stores).
    fn time(&self, field: &Field, v: &Value) -> Result<When, OqlError> {
        let when = self.time_unchecked(field, v)?;
        let year = match when {
            When::Day(d) => d.year(),
            When::Instant(t) => t.year(),
        };
        if (1..=9999).contains(&year) {
            Ok(when)
        } else {
            Err(value_error(v, "that date is out of range")
                .hint("dates must be between the years 1 and 9999"))
        }
    }

    fn time_unchecked(&self, field: &Field, v: &Value) -> Result<When, OqlError> {
        let bad = |msg: String| value_error(v, msg);
        if let Some((f, args)) = Self::function(field, v, Returns::Time)? {
            let base = match args.first() {
                Some(arg) => {
                    let Some(offset) = arg.text() else {
                        return Err(value_error(
                            arg,
                            format!("the argument of {}() must be an offset like -1w", f.name),
                        )
                        .hint(format!("e.g. {}(-1w)", f.name)));
                    };
                    dates::shift(self.ctx.now, offset)
                        .map_err(|m| value_error(arg, m).hint("offsets look like -1w or +2d"))?
                }
                None => self.ctx.now,
            };
            let period = |name: &str| match name
                .trim_start_matches("startOf")
                .trim_start_matches("endOf")
            {
                "Day" => Period::Day,
                "Week" => Period::Week,
                "Month" => Period::Month,
                _ => Period::Year,
            };
            let out_of_range = || bad("that date is out of range".into());
            return Ok(match f.name {
                "now" => When::Instant(base),
                "today" => When::Day(base.date_naive()),
                n if n.starts_with("startOf") => {
                    When::Instant(dates::start_of(base, period(n)).ok_or_else(out_of_range)?)
                }
                n => When::Instant(dates::end_of(base, period(n)).ok_or_else(out_of_range)?),
            });
        }
        let text = literal(field, v)?;
        if text.starts_with(|c: char| c.is_ascii_digit())
            && dates::shift(self.ctx.now, &format!("-{text}")).is_ok()
        {
            return Err(bad("relative dates start with + or -".into()).hint(format!(
                "use -{text} for the past or +{text} for the future"
            )));
        }
        if dates::is_relative(&text) {
            return dates::shift(self.ctx.now, &text)
                .map(When::Instant)
                .map_err(|m| bad(m).hint("relative dates look like -7d, -2w or +1d"));
        }
        dates::literal(&text).ok_or_else(|| {
            bad(format!("{text:?} is not a date")).hint(
                "use a date like 2026-01-15, a relative date like -7d, or a function like startOfWeek()",
            )
        })
    }

    fn ext(&mut self, field: &Field, e: &ExtField, v: &Value) -> Result<String, OqlError> {
        if let ValueKind::Call { name, args } = &v.kind {
            let f = e
                .functions
                .iter()
                .find(|f| f.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| misplaced_call(field, v, name))?;
            if !args.is_empty() {
                return Err(value_error(v, format!("{}() takes no arguments", f.name)));
            }
            return Ok(ext_related(e, &f.condition.replace("{user}", USER)));
        }
        let text = literal(field, v)?;
        Ok(if let Ok(id) = Uuid::try_parse(&text) {
            let id = self.sql.bind(Param::Uuid(id));
            ext_related(e, &e.by_id.replace("{id}", &id))
        } else {
            let name = self.sql.bind_text(text);
            ext_related(e, &e.by_name.replace("{name}", &name))
        })
    }
}

/// A contributed field's rows meeting `condition` exist for issue `i`.
/// Generated here, never by the contributor: rows are restricted to the
/// visible projects first, and their content is only tested inside the
/// CASE that checks the project (see `ext` and `guard::visible_first`).
fn ext_related(e: &ExtField, condition: &str) -> String {
    let exists = e
        .sources
        .iter()
        .map(|s| {
            format!(
                "EXISTS (SELECT 1 FROM {from} WHERE {link} AND {project} = ANY({VISIBLE_PROJECTS})
                   AND CASE WHEN {project} = ANY({VISIBLE_PROJECTS})
                            THEN ({filter}) AND ({condition}) ELSE false END)",
                from = s.from,
                link = s.link,
                project = s.project,
                filter = s.filter,
            )
        })
        .collect();
    join(exists, " OR ")
}

/// `field IS EMPTY`.
fn empty_sql(field: &Field) -> String {
    match field.kind {
        Kind::User { column, .. } => format!("{column} IS NULL"),
        Kind::Instant { column } | Kind::Day { column } | Kind::Number { column } => {
            format!("{column} IS NULL")
        }
        Kind::Watcher => {
            "NOT EXISTS (SELECT 1 FROM issue_watchers w WHERE w.issue_id = i.id)".into()
        }
        Kind::Label => "cardinality(i.labels) = 0".into(),
        Kind::Parent => "i.parent_id IS NULL".into(),
        Kind::Text { columns } => join(
            columns.iter().map(|c| format!("{c} = ''")).collect(),
            " AND ",
        ),
        Kind::Ext(e) => format!("(NOT {})", ext_related(e, e.empty)),
        // Never reached: these fields are not nullable.
        Kind::Project
        | Kind::Key
        | Kind::Status
        | Kind::Category
        | Kind::IssueType
        | Kind::Priority
        | Kind::Comment
        | Kind::SortOnly => "false".into(),
    }
}

/// A literal value (quoted or a word); functions are rejected.
fn literal(field: &Field, v: &Value) -> Result<String, OqlError> {
    match &v.kind {
        ValueKind::Quoted(s) | ValueKind::Word(s) => Ok(s.clone()),
        ValueKind::Call { name, .. } => Err(misplaced_call(field, v, name)),
        ValueKind::Empty => Err(value_error(v, "expected a value")),
    }
}

fn misplaced_call(field: &Field, v: &Value, name: &str) -> OqlError {
    if let Some((_, message)) = super::ext::PLANNED
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
    {
        return value_error(v, *message);
    }
    if let Some(owner) = fields::all().find(|f| match f.kind {
        Kind::Ext(e) => e
            .functions
            .iter()
            .any(|x| x.name.eq_ignore_ascii_case(name)),
        _ => false,
    }) {
        return value_error(
            v,
            format!(
                "{name}() can only be used with `{}`, not `{}`",
                owner.name, field.name
            ),
        )
        .hint(format!("e.g. {} IN {name}()", owner.name));
    }
    match fields::find_function(name) {
        Some(f) => value_error(
            v,
            format!("{}() cannot be used with `{}`", f.name, field.name),
        ),
        None => value_error(v, format!("unknown function {name}()"))
            .did_you_mean(name, fields::function_names()),
    }
}

/// The index of `v` among `options` (case-insensitive; spaces and dashes
/// count as underscores, and `to do` is `todo`).
fn choice(field: &Field, v: &Value, options: &[&str]) -> Result<usize, OqlError> {
    let text = literal(field, v)?;
    let norm = text.trim().to_lowercase().replace([' ', '-'], "_");
    let norm = if norm == "to_do" {
        "todo".to_owned()
    } else {
        norm
    };
    options.iter().position(|o| *o == norm).ok_or_else(|| {
        value_error(v, format!("unknown {} {text:?}", field.name))
            .did_you_mean(&text, options.iter().copied())
            .with_default_hint(&format!("use one of: {}", options.join(", ")))
    })
}

impl OqlError {
    fn with_default_hint(self, hint: &str) -> Self {
        if self.hint.is_some() {
            self
        } else {
            self.hint(hint)
        }
    }
}

/// Longest word list a text search uses.
pub const MAX_WORDS: usize = 8;

/// Every word of `text` appears in one of `columns` (case-insensitive, as a
/// substring). Uses the trigram indexes. `None` when there are no words.
///
/// A word that is an email address is not a substring: the text holds
/// references, not addresses (`crate::pi`), so it matches the rows that
/// mention that exact address (through its blind index). The words around it
/// still match as usual; a fragment of an address matches nothing.
pub fn text_match(sql: &mut Sql, columns: &[&str], text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().take(MAX_WORDS).collect();
    if words.is_empty() {
        return None;
    }
    let terms = words
        .into_iter()
        .map(|w| {
            let addresses = sql
                .key
                .as_ref()
                .map(|key| crate::pi::search::indexes(key, w))
                .unwrap_or_default();
            if addresses.is_empty() {
                let pattern = sql.bind_contains(w);
                return join(
                    columns
                        .iter()
                        .map(|c| format!("{c} ILIKE {pattern}"))
                        .collect(),
                    " OR ",
                );
            }
            join(
                addresses
                    .into_iter()
                    .map(|bidx| {
                        let bidx = sql.bind(Param::Bytes(bidx));
                        // The set of hits is limited to the visible projects (the
                        // placeholder is bound by the time the statement is).
                        let visible = sql
                            .visible_projects
                            .clone()
                            .unwrap_or_else(|| VISIBLE_PROJECTS.to_owned());
                        let lookup = if sql.address_by_row {
                            crate::pi::search::Lookup::Rows
                        } else {
                            crate::pi::search::Lookup::Set {
                                visible: Some(&visible),
                            }
                        };
                        join(
                            crate::pi::search::mentions_in(columns, &bidx, lookup),
                            " OR ",
                        )
                    })
                    .collect(),
                " AND ",
            )
        })
        .collect();
    Some(join(terms, " AND "))
}

/// Compare a `date` column (e.g. `due`) with a value, as a date comparison.
/// An instant stands for its day (UTC), except that `<` keeps the JQL
/// reading of a due date as the day's first moment, so `due < endOfWeek()`
/// includes Sunday. Otherwise `due = now()` is today, `due >= now()` today or
/// later (`>` or `=`), `due > now()` from tomorrow, `due <= now()` up to today.
fn day_comparison(op: Op, when: When) -> (Op, NaiveDate) {
    match when {
        When::Day(d) => (op, d),
        When::Instant(t) => {
            let d = t.date_naive();
            let midnight = t.time() == NaiveTime::MIN;
            let op = match op {
                // D 00:00 < t: before the day, or on it unless t is its midnight.
                Op::Lt if !midnight => Op::Le,
                other => other,
            };
            (op, d)
        }
    }
}

/// Compare a `timestamptz` column. A date-only value covers the whole day
/// (UTC): `= 2026-01-15` is that day, `> 2026-01-15` starts the day after.
fn instant_predicate(sql: &mut Sql, column: &str, op: Op, when: When) -> String {
    match when {
        When::Instant(t) => format!("{column} {} {}", sql_op(op), sql.bind(Param::Timestamp(t))),
        When::Day(d) => {
            let start = d.and_time(NaiveTime::MIN).and_utc();
            let next = d
                .checked_add_days(Days::new(1))
                .map_or(DateTime::<Utc>::MAX_UTC, |n| {
                    n.and_time(NaiveTime::MIN).and_utc()
                });
            let mut at = |t| sql.bind(Param::Timestamp(t));
            match op {
                Op::Gt => format!("{column} >= {}", at(next)),
                Op::Ge => format!("{column} >= {}", at(start)),
                Op::Lt => format!("{column} < {}", at(start)),
                Op::Le => format!("{column} < {}", at(next)),
                _ => {
                    let (s, n) = (at(start), at(next));
                    format!("({column} >= {s} AND {column} < {n})")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_people_in_the_results_are_ranked() {
        use crate::users::directory::Person;
        let people = Snapshot::new(
            (1..=4u128)
                .map(|n| {
                    Person::new(
                        Uuid::from_u128(n),
                        &format!("u{n}"),
                        &format!("Person {}", 5 - n),
                        None,
                    )
                })
                .collect(),
        );
        let mut sql = Sql::new(Uuid::nil());
        sql.rank_people(Some(&people));
        let full = people.display_ranks();
        let wanted = std::collections::HashSet::from([Uuid::from_u128(1), Uuid::from_u128(3)]);
        sql.restrict_ranks(&people, &wanted);
        let (Param::UuidArray(ids), Param::IntArray(ranks)) = (&sql.params[1], &sql.params[2])
        else {
            panic!("ranks are bound as arrays");
        };
        assert_eq!(ids.len(), 2, "two people, not everyone");
        for (id, rank) in ids.iter().zip(ranks) {
            let at = full.ids.iter().position(|i| i == id).unwrap();
            assert_eq!(*rank, full.ranks[at], "the rank is the one among everyone");
        }
    }

    fn ctx() -> Ctx {
        Ctx {
            now: DateTime::parse_from_rfc3339("2026-11-26T15:00:00Z")
                .expect("ts")
                .with_timezone(&Utc),
            ..Ctx::new(Uuid::nil(), &SecretKey::from_bytes([0; 32]))
        }
    }

    fn sql_of(oql: &str) -> (String, Vec<Param>) {
        let (plan, sql) = check(oql, &ctx()).unwrap_or_else(|e| panic!("{oql}: {e}"));
        (plan.predicate.unwrap_or_default(), sql.params)
    }

    fn err(oql: &str) -> OqlError {
        check(oql, &ctx()).map(|_| ()).expect_err(oql)
    }

    #[test]
    fn values_are_always_bound_never_interpolated() {
        let evil = "x'); DROP TABLE issues; --";
        for field in [
            "project", "status", "type", "assignee", "label", "summary", "text", "watcher",
            "reporter",
        ] {
            let ops = fields::find(field).expect("field").operators();
            let oql = [Op::Eq, Op::Contains]
                .into_iter()
                .filter(|o| ops.contains(o))
                .map(|o| format!("{field} {} \"{evil}\"", o.as_str()))
                .collect::<Vec<_>>()
                .join(" OR ");
            let (sql, params) = sql_of(&oql);
            assert!(!sql.contains("DROP"), "{field}: {sql}");
            assert!(!sql.contains('\''), "{field}: no literals in {sql}");
            // People are matched through a blind index and the directory:
            // the text itself is never bound.
            let person = matches!(field, "assignee" | "reporter" | "watcher");
            assert_eq!(
                params
                    .iter()
                    .any(|p| matches!(p, Param::Text(t) if t.contains("DROP"))),
                !person,
                "{field}"
            );
        }
    }

    #[test]
    fn unknown_fields_and_functions_are_rejected_with_hints() {
        let e = err("stauts = Done");
        assert_eq!((e.position, e.length), (0, 6));
        assert_eq!(e.hint.as_deref(), Some("did you mean `status`?"));
        let e = err("\"x; DROP\" = 1");
        assert!(
            e.message.contains("expected a field") || e.message.contains("unexpected"),
            "{e:?}"
        );
        let e = err("assignee = mee()");
        assert!(e.message.contains("unknown function"));
        assert_eq!(e.hint.as_deref(), Some("did you mean `me`?"));
        let e = err("created > startOfWek()");
        assert_eq!(e.hint.as_deref(), Some("did you mean `startOfWeek`?"));
        let e = err("status = me()");
        assert!(e.message.contains("cannot be used with `status`"));
        let e = err("created = currentSprint()");
        assert!(e.message.contains("only be used with `sprint`"), "{e:?}");
        let e = err("ORDER BY label");
        assert!(e.hint.unwrap().contains("sortable fields"));
        let e = err("rank = 1");
        assert!(e.message.contains("ORDER BY"));
    }

    #[test]
    fn operators_are_checked_per_field() {
        let e = err("status > Done");
        assert_eq!(e.position, 7);
        assert!(e.hint.unwrap().contains("use one of"));
        let e = err("status IS EMPTY");
        assert!(e.hint.unwrap().contains("always has a value"));
        assert!(check("assignee IS EMPTY", &ctx()).is_ok());
        assert!(check("assignee = EMPTY", &ctx()).is_ok());
        assert!(check("text = foo", &ctx()).is_err());
    }

    #[test]
    fn value_types_are_validated() {
        assert!(err("priority = hgh").hint.unwrap().contains("high"));
        assert!(err("category = doing").hint.is_some());
        assert!(check("category = \"in progress\"", &ctx()).is_ok());
        assert!(check("category = \"To Do\"", &ctx()).is_ok());
        assert!(err("key = banana").hint.unwrap().contains("OXI-12"));
        assert!(err("estimate > lots").message.contains("not a number"));
        assert!(err("estimate > NaN").message.contains("not a number"));
        assert!(err("created > yesterday").hint.unwrap().contains("-7d"));
        assert!(err("created > 7d").message.contains("start with"));
        assert!(err("created > startOfWeek(-1x)").message.contains("unit"));
        for oql in [
            "created > -9000y",
            "due < -100000M",
            "created > startOfYear(-100000y)",
            "due > +9000y",
        ] {
            assert!(err(oql).message.contains("out of range"), "{oql}");
        }
        assert!(err("assignee = me(1)").message.contains("no arguments"));
        assert!(err("text ~ \"   \"").message.contains("words"));
    }

    #[test]
    fn negation_is_two_valued() {
        let (sql, _) = sql_of("assignee != alice");
        assert!(
            sql.starts_with("(NOT (i.assignee_id IS NOT NULL AND"),
            "{sql}"
        );
        let (sql, _) = sql_of("label NOT IN (a, b)");
        assert!(
            sql.starts_with("(NOT (i.labels @> ARRAY[$2::text] OR"),
            "{sql}"
        );
    }

    #[test]
    fn me_binds_the_caller() {
        let (sql, params) = sql_of("assignee = me() OR watcher = currentUser()");
        assert!(sql.contains("i.assignee_id = $1::uuid"));
        assert!(sql.contains("w.user_id = $1::uuid"));
        assert_eq!(params, vec![Param::Uuid(Uuid::nil())]);
    }

    #[test]
    fn dates_cover_whole_days_and_relative_offsets() {
        let ts = |s: &str| {
            Param::Timestamp(
                DateTime::parse_from_rfc3339(s)
                    .expect("ts")
                    .with_timezone(&Utc),
            )
        };
        let (sql, params) = sql_of("created = 2026-01-15");
        assert_eq!(
            sql,
            "(i.created_at >= $2::timestamptz AND i.created_at < $3::timestamptz)"
        );
        assert_eq!(
            params[1..],
            [ts("2026-01-15T00:00:00Z"), ts("2026-01-16T00:00:00Z")]
        );
        let (_, params) = sql_of("created > -7d");
        assert_eq!(params[1], ts("2026-11-19T15:00:00Z"));
        let (_, params) = sql_of("updated >= startOfWeek()");
        assert_eq!(params[1], ts("2026-11-23T00:00:00Z"));
        let (_, params) = sql_of("updated >= startOfWeek(-1w)");
        assert_eq!(params[1], ts("2026-11-16T00:00:00Z"));
        let (sql, params) = sql_of("due <= endOfWeek()");
        assert_eq!(sql, "(i.due_date IS NOT NULL AND i.due_date <= $2::date)");
        assert_eq!(
            params[1],
            Param::Date(NaiveDate::from_ymd_opt(2026, 11, 29).expect("d"))
        );
        let (sql, _) = sql_of("resolved > \"2026-01-15 10:00\"");
        assert!(sql.starts_with("(i.resolved_at IS NOT NULL AND i.resolved_at >"));
    }

    #[test]
    fn priorities_compare_by_rank() {
        let (sql, params) = sql_of("priority >= high");
        assert!(
            sql.contains("array_position") && sql.ends_with(">= $2::int8"),
            "{sql}"
        );
        assert_eq!(params[1], Param::Int(4));
    }

    #[test]
    fn text_search_needs_every_word() {
        let (sql, params) = sql_of("\"login  timeout\"");
        assert_eq!(
            sql,
            "((i.summary ILIKE $2::text OR i.description ILIKE $2::text) AND (i.summary ILIKE $3::text OR i.description ILIKE $3::text))"
        );
        assert_eq!(params[1], Param::Text("%login%".into()));
        let (_, params) = sql_of("summary ~ \"100%_done\"");
        assert_eq!(params[1], Param::Text("%100\\%\\_done%".into()));
    }

    #[test]
    fn narrowing_by_project_does_not_buy_budget() {
        // Measured: `project = X AND ...` does not make text conditions
        // cheaper (Postgres still matches the text of every visible issue),
        // so it earns no discount, and the hint does not suggest it.
        let heavy = (1..=9)
            .map(|n| format!("description ~ \"e{n}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let e = err(&format!("project = WEB AND ({heavy})"));
        assert!(e.message.contains("too expensive"));
        assert!(!e.hint.unwrap_or_default().contains("project"));
    }

    #[test]
    fn expensive_queries_are_rejected() {
        let heavy = (1..=100)
            .map(|n| format!("text ~ \"e{n}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let e = err(&heavy);
        assert!(e.message.contains("too expensive"), "{e:?}");
        assert!(e.hint.unwrap().contains("fewer conditions"));
        let labels = (1..=40)
            .map(|n| format!("label ~ x{n}"))
            .collect::<Vec<_>>()
            .join(" OR ");
        assert!(err(&labels).message.contains("too expensive"));
        // Ordinary queries are far below the budget.
        let (plan, _) = check(
            "project = OXI AND text ~ \"login timeout page\" AND label IN (a, b, c) AND assignee = me()",
            &ctx(),
        )
        .expect("ok");
        assert!(plan.cost < MAX_COST / 2, "{}", plan.cost);
        let list = format!(
            "key IN ({})",
            (1..=200)
                .map(|n| format!("OXI-{n}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(check(&list, &ctx()).is_ok(), "exact lists stay affordable");
    }

    #[test]
    fn jira_habits_get_helpful_messages() {
        let e = err("resolution = Unresolved");
        assert!(e.hint.unwrap().contains("resolved IS EMPTY"));
        for f in [
            "membersOf(devs)",
            "standardIssueTypes()",
            "linkedIssues(OXI-1)",
        ] {
            for oql in [
                format!("key IN ({f})"),
                format!("key in {f}"),
                format!("sprint in {f}"),
                format!("type NOT IN {f}"),
            ] {
                let e = err(&oql);
                assert!(e.message.contains("not supported"), "{oql}: {e:?}");
            }
        }
        // Without a function, `IN` still needs a list.
        assert!(err("key IN OXI-1").message.contains("expected `(`"));
        let (plan, sql) = check("summary ~ \"log*\"", &ctx()).expect("ok");
        assert_eq!(sql.params[1], Param::Text("%log%".into()));
        assert_eq!(plan.warnings.len(), 1);
        assert!(plan.warnings[0].message.contains("wildcard"));
        let e = err("created > startOfWeek(startOfDay())");
        assert!(e.message.contains("offset like -1w"), "{e:?}");
        assert_eq!(e.hint.as_deref(), Some("e.g. startOfWeek(-1w)"));
        let (sql, _) = sql_of("comment ~ \"needs review\"");
        assert!(
            sql.starts_with("EXISTS (SELECT 1 FROM comments c JOIN issues ci"),
            "{sql}"
        );
        // Comment text is only compared once the issue is known to be visible.
        let case = sql.find("CASE WHEN ci.project_id = ANY(").expect("guard");
        assert!(case < sql.find("ILIKE").expect("match"), "{sql}");
    }

    #[test]
    fn date_fields_compare_with_instants_like_jira() {
        let day = |s: &str| Param::Date(NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("d"));
        // now = Thursday 2026-11-26 15:00; endOfWeek = Sunday 29th 23:59:59.999999.
        for (oql, expected_sql, expected_day) in [
            ("due < endOfWeek()", "i.due_date <= $2::date", "2026-11-29"),
            ("due < endOfDay()", "i.due_date <= $2::date", "2026-11-26"),
            ("due <= now()", "i.due_date <= $2::date", "2026-11-26"),
            ("due > now()", "i.due_date > $2::date", "2026-11-26"),
            ("due >= now()", "i.due_date >= $2::date", "2026-11-26"),
            (
                "due >= startOfWeek()",
                "i.due_date >= $2::date",
                "2026-11-23",
            ),
            ("due < startOfWeek()", "i.due_date < $2::date", "2026-11-23"),
            ("due = now()", "i.due_date = $2::date", "2026-11-26"),
            ("due < 2026-11-29", "i.due_date < $2::date", "2026-11-29"),
        ] {
            let (sql, params) = sql_of(oql);
            assert_eq!(
                sql,
                format!("(i.due_date IS NOT NULL AND {expected_sql})"),
                "{oql}"
            );
            assert_eq!(params[1], day(expected_day), "{oql}");
        }
    }

    #[test]
    fn contributed_fields_compile_with_bound_placeholders_and_the_guard() {
        use super::super::ext::{ExtFunction, ExtSource};
        static SPRINT: Field = Field {
            name: "sprint",
            aliases: &[],
            doc: "",
            kind: Kind::Ext(&ExtField {
                sources: &[ExtSource {
                    from: "sprint_issues si JOIN sprints sp ON sp.id = si.sprint_id",
                    link: "si.issue_id = i.id",
                    project: "si.project_id",
                    filter: "true",
                }],
                by_id: "sp.id = {id}",
                by_name: "lower(sp.name) = lower({name})",
                empty: "true",
                functions: &[ExtFunction {
                    name: "currentSprint",
                    doc: "",
                    condition: "sp.state = 'active' AND sp.owner = {user}",
                }],
                suggest: None,
                related_rows: true,
            }),
            nullable: true,
            sort: &[],
        };
        let value = |oql: &str| -> Value {
            let q = super::super::parser::parse(oql).expect("parse");
            match q.filter {
                Some(Expr::Clause(Clause {
                    operand: Operand::One(v),
                    ..
                })) => v,
                other => panic!("{other:?}"),
            }
        };
        let ctx = ctx();
        let mut sql = Sql::new(ctx.user_id);
        let mut c = Compiler {
            ctx: &ctx,
            sql: &mut sql,
            cost: 0,
            warnings: Vec::new(),
            related_fields: Vec::new(),
            names: Vec::new(),
            needs_people: false,
        };
        let by_fn = c
            .predicate(&SPRINT, Op::Eq, &value("x = currentsprint()"))
            .expect("fn");
        assert!(by_fn.contains("sp.owner = $1::uuid"), "{by_fn}");
        let by_name = c
            .predicate(&SPRINT, Op::Eq, &value("x = \"Sprint '1\""))
            .expect("name");
        assert!(by_name.contains("lower($2::text)"), "{by_name}");
        let by_id = c
            .predicate(&SPRINT, Op::Eq, &value(&format!("x = {}", Uuid::nil())))
            .expect("id");
        assert!(by_id.contains("sp.id = $3::uuid"), "{by_id}");
        // The search, not the contributor, restricts related rows to visible
        // projects and tests their content only inside the CASE guard.
        for generated in [&by_fn, &by_name, &by_id] {
            let guard = format!("CASE WHEN si.project_id = ANY({VISIBLE_PROJECTS})");
            let at = generated.find(&guard).expect("guard");
            assert!(generated.contains(&format!("si.project_id = ANY({VISIBLE_PROJECTS})")));
            for content in ["sp.state", "lower(sp.name)", "sp.id = $"] {
                if let Some(pos) = generated.find(content) {
                    assert!(at < pos, "{content} before the guard: {generated}");
                }
            }
        }
        assert!(empty_sql(&SPRINT).starts_with("(NOT EXISTS"));
        let e = c
            .predicate(&SPRINT, Op::Eq, &value("x = me()"))
            .unwrap_err();
        assert!(e.message.contains("cannot be used with `sprint`"), "{e:?}");
        assert_eq!(
            sql.params,
            [
                Param::Uuid(Uuid::nil()),
                Param::Text("Sprint '1".into()),
                Param::Uuid(Uuid::nil())
            ]
        );
    }

    #[test]
    fn order_by_expands_fields_and_defaults_to_newest() {
        let (plan, _) = check("ORDER BY key DESC, priority", &ctx()).expect("ok");
        let cols: Vec<_> = plan
            .order
            .iter()
            .map(|o| (o.part.sql, o.descending))
            .collect();
        assert_eq!(
            cols,
            vec![
                ("p.key", true),
                ("i.number", true),
                (PRIORITY_ORDINAL, false)
            ]
        );
        assert_eq!(plan.order_id, "key:d,priority:a");
        let (plan, _) = check("", &ctx()).expect("ok");
        assert_eq!(plan.order_id, "created:d");
        assert!(plan.predicate.is_none());
    }
}
