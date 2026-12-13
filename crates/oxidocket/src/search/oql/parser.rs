// SPDX-License-Identifier: MPL-2.0

//! Recursive-descent parser: tokens to an AST with character spans.
//!
//! ```text
//! query   := [or] [ORDER BY sort {"," sort}]
//! or      := and {OR and}
//! and     := unary {AND unary}
//! unary   := NOT unary | "(" or ")" | clause
//! clause  := STRING                      -- bare text search
//!          | "~" value                   -- text search
//!          | field op
//! op      := ("=" | "!=" | "~" | "!~" | ">" | ">=" | "<" | "<=") value
//!          | [NOT] IN "(" value {"," value} ")"
//!          | IS [NOT] EMPTY
//! value   := STRING | WORD | EMPTY | WORD "(" [value {"," value}] ")"
//! sort    := field [ASC | DESC]
//! ```
//!
//! Nesting depth, clause count, list length and sort keys are bounded, so a
//! hostile query cannot exhaust the stack or build a huge SQL statement.

use super::{
    OqlError,
    lexer::{self, CmpToken, Tok, Token},
};

pub const MAX_DEPTH: usize = 32;
pub const MAX_CLAUSES: usize = 100;
pub const MAX_LIST: usize = 200;
pub const MAX_SORT_KEYS: usize = 5;
pub const MAX_ARGS: usize = 4;

