// SPDX-License-Identifier: MPL-2.0

//! Project references in imported OQL (saved filters, board filters), read
//! with the search lexer: the values of `project`, `key` (and its aliases)
//! and `parent` conditions. Everything else, such as quoted text searched
//! in other fields, is never touched.

use std::collections::HashMap;

use crate::search::oql::{
    fields::{self, Kind},
    lexer::{self, Tok, Token},
};

/// A value of a `project`, `key` or `parent` condition.
struct KeyValue<'a> {
    token: &'a Token,
    value: &'a str,
    /// A `project` value (a key or name), not an issue key.
    project: bool,
}

/// The values of `project`, `key` and `parent` conditions, unquoted. Words
/// that call functions (`childrenOf(…)`) and keywords (`EMPTY`) are not.
fn key_values(tokens: &[Token]) -> Vec<KeyValue<'_>> {
    let mut out = Vec::new();
    let mut field: Option<Kind> = None;
    for (n, t) in tokens.iter().enumerate() {
        let next = tokens.get(n + 1);
        if let Tok::Word(w) = &t.tok {
            let condition = next.is_some_and(|next| {
                matches!(next.tok, Tok::Cmp(_)) || ["in", "not", "is"].iter().any(|k| next.is_kw(k))
            });
            if let Some(f) = fields::find(w).filter(|_| condition) {
                field =
                    Some(f.kind).filter(|k| matches!(k, Kind::Project | Kind::Key | Kind::Parent));
                continue;
            }
            if ["and", "or", "order"].iter().any(|k| t.is_kw(k)) {
                field = None;
                continue;
            }
        }
        let Some(kind) = &field else { continue };
        let value = match &t.tok {
            Tok::Word(w)
                if !next.is_some_and(|n| n.tok == Tok::LParen)
                    && !["in", "not", "is", "empty", "null"]
                        .iter()
                        .any(|k| t.is_kw(k)) =>
            {
                w.as_str()
            }
            Tok::Str {
                value,
                closed: true,
            } => value.as_str(),
            _ => continue,
        };
        out.push(KeyValue {
            token: t,
            value,
            project: matches!(kind, Kind::Project),
        });
    }
    out
}

/// `OLD` or `OLD-12` -> the project key part `OLD`.
fn issue_project(value: &str) -> Option<&str> {
    let (key, number) = value.rsplit_once('-')?;
    (!key.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then_some(key)
}

/// Project keys renamed in OQL: a value that is a renamed key or one of its
/// issue keys (`OLD`, `old-12`, `"OLD"`) follows, matched case-insensitively.
/// A query the lexer cannot read is kept as written.
pub(crate) fn rekey_oql(oql: &str, renamed: &HashMap<String, String>) -> String {
    let Ok(tokens) = lexer::tokenize(oql, false) else {
        return oql.to_owned();
    };
    let rekey = |value: &str| {
        renamed.iter().find_map(|(old, new)| {
            let rest = value
                .get(..old.len())
                .filter(|head| head.eq_ignore_ascii_case(old))
                .map(|_| &value[old.len()..])?;
            let issue = rest
                .strip_prefix('-')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            (rest.is_empty() || issue).then(|| format!("{new}{rest}"))
        })
    };
    let chars: Vec<char> = oql.chars().collect();
    let (mut out, mut copied) = (String::new(), 0);
    for kv in key_values(&tokens) {
        let Some(new) = rekey(kv.value) else { continue };
        let t = kv.token;
        out.extend(&chars[copied..t.start]);
        if matches!(t.tok, Tok::Str { .. }) {
            let quote = chars[t.start];
            out.push(quote);
            out.push_str(&new);
            out.push(quote);
        } else {
            out.push_str(&new);
        }
        copied = t.end;
    }
    out.extend(&chars[copied..]);
    out
}

/// The projects a query names (keys or names, as written): `project`
/// values, and the key part of `key` and `parent` issue keys.
pub fn project_refs(oql: &str) -> Vec<String> {
    let Ok(tokens) = lexer::tokenize(oql, false) else {
        return Vec::new();
    };
    let mut refs: Vec<String> = key_values(&tokens)
        .into_iter()
        .filter_map(|kv| {
            if kv.project {
                Some(kv.value)
            } else {
                issue_project(kv.value)
            }
        })
        .map(str::to_owned)
        .collect();
    refs.sort_by_key(|r| r.to_lowercase());
    refs.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oql_keys_follow_a_new_project_key() {
        let renamed = HashMap::from([("OXI".to_owned(), "NEW".to_owned())]);
        assert_eq!(
            rekey_oql("project = OXI AND key = OXI-4 or OXIDE", &renamed),
            "project = NEW AND key = NEW-4 or OXIDE"
        );
    }

    #[test]
    fn oql_rekeys_key_values_only_and_ignores_case() {
        let renamed = HashMap::from([("ALPHA".to_owned(), "BETA".to_owned())]);
        let rekey = |q: &str| rekey_oql(q, &renamed);
        assert_eq!(
            rekey(r#"summary ~ "ALPHA-1 ALPHA""#),
            r#"summary ~ "ALPHA-1 ALPHA""#
        );
        assert_eq!(rekey("project = alpha"), "project = BETA");
        assert_eq!(
            rekey(r#"project in ("ALPHA", other) and issue = 'alpha-12' or text ~ ALPHA"#),
            r#"project in ("BETA", other) and issue = 'BETA-12' or text ~ ALPHA"#
        );
        assert_eq!(
            rekey("parent = ALPHA-3 AND key != ALPHA-x ORDER BY key"),
            "parent = BETA-3 AND key != ALPHA-x ORDER BY key"
        );
        assert_eq!(
            rekey(r#"project = "ALPHA"#),
            r#"project = "ALPHA"#,
            "unreadable: kept"
        );
    }

    #[test]
    fn named_projects_are_found_in_conditions_only() {
        assert_eq!(
            project_refs(
                r#"project in (OXI, "Ops Team", oxi) and key = DOC-4 and parent in childrenOf(WEB-1) and summary ~ "SEC-1" and project is not EMPTY"#
            ),
            ["DOC", "Ops Team", "OXI", "WEB"]
        );
        assert_eq!(project_refs("project = \"unclosed"), Vec::<String>::new());
    }
}
