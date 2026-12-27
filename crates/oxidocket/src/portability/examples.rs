// SPDX-License-Identifier: MPL-2.0

//! What the reading view shows as a reference, and where: the examples that
//! the UI is tested with too (`ui/src/lib/generatedDocuments.test.js`). Each
//! name, key and short id is once in its text, so it is also a place.
//!
//! What the server reads differently, all of it on purpose or too rare for its
//! own rule. In 70,000 generated texts, made of nothing but such things, about
//! one in 2,000 has a reference that the server misses, and one in 10,000 one
//! that is in code for the UI:
//!
//! - Keys in the words of a link or an image count and follow, though the UI makes
//!   no second link of them. So do pages that a link definition names, also if
//!   nothing uses it. Its label follows on import, so that both stay the same.
//! - `http://host/p/…` with the host of this server is an address like any other.
//! - A `_` after `.` or `-` in a name (`@ada-_OXI-1_`) or beside a written `\_`
//!   belongs to the name: whether it starts an emphasis depends on all that
//!   follows. The same goes for an address and what comes right after it, as in
//!   `**https://x.example**OXI-1`.
//! - A line before `|---|` with another number of columns starts a paragraph in
//!   the UI. That only matters to code that goes across it.
//! - Text that goes on without the marks of several lists and quotes in each
//!   other, if one of them is empty.

use std::collections::BTreeSet;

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
/// the generated ones, a little more, but nothing in code. All that differs is
/// written to the folder `DIFFERENCES`.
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
        let code: Set = found.intersection(&example.code).cloned().collect();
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
        sizes[..3] == [0; 3] && more.len() * 50 < all.len(),
        "{sizes:?} (wrong, missed, in code, more) of {}: {first:#?}",
        all.len()
    );
}
