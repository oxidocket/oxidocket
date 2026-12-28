// SPDX-License-Identifier: MPL-2.0

//! The references in a Markdown text: `@username`, `KEY-12`, and where links
//! lead. What the reading view shows as a link is the measure
//! (`ui/src/lib/mentions.js`, `ui/src/lib/references.js`); the shared examples
//! are in `tests/fixtures/markdown_references.json`.
//!
//! Here is the only rule for them on the server. Notifications
//! (`notifications::mentions`), what a text refers to (`work::markdown_refs`)
//! and imports, which [`rewrite`] them, ask it.
//!
//! Code (fenced, or indented by four columns more than the list item it is in),
//! inline code spans and addresses in the text have none.

use std::{collections::HashMap, ops::Range};

use url::{Origin, Url};
use uuid::Uuid;

use super::{
    layout::{file_block, uuid},
    look::Look,
    text::{Block, ISSUE_PATH, Markdown, Piece, entity, inline, target_path, username_char, words},
};
use crate::pages::paths::short_id_in;

/// Something that a text refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reference<'a> {
    /// A username, without its `@`.
    Mention(&'a str),
    /// The key of a project and the number of a ticket: `OXI-42`, or an address
    /// that leads to it (`/issues/OXI-42`), a full one with the server it names.
    Issue(&'a str, i64, Option<&'a Origin>),
    /// The short id of a page that an address leads to, `/p/<id>` or a long one,
    /// a full one with the server it names.
    Page(&'a str, Option<&'a Origin>),
    /// A file, by a link or an image, or as `::file[…]{ref=…}`.
    File(Uuid),
}

/// Where a reference stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Spot {
    Text,
    /// What an image shows if it cannot be loaded.
    Image,
    /// The `[label]:` of a link definition, which nobody sees.
    Label,
}

/// Call `each` with the references in `markdown`, in order: what it is, where
/// it stands, and the part of the text that a new name takes the place of (the
/// username, the key of the project, the id).
pub(crate) fn references(
    markdown: &Markdown<'_>,
    mut each: impl FnMut(Reference<'_>, Spot, Range<usize>),
) {
    let place_of = |part: &str| {
        let start = markdown.offset(part);
        markdown.place(start..start + part.len())
    };
    markdown.blocks(|block| match block {
        Block::Code(_) | Block::Marks(_) => {}
        Block::File(line) => {
            if let Some((id, _)) = file_block(line) {
                each(Reference::File(id), Spot::Text, place_of(line));
            }
        }
        Block::Raw(line) => in_words(markdown, &Shown::Same(line), line, |what, at| {
            each(what, Spot::Text, at);
        }),
        Block::Prose(prose) => inline(prose, |piece| {
            let (text, spot) = match piece {
                Piece::Prose(text) => (text, Spot::Text),
                Piece::Label(text) => (text, Spot::Image),
                Piece::Name(text) => (text, Spot::Label),
                Piece::Code(_) => return,
                Piece::Link(link) | Piece::Target(link) => {
                    let address = target_path(link);
                    if let Some((server, part, number)) = leads_to(address) {
                        let server = server.as_ref();
                        let what = match number {
                            Some(number) => Reference::Issue(part, number, server),
                            None => Reference::Page(part, server),
                        };
                        each(what, Spot::Text, place_of(part));
                    } else if let Some(id) = (address.until(['?', '#']))
                        .strip_prefix("/api/v1/attachments/")
                        .and_then(|rest| rest.strip_suffix("/content"))
                        && let Some(file) = uuid(id)
                    {
                        each(Reference::File(file), Spot::Text, place_of(id));
                    }
                    return;
                }
            };
            in_words(markdown, &shown(text), text, |what, at| {
                each(what, spot, at);
            });
        }),
    });
}

/// The page or issue that `address` leads to: the server that a full address
/// names, the short id, or the key of the project and the number. As the
/// interface reads it (`ownPath` in `ui/src/lib/references.js`): one with a user
/// or a password is none.
fn leads_to(address: &str) -> Option<(Option<Origin>, &str, Option<i64>)> {
    let full = !address.starts_with('/');
    let path = if full {
        let host = address[address.to(':')?..].strip_prefix("://")?;
        &host[host.to(['/', '\\', '?', '#'])?..]
    } else {
        address
    };
    // The `\` that breaks the line after a bare address is a `/` in it.
    let path = path.until(['?', '#']).drop_end('\\');
    let (part, number) = if let Some(key) = path.strip_prefix(ISSUE_PATH) {
        let key = key.strip_suffix('/').unwrap_or(key);
        let project = &key[..key.run(|c: char| c.is_ascii_alphanumeric())];
        let number = key[project.len()..].strip_prefix('-')?;
        (project, Some(issue_number(project, number)?))
    } else {
        (short_id_in(path)?, None)
    };
    if !full {
        return Some((None, part, number));
    }
    let url = Url::parse(address).ok()?;
    let plain = url.username().is_empty() && url.password().is_none();
    let web = matches!(url.scheme(), "http" | "https");
    (plain && web).then(|| (Some(url.origin()), part, number))
}

/// What a reader sees of a piece of prose.
enum Shown<'a> {
    Same(&'a str),
    /// The text without the backslashes and the `&…;`, and for each byte of it,
    /// and its end, the place in what is written.
    Read(String, Vec<usize>),
}

fn shown(written: &str) -> Shown<'_> {
    if !written.has(['\\', '&']) {
        return Shown::Same(written);
    }
    let (mut text, mut places) = (String::with_capacity(written.len()), Vec::new());
    let mut at = 0;
    while let Some(c) = written[at..].chars().next() {
        let next = written[at + c.len_utf8()..].chars().next();
        let (c, length) = match c {
            '\\' if next.is_some_and(|n| n.is_ascii_punctuation()) => (next.unwrap_or(c), 2),
            '&' => entity(&written[at..]),
            c => (c, c.len_utf8()),
        };
        text.push(c);
        places.resize(text.len(), at);
        at += length;
    }
    places.push(at);
    Shown::Read(text, places)
}

