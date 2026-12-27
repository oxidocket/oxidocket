// SPDX-License-Identifier: MPL-2.0

//! Which lines a list item and a quote take, as `marked` 18.4.2 decides it (`list`
//! and `blockquote` in its Tokenizer; the names of its variables stand beside ours).
//! It gives each item its lines before it reads what is in them, so the
//! outermost item decides first, and may end while a paragraph far inside is
//! still open. This is that rule and no other: do not add cases to it from
//! examples, but compare it with the source when `marked` changes.

use super::{
    html,
    look::Look,
    text::{Cursor, Fence, Mark, fence_open, is_heading, is_rule, is_underline, opens},
};

/// How a container takes a line.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Taken {
    /// With its mark, or the indentation of its text.
    Whole,
    /// Without: only a paragraph goes on like that. The line keeps its columns.
    Lazy,
}

/// Block containers.
#[derive(Clone, Copy)]
pub(super) enum Container<'a> {
    Quote(Quote),
    Item(Item<'a>),
}

impl<'a> Container<'a> {
    /// What takes the line at `c`, which is then read up to its text there.
    /// `None`: the container ends before the line.
    pub fn takes(&mut self, c: &mut Cursor<'a>) -> Option<Taken> {
        match self {
            Self::Quote(quote) => quote.takes(c),
            Self::Item(item) => item.takes(c),
        }
    }
}

/// A blockquote.
#[derive(Clone, Copy)]
pub(super) struct Quote {
    /// The last line has text, with which a paragraph can go on.
    text: bool,
    /// It has its `>`.
    marked: bool,
    /// Then: it ends with one space, and no more.
    space: bool,
}

impl Quote {
    /// With the first line, read up to its text.
    pub fn new(c: &Cursor<'_>) -> Self {
        Self {
            text: !c.blank() && c.indent() < 4,
            marked: true,
            space: one_space(c.rest),
        }
    }

    /// Whether the last line has its `>`.
    pub fn is_marked(self) -> bool {
        self.marked
    }

    pub fn ends_in_space(self) -> bool {
        self.space
    }

    fn takes(&mut self, c: &mut Cursor<'_>) -> Option<Taken> {
        if c.quote_mark() {
            (self.text, self.space) = (!c.blank(), one_space(c.rest));
            self.marked = true;
            Some(Taken::Whole)
        } else {
            (self.marked, self.space) = (false, false);
            (self.text && !c.blank() && !starts_block(*c, 3)).then_some(Taken::Lazy)
        }
    }
}

/// The paragraph that surely goes on in the last line (`textCol`).
#[derive(Clone, Copy, PartialEq)]
enum Text {
    /// None, or that is not sure.
    No,
    /// Its text starts in this column.
    At(usize),
    /// A fence or HTML may hold every later line.
    Never,
}

/// Whether the lines of an item leave a code fence open (`trackFence`).
#[derive(Clone, Copy)]
enum Fenced {
    No,
    By(Fence),
    /// Another container or HTML may hold the fence (`?`).
    Unsure,
}

/// A list item.
#[derive(Clone, Copy)]
pub(super) struct Item<'a> {
    /// The column its text starts at (`indent`).
    width: usize,
    /// The last line, from there on (`line`).
    line: Cursor<'a>,
    /// That is the line with the mark of the item.
    first: bool,
    /// It is blank (`blankLine`).
    blank: bool,
    /// It has gone on with a paragraph (`lineIsLazy`).
    lazy: bool,
    text: Text,
    /// The indentation that keeps `===` in that paragraph (`textPad`).
    pad: usize,
    fence: Fenced,
}

impl<'a> Item<'a> {
    /// With the first line, read up to its text.
    pub fn new(width: usize, line: Cursor<'a>) -> Self {
        let mut item = Self {
            width,
            line,
            first: true,
            blank: line.blank(),
            lazy: false,
            text: Text::No,
            pad: 0,
            fence: Fenced::No,
        };
        item.add(line);
        item
    }

    fn takes(&mut self, c: &mut Cursor<'a>) -> Option<Taken> {
        let blank = c.blank();
        // An item can start with one blank line, not with two.
        if self.first && self.blank && blank || starts_block(*c, self.limit()) {
            return None;
        }
        let taken = if blank || c.indent() >= self.width {
            c.skip_cols(self.width);
            c.listed = true;
            self.add(*c);
            Taken::Whole
        } else {
            if self.blank || !self.lazy && self.ends_paragraph() {
                return None;
            }
            c.listed = true;
            self.keep_text(c);
            Taken::Lazy
        };
        self.line = *c;
        (self.first, self.blank) = (false, blank);
        self.lazy = taken == Taken::Lazy;
        Some(taken)
    }

