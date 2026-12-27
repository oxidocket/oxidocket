// SPDX-License-Identifier: MPL-2.0

//! What a reader sees of a Markdown text, as plain text. The search finds
//! pages by the words of it, and shows a part of it.
//!
//! Left out are the marks of headings, lists, quotes, tables, emphasis, code
//! and our layout blocks, and where links and images lead. A file is its name, an
//! image what it says in place of itself, a link its words.
//!
//! The text is read a little more simply than in the UI, as described at
//! `work::markdown_refs`.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use crate::{
    pi::reference,
    portability::{
        layout::file_block,
        look::{Look, last},
        text::{Block, Markdown, Piece, Prose, entity, inline},
    },
};

/// What a reader sees of `markdown` (as stored: references to personal values
/// stay whole). Each block is a line, or more.
pub fn seen(markdown: &str) -> String {
    let markdown = Markdown::read(markdown);
    let mut out = Text {
        labels: labels(&markdown),
        ..Text::default()
    };
    // The text is that of a list item, where `[x]` can be a box.
    let mut item = false;
    markdown.blocks(|block| match block {
        Block::Marks(marks) => {
            item = marks
                .drop_end([' ', '\t'])
                .ends_with(['-', '+', '*', '.', ')']);
        }
        Block::Code(line) | Block::Raw(line) => {
            out.shown.push_str(line);
            out.end();
        }
        Block::File(line) => {
            if let Some((_, label)) = file_block(line) {
                out.unescaped(label);
                out.end();
            }
        }
        Block::Prose(prose) => out.prose(prose, std::mem::take(&mut item)),
    });
    out.shown
}

/// What a line of a paragraph after the first can still have before its text.
const QUOTE: [char; 3] = [' ', '\t', '>'];

/// The labels that links by reference can use: those of `[label]: address`.
fn labels(markdown: &Markdown<'_>) -> HashSet<String> {
    let mut found = HashSet::new();
    if !markdown.text().has_text("]:") {
        return found;
    }
    markdown.blocks(|block| {
        if let Block::Prose(prose) = block {
            inline(prose, |piece| {
                if let Piece::Name(text) = piece
                    && let Some(text) = text.strip_suffix("]:")
                    && let Some(start) = text.to('[')
                {
                    found.extend(label(&text[start + 1..]));
                }
            });
        }
    });
    found
}

/// A label as compared, if it can be one: `[A  b]` is `[a B]`.
fn label(text: &str) -> Option<String> {
    (text.first(1000) == text).then(|| {
        let words: Vec<&str> = text.split_whitespace().collect();
        words.join(" ").to_lowercase()
    })
}

/// A run of `*`, `_` or `~` that may be marks.
struct Run {
    /// Where the characters not yet used are, in what is shown.
    at: Range<usize>,
    /// Where it is in the text of the block.
    written: usize,
    mark: char,
    /// How many there were.
    length: usize,
    opens: bool,
    closes: bool,
}

/// A `[` that is still open: where it is in what is shown (with the `!` of an
/// image), and where its words start in the text.
struct Open {
    at: Range<usize>,
    words: usize,
    /// There are brackets in it, so it is no label.
    more: bool,
}

/// A `[` and its `]`.
struct Pair {
    open: Range<usize>,
    close: usize,
    /// As written, if it can be a label.
    label: Option<Range<usize>>,
    /// It is a link or a label already.
    done: bool,
}

/// What may be marks in a block.
#[derive(Default)]
struct Found {
    runs: Vec<Run>,
    open: Vec<Open>,
    /// In the order of their `]`.
    pairs: Vec<Pair>,
}

#[derive(Default)]
struct Text {
    labels: HashSet<String>,
    shown: String,
    /// It ends with a `!` that makes an image of a `[` right after it.
    bang: bool,
}

impl Text {
    /// The next block starts on its own line.
    fn end(&mut self) {
        if !self.shown.is_empty() && !self.shown.ends_with('\n') {
            self.shown.push('\n');
        }
    }

    /// The name in a `::file[…]` line.
    fn unescaped(&mut self, label: &str) {
        let mut chars = label.chars().peekable();
        while let Some(c) = chars.next() {
            let escaped = chars.next_if(|next| c == '\\' && next.is_ascii_punctuation());
            self.shown.push(escaped.unwrap_or(c));
        }
    }