/// The names and keys in `shown`, which is `part` of `markdown`, and where they
/// are in its source.
fn in_words(
    markdown: &Markdown<'_>,
    shown: &Shown<'_>,
    part: &str,
    mut each: impl FnMut(Reference<'_>, Range<usize>),
) {
    let start = markdown.offset(part);
    let place = |at: Range<usize>| markdown.place(start + at.start..start + at.end);
    match shown {
        Shown::Same(text) => find(text, |_| 1, |what, at| each(what, place(at))),
        Shown::Read(text, places) => find(
            text,
            |at| places[at + 1] - places[at],
            |what, at| each(what, place(places[at.start]..places[at.end])),
        ),
    }
}

/// Every `@name` and `KEY-12` in `text`, each as a whole. `width` says how long
/// the character at a place is as written: `\@` is 2 long and mentions nobody
/// (`&#64;` is an `@` like any other), and only a `_` of 1 can be a mark.
fn find(
    text: &str,
    width: impl Fn(usize) -> usize,
    mut each: impl FnMut(Reference<'_>, Range<usize>),
) {
    let bytes = text.as_bytes();
    let word = |c: char| c.is_ascii_alphanumeric();
    // How many `_` there are at a place, all marks or none of them.
    let marks = |at: usize| {
        let run = text[at..].run('_');
        let mut same = 0;
        while same < run && (width(at + same) == 1) == (width(at) == 1) {
            same += 1;
        }
        same
    };
    let mut at = 0;
    // In a word, or after one and `_`: `my_OXI-1` is one word, `_OXI-1_` has marks.
    let mut inside = false;
    while at < bytes.len() {
        let c = char::from(bytes[at]);
        if c == '@' {
            let before = at.checked_sub(1).map(|n| char::from(bytes[n]));
            let after = &text[at + 1..];
            let all = after.run(username_char);
            let opened = before == Some('_') && !inside && width(at - 1) == 1;
            let run = without_emphasis(&after[..all], opened, |n| {
                (marks(at + 1 + n), width(at + 1 + n) == 1)
            });
            // What it ends with is punctuation: `ask @bob.`
            let name = after[..run].drop_end(['.', '_', '-']);
            if name.len() >= 2
                && name.starts_with(word)
                && !before.is_some_and(|c| word(c) || matches!(c, '@' | '.' | '/' | '\\' | '-'))
            {
                if width(at) != 2 {
                    each(Reference::Mention(name), at + 1..at + 1 + name.len());
                }
                // A key in a name is part of that: `@team-OXI-1`.
                at += run;
                // `@ada_@bob`: that `_` starts no emphasis.
                inside = run == all;
            } else {
                inside = false;
            }
            at += 1;
        } else if word(c) {
            let key = &text[at..at + text[at..].run(word)];
            let end = at + key.len();
            let digits = text[end..]
                .strip_prefix('-')
                .map(|rest| &rest[..rest.run(|c: char| c.is_ascii_digit())])
                .filter(|_| !inside)
                .unwrap_or_default();
            inside = true;
            let after = end + 1 + digits.len();
            if digits.is_empty() || text[after + marks(after)..].starts_with(word) {
                at = end;
                continue;
            }
            if let Some(number) = issue_number(key, digits) {
                each(Reference::Issue(key, number, None), at..end);
            }
            at = after;
        } else if c == '_' {
            // Marks beside a `_` of the text end the word.
            at += marks(at);
            inside &= bytes.get(at) != Some(&b'_');
        } else {
            inside = false;
            at += 1;
        }
    }
}

/// How much of `name` comes before a `_` that is a mark: one that ends the
/// emphasis that is `opened` before the name (`_@ada_.`), or one that starts
/// an emphasis which ends in the same word (`@ada-_OXI-1_`). `marks` says how
/// many `_` there are at a place, and whether they can be marks.
fn without_emphasis(name: &str, opened: bool, marks: impl Fn(usize) -> (usize, bool)) -> usize {
    let mut at = 0;
    let mut start = None;
    while let Some(n) = name[at..].to('_') {
        let (run, can) = marks(at + n);
        let after = &name[at + n + run..];
        if can && !after.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            if let Some(end) = start.or(opened.then_some(at + n)) {
                return end;
            }
        } else if can && name[..at + n].ends_with(['.', '-']) {
            start = Some(at + n);
        }
        at += n + run;
    }
    name.len()
}

/// The number of the issue `key`-`digits`, if there can be one.
fn issue_number(key: &str, digits: &str) -> Option<i64> {
    let number = is_key(key) && digits.len() <= 18 && !digits.starts_with('+');
    digits.parse().ok().filter(|n| number && *n > 0)
}

/// In capitals: `oxi-4` is a word like any other.
fn is_key(key: &str) -> bool {
    matches!(key.len(), 2..=10)
        && key.starts_with(|c: char| c.is_ascii_uppercase())
        && !key.has(|c: char| c.is_ascii_lowercase())
}

/// What has another name after an import, by its old one.
#[derive(Default)]
pub struct Renames {
    /// By username in lower case.
    pub people: HashMap<String, String>,
    /// By project key.
    pub projects: HashMap<String, String>,
    /// By short id.
    pub pages: HashMap<String, String>,
    /// This server: its full addresses lead to its own pages.
    pub server: Option<Origin>,
}

impl Renames {
    fn is_empty(&self) -> bool {
        self.people.is_empty() && self.projects.is_empty() && self.pages.is_empty()
    }

    fn is_ours(&self, server: Option<&Origin>) -> bool {
        server.is_none() || server == self.server.as_ref()
    }

    fn of(&self, what: Reference<'_>) -> Option<&str> {
        let new = match what {
            Reference::Mention(name) => self.people.get(&name.to_ascii_lowercase()),
            Reference::Issue(project, _, server) => {
                self.projects.get(project).filter(|_| self.is_ours(server))
            }
            Reference::Page(id, server) => self.pages.get(id).filter(|_| self.is_ours(server)),
            Reference::File(_) => None,
        };
        new.map(String::as_str)
    }
}

/// `text` with the new names of people (`@ada`), projects (`OXI-12`) and pages
/// (their short ids), also in the addresses of this server that lead to them. Of
/// a long one, only the short id at its end is new: the rest is for people.
///
/// Each reference is looked up once, as a whole, and what is written is never
/// read again: so renames that chain (`ada` -> `ada-imported` while
/// `ada-imported` -> `ada-imported-2`) cannot pass a mention on to someone else.
/// All else stays letter by letter.
pub fn rewrite(text: &str, renames: &Renames) -> String {
    if renames.is_empty() {
        return text.to_owned();
    }
    let mut out = Rewritten::of(text);
    references(&Markdown::read(text), |what, _, at| {
        if let Some(new) = renames.of(what) {
            out.put(at, new);
        }
    });
    out.finish()
}

/// [`rewrite`] for a text that is no Markdown, like a title: only the keys in
/// it are references, except in addresses.
pub fn rewrite_plain(text: &str, renames: &Renames) -> String {
    let mut out = Rewritten::of(text);
    if !renames.projects.is_empty() {
        words(text, |part, start| {
            find(
                part,
                |_| 1,
                |what, at| {
                    if let Reference::Issue(..) = what
                        && let Some(new) = renames.of(what)
                    {
                        out.put(start + at.start..start + at.end, new);
                    }
                },
            );
        });
    }
    out.finish()
}

/// A text in which some places are written anew. All else is taken from the
/// text itself, whatever a reader of Markdown makes of it.
struct Rewritten<'a> {
    text: &'a str,
    /// How far it is written.
    at: usize,
    out: String,
    in_order: bool,
}