    /// Up to so many spaces before a mark, it starts a block beside the item.
    fn limit(&self) -> usize {
        self.width.saturating_sub(1).min(3)
    }

    /// Note what the item has with this line, that it takes whole.
    fn add(&mut self, line: Cursor<'a>) {
        self.fence = match self.fence {
            Fenced::By(fence) if fence.closes(line.indent(), line.body()) => Fenced::No,
            Fenced::No if line.indent() <= 3 => {
                let body = line.body();
                if body.starts_with(['<', '>']) || opens(&mut line.clone(), false).is_some() {
                    Fenced::Unsure
                } else {
                    fence_open(body).map_or(Fenced::No, |(mark, len)| {
                        Fenced::By(Fence {
                            mark,
                            len,
                            depth: 0,
                        })
                    })
                }
            }
            fence => fence,
        };
        let indent = line.indent();
        let goes_on = matches!(self.text, Text::At(col)
            if !line.blank() && (indent >= col + 4 || !may_interrupt(line.body())));
        if self.text == Text::Never || goes_on {
            return;
        }
        self.text = Text::No;
        let block = self.after_marks(line);
        if block.blank() || block.indent() > 3 {
            return;
        }
        let text = block.body();
        if !may_interrupt(text) {
            let col = indent + line.body().len() - text.len();
            self.text = Text::At(col);
            self.pad = if text.len() == line.body().len() {
                col + 4
            } else {
                0
            };
        } else if text.starts_with(['`', '~', '<']) {
            self.text = Text::Never;
        }
    }

    /// `line` after the marks of lists and quotes in it. The width of tabs
    /// depends on where they are, so a line with one stays.
    fn after_marks(&self, line: Cursor<'a>) -> Cursor<'a> {
        let tabs = line.body().has('\t');
        let mut block = line;
        while !(tabs || block.indent() <= self.limit() && is_rule(&block))
            && let Some(mut after) = block.mark()
            && (block.quoted() || after.rest.is_empty() || after.rest.starts_with(' '))
        {
            after.skip_cols(1);
            block = after;
        }
        block
    }

    /// Whether the last line is no paragraph that can go on.
    fn ends_paragraph(&self) -> bool {
        let last = if self.first {
            self.after_marks(self.line)
        } else {
            self.line
        };
        let mut inside = self.line;
        while let Some(mut after) = inside.mark()
            && (inside.quoted() || after.indent() > 0)
        {
            after.skip_cols(if inside.quoted() { 1 } else { after.indent() });
            inside = after;
        }
        let (body, rel) = (last.body(), last.indent());
        matches!(self.fence, Fenced::By(_))
            || self.first && last.blank()
            || rel >= 4 && !matches!(self.text, Text::At(_))
            || rel <= self.limit() && (is_block(&last) || html::start(body, false).is_some())
            // A tab that is left there is no space.
            || inside.indent() <= 3 && !inside.rest.starts_with(['\t']) && is_block(&inside)
    }

    /// Set text that goes on so far in that nothing in the item takes it for
    /// the line under a heading, or for an item of a list.
    fn keep_text(&self, c: &mut Cursor<'a>) {
        let last = self.line.indent();
        let in_text = matches!(self.text, Text::At(_));
        if is_underline(c) {
            let indented = !self.lazy && last >= 4;
            let under_text = last <= 3 && !starts_block(self.line, 3) && !self.line.blank();
            if indented || self.lazy || under_text {
                let pad = match (indented, in_text && self.pad == 0) {
                    (true, _) => self.pad,
                    (false, true) => 0,
                    (false, false) => 4,
                };
                c.skip_cols(c.indent());
                c.pending = pad;
            }
        }
        let mut text = self.line;
        if !self.lazy
            && c.indent() >= 4
            && let Some(Mark::Item(width)) = opens(&mut text, false)
            && !text.blank()
            && text.indent() == 0
            && text.mark().is_none()
            && c.indent() >= width
        {
            let mut rest = *c;
            rest.skip_cols(width);
            if matches!(opens(&mut rest, true), Some(Mark::Item(_))) {
                c.pending += 4;
            }
        }
    }
}

fn one_space(line: &str) -> bool {
    line.len() - line.drop_end([' ', '\t']).len() == 1
}

/// Whether the line at `c`, with at most `limit` spaces before it, starts
/// something of its own, instead of going on with the paragraph.
fn starts_block(mut c: Cursor<'_>, limit: usize) -> bool {
    c.indent() <= limit
        && (is_block(&c)
            || html::start(c.body(), false).is_some()
            || opens(&mut c, false).is_some())
}

/// Whether the line is a fence, a heading or a rule.
fn is_block(c: &Cursor<'_>) -> bool {
    is_rule(c) || is_heading(c.body()) || fence_open(c.body()).is_some()
}

/// Whether `text` might be something else than a paragraph, also a table
/// (`listTextInterrupt`).
fn may_interrupt(text: &str) -> bool {
    let mut c = Cursor::new(text);
    let rule = text.run(['-', '*', '_', ' ', '\t']) == text.len() && {
        let marks = text.chars().filter(|c| !matches!(c, ' ' | '\t')).count();
        marks >= 3
    };
    text.starts_with(['>', '<'])
        || text.starts_with("```")
        || text.starts_with("~~~")
        || is_heading(text)
        || is_underline(&c)
        || rule
        || text.has('|')
        || opens(&mut c, false).is_some()
}

#[cfg(test)]
mod tests {
    use base64::prelude::{BASE64_STANDARD, Engine as _};

