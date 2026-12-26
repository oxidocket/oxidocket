// SPDX-License-Identifier: MPL-2.0

//! What a Markdown text refers to: attachments, pages and issues. Code is
//! ignored, as are things that only look like a reference.
//!
//! The UI renders the same syntax (`ui/src/lib/layoutBlocks.js`); both sides
//! test against `tests/fixtures/markdown_blocks.json`.

use std::collections::BTreeSet;

use uuid::Uuid;

use super::access::parse_issue_key;
use crate::portability::{
    look::Look,
    text::{Block, PAGE_PATH, Piece, Prose, blocks, inline, issue_key_words, target_path},
};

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
///
/// Page links and issue keys are found by the structure of the text, which
/// here is read a little more simply than in the UI. It can miss a page link
/// that the UI shows: one split over two lines where the second leaves out the
/// marks of a list in a quote (`> - [a](`, then `/p/…)`), one in a figure
/// caption that starts with `~~~` or three backticks, and some next to `:::`
/// lines that open no valid block. Do not delete anything only because it is
/// not found here.
pub fn refs(markdown: &str) -> Refs {
    let mut out = Refs::default();
    out.add(markdown);
    out
}

impl Refs {
    /// Add the references in another text.
    pub fn add(&mut self, markdown: &str) {
        blocks(markdown, |block| match block {
            Block::Code(_) | Block::Marks(_) => {}
            Block::Prose(prose) => self.add_prose(prose),
            Block::Fence(line) => match file_block(line.text) {
                Some((id, _)) => drop(self.attachments.insert(id)),
                None => self.add_prose(line),
            },
        });
    }

    fn add_prose(&mut self, prose: Prose<'_>) {
        inline(prose, |piece| match piece {
            Piece::Prose(text) | Piece::Label(text) | Piece::Name(text) => self.issues.extend(
                issue_key_words(text)
                    .filter(|(_, key)| !key.has(|c: char| c.is_ascii_lowercase()))
                    .filter_map(|(_, key)| parse_issue_key(key))
                    .map(|(project, number)| format!("{project}-{number}")),
            ),
            Piece::Target(target) => self.add_target(target),
            Piece::Code(_) | Piece::Link(_) => {}
        });
    }

