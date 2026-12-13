// SPDX-License-Identifier: MPL-2.0

//! OQL tokens. Positions are 0-based offsets in Unicode characters (not bytes),
//! so they line up with what a user sees in a query editor.

use super::OqlError;

/// Longest query we accept, in characters.
pub const MAX_LEN: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpToken {
    Eq,
    Ne,
    Contains,
    NotContains,
    Gt,
    Ge,
    Lt,
    Le,
}

impl CmpToken {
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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    /// An unquoted word: a field, keyword, function name or bare value.
    Word(String),
    /// A quoted string (`"..."` or `'...'`). `closed` is false when the input
    /// ended before the closing quote (only produced in lenient mode).
    Str {
        value: String,
        closed: bool,
    },
    Cmp(CmpToken),
    LParen,
    RParen,
    Comma,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub tok: Tok,
    pub start: usize,
    pub end: usize,
}

impl Token {
    /// The word, if this is an unquoted word equal (case-insensitively) to `kw`.
    pub fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.tok, Tok::Word(w) if w.eq_ignore_ascii_case(kw))
    }
}

/// Characters that end an unquoted word.
fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || c.is_control() || "\"'(),=!~<>".contains(c)
}

/// Tokenize `input`. In lenient mode (used by autocomplete) errors are
/// skipped instead of reported, and unterminated strings are returned open.
pub fn tokenize(input: &str, lenient: bool) -> Result<Vec<Token>, OqlError> {
    let chars: Vec<char> = input.chars().collect();
    if chars.len() > MAX_LEN && !lenient {
        return Err(OqlError::new(
            format!("the query is too long (at most {MAX_LEN} characters)"),
            MAX_LEN,
            chars.len() - MAX_LEN,
        ));
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let start = i;
        let simple = |tok, len: usize| Token {
            tok,
            start,
            end: start + len,
        };
        let next = chars.get(i + 1).copied();
        match c {
            c if c.is_whitespace() => {
                i += 1;
                continue;
            }
            '(' => out.push(simple(Tok::LParen, 1)),
            ')' => out.push(simple(Tok::RParen, 1)),
            ',' => out.push(simple(Tok::Comma, 1)),
            '=' => {
                // Accept `==` as a friendly synonym for `=`.
                let len = if next == Some('=') { 2 } else { 1 };
                out.push(simple(Tok::Cmp(CmpToken::Eq), len));
            }
            '~' => out.push(simple(Tok::Cmp(CmpToken::Contains), 1)),
            '!' => match next {
                Some('=') => out.push(simple(Tok::Cmp(CmpToken::Ne), 2)),
                Some('~') => out.push(simple(Tok::Cmp(CmpToken::NotContains), 2)),
                _ if lenient => out.push(simple(Tok::Cmp(CmpToken::Ne), 1)),
                _ => {
                    return Err(OqlError::new("`!` must be followed by `=` or `~`", i, 1)
                        .hint("use `!=` for \"is not\" or `!~` for \"does not contain\""));
                }
            },
            '<' => match next {
                Some('=') => out.push(simple(Tok::Cmp(CmpToken::Le), 2)),
                Some('>') => out.push(simple(Tok::Cmp(CmpToken::Ne), 2)),
                _ => out.push(simple(Tok::Cmp(CmpToken::Lt), 1)),
            },
            '>' => {
                if next == Some('=') {
                    out.push(simple(Tok::Cmp(CmpToken::Ge), 2));
                } else {
                    out.push(simple(Tok::Cmp(CmpToken::Gt), 1));
                }
            }
            '"' | '\'' => {
                let (token, len) = string(&chars, i, lenient)?;
                out.push(token);
                i += len;
                continue;
            }
            c if c.is_control() => {
                if !lenient {
                    return Err(OqlError::new("unexpected control character", i, 1));
                }
                i += 1;
                continue;
            }
            _ => {
                let mut j = i;
                while j < chars.len() && !is_delimiter(chars[j]) {
                    j += 1;
                }
                out.push(Token {
                    tok: Tok::Word(chars[i..j].iter().collect()),
                    start: i,
                    end: j,
                });
                i = j;
                continue;
            }
        }
        i = out.last().map_or(i + 1, |t| t.end);
    }
    Ok(out)
}