/// Reserved words (case-insensitive). Quote them to use them as values.
pub const KEYWORDS: &[&str] = &[
    "AND", "OR", "NOT", "IN", "IS", "EMPTY", "NULL", "ORDER", "BY", "ASC", "DESC",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Spanned<T> {
    pub value: T,
    pub start: usize,
    pub end: usize,
}

impl<T> Spanned<T> {
    fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Query {
    pub filter: Option<Expr>,
    pub order: Vec<SortKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Clause(Clause),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Contains,
    NotContains,
    Gt,
    Ge,
    Lt,
    Le,
    In,
    NotIn,
    IsEmpty,
    IsNotEmpty,
}

impl Op {
    pub const ALL: [Op; 12] = [
        Op::Eq,
        Op::Ne,
        Op::Contains,
        Op::NotContains,
        Op::Gt,
        Op::Ge,
        Op::Lt,
        Op::Le,
        Op::In,
        Op::NotIn,
        Op::IsEmpty,
        Op::IsNotEmpty,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Contains => "~",
            Self::NotContains => "!~",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::In => "IN",
            Self::NotIn => "NOT IN",
            Self::IsEmpty => "IS EMPTY",
            Self::IsNotEmpty => "IS NOT EMPTY",
        }
    }

    fn from_cmp(c: CmpToken) -> Self {
        match c {
            CmpToken::Eq => Self::Eq,
            CmpToken::Ne => Self::Ne,
            CmpToken::Contains => Self::Contains,
            CmpToken::NotContains => Self::NotContains,
            CmpToken::Gt => Self::Gt,
            CmpToken::Ge => Self::Ge,
            CmpToken::Lt => Self::Lt,
            CmpToken::Le => Self::Le,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    /// The field as written (resolved by the compiler).
    pub field: Spanned<String>,
    pub op: Spanned<Op>,
    pub operand: Operand,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// `IS EMPTY` / `IS NOT EMPTY`.
    None,
    One(Value),
    List(Vec<Value>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub kind: ValueKind,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ValueKind {
    /// Quoted text: always a literal.
    Quoted(String),
    /// An unquoted word: a name, number, key, date or relative date.
    Word(String),
    /// `EMPTY` or `NULL`.
    Empty,
    /// A function call such as `me()` or `startOfWeek(-1w)`.
    Call { name: String, args: Vec<Value> },
}

impl Value {
    /// The literal text of a word or quoted value.
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            ValueKind::Quoted(s) | ValueKind::Word(s) => Some(s),
            _ => None,
        }
    }

    pub fn width(&self) -> usize {
        self.end.saturating_sub(self.start)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SortKey {
    pub field: Spanned<String>,
    pub descending: bool,
}

/// Parse a query. An empty (or blank) query matches every visible issue.
pub fn parse(input: &str) -> Result<Query, OqlError> {
    let tokens = lexer::tokenize(input, false)?;
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
        clauses: 0,
        eof: input.chars().count(),
    };
    p.query()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    clauses: usize,
    /// Position reported for errors at the end of the input.
    eof: usize,
}

fn is_keyword(word: &str) -> bool {
    KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(word))
}

fn describe(t: &Token) -> String {
    match &t.tok {
        Tok::Word(w) => format!("`{w}`"),
        Tok::Str { value, .. } => format!("\"{value}\""),
        Tok::Cmp(c) => format!("`{}`", c.as_str()),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::Comma => "`,`".into(),
    }
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_kw(&self, kw: &str) -> bool {
        self.peek().is_some_and(|t| t.is_kw(kw))
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    /// Error at the current token (or the end of the query).
    fn error_here(&self, message: impl Into<String>) -> OqlError {
        match self.peek() {
            Some(t) => OqlError::new(message, t.start, t.end - t.start),
            None => OqlError::new(message, self.eof, 0),
        }
    }

    fn enter(&mut self) -> Result<(), OqlError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error_here(format!(
                "the query is nested too deeply (at most {MAX_DEPTH} levels)"
            )));
        }
        Ok(())
    }

    fn query(&mut self) -> Result<Query, OqlError> {
        let filter = if self.peek().is_none() || self.peek_kw("ORDER") {
            None
        } else {
            Some(self.or()?)
        };
        let mut order = Vec::new();
        if self.peek_kw("ORDER") {
            self.next();
            if !self.peek_kw("BY") {
                return Err(self
                    .error_here("expected BY after ORDER")
                    .hint("write `ORDER BY created DESC`"));
            }
            self.next();
            loop {
                order.push(self.sort_key()?);
                if order.len() > MAX_SORT_KEYS {
                    return Err(OqlError::new(
                        format!("at most {MAX_SORT_KEYS} sort keys"),
                        order.last().map_or(self.eof, |k| k.field.start),
                        0,
                    ));
                }
                if matches!(self.peek().map(|t| &t.tok), Some(Tok::Comma)) {
                    self.next();
                } else {
                    break;
                }
            }
        }
        if let Some(t) = self.peek() {
            let mut err = self.error_here(format!("unexpected {}", describe(t)));
            err = match &t.tok {
                Tok::RParen => err.hint("this `)` has no matching `(`"),
                Tok::Word(_) | Tok::Str { .. } | Tok::LParen
                    if filter.is_some() && order.is_empty() =>
                {
                    err.hint("join conditions with AND or OR")
                }
                _ if !order.is_empty() => err
                    .hint("separate sort keys with commas, e.g. `ORDER BY priority DESC, created`"),
                _ => err,
            };
            return Err(err);
        }
        Ok(Query { filter, order })
    }

    fn sort_key(&mut self) -> Result<SortKey, OqlError> {
        let Some(Token {
            tok: Tok::Word(w),
            start,
            end,
        }) = self.peek().cloned()
        else {
            return Err(self
                .error_here("expected a field to sort by")
                .hint("e.g. `ORDER BY priority DESC`"));
        };
        if is_keyword(&w) {
            return Err(self
                .error_here("expected a field to sort by")
                .hint("e.g. `ORDER BY priority DESC`"));
        }
        self.next();
        let descending = if self.peek_kw("DESC") {
            self.next();
            true
        } else {
            if self.peek_kw("ASC") {
                self.next();
            }
            false
        };
        Ok(SortKey {
            field: Spanned {
                value: w,
                start,
                end,
            },
            descending,
        })
    }

    fn or(&mut self) -> Result<Expr, OqlError> {
        let mut terms = vec![self.and()?];
        while self.peek_kw("OR") {
            self.next();
            terms.push(self.and()?);
        }
        Ok(if terms.len() == 1 {
            terms.remove(0)
        } else {
            Expr::Or(terms)
        })
    }

    fn and(&mut self) -> Result<Expr, OqlError> {
        let mut terms = vec![self.unary()?];
        while self.peek_kw("AND") {
            self.next();
            terms.push(self.unary()?);
        }
        Ok(if terms.len() == 1 {
            terms.remove(0)
        } else {
            Expr::And(terms)
        })
    }

    /// Each `NOT` and `(` is one level of nesting.
    fn unary(&mut self) -> Result<Expr, OqlError> {
        let nested =
            self.peek_kw("NOT") || matches!(self.peek().map(|t| &t.tok), Some(Tok::LParen));
        if !nested {
            return Ok(Expr::Clause(self.clause()?));
        }
        self.enter()?;
        let expr = if self.peek_kw("NOT") {
            self.next();
            Expr::Not(Box::new(self.unary()?))
        } else {
            let open = self.next().map_or(self.eof, |t| t.start);
            let inner = self.or()?;
            if !matches!(self.peek().map(|t| &t.tok), Some(Tok::RParen)) {
                let err = self.error_here("expected `)`");
                return Err(match self.peek() {
                    Some(_) => err.hint("join conditions with AND or OR"),
                    None => err.hint(format!("close the `(` opened at position {open}")),
                });
            }
            self.next();
            inner
        };
        self.depth -= 1;
        Ok(expr)
    }

    fn clause(&mut self) -> Result<Clause, OqlError> {
        self.clauses += 1;
        if self.clauses > MAX_CLAUSES {
            return Err(self.error_here(format!("too many conditions (at most {MAX_CLAUSES})")));
        }
        let Some(t) = self.peek().cloned() else {
            return Err(self
                .error_here("expected a condition")
                .hint("e.g. `status = Done`, or text in quotes to search for it"));
        };
        let text_field = |at: usize| Spanned {
            value: "text".to_owned(),
            start: at,
            end: at,
        };
        match &t.tok {
            // A bare quoted string searches summary and description.
            Tok::Str { .. } => {
                let value = self.value()?;
                Ok(Clause {
                    field: text_field(t.start),
                    op: Spanned {
                        value: Op::Contains,
                        start: t.start,
                        end: t.start,
                    },
                    operand: Operand::One(value),
                })
            }
            Tok::Cmp(CmpToken::Contains) => {
                self.next();
                let value = self.value()?;
                Ok(Clause {
                    field: text_field(t.start),
                    op: Spanned {
                        value: Op::Contains,
                        start: t.start,
                        end: t.end,
                    },
                    operand: Operand::One(value),
                })
            }
            Tok::Word(w) if !is_keyword(w) => {
                self.next();
                let field = Spanned {
                    value: w.clone(),
                    start: t.start,
                    end: t.end,
                };
                let (op, operand) = self.operator(&field)?;
                Ok(Clause { field, op, operand })
            }
            _ => Err(self
                .error_here(format!("expected a field name, found {}", describe(&t)))
                .hint("conditions look like `status = Done`")),
        }
    }

    fn operator(&mut self, field: &Spanned<String>) -> Result<(Spanned<Op>, Operand), OqlError> {
        let Some(t) = self.peek().cloned() else {
            return Err(self
                .error_here(format!("expected an operator after `{}`", field.value))
                .hint("e.g. `=`, `!=`, `~`, `IN (...)` or `IS EMPTY`"));
        };
        let spanned = |value, end| Spanned {
            value,
            start: t.start,
            end,
        };
        match &t.tok {
            Tok::Cmp(c) => {
                self.next();
                let value = self.value()?;
                Ok((spanned(Op::from_cmp(*c), t.end), Operand::One(value)))
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("IN") => {
                self.next();
                let list = self.list()?;
                Ok((spanned(Op::In, t.end), Operand::List(list)))
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("NOT") => {
                self.next();
                if !self.peek_kw("IN") {
                    return Err(self.error_here("expected IN after NOT").hint(format!(
                        "write `{} NOT IN (a, b)` or `NOT {} = a`",
                        field.value, field.value
                    )));
                }
                let end = self.next().map_or(t.end, |i| i.end);
                let list = self.list()?;
                Ok((spanned(Op::NotIn, end), Operand::List(list)))
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("IS") => {
                self.next();
                let negated = self.peek_kw("NOT");
                if negated {
                    self.next();
                }
                if !(self.peek_kw("EMPTY") || self.peek_kw("NULL")) {
                    return Err(self.error_here("expected EMPTY").hint(format!(
                        "write `{} IS EMPTY` or `{} IS NOT EMPTY`",
                        field.value, field.value
                    )));
                }
                let end = self.next().map_or(t.end, |e| e.end);
                let op = if negated { Op::IsNotEmpty } else { Op::IsEmpty };
                Ok((spanned(op, end), Operand::None))
            }
            _ => {
                let mut err = self.error_here(format!(
                    "expected an operator after `{}`, found {}",
                    field.value,
                    describe(&t)
                ));
                if let Tok::Word(w) = &t.tok {
                    err = err.did_you_mean(w, ["IN", "NOT", "IS"]);
                }
                if err.hint.is_none() {
                    err = err.hint("e.g. `=`, `!=`, `~`, `IN (...)` or `IS EMPTY`");
                }
                Err(err)
            }
        }
    }

    fn list(&mut self) -> Result<Vec<Value>, OqlError> {
        // JQL style `IN openSprints()`: a function call standing for a list.
        if matches!(self.peek().map(|t| &t.tok), Some(Tok::Word(_)))
            && matches!(
                self.tokens.get(self.pos + 1).map(|t| &t.tok),
                Some(Tok::LParen)
            )
        {
            return Ok(vec![self.value()?]);
        }
        if !matches!(self.peek().map(|t| &t.tok), Some(Tok::LParen)) {
            return Err(self
                .error_here("expected `(` to start a list")
                .hint("e.g. `status IN (Done, \"In Progress\")`"));
        }
        self.next();
        let mut values = vec![self.value()?];
        loop {
            match self.peek().map(|t| &t.tok) {
                Some(Tok::Comma) => {
                    self.next();
                    values.push(self.value()?);
                    if values.len() > MAX_LIST {
                        return Err(
                            self.error_here(format!("lists hold at most {MAX_LIST} values"))
                        );
                    }
                }
                Some(Tok::RParen) => {
                    self.next();
                    return Ok(values);
                }
                _ => {
                    return Err(self
                        .error_here("expected `,` or `)` in the list")
                        .hint("separate values with commas and close the list with `)`"));
                }
            }
        }
    }

    fn value(&mut self) -> Result<Value, OqlError> {
        let Some(t) = self.peek().cloned() else {
            return Err(self
                .error_here("expected a value")
                .hint("quote values that contain spaces, e.g. \"In Progress\""));
        };
        let value = match &t.tok {
            Tok::Str { value, .. } => {
                self.next();
                Value {
                    kind: ValueKind::Quoted(value.clone()),
                    start: t.start,
                    end: t.end,
                }
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("EMPTY") || w.eq_ignore_ascii_case("NULL") => {
                self.next();
                Value {
                    kind: ValueKind::Empty,
                    start: t.start,
                    end: t.end,
                }
            }
            Tok::Word(w) if is_keyword(w) => {
                return Err(self
                    .error_here(format!("expected a value, found the keyword `{w}`"))
                    .hint(format!("put it in quotes to use it as a value: \"{w}\"")));
            }
            Tok::Word(w) => {
                self.next();
                if matches!(self.peek().map(|t| &t.tok), Some(Tok::LParen)) {
                    // Each function call is one level of nesting.
                    self.enter()?;
                    let call = self.call(w.clone(), t.start)?;
                    self.depth -= 1;
                    call
                } else {
                    Value {
                        kind: ValueKind::Word(w.clone()),
                        start: t.start,
                        end: t.end,
                    }
                }
            }
            _ => {
                return Err(self
                    .error_here(format!("expected a value, found {}", describe(&t)))
                    .hint("quote values that contain spaces, e.g. \"In Progress\""));
            }
        };
        Ok(value)
    }

    fn call(&mut self, name: String, start: usize) -> Result<Value, OqlError> {
        self.next(); // "("
        let mut args = Vec::new();
        if matches!(self.peek().map(|t| &t.tok), Some(Tok::RParen)) {
            let end = self.next().map_or(self.eof, |t| t.end);
            return Ok(Value {
                kind: ValueKind::Call { name, args },
                start,
                end,
            });
        }
        loop {
            args.push(self.value()?);
            if args.len() > MAX_ARGS {
                return Err(self.error_here(format!("functions take at most {MAX_ARGS} arguments")));
            }
            match self.peek().map(|t| &t.tok) {
                Some(Tok::Comma) => {
                    self.next();
                }
                Some(Tok::RParen) => {
                    let end = self.next().map_or(self.eof, |t| t.end);
                    return Ok(Value {
                        kind: ValueKind::Call { name, args },
                        start,
                        end,
                    });
                }
                _ => {
                    return Err(self
                        .error_here(format!("expected `)` to close {name}("))
                        .hint(format!("write `{name}()`")));
                }
            }
        }
    }
}

/// The span of an error about a value, for the compiler.
pub fn value_error(v: &Value, message: impl Into<String>) -> OqlError {
    OqlError::new(message, v.start, v.width())
}

/// The span of an error about a field, for the compiler.
pub fn field_error(f: &Spanned<String>, message: impl Into<String>) -> OqlError {
    OqlError::new(message, f.start, f.len())
}

/// The span of an error about an operator, for the compiler.
pub fn op_error(o: &Spanned<Op>, message: impl Into<String>) -> OqlError {
    OqlError::new(message, o.start, o.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clause(e: &Expr) -> &Clause {
        match e {
            Expr::Clause(c) => c,
            other => panic!("not a clause: {other:?}"),
        }
    }

    #[test]
    fn parses_precedence_and_order_by() {
        let q = parse(
            "project = OXI AND (status = Done OR NOT label ~ ui) ORDER BY priority DESC, created",
        )
        .expect("parse");
        let Some(Expr::And(terms)) = &q.filter else {
            panic!("expected AND: {q:?}")
        };
        assert_eq!(clause(&terms[0]).field.value, "project");
        let Expr::Or(alts) = &terms[1] else {
            panic!("expected OR")
        };
        assert!(matches!(alts[1], Expr::Not(_)));
        assert_eq!(q.order.len(), 2);
        assert!(q.order[0].descending);
        assert!(!q.order[1].descending);
    }

    #[test]
    fn and_binds_tighter_than_or() {
        let q = parse("a = 1 OR b = 2 AND c = 3").expect("parse");
        let Some(Expr::Or(alts)) = q.filter else {
            panic!()
        };
        assert!(matches!(alts[1], Expr::And(_)));
    }

    #[test]
    fn parses_lists_empty_functions_and_bare_text() {
        let q = parse(r#"status NOT IN (Done, "In Progress") AND assignee IS NOT EMPTY AND created > startOfWeek(-1w) AND "login bug""#)
            .expect("parse");
        let Some(Expr::And(t)) = q.filter else {
            panic!()
        };
        let c = clause(&t[0]);
        assert_eq!(c.op.value, Op::NotIn);
        assert!(matches!(&c.operand, Operand::List(v) if v.len() == 2));
        assert_eq!(clause(&t[1]).op.value, Op::IsNotEmpty);
        let Operand::One(v) = &clause(&t[2]).operand else {
            panic!()
        };
        assert!(
            matches!(&v.kind, ValueKind::Call { name, args } if name == "startOfWeek" && args.len() == 1)
        );
        assert_eq!(clause(&t[3]).field.value, "text");
    }

    #[test]
    fn keywords_are_case_insensitive_and_empty_query_is_valid() {
        assert!(parse("status = done and label = x order by key asc").is_ok());
        assert_eq!(parse("  ").expect("blank"), Query::default());
        assert!(
            parse("ORDER BY created DESC")
                .expect("order only")
                .filter
                .is_none()
        );
    }

    #[test]
    fn errors_point_at_the_problem() {
        let e = parse("status = Done label = x").unwrap_err();
        assert_eq!(e.position, 14);
        assert!(e.hint.unwrap().contains("AND or OR"));

        let e = parse("(status = Done").unwrap_err();
        assert_eq!(e.position, 14);
        assert!(e.hint.unwrap().contains("position 0"));

        let e = parse("status =").unwrap_err();
        assert_eq!((e.position, e.length), (8, 0));

        let e = parse("status = AND").unwrap_err();
        assert!(e.hint.unwrap().contains("quotes"));

        let e = parse("status inn (a)").unwrap_err();
        assert_eq!(e.hint.as_deref(), Some("did you mean `IN`?"));

        let e = parse("status = a)").unwrap_err();
        assert!(e.hint.unwrap().contains("no matching"));

        let e = parse("ORDER created").unwrap_err();
        assert!(e.message.contains("BY"));
    }

    #[test]
    fn nesting_and_size_are_bounded() {
        let deep = format!("{}a = 1{}", "(".repeat(100), ")".repeat(100));
        assert!(parse(&deep).unwrap_err().message.contains("nested"));
        // The limit in the message is the real one.
        let at = |n: usize| format!("{}a = 1{}", "(".repeat(n), ")".repeat(n));
        assert!(parse(&at(MAX_DEPTH)).is_ok());
        let e = parse(&at(MAX_DEPTH + 1)).unwrap_err();
        assert!(e.message.contains(&format!("at most {MAX_DEPTH}")), "{e:?}");
        let calls = |n: usize| format!("created > {}-1d{}", "startOfDay(".repeat(n), ")".repeat(n));
        assert!(parse(&calls(MAX_DEPTH)).is_ok());
        assert!(parse(&calls(MAX_DEPTH + 1)).is_err());
        let nots = format!("{}a = 1", "NOT ".repeat(100));
        assert!(parse(&nots).unwrap_err().message.contains("nested"));
        let calls = format!("created > {}1{}", "f(".repeat(100), ")".repeat(100));
        assert!(parse(&calls).unwrap_err().message.contains("nested"));
        let many = vec!["a = 1"; MAX_CLAUSES + 1].join(" AND ");
        assert!(parse(&many).unwrap_err().message.contains("too many"));
        let list = format!("label IN ({})", vec!["x"; MAX_LIST + 1].join(","));
        assert!(parse(&list).unwrap_err().message.contains("at most"));
        let sorts = format!("ORDER BY {}", ["key"; MAX_SORT_KEYS + 1].join(","));
        assert!(parse(&sorts).is_err());
    }
}