    use crate::portability::text::{Block, Markdown};

    /// All texts of some lines, from `ui/src/lib/generatedDocuments.js`.
    #[derive(serde::Deserialize)]
    struct Texts {
        /// The lines that can stand in each place.
        places: Vec<Vec<String>>,
        /// Whether the UI shows the last line as code: one bit for each text.
        code: String,
    }

    fn ends_in_code(text: &str) -> bool {
        let markdown = Markdown::read(text);
        let mut code = false;
        markdown.blocks(|block| match block {
            Block::Code(line) => code = line.contains("OXI-1"),
            Block::Prose(prose) if prose.text.contains("OXI-1") => code = false,
            _ => {}
        });
        code
    }

    /// Those that differ from the UI: a last line that is code there, and one
    /// that is only code here.
    fn differences(texts: &Texts, part: usize, parts: usize) -> [Vec<String>; 2] {
        let bits = BASE64_STANDARD.decode(&texts.code).unwrap();
        let all: usize = texts.places.iter().map(Vec::len).product();
        let mut differ = [Vec::new(), Vec::new()];
        for n in (part..all).step_by(parts) {
            let (mut lines, mut rest) = (Vec::new(), n);
            for place in texts.places.iter().rev() {
                lines.push(&*place[rest % place.len()]);
                rest /= place.len();
            }
            lines.reverse();
            let text = lines.join("\n");
            let shown = bits[n / 8] >> (n % 8) & 1 == 1;
            if ends_in_code(&text) != shown {
                differ[usize::from(!shown)].push(text);
            }
        }
        differ
    }

    /// Nothing in code is taken for text; a few texts may be taken for code.
    /// `LISTS` names a file of more of them.
    #[test]
    fn a_list_ends_where_the_reading_view_ends_it() {
        let file = std::env::var("LISTS").map_or_else(
            |_| include_str!("../../tests/fixtures/markdown_lists.json").to_owned(),
            |path| std::fs::read_to_string(path).unwrap(),
        );
        for texts in serde_json::from_str::<Vec<Texts>>(&file).unwrap() {
            let parts: Vec<_> = std::thread::scope(|scope| {
                let start = |part| {
                    let texts = &texts;
                    scope.spawn(move || differences(texts, part, 6))
                };
                let all: Vec<_> = (0..6).map(start).collect();
                all.into_iter().map(|part| part.join().unwrap()).collect()
            });
            let [code, missed] = [0, 1].map(|kind| {
                parts
                    .iter()
                    .flat_map(|p| p[kind].iter())
                    .collect::<Vec<_>>()
            });
            let first = |list: &[&String]| {
                let mut list: Vec<_> = list
                    .iter()
                    .map(|text| (text.len(), (*text).clone()))
                    .collect();
                list.sort();
                list.truncate(12);
                list
            };
            println!(
                "{} in code, {} missed: {:#?}",
                code.len(),
                missed.len(),
                first(&missed)
            );
            assert!(
                code.is_empty(),
                "{} in code: {:#?}",
                code.len(),
                first(&code)
            );
            let all: usize = texts.places.iter().map(Vec::len).product();
            // After an indented `|---|` that makes no table, all counts as code.
            let missed = missed.iter().filter(|text| !text.contains("   -|-"));
            assert!(missed.count() * 500 < all, "too many are missed");
        }
    }
}