/// A quoted string starting at `start`; returns the token and its length.
fn string(chars: &[char], start: usize, lenient: bool) -> Result<(Token, usize), OqlError> {
    let quote = chars[start];
    let mut value = String::new();
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() && chars[i + 1] == '\0' && !lenient => {
                return Err(OqlError::new("text must not contain NUL characters", i, 2));
            }
            '\\' if i + 1 < chars.len() => {
                value.push(chars[i + 1]);
                i += 2;
            }
            c if c == quote => {
                let token = Token {
                    tok: Tok::Str {
                        value,
                        closed: true,
                    },
                    start,
                    end: i + 1,
                };
                return Ok((token, i + 1 - start));
            }
            '\0' if !lenient => {
                return Err(OqlError::new("text must not contain NUL characters", i, 1));
            }
            c => {
                value.push(c);
                i += 1;
            }
        }
    }
    if lenient {
        let token = Token {
            tok: Tok::Str {
                value,
                closed: false,
            },
            start,
            end: chars.len(),
        };
        return Ok((token, chars.len() - start));
    }
    Err(OqlError::new(
        "this quoted text is never closed",
        start,
        chars.len() - start,
    )
    .hint(format!("add a closing {quote} at the end of the text")))
}

/// Quote `value` for OQL when it is not a plain word (spaces, operators,
/// keywords...). Used by autocomplete and "did you mean" hints.
pub fn quote_if_needed(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.chars().any(is_delimiter)
        && !super::parser::KEYWORDS
            .iter()
            .any(|k| k.eq_ignore_ascii_case(value));
    if plain {
        value.to_owned()
    } else {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(input: &str) -> Vec<Tok> {
        tokenize(input, false)
            .expect("lex")
            .into_iter()
            .map(|t| t.tok)
            .collect()
    }

    #[test]
    fn lexes_operators_words_and_strings() {
        assert_eq!(
            kinds(r#"status!="In Progress" AND label~ui"#),
            vec![
                Tok::Word("status".into()),
                Tok::Cmp(CmpToken::Ne),
                Tok::Str {
                    value: "In Progress".into(),
                    closed: true
                },
                Tok::Word("AND".into()),
                Tok::Word("label".into()),
                Tok::Cmp(CmpToken::Contains),
                Tok::Word("ui".into()),
            ]
        );
        assert_eq!(
            kinds("created>=-7d"),
            vec![
                Tok::Word("created".into()),
                Tok::Cmp(CmpToken::Ge),
                Tok::Word("-7d".into())
            ]
        );
    }

    #[test]
    fn positions_count_characters_not_bytes() {
        let tokens = tokenize("label = \"é\" AND x", false).expect("lex");
        assert_eq!((tokens[2].start, tokens[2].end), (8, 11));
        assert_eq!(tokens[3].start, 12);
    }

    #[test]
    fn escaped_nul_is_rejected() {
        let err = tokenize("label = \"a\\\0b\"", false).unwrap_err();
        assert!(err.message.contains("NUL"), "{err:?}");
        assert_eq!(err.position, 10);
        assert!(tokenize("label = \"a\\\0b\"", true).is_ok());
    }

    #[test]
    fn strings_unescape_and_report_unterminated() {
        assert_eq!(
            kinds(r#"'it\'s' "a\"b""#),
            vec![
                Tok::Str {
                    value: "it's".into(),
                    closed: true
                },
                Tok::Str {
                    value: "a\"b".into(),
                    closed: true
                }
            ]
        );
        let err = tokenize("summary ~ \"oops", false).unwrap_err();
        assert_eq!(err.position, 10);
        assert!(err.hint.unwrap().contains("closing"));
        let lenient = tokenize("summary ~ \"oops", true).expect("lenient");
        assert_eq!(
            lenient[2].tok,
            Tok::Str {
                value: "oops".into(),
                closed: false
            }
        );
    }

    #[test]
    fn lone_bang_is_an_error_with_a_hint() {
        let err = tokenize("status ! done", false).unwrap_err();
        assert_eq!(err.position, 7);
        assert!(err.hint.is_some());
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(quote_if_needed("done"), "done");
        assert_eq!(quote_if_needed("In Progress"), "\"In Progress\"");
        assert_eq!(quote_if_needed("and"), "\"and\"");
        assert_eq!(quote_if_needed(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_if_needed(""), "\"\"");
    }
}
