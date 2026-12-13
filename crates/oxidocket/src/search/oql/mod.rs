// SPDX-License-Identifier: MPL-2.0

//! OxiDocket Query Language (OQL): a small, JQL-like language for finding
//! issues, e.g. `project = OXI AND status != Done AND assignee = me() ORDER BY priority DESC`.
//!
//! Pipeline: [`lexer`] (characters to tokens) -> [`parser`] (tokens to an AST)
//! -> [`compile`] (AST to a SQL predicate with bound parameters only).
//! [`fields`] is the single table of fields, operators and functions that
//! drives the compiler, error hints, autocomplete and documentation.
//! [`suggest`] works out what may come next at a cursor position.
//!
//! The user guide is `docs/oql.md`.

pub mod compile;
pub mod dates;
pub mod ext;
pub mod fields;
pub mod lexer;
pub mod parser;
pub mod suggest;

#[cfg(test)]
mod fuzz;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A problem with a query, pointing at the offending text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct OqlError {
    pub message: String,
    /// 0-based offset of the problem, in characters (Unicode scalar values).
    pub position: usize,
    /// How many characters the problem spans (0 at the end of the query).
    pub length: usize,
    /// A suggestion for fixing it, e.g. "did you mean `status`?".
    pub hint: Option<String>,
}

impl OqlError {
    pub fn new(message: impl Into<String>, position: usize, length: usize) -> Self {
        Self {
            message: message.into(),
            position,
            length,
            hint: None,
        }
    }

    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Adds "did you mean ..." when `word` is close to one of `candidates`.
    #[must_use]
    pub fn did_you_mean<'a>(
        self,
        word: &str,
        candidates: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        match closest(word, candidates) {
            Some(c) => self.hint(format!("did you mean `{c}`?")),
            None => self,
        }
    }
}

impl std::fmt::Display for OqlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (at position {})", self.message, self.position)?;
        if let Some(h) = &self.hint {
            write!(f, "; {h}")?;
        }
        Ok(())
    }
}

/// Case-insensitive edit distance (insertions, deletions, substitutions and
/// adjacent transpositions).
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = d;
        }
    }
    rows[a.len()][b.len()]
}

/// The candidate closest to `word`, if it is close enough to be a typo
/// (or `word` is a prefix of it).
pub fn closest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    if word.is_empty() || word.chars().count() > 64 {
        return None;
    }
    let lower = word.to_lowercase();
    let allowed = (word.chars().count() / 3).clamp(1, 3);
    candidates
        .into_iter()
        .filter_map(|c| {
            let d = distance(word, c);
            let prefix = word.chars().count() >= 2 && c.to_lowercase().starts_with(&lower);
            (d <= allowed || prefix).then_some((if prefix { 0 } else { d }, c))
        })
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_and_closest_matches() {
        assert_eq!(distance("status", "status"), 0);
        assert_eq!(distance("stauts", "status"), 1);
        assert_eq!(distance("Status", "status"), 0);
        assert_eq!(distance("", "abc"), 3);
        let fields = ["status", "summary", "assignee", "project"];
        assert_eq!(closest("stauts", fields), Some("status"));
        assert_eq!(closest("asignee", fields), Some("assignee"));
        assert_eq!(closest("proj", fields), Some("project"));
        assert_eq!(closest("zzzzzz", fields), None);
    }
}
