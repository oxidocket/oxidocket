// SPDX-License-Identifier: MPL-2.0

//! What a Markdown text refers to: attachments, pages and issues. Code is
//! ignored, as are things that only look like a reference.
//!
//! The UI renders the same syntax (`ui/src/lib/layoutBlocks.js`); both sides
//! test against `tests/fixtures/markdown_blocks.json`.

use std::collections::BTreeSet;

use uuid::Uuid;

use super::access::parse_issue_key;
use crate::portability::text::{Piece, Place, inline, issue_key_words, lines};

/// The references in one text (or several, see [`Refs::add`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Refs {
    /// From `/api/v1/attachments/<uuid>/content` in links and images, and
    /// from `::file[…]{ref=<uuid>}`.
    pub attachments: BTreeSet<Uuid>,
    /// Short ids, from links to `/p/<short_id>`.
    pub pages: BTreeSet<String>,
    /// Issue keys written in prose or link text (`OXI-42`). Whether the
    /// project and the issue exist is for the caller to find out.
    pub issues: BTreeSet<String>,
}

/// The references in `markdown`.
pub fn refs(markdown: &str) -> Refs {
    let mut out = Refs::default();
    out.add(markdown);
    out
}

impl Refs {
    /// Add the references in another text.
    pub fn add(&mut self, markdown: &str) {
        let mut prose = String::new();
        lines(markdown, |line, place| {
            let file = (place == Place::Top).then(|| file_block(line)).flatten();
            if place != Place::Code && file.is_none() {
                prose.push_str(line);
                return;
            }
            self.add_prose(&std::mem::take(&mut prose));
            self.attachments.extend(file);
        });
        self.add_prose(&prose);
    }

    fn add_prose(&mut self, prose: &str) {
        let mut brackets = Brackets::default();
        inline(prose, |piece| match piece {
            Piece::Prose(text) => {
                brackets.read(text);
                self.issues.extend(
                    issue_key_words(text)
                        .filter(|(_, key)| !key.contains(|c: char| c.is_ascii_lowercase()))
                        .filter_map(|(_, key)| parse_issue_key(key))
                        .map(|(project, number)| format!("{project}-{number}")),
                );
            }
            Piece::Target(target) => {
                if !target.starts_with('(') || brackets.closed_a_link {
                    self.add_target(target);
                }
                brackets.closed_a_link = false;
            }
            Piece::Code(_) | Piece::Link(_) => brackets.closed_a_link = false,
        });
    }

    /// `target` is `(/path "title")` or what follows `[label]:`.
    fn add_target(&mut self, target: &str) {
        let target = target.strip_prefix('(').unwrap_or(target).trim_start();
        let path = match target.strip_prefix('<') {
            Some(rest) => rest.split('>').next(),
            None => target.split(|c: char| c.is_whitespace() || c == ')').next(),
        };
        let path = path
            .unwrap_or_default()
            .split(['?', '#'])
            .next()
            .unwrap_or_default();
        if let Some(id) = path.strip_prefix("/p/").filter(|id| is_short_id(id)) {
            self.pages.insert(id.to_owned());
        } else if let Some(id) = path
            .strip_prefix("/api/v1/attachments/")
            .and_then(|rest| rest.strip_suffix("/content"))
            .and_then(uuid)
        {
            self.attachments.insert(id);
        }
    }
}

/// Whether the `]` just read closes a `[`, so that `(…)` after it is a
/// link's target. Escaped brackets are text, and a blank line ends a link.
#[derive(Default)]
struct Brackets {
    open: usize,
    closed_a_link: bool,
}

impl Brackets {
    fn read(&mut self, text: &str) {
        let mut chars = text.chars();
        let mut line_is_blank = false;
        while let Some(c) = chars.next() {
            self.closed_a_link = false;
            match c {
                '\\' => {
                    chars.next();
                }
                '[' => self.open += 1,
                ']' => {
                    self.closed_a_link = self.open > 0;
                    self.open = self.open.saturating_sub(1);
                }
                '\n' if line_is_blank => self.open = 0,
                _ => {}
            }
            line_is_blank = c == '\n' || (line_is_blank && c.is_whitespace());
        }
    }
}

/// A page's short id: 8 characters without look-alikes, at least one digit.
pub fn is_short_id(id: &str) -> bool {
    id.len() == 8
        && id
            .bytes()
            .all(|b| matches!(b, b'2'..=b'9' | b'a'..=b'z') && !matches!(b, b'i' | b'l' | b'o'))
        && id.bytes().any(|b| b.is_ascii_digit())
}

/// A UUID in its hyphenated form only.
fn uuid(text: &str) -> Option<Uuid> {
    (text.len() == 36)
        .then(|| Uuid::try_parse(text).ok())
        .flatten()
}

/// The attachment of a valid `::file[label]{ref=<uuid> …}` line. Any mistake
/// in it makes the line ordinary text.
fn file_block(line: &str) -> Option<Uuid> {
    let line = line.trim_end_matches(['\n', '\r', ' ', '\t']);
    let body = line.trim_start_matches(' ');
    if line.len() - body.len() > 3 {
        return None;
    }
    let rest = body.strip_prefix("::file[")?;
    let mut chars = rest.char_indices();
    let label = loop {
        match chars.next()? {
            (_, '\\') => {
                chars.next()?;
            }
            (_, '[') => return None,
            (at, ']') => break at,
            _ => {}
        }
    };
    let attrs = rest[label + 1..].strip_prefix('{')?.strip_suffix('}')?;
    if label == 0 || attrs.contains(['{', '}']) {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut id = None;
    for pair in attrs.split([' ', '\t']).filter(|p| !p.is_empty()) {
        let (name, value) = pair.split_once('=')?;
        let valid = match name {
            "ref" => {
                id = uuid(value);
                id.is_some()
            }
            "view" => matches!(value, "card" | "preview"),
            "width" => matches!(value, "25" | "33" | "50" | "66" | "75" | "100"),
            "align" => matches!(value, "left" | "center" | "right" | "full"),
            _ => false,
        };
        if !valid || !seen.insert(name) {
            return None;
        }
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vectors the UI tests too (ui/src/lib/layoutBlocks.test.js).
    #[test]
    fn shared_vectors() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/markdown_blocks.json"))
                .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let list = |name: &str| -> Vec<String> {
                serde_json::from_value(case["refs"][name].clone()).unwrap_or_default()
            };
            let found = refs(case["markdown"].as_str().unwrap());
            let name = &case["name"];
            let attachments: Vec<String> =
                found.attachments.iter().map(ToString::to_string).collect();
            assert_eq!(attachments, list("attachments"), "attachments of {name}");
            assert_eq!(
                Vec::from_iter(found.pages),
                list("pages"),
                "pages of {name}"
            );
            assert_eq!(
                Vec::from_iter(found.issues),
                list("issues"),
                "issues of {name}"
            );
        }
    }

    #[test]
    fn a_blank_line_ends_a_link() {
        assert_eq!(refs("[a\n\nb](/p/k7m2qx9a)"), Refs::default());
        assert_eq!(refs("[a [b] c](/p/k7m2qx9a)").pages.len(), 1);
        assert_eq!(refs("[![x](/a.png)](/p/k7m2qx9a)").pages.len(), 1);
        assert_eq!(refs("[`]`](/p/k7m2qx9a)").pages.len(), 1);
    }

    #[test]
    fn several_texts_add_up() {
        let mut all = refs("OXI-2");
        all.add("OXI-1 and OXI-2");
        assert_eq!(Vec::from_iter(all.issues), ["OXI-1", "OXI-2"]);
    }
}
