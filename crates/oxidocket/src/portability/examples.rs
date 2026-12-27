// SPDX-License-Identifier: MPL-2.0

//! What the reading view shows as a reference, and where: the examples that
//! the UI is tested with too (`ui/src/lib/generatedDocuments.test.js`). Each
//! name, key and short id is once in its text, so it is also a place.
//!
//! What the server still reads differently. Where a text can be read in two ways,
//! it takes it for code. That still fails in a few texts that nobody writes (39 of
//! 35 million of six lines): a quote or an item with a line like `| - |` in it, an
//! indented line that goes on without the marks, `===`, and indented code.
//!
//! It finds more, so an import rewrites more:
//! - Keys in the words of a link or an image, though the UI makes no second link
//!   of them; pages that a link definition names, also if nothing uses it. The
//!   label of a definition follows on import, so that both stay the same.
//! - A title of a link definition that goes on over a list or a heading.
//!
//! It finds less, so these keep their old name:
//! - An address of this server that no button makes: with `..` or `%…` in it.
//! - A name right before a written `\_` and a mark (`@ada\__OXI-1_`), one with a
//!   mark that belongs to another further on (`@ada-_see this_`), and what comes
//!   right after an address in an emphasis that starts before it
//!   (`**see https://x.example**OXI-1`): that depends on all of the paragraph.
//! - A key in an address in `<…>` with a user or a password, which is no link.
//! - What is around a line like `|---|` that is indented by three columns or more
//!   and has no head of a table above it: from the start of the paragraph up to
//!   a blank line and then one that is not indented and no item of a list. If a
//!   fence or an HTML comment is in between, up to the end.
//! - A paragraph that has both a link definition and a line like `| - |` in it,
//!   and text indented by four columns or more after that.
//! - In a quote that goes on without its `>`: indented text after a paragraph
//!   that has an indented line, and lines that start with a tab after a list.
//! - After a code span with the `]` of a link that starts before it: all up to
//!   the last backtick of the paragraph.

use std::collections::BTreeSet;

/// Where the UI's tests run: a full address there is one of ours.
pub const SERVER: &str = "http://localhost:3000";

type Set = BTreeSet<String>;

#[derive(serde::Deserialize)]
pub struct Example {
    pub markdown: String,
    /// With their `@`, in lower case.
    #[serde(default)]
    pub mentions: Set,
    #[serde(default)]
    pub issues: Set,
    #[serde(default)]
    pub pages: Set,
    /// Keys in the words of a link or an image.
    #[serde(default)]
    pub words: Set,
    /// Keys and names in code.
    #[serde(default)]
    pub code: Set,
}

impl Example {
    /// The keys that are references, also those that lead where a link does.
    pub fn keys(&self) -> Set {
        self.issues.union(&self.words).cloned().collect()
    }
}

/// Those written by hand: nothing else in them is a reference.
pub fn by_hand() -> Vec<Example> {
    #[derive(serde::Deserialize)]
    struct File {
        cases: Vec<Example>,
    }
    let file = include_str!("../../tests/fixtures/markdown_references.json");
    serde_json::from_str::<File>(file).unwrap().cases
}

/// Generated ones: each kind of mark beside a key and a name, and texts of all
/// that is easy to read differently. `EXAMPLES` names a file of others.
pub fn generated() -> Vec<Example> {
    if let Ok(path) = std::env::var("EXAMPLES") {
        return serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    }
    let file = include_str!("../../tests/fixtures/markdown_references_generated.json");
    serde_json::from_str(file).unwrap()
}

/// What `find` finds in the examples is what a reader sees (`shown`), or, in
/// the generated ones, a little more or less, but nothing in code. All that differs
/// is written to the folder `DIFFERENCES`.
pub fn compare(shown: impl Fn(&Example) -> Set, find: impl Fn(&Example) -> Set) {
    let mut wrong = Vec::new();
    for example in by_hand() {
        let (shown, found) = (shown(&example), find(&example));
        if shown != found {
            wrong.push(format!("{:?}: {shown:?}, not {found:?}", example.markdown));
        }
    }
    let all = generated();
    let (mut missed, mut more, mut in_code) = (Vec::new(), Vec::new(), Vec::new());
    for example in &all {
        let (shown, found) = (shown(example), find(example));
        let text = &example.markdown;
        // `@ada1` and a 1 after it can make a name that is there twice.
        let code: Set = (found
            .intersection(&example.code)
            .filter(|word| !shown.contains(*word)))
        .cloned()
        .collect();
        if !shown.is_subset(&found) {
            missed.push(format!("{text:?}: {shown:?}, not {found:?}"));
        }
        if !found.is_subset(&shown) {
            more.push(format!("{text:?}: {shown:?}, not {found:?}"));
        }
        if !code.is_empty() {
            in_code.push(format!("{text:?}: {code:?}"));
        }
    }
    if let Ok(dir) = std::env::var("DIFFERENCES") {
        let name = std::thread::current().name().unwrap().replace("::", "-");
        for (kind, list) in [("missed", &missed), ("more", &more), ("code", &in_code)] {
            std::fs::write(format!("{dir}/{name}.{kind}"), list.join("\n")).unwrap();
        }
    }
    let sizes = [wrong.len(), missed.len(), in_code.len(), more.len()];
    let first = [&wrong, &missed, &in_code].map(|list| list.iter().take(3).collect::<Vec<_>>());
    assert!(
        [sizes[0], sizes[2]] == [0; 2]
            && missed.len() * 1000 < all.len()
            && more.len() * 50 < all.len(),
        "{sizes:?} (wrong, missed, in code, more) of {}: {first:#?}",
        all.len()
    );
}
