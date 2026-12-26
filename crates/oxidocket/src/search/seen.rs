// SPDX-License-Identifier: MPL-2.0

//! What a reader sees of a Markdown text, as plain text. The search finds
//! pages by the words of it, and shows a part of it.
//!
//! Left out are the marks of headings, lists, quotes, tables, emphasis, code
//! and our layout blocks, and where links and images lead. A file is its name, an
//! image what it says in place of itself, a link its words.
//!
//! The text is read a little more simply than in the UI, as described at
//! `work::markdown_refs`. The marks of a link by reference (`[words][label]`)
//! stay.

use std::ops::Range;

use crate::{
    pi::reference,
    portability::text::{Block, Piece, Prose, blocks, inline, is_delimiter_row},
    work::markdown_refs::file_block,
};

/// What a reader sees of `markdown` (as stored: references to personal values
/// stay whole). Each block is a line, or more.
pub fn seen(markdown: &str) -> String {
    let mut out = Text::default();
    // The text is that of a list item, where `[x]` can be a box.
    let mut item = false;
    blocks(markdown, |block| match block {
        Block::Marks(marks) => {
            item = marks.trim_end().ends_with(['-', '+', '*', '.', ')']);
        }
        Block::Code(line) => {
            out.shown.push_str(line);
            out.end();
        }
        Block::Fence(line) => {
            if let Some((_, label)) = file_block(line.text) {
                out.unescaped(label);
                out.end();
            } else if !is_layout(line.text) {
                out.prose(line, false);
            }
        }
        Block::Prose(prose) => out.prose(prose, std::mem::take(&mut item)),
    });
    out.shown
}

/// A line that opens or closes one of our blocks: `:::figure{…}`, `:::`.
fn is_layout(line: &str) -> bool {
    let line = line.trim();
    let name = line.trim_start_matches(':');
    let kind = name.split('{').next().unwrap_or_default();
    line.len() - name.len() >= 3
        && (name.is_empty()
            || matches!(kind, "figure" | "table" | "column" | "columns")
                && (name.len() == kind.len() || name.ends_with('}')))
}

/// A line under a heading (`===`), between blocks (`---`) or under the head of
/// a table.
fn is_line(text: &str) -> bool {
    let text = text.trim();
    let rule = |mark| {
        text.chars().filter(|c| *c == mark).count() >= 3
            && text.chars().all(|c| c == mark || c.is_whitespace())
    };
    is_delimiter_row(text) || ['*', '_', '='].into_iter().any(rule)
}

/// A run of `*`, `_` or `~` that may be marks.
struct Run {
    /// Where the characters not yet used are, in what is shown.
    at: Range<usize>,
    mark: char,
    opens: bool,
    closes: bool,
}