    fn prose(&mut self, prose: Prose<'_>, item: bool) {
        let mut text = prose.text.core();
        if item {
            let task = ["[ ]", "[x]", "[X]"];
            text = task
                .iter()
                .find_map(|t| text.strip_prefix(t)?.strip_prefix([' ', '\t']))
                .map(|t| t.skip([' ', '\t']))
                .filter(|t| !t.is_empty() && !t.starts_with('\n'))
                .unwrap_or(text);
        }
        let from = self.shown.len();
        self.bang = false;
        // What to take out again, in what is shown.
        let mut marks: Vec<Range<usize>> = Vec::new();
        let mut found = Found::default();
        let mut definition = false;
        // Where the piece is in the text.
        let mut at = 0;
        inline(Prose { text, ..prose }, |piece| {
            self.bang &= matches!(piece, Piece::Prose(_) | Piece::Label(_));
            let (Piece::Prose(written)
            | Piece::Label(written)
            | Piece::Name(written)
            | Piece::Code(written)
            | Piece::Link(written)
            | Piece::Target(written)) = piece;
            match piece {
                Piece::Name(_) => definition = true,
                Piece::Target(_) if definition => definition = false,
                Piece::Target(_) => {
                    if let Some(pair) = found.pairs.last_mut() {
                        pair.done = true;
                        marks.push(pair.open.clone());
                        marks.push(pair.close..pair.close + 1);
                    }
                }
                Piece::Code(span) => {
                    let code = span.skip('`').drop_end('`');
                    let inner = code.strip_prefix(' ').and_then(|c| c.strip_suffix(' '));
                    let inner = inner.filter(|c| !c.blank());
                    for (n, line) in inner.unwrap_or(code).split('\n').enumerate() {
                        // As in `words`: the `>` of a quote.
                        let marks = if n > 0 { line.run(QUOTE) } else { 0 };
                        self.shown.push_str(if n > 0 { "\n" } else { "" });
                        self.shown.push_str(&line[marks..]);
                    }
                }
                Piece::Link(link) => {
                    let bare = link.strip_prefix('<').and_then(|l| l.strip_suffix('>'));
                    self.shown.push_str(bare.unwrap_or(link));
                }
                Piece::Prose(_) | Piece::Label(_) => {
                    self.words(written, at, prose.dense, &mut found);
                }
            }
            at += written.len();
        });
        if !prose.dense {
            pair_up(text, found.runs, &mut marks);
        }
        if !self.labels.is_empty() {
            self.by_reference(text, found.pairs, &mut marks);
        }
        self.take_out(from, marks);
        self.end();
    }

    /// Show the prose `text`, which starts at `start` in its block, and note what
    /// may be marks.
    fn words(&mut self, text: &str, start: usize, dense: bool, found: &mut Found) {
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let at = self.shown.len();
            let next = rest[c.len_utf8()..].chars().next();
            let mut used = c.len_utf8();
            let image = std::mem::take(&mut self.bang);
            match c {
                '\\' if next.is_some_and(|n| n.is_ascii_punctuation()) => {
                    self.shown.extend(next);
                    used += 1;
                }
                // The end of a line that the next one does not go on from.
                '\\' if next == Some('\n') => {}
                '&' => {
                    let (shown, length) = entity(rest);
                    self.shown.push(shown);
                    used = length;
                }
                '\n' => {
                    self.shown.push('\n');
                    // Lines after the first still have the `>` of a quote.
                    used = 1 + rest[1..].run(QUOTE);
                }
                '*' | '_' | '~' if !dense => {
                    used = rest.run(c);
                    self.shown.push_str(&rest[..used]);
                    found.runs.push(Run {
                        at: at..at + used,
                        written: start + text.len() - rest.len(),
                        mark: c,
                        length: used,
                        opens: false,
                        closes: false,
                    });
                }
                '[' => {
                    self.shown.push(c);
                    if let Some(around) = found.open.last_mut() {
                        around.more = true;
                    }
                    found.open.push(Open {
                        at: at - usize::from(image)..at + 1,
                        words: start + text.len() - rest.len() + 1,
                        more: false,
                    });
                }
                ']' => {
                    self.shown.push(c);
                    let end = start + text.len() - rest.len();
                    found.pairs.extend(found.open.pop().map(|open| Pair {
                        open: open.at,
                        close: at,
                        label: (!open.more).then_some(open.words..end),
                        done: false,
                    }));
                }
                c => {
                    self.bang = c == '!';
                    self.shown.push(c);
                }
            }
            rest = &rest[used..];
        }
    }

    /// Find the marks of links by reference: `[words][label]`, `[label][]` and
    /// `[label]`.
    fn by_reference(&self, text: &str, mut pairs: Vec<Pair>, marks: &mut Vec<Range<usize>>) {
        pairs.sort_unstable_by_key(|p| p.open.end);
        let starts: HashMap<usize, usize> = pairs
            .iter()
            .enumerate()
            .map(|(n, p)| (p.open.start, n))
            .collect();
        let known = |p: &Pair| {
            let label = p.label.clone().and_then(|at| label(&text[at]));
            label.is_some_and(|label| self.labels.contains(&label))
        };
        for n in 0..pairs.len() {
            if pairs[n].done {
                continue;
            }
            let (open, close) = (pairs[n].open.clone(), pairs[n].close);
            let next = starts.get(&(close + 1)).copied();
            let next = next.filter(|next| {
                let next = &pairs[*next];
                let empty = next.open.end == next.close;
                !next.done && known(if empty { &pairs[n] } else { next })
            });
            if let Some(next) = next {
                pairs[next].done = true;
                marks.push(open);
                marks.push(close..pairs[next].close + 1);
            } else if known(&pairs[n]) {
                marks.push(open);
                marks.push(close..close + 1);
            }
        }
    }

    /// Take `marks` out of what is shown since `from`.
    fn take_out(&mut self, from: usize, mut marks: Vec<Range<usize>>) {
        if marks.is_empty() {
            return;
        }
        marks.sort_unstable_by_key(|m| m.start);
        let block = self.shown.split_off(from);
        let mut at = 0;
        for mark in marks {
            // A label goes with the marks in it.
            if mark.start - from >= at {
                self.shown.push_str(&block[at..mark.start - from]);
                at = mark.end - from;
            }
        }
        self.shown.push_str(&block[at..]);
    }
}

