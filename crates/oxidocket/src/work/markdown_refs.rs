// SPDX-License-Identifier: MPL-2.0

//! What a Markdown text refers to: attachments, pages and issues. Code is
//! ignored, as are things that only look like a reference.
//!
//! The UI renders the same syntax (`ui/src/lib/layoutBlocks.js`); both sides
//! test against `tests/fixtures/markdown_blocks.json`.

use std::collections::BTreeSet;

use url::Origin;
use uuid::Uuid;

use crate::portability::{
    references::{Reference, Spot, references},
    text::{ISSUE_PATH, Markdown, PAGE_PATH},
};

/// The references in one text (or several, see [`Refs::add`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Refs {
    /// From `/api/v1/attachments/<uuid>/content` in links and images, and
    /// from `::file[…]{ref=<uuid>}`.
    pub attachments: BTreeSet<Uuid>,
    /// From links to pages: the short id, and from full addresses
    /// what [`page_on`] makes of it. Which of those are ours is for whoever
    /// reads them: that changes with the address of the server, not the text.
    pub pages: BTreeSet<String>,
    /// Issue keys written in prose or link text (`OXI-42`). Whether the
    /// project and the issue exist is for the caller to find out.
    pub issues: BTreeSet<String>,
    /// From full addresses of issues: what [`issue_on`] makes of them.
    pub issues_elsewhere: BTreeSet<String>,
}

/// The references in `markdown`.
///
/// Page links and issue keys are found by the structure of the text, as the
/// reading view shows it: the tests compare the two over thousands of texts. A
/// text can still be made that they read differently. Do not delete anything
/// only because it is not found here.
pub fn refs(markdown: &str) -> Refs {
    let mut out = Refs::default();
    out.add(markdown);
    out
}

impl Refs {
    /// Add the references in another text.
    pub fn add(&mut self, markdown: &str) {
        references(&Markdown::read(markdown), |what, spot, _| match what {
            Reference::Issue(project, number, Some(server)) => {
                let issue = issue_on(server, project, number);
                self.issues_elsewhere.extend(issue);
            }
            Reference::Issue(project, number, None) if spot != Spot::Label => {
                self.issues.insert(format!("{project}-{number}"));
            }
            Reference::Page(id, server) => {
                let page = server.map_or_else(|| Some(id.to_owned()), |s| page_on(s, id));
                self.pages.extend(page);
            }
            Reference::File(id) => {
                self.attachments.insert(id);
            }
            _ => {}
        });
    }
}

/// The page `id` of a server, as one word: `https://host/p/<id>`. `None` if the
/// name of the host is longer than any that exists.
pub fn page_on(server: &Origin, id: &str) -> Option<String> {
    on(server, &format!("{PAGE_PATH}{id}"))
}

/// An issue of a server, in the same way: `https://host/issues/OXI-42`.
pub fn issue_on(server: &Origin, project: &str, number: i64) -> Option<String> {
    on(server, &format!("{ISSUE_PATH}{project}-{number}"))
}

fn on(server: &Origin, path: &str) -> Option<String> {
    let address = server.ascii_serialization() + path;
    (address.len() <= 300).then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portability::examples::{self, Example};
    use crate::portability::look::steps;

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
            let here = found.pages.into_iter().filter(|page| !page.contains(':'));
            assert_eq!(Vec::from_iter(here), list("pages"), "pages of {name}");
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

    #[test]
    fn finds_the_keys_that_the_reading_view_shows() {
        examples::compare(Example::keys, |example| {
            let mut found = refs(&example.markdown);
            let ours = format!("{}/issues/", examples::SERVER);
            let there = found.issues_elsewhere.iter();
            let here = there.filter_map(|issue| issue.strip_prefix(&ours));
            found.issues.extend(here.map(str::to_owned));
            found.issues
        });
    }

    #[test]
    fn finds_the_pages_that_the_reading_view_links() {
        examples::compare(
            |example| example.pages.clone(),
            |example| {
                let ours = format!("{}/p/", examples::SERVER);
                let mut pages = refs(&example.markdown).pages;
                pages.retain(|page| !page.contains("://") || page.starts_with(&ours));
                let ids = pages.iter().map(|page| page.replace(&ours, ""));
                ids.collect()
            },
        );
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
    fn the_name_of_a_definition_mentions_nothing() {
        assert_eq!(refs("[OXI-1]: /x"), Refs::default());
    }

    #[test]
    fn a_full_address_is_kept_with_its_server() {
        let pages = |text: &str| Vec::from_iter(refs(text).pages);
        assert_eq!(
            pages("HTTPS://Host.Example:443/p/k7m2qx9a http://host.example/p/k7m2qx9a"),
            [
                "http://host.example/p/k7m2qx9a",
                "https://host.example/p/k7m2qx9a"
            ]
        );
        // Longer than an index takes.
        let long = "a".repeat(4_000);
        assert_eq!(
            pages(&format!("https://{long}.example/p/k7m2qx9a")).len(),
            0
        );
    }

    #[test]
    fn long_addresses_name_the_same_things() {
        let text = "[a](/projects/OXI/pages/x/caf%C3%A9-k7m2qx9a#b) [b](/u/ada/n-p4x8w2nc/) \
                    [c](/issues/OXI-007?x) [d](/issues/oxi-8) [e](/issues/OXI-9/x) \
                    [f](/issues/OXI-+9) [g](/issues/12-9) \
                    HTTPS://Host.example/u/ada/n-k7m2qx9a https://host.example/issues/OXI-10";
        let found = refs(text);
        let pages = ["https://host.example/p/k7m2qx9a", "k7m2qx9a", "p4x8w2nc"];
        assert_eq!(Vec::from_iter(found.pages), pages);
        assert_eq!(Vec::from_iter(found.issues), ["OXI-7"]);
        let there = ["https://host.example/issues/OXI-10"];
        assert_eq!(Vec::from_iter(found.issues_elsewhere), there);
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
