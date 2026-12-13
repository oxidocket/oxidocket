// SPDX-License-Identifier: MPL-2.0

//! Autocomplete, the pure part: work out what may be typed at the cursor
//! (a field, an operator, a value of some field, a keyword...) and offer
//! the suggestions that need no database. `search::suggest` adds values
//! from the database (statuses, users, labels, projects).
//!
//! It never fails: any text, even broken, yields some context.

use serde::Serialize;
use utoipa::ToSchema;

use super::{
    fields::{self, CATEGORIES, Field, Kind, PRIORITIES, Returns},
    lexer::{self, Tok, Token, quote_if_needed},
};

/// What the token at the cursor is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    Field,
    Operator(&'static Field),
    Value(&'static Field),
    Keywords(Vec<&'static str>),
    SortField,
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub expect: Expect,
    /// What has been typed of the current token (unquoted).
    pub prefix: String,
    /// The character range a chosen suggestion replaces.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    Field,
    Operator,
    Keyword,
    Function,
    Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Suggestion {
    /// What to show.
    pub label: String,
    /// What to insert in place of the replaced range (quoted when needed).
    pub insert: String,
    pub kind: SuggestionKind,
    /// Extra information, e.g. a field's description or a status's projects.
    pub detail: Option<String>,
}

impl Suggestion {
    pub fn new(
        kind: SuggestionKind,
        label: impl Into<String>,
        insert: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            label: label.into(),
            insert: insert.into(),
            kind,
            detail,
        }
    }

    /// A value, quoted for insertion when needed.
    pub fn value(label: &str, detail: Option<String>) -> Self {
        Self::new(SuggestionKind::Value, label, quote_if_needed(label), detail)
    }
}

#[derive(Debug, Clone, Copy)]
enum State {
    Term,
    Op(&'static Field),
    NotIn(&'static Field),
    Is(&'static Field),
    Value(&'static Field),
    ListOpen(&'static Field),
    ListValue(&'static Field),
    ListNext(&'static Field),
    After,
    OrderBy,
    SortField,
    SortNext,
    /// Unrecognised input (e.g. an unknown field): offer nothing.
    Lost,
}

/// Analyse `input` with the cursor at character `cursor` (clamped).
pub fn analyze(input: &str, cursor: usize) -> Context {
    let len = input.chars().count();
    let cursor = cursor.min(len);
    let tokens = lexer::tokenize(input, true).unwrap_or_default();
    // The token being typed: a word or string the cursor is inside or just after.
    let current = tokens.iter().position(|t| match &t.tok {
        Tok::Word(_) => t.start < cursor && cursor <= t.end,
        Tok::Str { closed, .. } => t.start < cursor && (cursor < t.end || !closed),
        _ => false,
    });
    let (start, end, prefix) = match current.map(|i| &tokens[i]) {
        Some(t) => {
            let chars: Vec<char> = input.chars().collect();
            let skip = usize::from(matches!(t.tok, Tok::Str { .. }));
            let typed: String = chars[(t.start + skip).min(cursor)..cursor].iter().collect();
            (t.start, t.end, typed)
        }
        None => (cursor, cursor, String::new()),
    };
    let before: Vec<&Token> = tokens.iter().filter(|t| t.end <= start).collect();
    let (state, depth) = run(&before);
    let expect = match state {
        State::Term => Expect::Field,
        State::Op(f) => Expect::Operator(f),
        State::NotIn(_) => Expect::Keywords(vec!["IN"]),
        State::Is(_) => Expect::Keywords(vec!["EMPTY", "NOT EMPTY"]),
        State::Value(f) | State::ListValue(f) => Expect::Value(f),
        State::ListOpen(_) => Expect::Keywords(vec!["("]),
        State::ListNext(_) => Expect::Keywords(vec![",", ")"]),
        State::After if depth > 0 => Expect::Keywords(vec!["AND", "OR", ")"]),
        State::After => Expect::Keywords(vec!["AND", "OR", "ORDER BY"]),
        State::OrderBy => Expect::Keywords(vec!["BY"]),
        State::SortField => Expect::SortField,
        State::SortNext => Expect::Keywords(vec!["ASC", "DESC", ","]),
        State::Lost => Expect::Nothing,
    };
    Context {
        expect,
        prefix,
        start,
        end,
    }
}

/// Run the grammar over complete tokens; returns the state and paren depth.
fn run(tokens: &[&Token]) -> (State, usize) {
    let mut state = State::Term;
    let mut depth = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        let kw = |k: &str| t.is_kw(k);
        state = match state {
            State::Term => match &t.tok {
                Tok::LParen => {
                    depth += 1;
                    State::Term
                }
                Tok::Str { .. } => State::After,
                Tok::Cmp(lexer::CmpToken::Contains) => {
                    fields::find("text").map_or(State::Lost, State::Value)
                }
                Tok::Word(_) if kw("NOT") => State::Term,
                Tok::Word(_) if kw("ORDER") => State::OrderBy,
                Tok::Word(w) => fields::find(w).map_or(State::Lost, State::Op),
                _ => State::Lost,
            },
            State::Op(f) => match &t.tok {
                Tok::Cmp(_) => State::Value(f),
                Tok::Word(_) if kw("IN") => State::ListOpen(f),
                Tok::Word(_) if kw("NOT") => State::NotIn(f),
                Tok::Word(_) if kw("IS") => State::Is(f),
                _ => State::Lost,
            },
            State::NotIn(f) if kw("IN") => State::ListOpen(f),
            State::Is(f) if kw("NOT") => State::Is(f),
            State::Is(_) if kw("EMPTY") || kw("NULL") => State::After,
            State::ListOpen(f) if t.tok == Tok::LParen => State::ListValue(f),
            State::Value(f) | State::ListValue(f) => {
                let in_list = matches!(state, State::ListValue(_));
                if matches!(t.tok, Tok::Word(_))
                    && tokens.get(i + 1).is_some_and(|n| n.tok == Tok::LParen)
                {
                    // A function call: skip its arguments.
                    let mut level = 0usize;
                    i += 1;
                    while i < tokens.len() {
                        match tokens[i].tok {
                            Tok::LParen => level += 1,
                            Tok::RParen => {
                                level -= 1;
                                if level == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    if i >= tokens.len() {
                        return (State::Lost, depth); // inside the call's arguments
                    }
                }
                match t.tok {
                    Tok::Word(_) | Tok::Str { .. } if in_list => State::ListNext(f),
                    Tok::Word(_) | Tok::Str { .. } => State::After,
                    _ => State::Lost,
                }
            }
            State::ListNext(f) => match t.tok {
                Tok::Comma => State::ListValue(f),
                Tok::RParen => State::After,
                _ => State::Lost,
            },
            State::After => match &t.tok {
                Tok::Word(_) if kw("AND") || kw("OR") => State::Term,
                Tok::Word(_) if kw("ORDER") => State::OrderBy,
                Tok::RParen if depth > 0 => {
                    depth -= 1;
                    State::After
                }
                _ => State::Lost,
            },
            State::OrderBy if kw("BY") => State::SortField,
            State::SortField if matches!(t.tok, Tok::Word(_)) => State::SortNext,
            State::SortNext => match t.tok {
                Tok::Comma => State::SortField,
                Tok::Word(_) if kw("ASC") || kw("DESC") => State::SortNext,
                _ => State::Lost,
            },
            _ => State::Lost,
        };
        i += 1;
    }
    (state, depth)
}

fn matches_prefix(candidate: &str, prefix: &str) -> bool {
    candidate.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// Suggestions that need no database, best first.
pub fn static_suggestions(ctx: &Context) -> Vec<Suggestion> {
    use SuggestionKind as K;
    let p = ctx.prefix.as_str();
    let mut out: Vec<Suggestion> = match &ctx.expect {
        Expect::Field => {
            let mut v: Vec<Suggestion> = fields::all()
                .filter(|f| f.filterable() && matches_prefix(f.name, p))
                .map(|f| Suggestion::new(K::Field, f.name, f.name, Some(f.doc.to_owned())))
                .collect();
            if v.is_empty()
                && let Some(c) =
                    super::closest(p, fields::all().filter(|f| f.filterable()).map(|f| f.name))
            {
                v.push(Suggestion::new(
                    K::Field,
                    c,
                    c,
                    Some(format!("did you mean `{c}`?")),
                ));
            }
            if matches_prefix("NOT", p) {
                v.push(Suggestion::new(K::Keyword, "NOT", "NOT", None));
            }
            v
        }
        Expect::Operator(f) => f
            .operators()
            .into_iter()
            .map(|o| Suggestion::new(K::Operator, o.as_str(), o.as_str(), None))
            .filter(|s| p.is_empty() || matches_prefix(&s.label, p))
            .collect(),
        Expect::Keywords(kws) => kws
            .iter()
            .filter(|k| matches_prefix(k, p))
            .map(|k| Suggestion::new(K::Keyword, *k, *k, None))
            .collect(),
        Expect::SortField => fields::all()
            .filter(|f| !f.sort.is_empty() && matches_prefix(f.name, p))
            .map(|f| Suggestion::new(K::Field, f.name, f.name, Some(f.doc.to_owned())))
            .collect(),
        Expect::Value(f) => value_suggestions(f, p),
        Expect::Nothing => Vec::new(),
    };
    out.truncate(MAX_SUGGESTIONS);
    out
}

pub const MAX_SUGGESTIONS: usize = 25;

fn value_suggestions(f: &Field, p: &str) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let function = |name: &str, doc: &str| {
        Suggestion::new(SuggestionKind::Function, name, name, Some(doc.to_owned()))
    };
    match f.kind {
        Kind::Category => out.extend(
            CATEGORIES
                .iter()
                .filter(|c| matches_prefix(c, p))
                .map(|c| Suggestion::value(c, None)),
        ),
        Kind::Priority => out.extend(
            PRIORITIES
                .iter()
                .rev()
                .filter(|c| matches_prefix(c, p))
                .map(|c| Suggestion::value(c, None)),
        ),
        Kind::Ext(e) => out.extend(
            e.functions
                .iter()
                .filter(|x| matches_prefix(x.name, p))
                .map(|x| function(&format!("{}()", x.name), x.doc)),
        ),
        _ => {}
    }
    let wants = if f.takes_users() {
        Some(Returns::User)
    } else if f.takes_dates() {
        Some(Returns::Time)
    } else {
        None
    };
    if let Some(wants) = wants {
        out.extend(
            fields::FUNCTIONS
                .iter()
                .filter(|x| x.returns == wants && matches_prefix(x.name, p))
                .map(|x| function(&format!("{}()", x.name), x.doc)),
        );
    }
    if f.takes_dates() && (p.is_empty() || p.starts_with('-')) {
        for (rel, doc) in [
            ("-1d", "a day ago"),
            ("-7d", "a week ago"),
            ("-30d", "30 days ago"),
        ] {
            if matches_prefix(rel, p) {
                out.push(Suggestion::new(
                    SuggestionKind::Value,
                    rel,
                    rel,
                    Some(doc.to_owned()),
                ));
            }
        }
    }
    if f.nullable && matches_prefix("EMPTY", p) {
        out.push(Suggestion::new(
            SuggestionKind::Keyword,
            "EMPTY",
            "EMPTY",
            None,
        ));
    }
    out
}

/// Where autocomplete values for a field come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueSource {
    Projects,
    Statuses,
    Types,
    Users,
    Labels,
    Issues,
    Ext(&'static super::ext::ExtSuggest),
}

pub fn value_source(f: &Field) -> Option<ValueSource> {
    match f.kind {
        Kind::Project => Some(ValueSource::Projects),
        Kind::Status => Some(ValueSource::Statuses),
        Kind::IssueType => Some(ValueSource::Types),
        Kind::User { .. } | Kind::Watcher => Some(ValueSource::Users),
        Kind::Label => Some(ValueSource::Labels),
        Kind::Key | Kind::Parent => Some(ValueSource::Issues),
        Kind::Ext(e) => e.suggest.as_ref().map(ValueSource::Ext),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_end(input: &str) -> Context {
        analyze(input, input.chars().count())
    }

    fn labels(input: &str) -> Vec<String> {
        static_suggestions(&at_end(input))
            .into_iter()
            .map(|s| s.label)
            .collect()
    }

    #[test]
    fn suggests_fields_at_the_start_and_after_connectives() {
        assert_eq!(at_end("").expect, Expect::Field);
        assert!(labels("sta").contains(&"status".to_owned()));
        let ctx = at_end("status = Done AND as");
        assert_eq!(ctx.expect, Expect::Field);
        assert_eq!((ctx.prefix.as_str(), ctx.start, ctx.end), ("as", 18, 20));
        assert_eq!(labels("status = Done AND as"), vec!["assignee"]);
        assert_eq!(labels("stauts")[0], "status");
        assert_eq!(at_end("(NOT ").expect, Expect::Field);
    }

    #[test]
    fn suggests_operators_for_the_field() {
        let ops = labels("assignee ");
        assert!(ops.contains(&"IS EMPTY".to_owned()) && ops.contains(&"=".to_owned()));
        assert!(!labels("status ").contains(&"IS EMPTY".to_owned()));
        assert_eq!(at_end("assignee NOT ").expect, Expect::Keywords(vec!["IN"]));
        assert_eq!(at_end("bogus ").expect, Expect::Nothing);
    }

    #[test]
    fn suggests_values_of_the_field() {
        let ctx = at_end("status = \"In Pro");
        assert!(matches!(ctx.expect, Expect::Value(f) if f.name == "status"));
        assert_eq!((ctx.prefix.as_str(), ctx.start), ("In Pro", 9));
        assert_eq!(labels("priority = h"), vec!["highest", "high"]);
        assert!(labels("assignee = ").contains(&"me()".to_owned()));
        assert!(labels("created > ").contains(&"startOfWeek()".to_owned()));
        assert!(labels("due < ").contains(&"-7d".to_owned()));
        let ctx = at_end("label IN (a, ");
        assert!(matches!(ctx.expect, Expect::Value(f) if f.name == "label"));
        assert_eq!(
            at_end("label IN (a ").expect,
            Expect::Keywords(vec![",", ")"])
        );
    }

    #[test]
    fn suggests_connectives_and_sorting() {
        assert_eq!(labels("status = Done "), vec!["AND", "OR", "ORDER BY"]);
        assert_eq!(labels("(status = Done "), vec!["AND", "OR", ")"]);
        assert_eq!(labels("assignee = me() "), vec!["AND", "OR", "ORDER BY"]);
        assert_eq!(labels("assignee IS NOT EMPTY o"), vec!["OR", "ORDER BY"]);
        assert_eq!(at_end("status = Done ORDER BY ").expect, Expect::SortField);
        assert!(labels("ORDER BY pri").contains(&"priority".to_owned()));
        assert_eq!(labels("ORDER BY priority "), vec!["ASC", "DESC", ","]);
        assert_eq!(at_end("ORDER BY priority DESC, ").expect, Expect::SortField);
    }

    #[test]
    fn cursor_in_the_middle_replaces_the_whole_word() {
        let input = "stat = Done";
        let ctx = analyze(input, 2);
        assert_eq!(ctx.expect, Expect::Field);
        assert_eq!((ctx.prefix.as_str(), ctx.start, ctx.end), ("st", 0, 4));
        let ctx = analyze("status = Done ", 999);
        assert_eq!(ctx.expect, Expect::Keywords(vec!["AND", "OR", "ORDER BY"]));
    }

    #[test]
    fn values_are_quoted_for_insertion() {
        let s = Suggestion::value("In Progress", None);
        assert_eq!(s.insert, "\"In Progress\"");
    }
}