impl<'a> Rewritten<'a> {
    fn of(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            out: String::with_capacity(text.len()),
            in_order: true,
        }
    }

    /// Write `new` in the place `at`.
    fn put(&mut self, at: Range<usize>, new: &str) {
        match self.text.get(self.at..at.start) {
            Some(before) if self.text.get(at.clone()).is_some() => {
                self.out.push_str(before);
                self.out.push_str(new);
                self.at = at.end;
            }
            _ => self.in_order = false,
        }
    }

    /// The text as it was, if a place came twice: better an old link than a
    /// damaged text.
    fn finish(mut self) -> String {
        if !self.in_order {
            tracing::error!("a text is not rewritten: its references are not in order");
            return self.text.to_owned();
        }
        self.out.push_str(&self.text[self.at..]);
        self.out
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{
        config::origin,
        portability::examples::{self, Example},
    };

    fn map(list: &[(String, String)]) -> HashMap<String, String> {
        list.iter().cloned().collect()
    }

    fn rewrite_mentions(text: &str, people: &[(String, String)]) -> String {
        let people = map(people);
        rewrite(
            text,
            &Renames {
                people,
                ..Renames::default()
            },
        )
    }

    fn rekey_references(text: &str, projects: &[(String, String)]) -> String {
        let projects = map(projects);
        rewrite(
            text,
            &Renames {
                projects,
                ..Renames::default()
            },
        )
    }

    fn relink_pages(text: &str, pages: &HashMap<String, String>) -> String {
        let pages = pages.clone();
        rewrite(
            text,
            &Renames {
                pages,
                ..Renames::default()
            },
        )
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn words_are_replaced_whole_only() {
        let bob = pairs(&[("bob", "bobby")]);
        assert_eq!(
            rewrite_mentions("ask @bob. or @bob, not @bobcat or x@bob", &bob),
            "ask @bobby. or @bobby, not @bobcat or x@bob"
        );
        assert_eq!(
            rewrite_mentions("@bob.smith stays", &bob),
            "@bob.smith stays"
        );
    }

    #[test]
    fn chained_renames_reach_the_right_person() {
        // The validator's case: archive users ada and ada-imported, a local ada.
        let renames = pairs(&[
            ("ada", "ada-imported"),
            ("ada-imported", "ada-imported-imported"),
        ]);
        assert_eq!(
            rewrite_mentions("@ada and @ada-imported", &renames),
            "@ada-imported and @ada-imported-imported"
        );
        let keys = pairs(&[("OXI", "NEW"), ("NEW", "NEWER")]);
        assert_eq!(rekey_references("OXI-1 NEW-2", &keys), "NEW-1 NEWER-2");
    }

    #[test]
    fn mentions_ignore_case_and_use_the_new_name_as_written() {
        let ada = pairs(&[("ada", "Ada-imported")]);
        assert_eq!(
            rewrite_mentions("@Ada @ADA @ada.", &ada),
            "@Ada-imported @Ada-imported @Ada-imported."
        );
    }

    #[test]
    fn code_is_left_as_written() {
        let bob = pairs(&[("bob", "bob-imported")]);
        let text = "Hi @bob, see `@bob` and ``a ` @bob``.\n\n```\n@bob\n```\n\n    @bob indented\n\nbye @bob\n~~~~\n@bob\n~~~~\n";
        assert_eq!(
            rewrite_mentions(text, &bob),
            "Hi @bob-imported, see `@bob` and ``a ` @bob``.\n\n```\n@bob\n```\n\n    @bob indented\n\nbye @bob-imported\n~~~~\n@bob\n~~~~\n"
        );
        // An unclosed backtick is literal text, not code.
        assert_eq!(rewrite_mentions("a ` @bob", &bob), "a ` @bob-imported");
        // An indented line that continues a paragraph is prose.
        assert_eq!(
            rewrite_mentions("text\n    @bob", &bob),
            "text\n    @bob-imported"
        );
    }

    #[test]
    fn list_items_hold_paragraphs_and_code_by_their_own_indent() {
        let renames = pairs(&[("ada", "ada-imported")]);
        let keys = pairs(&[("TXT", "NEW")]);
        let both = |t: &str| rekey_references(&rewrite_mentions(t, &renames), &keys);
        // The validator's case: an indented paragraph of a list item.
        assert_eq!(
            both("1. item\n\n    continuation @ada TXT-15"),
            "1. item\n\n    continuation @ada-imported NEW-15"
        );
        // Four columns past the item's text: code inside the item.
        assert_eq!(
            both("- item\n\n      @ada TXT-1\n\nafter @ada"),
            "- item\n\n      @ada TXT-1\n\nafter @ada-imported"
        );
        // A fence inside an item.
        assert_eq!(
            both("1. item\n\n   ```\n   @ada\n   ```\n   @ada"),
            "1. item\n\n   ```\n   @ada\n   ```\n   @ada-imported"
        );
        // Out of the list again: four spaces are code.
        assert_eq!(
            both("- item\n\npara\n\n    @ada"),
            "- item\n\npara\n\n    @ada"
        );
    }

    #[test]
    fn tabs_and_blockquotes_nest_like_marked_renders_them() {
        let renames = pairs(&[("ada", "ada-imported")]);
        let keys = pairs(&[("OXI", "NEW")]);
        let both = |t: &str| rekey_references(&rewrite_mentions(t, &renames), &keys);
        let same = |t: &str| assert_eq!(both(t), t, "{t:?} is code");
        // The validator's cases (code in marked).
        same("-\tfoo\n\n\t\tcode @ada OXI-19");
        same("> - a\n>\n>       code @ada OXI-20");
        // More code in containers.
        same(">     code @ada");
        same("> quote\n>\n>     code @ada");
        same("> ```\n> @ada\n> ```");
        same("- > ```\n  > @ada\n  > ```");
        // Prose in containers.
        assert_eq!(
            both("-\tfoo\n\n\tpara @ada"),
            "-\tfoo\n\n\tpara @ada-imported"
        );
        assert_eq!(
            both("> - a\n>\n>   para @ada"),
            "> - a\n>\n>   para @ada-imported"
        );
        assert_eq!(
            both("> ```\n> @ada\n> ```\nafter @ada OXI-1"),
            "> ```\n> @ada\n> ```\nafter @ada-imported NEW-1"
        );
        assert_eq!(both("> quote\nlazy @ada"), "> quote\nlazy @ada-imported");
        // A backtick fence's info string cannot hold a backtick: prose (marked
        // renders `x` as a code span); a tilde fence's can.
        assert_eq!(
            both("``` js `x`\n@ada OXI-1"),
            "``` js `x`\n@ada-imported NEW-1"
        );
        same("~~~ js `x`\n@ada\n~~~");
    }

    #[test]
    fn a_key_has_capitals_and_a_number_that_fits() {
        let new = pairs(&[("OXI", "NEW"), ("OxI", "BAD")]);
        assert_eq!(
            rekey_references("OXI-123456789012345678 OXI-1234567890123456789 OxI-4", &new),
            "NEW-123456789012345678 OXI-1234567890123456789 OxI-4"
        );
    }

    #[test]
    fn issue_keys_follow_a_new_project_key() {
        let oxi = pairs(&[("OXI", "NEW")]);
        assert_eq!(
            rekey_references(
                "OXI-1, (OXI-22). XOXI-3 OXI-4a OXI- OXI `OXI-5` OXI_1 OXI-6",
                &oxi
            ),
            "NEW-1, (NEW-22). XOXI-3 OXI-4a OXI- OXI `OXI-5` OXI_1 NEW-6"
        );
        assert_eq!(rekey_references("ünï OXI-7", &oxi), "ünï NEW-7");
    }

    #[test]
    fn links_to_pages_follow_their_new_short_ids() {
        let new = HashMap::from([
            ("aaaaaaa2".to_owned(), "bbbbbbb2".to_owned()),
            ("bbbbbbb2".to_owned(), "ccccccc2".to_owned()),
        ]);
        for (text, expected) in [
            (
                "[a](/p/aaaaaaa2) [b](/p/bbbbbbb2)",
                "[a](/p/bbbbbbb2) [b](/p/ccccccc2)",
            ),
            (
                "[a](</p/aaaaaaa2#x> \"/p/aaaaaaa2\")",
                "[a](</p/bbbbbbb2#x> \"/p/aaaaaaa2\")",
            ),
            ("[a]: /p/aaaaaaa2?q\n", "[a]: /p/bbbbbbb2?q\n"),
            (
                "`[a](/p/aaaaaaa2)` /p/aaaaaaa2",
                "`[a](/p/aaaaaaa2)` /p/aaaaaaa2",
            ),
            (
                "[a](/p/aaaaaaa2x) [a](/x/p/aaaaaaa2)",
                "[a](/p/aaaaaaa2x) [a](/x/p/aaaaaaa2)",
            ),
        ] {
            assert_eq!(relink_pages(text, &new), expected);
        }
    }

    /// Here the UI shows a key, but the reader is careful: a fence or HTML came
    /// in some container or before the rule, or an item of a list follows.
    #[test]
    fn after_an_odd_table_rule_the_reader_is_careful() {
        for text in [
            ">    |---|---|\n> <!--\n\nOXI-1",
            "- a\n     |---|---|\n\t<!--\n\nOXI-1",
            "a ~~~\n   |---|---|\n\nOXI-1",
            "   |---|---|\n\n- OXI-1",
        ] {
            let new = rekey_references(text, &pairs(&[("OXI", "NEW")]));
            assert_eq!(new, text);
        }
    }

    #[test]
    fn addresses_of_this_server_follow() {
        let renames = Renames {
            projects: map(&pairs(&[("OXI", "NEW")])),
            pages: map(&pairs(&[("k7m2qx9a", "p4x8w2nc")])),
            server: origin("https://h.example"),
            ..Renames::default()
        };
        let own = "https://h.example";
        for path in [
            "/p/k7m2qx9a",
            "/u/ada/n-k7m2qx9a/?x#y",
            "/projects/OXI/pages/a/n-k7m2qx9a",
        ] {
            let new = path.replace("k7m2qx9a", "p4x8w2nc");
            for (from, to) in [
                (format!("[a]({path})"), format!("[a]({new})")),
                (format!("{own}{path}"), format!("{own}{new}")),
            ] {
                assert_eq!(rewrite(&from, &renames), to);
            }
        }
        let text = "[OXI-1 there](/issues/OXI-1#c) <https://h.example/issues/OXI-2>";
        assert_eq!(rewrite(text, &renames), text.replace("OXI", "NEW"));
        // `ftp` has a port of its own, and `x:` no server at all.
        for other in [
            "https://h.example:8443",
            "http://h.example",
            "https://a@h.example",
            "ftp://h.example",
            "x://h.example",
        ] {
            for path in ["/p/k7m2qx9a", "/u/ada/n-k7m2qx9a", "/issues/OXI-1"] {
                let text = format!("[a]({other}{path})");
                assert_eq!(rewrite(&text, &renames), text);
            }
        }
        // Only a web address can be of this server, whatever that says of itself.
        for (scheme, leads) in [("https", true), ("http", true), ("ftp", false)] {
            let found = leads_to(&format!("{scheme}://h.example/p/k7m2qx9a")).is_some();
            assert_eq!(found, leads, "{scheme}");
        }
    }

    #[test]
    fn urls_stay_as_written_but_link_text_follows() {
        let txt = pairs(&[("TXT", "NEW")]);
        let ada = pairs(&[("ada", "ada-imported")]);
        assert_eq!(
            rekey_references(
                "[TXT-7](https://jira.example/browse/TXT-7) <https://x.test/TXT-8> see https://x.test/TXT-9, www.x.test/TXT-10. TXT-11",
                &txt
            ),
            "[NEW-7](https://jira.example/browse/TXT-7) <https://x.test/TXT-8> see https://x.test/TXT-9, www.x.test/TXT-10. NEW-11"
        );
        assert_eq!(
            rekey_references("[t]: https://x.test/TXT-1 \"TXT-2\"\n\n[t] TXT-3", &txt),
            "[t]: https://x.test/TXT-1 \"TXT-2\"\n\n[t] NEW-3"
        );
        assert_eq!(
            rewrite_mentions("https://x.test/@ada (see https://x.test/a_(b)) @ada", &ada),
            "https://x.test/@ada (see https://x.test/a_(b)) @ada-imported"
        );
    }

    /// The references in `example` that have the new name, key or short id after
    /// an import that gives each a new one.
    fn follow(example: &Example, prefix: &str) -> BTreeSet<String> {
        let markdown = &example.markdown;
        let mut names: BTreeSet<String> = example.mentions.clone();
        names.extend(markdown.match_indices("@ada").map(|(at, _)| {
            let name = &markdown[at + 1..];
            let name = name[..name.run(username_char)].drop_end(['.', '_', '-']);
            format!("@{}", name.to_lowercase())
        }));
        let new = |n: usize| format!("someone{n}else");
        let people = (names.iter().enumerate())
            .map(|(n, name)| (name[1..].to_owned(), new(n)))
            .collect();
        // Those on other servers too.
        let ids = (markdown.match_indices("k7m2q")).filter_map(|(at, _)| markdown.get(at..at + 8));
        let pages: HashMap<String, String> = (ids.enumerate())
            .map(|(n, id)| (id.to_owned(), format!("zzzz{:04}", n + 2000)))
            .collect();
        let renames = Renames {
            people,
            projects: map(&pairs(&[("OXI", "NEW")])),
            pages: pages.clone(),
            server: origin(examples::SERVER),
        };
        let text = rewrite(markdown, &renames)
            .replace("&#45;", "-")
            .replace("\\-", "-");
        let mut found: BTreeSet<String> = (names.into_iter().enumerate())
            .filter(|(n, _)| text.contains(&new(*n)))
            .map(|(_, name)| name)
            .collect();
        found.extend(text.match_indices("NEW-").map(|(at, _)| {
            let number = &text[at + 4..];
            format!(
                "OXI-{}",
                &number[..number.run(|c: char| c.is_ascii_digit())]
            )
        }));
        found.extend((pages.into_iter()).filter_map(|(id, new)| text.contains(&new).then_some(id)));
        found.retain(|f| f.starts_with(prefix));
        found
    }

    /// Whatever the reading view shows as a link follows, and nothing in code.
    #[test]
    fn names_that_are_shown_follow() {
        examples::compare(|e| e.mentions.clone(), |e| follow(e, "@"));
    }

    #[test]
    fn keys_that_are_shown_follow() {
        examples::compare(Example::keys, |e| follow(e, "OXI-"));
    }

    #[test]
    fn pages_that_are_linked_follow() {
        examples::compare(|e| e.pages.clone(), |e| follow(e, "k7m2q"));
    }

    /// The blocks of `text` one after the other, and the pieces of each.
    fn put_together(text: &Markdown<'_>) -> [String; 2] {
        let [mut all, mut pieces] = [String::new(), String::new()];
        text.blocks(|block| match block {
            Block::Code(raw) | Block::Raw(raw) | Block::Marks(raw) | Block::File(raw) => {
                all.push_str(raw);
                pieces.push_str(raw);
            }
            Block::Prose(prose) => {
                all.push_str(prose.text);
                inline(prose, |piece| pieces.push_str(piece.text()));
            }
        });
        [all, pieces]
    }

    /// Nothing of `text` is left out, and rewriting changes what it is told to
    /// and nothing else. (`NEW` and `bea` are not in it.)
    fn stays_whole(text: &str) {
        let read = Markdown::read(text);
        let [all, pieces] = put_together(&read);
        assert_eq!(all, read.text(), "blocks of {text:?}");
        assert_eq!(pieces, read.text(), "pieces of {text:?}");
        let mut end = 0;
        references(&read, |what, _, at| {
            assert!(
                end <= at.start && at.end <= text.len(),
                "{what:?} at {at:?} of {text:?}"
            );
            end = at.end;
        });
        let there = pairs(&[("OXI", "NEW"), ("ada", "bea")]);
        let back = pairs(&[("NEW", "OXI"), ("bea", "ada")]);

        let page = |from: &str, to: &str| HashMap::from([(from.to_owned(), to.to_owned())]);
        let rewritten = |text: &str, names: &[(String, String)], from: &str, to: &str| {
            let text = rewrite_mentions(&rekey_references(text, names), names);
            relink_pages(&text, &page(from, to))
        };
        let (here, away) = ("k7m2qx9a", "zzzzzzz9");
        assert_eq!(rewritten(text, &back, away, here), text, "not rewritten");
        let changed = rewritten(text, &there, here, away);
        assert_eq!(rewritten(&changed, &back, away, here), text, "and back");
    }

    #[test]
    fn nothing_of_a_table_is_left_out() {
        for end in [
            "", " ", "\t", "  \t ", "|", "||", "| |", " | | ", "\\|", "\\\\|", "| \\", "\u{a0}",
            "|\u{a0}",
        ] {
            for stop in ["\n", "\r\n", " \r\n", "\r\r\n"] {
                for mark in ["", "> ", "- ", "> - ", "1. ", "   "] {
                    let go_on = if mark.contains(['-', '1']) {
                        "    "
                    } else {
                        mark
                    };
                    for last in ["", "|", "||", "| OXI-1 |", " | "] {
                        let text = format!(
                            "{mark}| A | @ada{end}{stop}{go_on}| - | -{end}{stop}{go_on}| OXI-1 | b{end}{stop}{go_on}{last}{stop}after"
                        );
                        stays_whole(&text);
                        stays_whole(text.drop_end(['a', 'f', 't', 'e', 'r', '\r', '\n']));
                    }
                }
            }
        }
        let new = pairs(&[("OXI", "NEW")]);
        assert_eq!(
            rekey_references("| A | B |\n| - | - |\n| OXI-1 | b |  \r\n\nx", &new),
            "| A | B |\n| - | - |\n| NEW-1 | b |  \r\n\nx"
        );
    }

    /// Even if the places are wrong.
    #[test]
    fn what_is_not_a_reference_stays_in_the_text() {
        let text = "| é | OXI-1 |";
        let mut out = Rewritten::of(text);
        out.put(7..10, "NEW");
        out.put(10..12, "-2");
        assert_eq!(out.finish(), "| é | NEW-2 |");
        for again in [7..10, 0..4, 12..99, 3..12] {
            let mut out = Rewritten::of(text);
            out.put(7..10, "NEW");
            out.put(again, "NEW");
            assert_eq!(out.finish(), text);
        }
    }

    #[test]
    fn a_title_is_no_markdown() {
        let renames = Renames {
            people: map(&pairs(&[("ada", "bea")])),
            projects: map(&pairs(&[("OXI", "NEW")])),
            ..Renames::default()
        };
        for (title, expected) in [
            ("[Bug]: OXI-1 crashes", "[Bug]: NEW-1 crashes"),
            ("[Bug]: OXI-1", "[Bug]: NEW-1"),
            ("    `OXI-1` and _OXI-2_", "    `NEW-1` and _NEW-2_"),
            ("a\\OXI-1 @team-OXI-2 xOXI-3", "a\\NEW-1 @team-OXI-2 xOXI-3"),
            ("[OXI-1](OXI-2) <OXI-3>", "[NEW-1](NEW-2) <NEW-3>"),
            (
                "https://x.io/OXI-1 OXI-2@x.io, OXI-3 of @ada",
                "https://x.io/OXI-1 OXI-2@x.io, NEW-3 of @ada",
            ),
        ] {
            assert_eq!(rewrite_plain(title, &renames), expected);
        }
    }

    /// What the generated texts are made of.
    const PARTS: &[&str] = &[
        "|",
        "|",
        " | ",
        "\\|",
        "|-|-|",
        "| - | :-: |",
        "|---|---|\n",
        "| a | b |\n|---|---|\n",
        "\\",
        "\n",
        "\n",
        "\n",
        "\r\n",
        "\r",
        "\n\n",
        " ",
        "  ",
        "    ",
        "\t",
        "> ",
        ">",
        "- ",
        "* ",
        "1. ",
        "2) ",
        "# ",
        "## ",
        " #",
        "---\n",
        "===",
        "```",
        "```\n",
        "~~~\n",
        "`",
        "``",
        "::file[a]{ref=x}",
        ":::figure\n",
        ":::\n",
        "::::columns\n",
        "<div>",
        "</div>\n",
        "<!-- ",
        " -->",
        "<b",
        "<https://x.io/OXI-1>",
        "&amp;",
        "[",
        "]",
        "![",
        "](",
        ")",
        "(",
        "[a](/p/k7m2qx9a)",
        "[r]: /p/k7m2qx9a \"t\"\n",
        "[r]:",
        "www.x.io/@ada",
        "@ada",
        "@ada.",
        "OXI-1",
        "OXI-22 ",
        "*",
        "**",
        "_",
        "~~",
        "!",
        "a",
        "word ",
        "é",
        "😀",
        "\u{a0}",
        "\u{200b}",
        "\u{feff}",
        "\u{ad}",
        "\u{202e}",
        "\u{b}",
        "\u{c}",
        "\u{85}",
        "\u{2028}",
        "\0",
        "\u{1}",
    ];

    /// Whatever stands in a text, and however long it is.
    #[test]
    fn the_blocks_of_a_text_are_all_of_it() {
        #[derive(serde::Deserialize)]
        struct Document {
            markdown: String,
        }
        let mut x = 88_172_645_463_325_252_u64;
        let mut any = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % n as u64).unwrap()
        };
        for _ in 0..20_000 {
            let text: String = (0..=any(30)).map(|_| PARTS[any(PARTS.len())]).collect();
            stays_whole(&text);
        }
        // The largest that a page may have, all mixed, and each part again and again.
        let most = |text: String| {
            text.chars()
                .take(crate::pages::MAX_BODY)
                .collect::<String>()
        };
        let long = |_| PARTS[any(PARTS.len())];
        stays_whole(&most((0..crate::pages::MAX_BODY).map(long).collect()));
        for part in PARTS {
            stays_whole(&most(part.repeat(crate::pages::MAX_BODY / part.len())));
        }
        let documents: Vec<Document> =
            serde_json::from_str(include_str!("../../tests/fixtures/markdown_generated.json"))
                .unwrap();
        for document in documents {
            stays_whole(&document.markdown);
        }
    }
}