#[derive(Default)]
struct Text {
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
        let Prose { text, dense } = prose;
        let mut text = text.trim();
        if is_line(text) {
            return;
        }
        // `===` or `---` below the last line makes it a heading.
        if let Some((above, last)) = text.rsplit_once('\n')
            && ['=', '-']
                .into_iter()
                .any(|c| last.trim().trim_matches(c).is_empty())
        {
            text = above.trim_end();
        }
        let level = text.len() - text.trim_start_matches('#').len();
        if (1..=6).contains(&level) && text[level..].starts_with([' ', '\t']) {
            text = text[level..].trim_start();
            let open = text.trim_end_matches('#');
            if open.is_empty() || open.ends_with([' ', '\t']) {
                text = open.trim_end();
            }
        }
        if item {
            let task = ["[ ] ", "[x] ", "[X] "];
            text = task
                .iter()
                .find_map(|t| text.strip_prefix(t))
                .unwrap_or(text);
        }
        let from = self.shown.len();
        self.bang = false;
        // What to take out again, in what is shown.
        let mut marks: Vec<Range<usize>> = Vec::new();
        let mut runs: Vec<Run> = Vec::new();
        // The `[` still open (with the `!` of an image), and the last pair.
        let mut open: Vec<Range<usize>> = Vec::new();
        let mut pair: Option<(Range<usize>, usize)> = None;
        let mut definition = false;
        inline(Prose { text, dense }, |piece| {
            self.bang &= matches!(piece, Piece::Prose(_) | Piece::Label(_));
            match piece {
                // `[label]: address`
                Piece::Label(label) if label.ends_with("]:") => definition = true,
                Piece::Target(_) if definition => definition = false,
                Piece::Target(_) => {
                    if let Some((open, close)) = pair.take() {
                        marks.push(open);
                        marks.push(close..close + 1);
                    }
                }
                Piece::Code(span) => {
                    let code = span.trim_matches('`');
                    let inner = code.strip_prefix(' ').and_then(|c| c.strip_suffix(' '));
                    let inner = inner.filter(|c| !c.trim().is_empty());
                    self.shown.push_str(inner.unwrap_or(code));
                }
                Piece::Link(link) => {
                    let bare = link.strip_prefix('<').and_then(|l| l.strip_suffix('>'));
                    self.shown.push_str(bare.unwrap_or(link));
                }
                Piece::Prose(text) | Piece::Label(text) => {
                    self.words(text, dense, &mut runs, &mut open, &mut pair);
                }
            }
        });
        if !dense {
            self.pair_up(from, runs, &mut marks);
        }
        self.take_out(from, marks);
        self.end();
    }

    /// Show the prose `text`, and note what may be marks.
    fn words(
        &mut self,
        text: &str,
        dense: bool,
        runs: &mut Vec<Run>,
        open: &mut Vec<Range<usize>>,
        pair: &mut Option<(Range<usize>, usize)>,
    ) {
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
                    let line = rest[1..].trim_start_matches([' ', '\t', '>']);
                    used = rest.len() - line.len();
                }
                '*' | '_' | '~' if !dense => {
                    used = rest.len() - rest.trim_start_matches(c).len();
                    self.shown.push_str(&rest[..used]);
                    runs.push(Run {
                        at: at..at + used,
                        mark: c,
                        opens: false,
                        closes: false,
                    });
                }
                '[' => {
                    self.shown.push(c);
                    open.push(at - usize::from(image)..at + 1);
                }
                ']' => {
                    self.shown.push(c);
                    *pair = open.pop().map(|open| (open, at));
                }
                c => {
                    self.bang = c == '!';
                    self.shown.push(c);
                }
            }
            rest = &rest[used..];
        }
    }

    /// Find the runs that are marks: those that open before a word and close
    /// after one. (There are few of them, or the text is `dense`.)
    fn pair_up(&self, from: usize, mut runs: Vec<Run>, marks: &mut Vec<Range<usize>>) {
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let sign = |c: Option<char>| {
            c.is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace() && !reference::is_part(c))
        };
        for run in &mut runs {
            let before = self.shown[from..run.at.start].chars().next_back();
            let after = self.shown[run.at.end..].chars().next();
            let left = !space(after) && (!sign(after) || space(before) || sign(before));
            let right = !space(before) && (!sign(before) || space(after) || sign(after));
            let word = run.mark == '_';
            run.opens = left && (!word || !right || sign(before));
            run.closes = right && (!word || !left || sign(after));
        }
        let mut open: Vec<Run> = Vec::new();
        for mut run in runs {
            while run.closes && !run.at.is_empty() {
                let fits = |o: &Run| {
                    o.mark == run.mark
                        && (run.mark != '~' || (o.at.len() == run.at.len() && run.at.len() <= 2))
                };
                let Some(found) = open.iter().rposition(fits) else {
                    break;
                };
                open.truncate(found + 1);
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

    /// Take `marks` out of what is shown since `from`.
    fn take_out(&mut self, from: usize, mut marks: Vec<Range<usize>>) {
        if marks.is_empty() {
            return;
        }
        marks.sort_unstable_by_key(|m| m.start);
        let block = self.shown.split_off(from);
        let mut at = 0;
        for mark in marks {
            self.shown.push_str(&block[at..mark.start - from]);
            at = mark.end - from;
        }
        self.shown.push_str(&block[at..]);
    }
}

/// The character that `text` starts with, which starts with `&`, and how many
/// bytes that is. Only what people need to write is known by name.
fn entity(text: &str) -> (char, usize) {
    [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&#39;", '\''),
        ("&nbsp;", '\u{a0}'),
        ("&#x20;", ' '),
    ]
    .into_iter()
    .find(|(name, _)| text.starts_with(name))
    .map_or(('&', 1), |(name, c)| (c, name.len()))
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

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
            ("## One ##\n---\nx", "One x"),
            ("**bold** _it_ ***both*** ~~old~~", "bold it both old"),
            ("**a [b](/c) d**", "a b d"),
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

    /// The text is read once, however it is made.
    #[test]
    fn many_marks_are_no_trouble() {
        for part in ["*a ", "[", "![a](", "_a_ ", "~", "> ", "\\", "&"] {
            let text = part.repeat(200_000 / part.len());
            assert!(seen(&text).len() <= text.len() + 1);
        }
    }
}