/// Find the runs that are marks: those that open before a word and close
/// after one.
fn pair_up(text: &str, mut runs: Vec<Run>, marks: &mut Vec<Range<usize>>) {
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let sign = |c: Option<char>| {
        c.is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace() && !reference::is_part(c))
    };
    for run in &mut runs {
        let before = text[..run.written].chars().next_back();
        let after = text[run.written + run.length..].chars().next();
        let left = !space(after) && (!sign(after) || space(before) || sign(before));
        let right = !space(before) && (!sign(before) || space(after) || sign(after));
        let word = run.mark == '_';
        run.opens = left && (!word || !right || sign(before));
        run.closes = right && (!word || !left || sign(after));
    }
    let mut open: Vec<Run> = Vec::new();
    // How many of those have nothing for a run of a kind: they are not looked
    // at again for the next one, as there can be many.
    let mut nothing: HashMap<(char, bool, usize), usize> = HashMap::new();
    for mut run in runs {
        let length = if run.mark == '~' {
            run.length.min(3)
        } else {
            run.length % 3
        };
        let kind = (run.mark, run.opens, length);
        while run.closes && !run.at.is_empty() {
            let fits = |o: &Run| {
                let (a, b) = (o.length, run.length);
                o.mark == run.mark
                    && if run.mark == '~' {
                        a == b && a <= 2
                    } else {
                        // `**a*b**` has a star in it.
                        !(o.closes || run.opens) || (a + b) % 3 != 0 || a % 3 == 0
                    }
            };
            let from = nothing.get(&kind).copied().unwrap_or_default();
            let Some(found) = last(&open[from..], fits).map(|n| from + n) else {
                nothing.insert(kind, open.len());
                break;
            };
            open.truncate(found + 1);
            for n in nothing.values_mut() {
                *n = found.min(*n);
            }
            let opener = &mut open[found].at;
            let both = opener.len().min(run.at.len());
            marks.push(opener.end - both..opener.end);
            marks.push(run.at.start..run.at.start + both);
            opener.end -= both;
            run.at.start += both;
            if opener.start == opener.end {
                open.pop();
            }
        }
        if run.opens && !run.at.is_empty() {
            open.push(run);
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::{
        portability::{
            look::steps,
            references::{Renames, rewrite},
        },
        work::markdown_refs::refs,
    };

    /// On one line, as an excerpt is.
    fn line(markdown: &str) -> String {
        seen(markdown)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn only_what_a_reader_sees() {
        for (markdown, shown) in [
            ("# One\n\ntwo\n===\n\nthree ##", "One two three ##"),
            ("#\n\na\n\n===\n\n## ##\n\n- ---\n[x] b", "a === [x] b"),
            ("## One ##\n---\nx", "One x"),
            ("**bold** _it_ ***both*** ~~old~~", "bold it both old"),
            ("**a [b](/c) d**", "a b d"),
            ("**a*b** *a **b** c* a*b*c", "a*b a b c abc"),
            (
                "<https://x.io>**a** ![b](/c)**d** `e`*f*",
                "https://x.ioa bd ef",
            ),
            (
                "2 * 3 * 4, snake_case_name, a ~ b, *",
                "2 * 3 * 4, snake_case_name, a ~ b, *",
            ),
            (r"\*not\* \[this\] a\_b", "*not* [this] a_b"),
            ("[words](https://example.com/x \"Title\") on", "words on"),
            ("a![alt](/a.png) ![](/b.png)", "aalt"),
            ("[![alt](/a.png)](/b)", "alt"),
            ("[no link] [x]", "[no link] [x]"),
            ("[a]: https://example.com/a\n\ntext", "text"),
            (
                "<https://example.com/a> https://example.com/b",
                "https://example.com/a https://example.com/b",
            ),
            ("Use `a * b` and `` `c` ``", "Use a * b and `c`"),
            ("- [x] done\n- [ ] open\n1. first", "done open first"),
            ("[x] no list", "[x] no list"),
            ("---\n[x] no list\n- [x]", "[x] no list [x]"),
            ("> quoted *words*\n> go on\n\nend", "quoted words go on end"),
            (
                "| Name | `Code` |\n| :-- | --- |\n| a \\| b | *c* |",
                "Name Code a | b c",
            ),
            (
                "```rust\nlet a = b * c * d;\n```\nx",
                "let a = b * c * d; x",
            ),
            ("> ```\n> in * a\n> ```", "in * a"),
            ("    indented *code*", "indented *code*"),
            ("one\\\ntwo", "one two"),
            ("R&amp;D &lt;b> <b>raw</b> &", "R&D <b> <b>raw</b> &"),
            ("one\n\n* * *\n\ntwo", "one two"),
            ("", ""),
        ] {
            assert_eq!(line(markdown), shown, "{markdown}");
        }
    }

    #[test]
    fn links_by_reference_are_their_words() {
        for (text, shown) in [
            (
                "[words][label] and [label] and [Label][] and [no]",
                "words and label and Label and [no]",
            ),
            (
                "![alt][label] [**a** b][ LABEL ] [x][no]",
                "alt a b [x][no]",
            ),
            ("[a [label] b](/c) [_][label]", "a label b _"),
            (r"[a][l\]] ![ `c` [b]:](/x) d", "a c [b]: d"),
        ] {
            let text = format!("{text}\n\n[label]: https://example.com/hidden \"T\"\n[l\\]]: /b\n");
            assert_eq!(line(&text), shown, "{text}");
        }
        assert_eq!(line("[words][label]"), "[words][label]");
    }

    #[test]
    fn no_entity_makes_a_reference() {
        assert_eq!(
            line("&#65;&#x42; &#39; &#0; &#x110000; &#;"),
            "AB ' &#0; &#x110000; &#;"
        );
        let ada = reference::encode(Uuid::now_v7());
        let forged = ada
            .chars()
            .map(|c| format!("&#{};", u32::from(c)))
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(line(&forged), forged);
        assert!(!seen(&forged).contains(reference::is_part));
    }

    #[test]
    fn code_over_several_lines_has_no_marks_of_a_quote() {
        assert_eq!(line("> `a\n> b` c"), "a b c");
        assert_eq!(line("> - `a\n>   b` c"), "a b c");
        assert_eq!(line("> ``a > b\n> `c` ``"), "a > b `c`");
    }

    #[test]
    fn our_blocks_are_their_content() {
        let id = Uuid::now_v7();
        let text = format!(
            "::file[a \\[1\\].pdf]{{ref={id} view=card}}\n\n\
             ::::columns\n:::column\n::file[left.pdf]{{ref={id}}}\n:::\n:::column\nright\n:::\n::::\n\n\
             :::table{{sort=1 dir=asc}}\n| Name |\n| - |\n| kiwi |\n:::\n\n\
             :::figure{{align=right width=50}}\n![plan](/api/v1/attachments/{id}/content)\nCaption\n:::"
        );
        assert_eq!(
            line(&text),
            "a [1].pdf left.pdf right Name kiwi plan Caption"
        );
        // Not valid: the text that the reader sees too.
        assert_eq!(line("::file[a.pdf]{ref=1}"), "::file[a.pdf]{ref=1}");
        assert_eq!(line("::: note"), "::: note");
    }

    #[test]
    fn a_personal_value_stays_whole_or_goes() {
        let ada = reference::encode(Uuid::now_v7());
        let text = format!("*{ada}* [mail](mailto:{ada}) <{ada}>");
        assert_eq!(line(&text), format!("{ada} mail <{ada}>"));
    }

    /// What the UI shows of two thousand generated documents
    /// (ui/src/lib/generatedDocuments.test.js), apart from spaces.
    #[test]
    fn reads_what_the_ui_shows() {
        #[derive(serde::Deserialize)]
        struct Document {
            markdown: String,
            text: String,
        }
        let documents: Vec<Document> =
            serde_json::from_str(include_str!("../../tests/fixtures/markdown_generated.json"))
                .unwrap();
        // Our blocks count as marks here, even if one is not complete.
        let words = |text: &str| {
            let text: String = text.split_whitespace().collect();
            text.replace("columns", "")
                .replace("column", "")
                .replace("figure{align=left}", "")
                .replace(':', "")
        };
        let other: Vec<String> = documents
            .iter()
            .filter(|d| words(&seen(&d.markdown)) != words(&d.text))
            .map(|d| {
                format!(
                    "{:?}\n  {:?}\n  {:?}",
                    d.markdown,
                    d.text,
                    line(&d.markdown)
                )
            })
            .collect();
        // Marks that belong to nothing, and what goes on without the marks of a
        // list or quote, are read more simply here.
        assert!(
            other.len() * 25 < documents.len(),
            "{}: {}",
            other.len(),
            other.join("\n")
        );
    }

    /// `text` with `c`, after `shift` other bytes, before each run of marks.
    fn widened(text: &str, c: char, shift: usize) -> String {
        let mut out = String::new();
        let mut marks = false;
        for at in text.chars() {
            if at.is_ascii_punctuation() && !marks {
                out.extend(std::iter::repeat_n('x', shift));
                out.push(c);
            }
            marks = at.is_ascii_punctuation();
            out.push(at);
        }
        out
    }

    /// Four times the text is four times the work, however it is made and
    /// wherever its characters begin.
    #[test]
    #[allow(clippy::too_many_lines)] // the shapes
    fn the_work_grows_with_the_text_and_not_faster() {
        type Make<'a> = &'a dyn Fn(usize) -> String;
        let closed = |n: usize| format!("{}a{}", "[".repeat(n), "]".repeat(n));
        let after_a_lost_fence = |text: String| format!("- a\n  ```\n\n{text}");
        let shapes: &[(&str, Make)] = &[
            ("closed brackets", &closed),
            ("groups of brackets", &|n| closed(100).repeat(n / 100)),
            ("open brackets", &|n| "[".repeat(n)),
            ("brackets and words", &|n| "[a ".repeat(n)),
            ("labels", &|n| "[b][a]".repeat(n)),
            ("images", &|n| {
                format!("{}a{}", "![".repeat(n), "](/b)".repeat(n))
            }),
            ("links", &|n| "[a](b ".repeat(n)),
            ("titles", &|n| "[a](b \"c [a](b 'c ".repeat(n)),
            ("addresses", &|n| "[a](<b ".repeat(n)),
            ("parentheses", &|n| {
                format!("[a]{}{}", "(".repeat(n), ")".repeat(n))
            }),
            ("stars", &|n| "*a ".repeat(n)),
            ("stars and lines", &|n| {
                after_a_lost_fence(format!("{}{}", "*a ".repeat(n), "b_ ".repeat(n)))
            }),
            ("runs", &|n| {
                after_a_lost_fence(format!("{}{}", "**a ".repeat(n), "b*c ".repeat(n)))
            }),
            ("tildes", &|n| {
                after_a_lost_fence(format!("{}{}", "~a ".repeat(n), "b~~ ".repeat(n)))
            }),
            ("backticks", &|n| "`".repeat(n)),
            ("runs of backticks", &|n| {
                after_a_lost_fence((0..n).map(|n| "`".repeat(n % 50) + "a").collect())
            }),
            ("<", &|n| "<".repeat(n)),
            ("open autolinks", &|n| "<http://a".repeat(n)),
            ("&", &|n| "&".repeat(n)),
            ("numbers", &|n| "&#1".repeat(n)),
            ("definitions", &|n| "[a]: b\n".repeat(n)),
            ("open definitions", &|n| "[a\n".repeat(n)),
            ("definitions without an address", &|n| "[a]:\n\n".repeat(n)),
            ("tables", &|n| {
                format!("|a|b|\n|-|-|\n{}", "|*a|[b]|\n".repeat(n))
            }),
            ("a wide table", &|n| {
                format!("{}\n{}\n", "|a".repeat(n), "|-".repeat(n))
            }),
            ("lines like tables", &|n| "|-|\n".repeat(n)),
            ("quotes", &|n| "> ".repeat(n)),
            ("lists", &|n| "- ".repeat(n)),
            ("spaces", &|n| format!("- a\n{}b", " ".repeat(n))),
            ("addresses in the text", &|n| "www.a.".repeat(n)),
            ("addresses and brackets", &|n| "www.a](".repeat(n)),
            ("addresses and parentheses", &|n| "www.a)".repeat(n)),
            ("open numbers", &|n| "&#".repeat(n)),
            ("mentions", &|n| "@a.".repeat(n)),
            ("keys", &|n| "OXI-4".repeat(n)),
            ("a table that ends in spaces", &|n| {
                format!("{}\n{}{}\n", "|a".repeat(n), "|-".repeat(n), " ".repeat(n))
            }),
            ("a deep list and empty lines", &|n| {
                format!("{}a{}", "- ".repeat(n), "\n".repeat(n))
            }),
            ("files", &|n| "::file[".repeat(n)),
            ("attributes of files", &|n| {
                format!("::file[a]{{{}}}", "view=card ".repeat(n))
            }),
            ("figures without an end", &|n| {
                ":::figure\n![x](/x)\n".repeat(n)
            }),
            ("a figure and lines", &|n| {
                format!(":::figure\n![x](/x)\n{}", "a\n".repeat(n))
            }),
            ("columns without an end", &|n| {
                "::::columns\n:::column\na\n".repeat(n)
            }),
            ("columns that are too many", &|n| {
                format!("::::columns\n{}", ":::column\n:::\n".repeat(n))
            }),
            ("figures in a column", &|n| {
                format!(
                    "::::columns\n:::column\n{}",
                    ":::figure\n![x](/x)\n:::\n".repeat(n)
                )
            }),
            ("tables of ours", &|n| ":::table\n|a|\n|-|\n".repeat(n)),
            ("open definitions", &|n| "[a]: /x \"".repeat(n)),
            ("lines of definitions", &|n| "[a]: /x\n\"".repeat(n)),
            ("definitions and underlines", &|n| {
                format!("> {}x\n{}", "[a]: /b\n".repeat(n), "===\n".repeat(n))
            }),
            ("addresses that lead nowhere", &|n| {
                "www.a.b[OXI-1](/x) ".repeat(n)
            }),
            ("marks beside keys", &|n| {
                format!("{}OXI-1{}", "_".repeat(n), "_".repeat(n))
            }),
            ("keys and marks", &|n| "OXI-1_".repeat(n)),
            ("escapes", &|n| "\\@ada&#64;".repeat(n)),
            ("local parts", &|n| "a.b@".repeat(n)),
            ("old line ends", &|n| "a\r".repeat(n)),
            ("html", &|n| "<div>\n\n<b a=\"".repeat(n)),
            ("html that never ends", &|n| "<!--\na".repeat(n)),
            ("groups", &|n| ":::a{\n".repeat(n)),
        ];
        for (name, make) in shapes {
            let check = |name: &str, n: usize, make: &dyn Fn(usize) -> String| {
                let work = |n| {
                    let text = make(n) + "\n\n[a]: /b";
                    assert!(seen(&text).len() <= text.len() + 1, "{name}");
                    let new = |old: &str| HashMap::from([(old.to_owned(), "new".to_owned())]);
                    let renames = Renames {
                        people: new("oxi"),
                        projects: new("OXI"),
                        pages: new("ab2cd3ef"),
                        ..Renames::default()
                    };
                    let steps = steps(|| {
                        drop(seen(&text));
                        drop(refs(&text));
                        drop(rewrite(&text, &renames));
                    });
                    (steps, text.len())
                };
                let ((few, _), (many, length)) = (work(n), work(4 * n));
                assert!(many <= few * 9 / 2 + 1000, "{name}: {few}, then {many}");
                assert!(many <= length * 300, "{name}: {many} for {length}");
            };
            check(name, 1500, make);
            for c in ['é', '—', '😀'] {
                for shift in 0..=8 {
                    let make = |n| widened(&make(n), c, shift);
                    check(&format!("{name}, {c} after {shift}"), 100, &make);
                }
            }
        }
    }
}