    /// `target` is `(/path "title")` or what follows `[label]:`.
    fn add_target(&mut self, target: &str) {
        let path = target_path(target).until(['?', '#']);
        if let Some(id) = path.strip_prefix(PAGE_PATH).filter(|id| is_short_id(id)) {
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

/// A page's short id: 8 characters without look-alikes, at least one digit.
pub fn is_short_id(id: &str) -> bool {
    id.len() == 8
        && id.run(|c| matches!(c, '2'..='9' | 'a'..='z') && !matches!(c, 'i' | 'l' | 'o')) == 8
        && id.has(|c: char| c.is_ascii_digit())
}

/// A UUID in its hyphenated form only.
fn uuid(text: &str) -> Option<Uuid> {
    (text.len() == 36)
        .then(|| Uuid::try_parse(text).ok())
        .flatten()
}

/// The attachment and the label (as written) of a valid
/// `::file[label]{ref=<uuid> …}` line. Any mistake in it makes the line
/// ordinary text.
pub(crate) fn file_block(line: &str) -> Option<(Uuid, &str)> {
    let line = line.drop_end(['\n', '\r', ' ', '\t']);
    let body = line.skip(' ');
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
    if label == 0 || attrs.has(['{', '}']) {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut id = None;
    for pair in attrs.split([' ', '\t']).filter(|p| !p.is_empty()) {
        let end = pair.to('=')?;
        let (name, value) = (&pair[..end], &pair[end + 1..]);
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
    Some((id?, &rest[..label]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portability::text::steps;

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

    /// What a reader can follow in a thousand generated documents, as the UI
    /// renders them (ui/src/lib/generatedDocuments.test.js). A reference that
    /// is missed can cost a file; one too many only keeps it.
    #[test]
    fn misses_nothing_the_ui_links() {
        #[derive(serde::Deserialize)]
        struct Document {
            markdown: String,
            pages: BTreeSet<String>,
        }
        let documents: Vec<Document> =
            serde_json::from_str(include_str!("../../tests/fixtures/markdown_generated.json"))
                .unwrap();
        let mut extra = 0;
        for Document { markdown, pages } in &documents {
            let found = refs(markdown).pages;
            assert!(
                pages.is_subset(&found),
                "{markdown:?} links {pages:?}, not only {found:?}"
            );
            extra += usize::from(found.len() > pages.len());
        }
        assert!(extra * 20 < documents.len(), "{extra} with something extra");
    }

    /// Only spaces and tabs can follow the end of a code block, and only they
    /// make a blank line. As the page shows it.
    #[test]
    fn a_line_with_any_other_character_is_not_blank() {
        let link = "[a](/p/k7m2qx9a)";
        let found = |text: String| refs(&text).pages.len();
        for (c, blank) in [
            (" ", true),
            ("\t", true),
            ("\u{a0}", false),
            ("\u{b}", false),
            ("\u{c}", false),
            ("\u{2003}", false),
            ("\u{feff}", false),
            (" ```", false),
            (" a", false),
        ] {
            for mark in ["", "> "] {
                let closes = format!("{mark}```\n{mark}x\n{mark}```{c}\n{mark}{link}");
                assert_eq!(found(closes), usize::from(blank), "{mark}{c:?}");
                // What did not close it does not open the next one.
                let again = format!("```\nx\n```{c}\n{link}\n```\n{link}");
                assert_eq!(found(again), 1, "{c:?}");
            }
            // Indented after a blank line it is code, in a paragraph it is not.
            let after = format!("a\n{c}\n    {link}");
            let is_text = !blank && !c.contains('`');
            assert_eq!(found(after), usize::from(is_text), "{c:?}");
        }
    }

    #[test]
    fn a_table_and_a_definition_do_not_hide_the_list_around_them() {
        let link = "[a](/p/k7m2qx9a)";
        for text in [
            "| a | b |\n|---|---|\n2. x\n\n    ",
            "| a | b |\n|---|---|\n| 1 | 2 |\n2. x\n\n    ",
            "| a | b |\n|---|---|\n| 1 | 2 |\n-\n    ",
            "- x\n[r]: /x\n\n    ",
        ] {
            assert_eq!(refs(&format!("{text}{link}")).pages.len(), 1, "{text:?}");
        }
        // Without a table, only `1.` starts a list in a paragraph.
        assert_eq!(refs(&format!("a\n2. x\n\n    {link}")), Refs::default());
    }

    #[test]
    fn a_link_can_go_nowhere() {
        assert_eq!(refs("[a](<> \"OXI-1\")"), Refs::default());
    }

    #[test]
    fn a_blank_line_ends_a_link() {
        assert_eq!(refs("[a\n\nb](/p/k7m2qx9a)"), Refs::default());
        assert_eq!(refs("[a [b] c](/p/k7m2qx9a)").pages.len(), 1);
        assert_eq!(refs("[![x](/a.png)](/p/k7m2qx9a)").pages.len(), 1);
        assert_eq!(refs("[`]`](/p/k7m2qx9a)").pages.len(), 1);
    }

    /// Every look ahead must be shared: a page can have 200,000 characters,
    /// and this runs on every save.
    #[test]
    fn work_grows_with_the_length_and_not_faster() {
        // Eight times the text: 8 times as far to look, or 64 if it is quadratic.
        let linear = |name: &str, short: &str, long: &str| {
            let [few, many] = [short, long].map(|text| steps(|| drop(refs(text))));
            assert!(many <= few * 9 + 1000, "{name:?}: {few}, then {many}");
            assert!(many <= long.len() * 70, "{name:?}: {many} steps");
        };
        for unit in [
            "](",
            "[a](",
            "[a](/p/ \"",
            "[a](/p/ 'x ",
            "[a](<",
            "[a](x (",
            "<a",
            "<",
            "`a``b```c",
            "[",
            "[a\n",
            "[a]:\n",
            "www.a.",
            "www.a](",
            "www.a)",
            ")",
            "> ",
            "- ",
            "a\n",
            "- a\n",
            "|",
            "|-",
            "|-\n",
            "\\",
            "_a",
            "@a",
            "OXI-1",
            ":::figure\n",
            "::file[",
        ] {
            let text = |n: usize| unit.repeat(n / unit.len());
            linear(unit, &text(20_000), &text(160_000));
        }
        // Runs of backticks that all differ, and blank lines in deep lists.
        let runs = |n: usize| (1..n).map(|i| "`".repeat(i) + "a").collect::<String>();
        linear("runs", &runs(198), &runs(560));
        let deep = |n: usize| "- ".repeat(n) + "a" + &"\n".repeat(n);
        linear("deep", &deep(1_000), &deep(8_000));
    }

    #[test]
    fn several_texts_add_up() {
        let mut all = refs("OXI-2");
        all.add("OXI-1 and OXI-2");
        assert_eq!(Vec::from_iter(all.issues), ["OXI-1", "OXI-2"]);
    }
}
