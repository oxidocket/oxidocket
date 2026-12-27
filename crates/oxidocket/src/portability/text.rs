// SPDX-License-Identifier: MPL-2.0

//! Reading Markdown the way the reading view renders it (GFM, `marked`, and our
//! layout blocks): what is prose, code, a link and where it leads. What in the
//! prose is a reference, `portability::references` says.

use std::{borrow::Cow, cell::Cell, collections::HashMap, ops::Range};

use super::{
    html::{self, Ends},
    layout::{Fences, Layout, colons, layout},
    lists::{Container, Item, Quote, Taken},
    look::{Chars, Look, looked},
};
use crate::pi::reference;

/// What the address of an issue starts with, before its key (`ui/src/routes.js`).
pub(crate) const ISSUE_PATH: &str = "/issues/";
/// What a link to a page starts with, before its short id.
pub(crate) const PAGE_PATH: &str = "/p/";

/// A Markdown text as the reading view takes it (`renderMarkdown`): each line
/// ends with `\n`, without the characters that turn text around, and without
/// quotes and lists deeper than it shows them.
pub(crate) struct Markdown<'a> {
    text: Cow<'a, str>,
    /// Where something is left out, in `text`, and how much until there.
    left_out: Vec<(usize, usize)>,
}

/// Quotes and lists in each other, and spaces before them, that are shown.
const MAX_MARKS: usize = 16;
const MAX_INDENT: usize = 64;

/// Characters that turn text around.
fn turns(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The length of the mark of a quote or a list item that `line` starts with,
/// with the spaces after it.
fn mark(line: &str) -> Option<usize> {
    let mark = match line.bytes().next()? {
        b'>' => return Some(1 + line[1..].run([' ', '\t'])),
        b'-' | b'*' | b'+' => 1,
        b'0'..=b'9' => {
            let digits = line.run(|c: char| c.is_ascii_digit());
            if digits > 9 || !line[digits..].starts_with(['.', ')']) {
                return None;
            }
            digits + 1
        }
        _ => return None,
    };
    let space = line[mark..].run([' ', '\t']);
    (space > 0).then_some(mark + space)
}

impl<'a> Markdown<'a> {
    pub fn read(source: &'a str) -> Self {
        let mut out = Self {
            text: Cow::Borrowed(source),
            left_out: Vec::new(),
        };
        // What stays, in order. (Most texts stay as they are.)
        let mut parts: Vec<Range<usize>> = Vec::new();
        let mut at = 0;
        let mut keep = |part: Range<usize>| match parts.last_mut() {
            Some(last) if last.end == part.start => last.end = part.end,
            _ => parts.push(part),
        };
        while at < source.len() {
            let line = source[at..].until(['\n', '\r']);
            let spaces = line.run([' ', '\t']);
            let mut end = spaces;
            let (mut depth, mut shown) = (0, spaces);
            while let Some(mark) = mark(&line[end..]) {
                end += mark;
                depth += 1;
                if depth <= MAX_MARKS {
                    shown = end;
                }
            }
            for part in [0..spaces.min(MAX_INDENT), spaces..shown, end..line.len()] {
                let mut from = part.start;
                for (n, c) in line[part.clone()].char_indices().filter(|(_, c)| turns(*c)) {
                    keep(at + from..at + part.start + n);
                    from = part.start + n + c.len_utf8();
                }
                keep(at + from..at + part.end);
            }
            at += line.len();
            // `\r\n` is one end.
            at += usize::from(source[at..].starts_with("\r\n"));
            if at < source.len() {
                keep(at..at + 1);
                at += 1;
            }
        }
        let whole = parts.len() <= 1 && parts.iter().all(|part| *part == (0..source.len()));
        if whole && !source.has('\r') {
            return out;
        }
        let mut text = String::with_capacity(source.len());
        for part in parts {
            out.left_out.push((text.len(), part.start - text.len()));
            text.push_str(&source[part]);
        }
        // The ends that are left: as long as they were.
        out.text = Cow::Owned(text.replace('\r', "\n"));
        out
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where `part`, a part of [`Self::text`], starts.
    pub fn offset(&self, part: &str) -> usize {
        part.as_ptr().addr() - self.text.as_ptr().addr()
    }

    /// The place in the source of a place in [`Self::text`], with what is left
    /// out in the middle of it.
    pub fn place(&self, at: Range<usize>) -> Range<usize> {
        let left_out = |at: usize| {
            let n = self.left_out.partition_point(|(from, _)| *from <= at);
            n.checked_sub(1).map_or(0, |n| self.left_out[n].1)
        };
        let start = at.start + left_out(at.start);
        if at.is_empty() {
            return start..start;
        }
        start..at.end + left_out(at.end - 1)
    }

    /// Call `each` with every block, in order. Together they are all of
    /// [`Self::text`].
    pub fn blocks<'s>(&'s self, each: impl FnMut(Block<'s>)) {
        blocks(&self.text, each);
    }
}

/// Where a [`Piece::Target`] leads, without its title.
pub(crate) fn target_path(target: &str) -> &str {
    let target = target
        .strip_prefix('(')
        .unwrap_or(target)
        .skip(|c: char| c.is_whitespace() || c == '>');
    match target.strip_prefix('<') {
        Some(rest) => rest.until('>'),
        None => target.until(|c: char| c.is_whitespace() || c == ')'),
    }
}

pub(crate) fn username_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// Leading whitespace in columns (a tab advances to the next multiple of 4)
/// and in bytes, for a line starting at column 0.
fn indent(line: &str) -> (usize, usize) {
    let c = Cursor::new(line);
    (c.indent(), line.run([' ', '\t']))
}

/// Whether the rest of a line is blank, as the page has it: a no-break space is
/// a character like any other.
fn only_spaces(rest: &str) -> bool {
    !rest.has(|c| !matches!(c, ' ' | '\t' | '\r'))
}

/// A position in a line, in columns: tabs advance to the next multiple of
/// 4 and may be consumed in part (`pending` columns of one remain).
#[derive(Clone, Copy)]
pub(super) struct Cursor<'a> {
    pub rest: &'a str,
    col: usize,
    pub pending: usize,
    /// In a list: the UI counts the columns of tabs anew after `> `.
    pub listed: bool,
}

impl<'a> Cursor<'a> {
    pub fn new(line: &'a str) -> Self {
        Self {
            rest: line,
            col: 0,
            pending: 0,
            listed: false,
        }
    }

    /// Columns of whitespace ahead.
    pub fn indent(&self) -> usize {
        let (mut cols, mut col) = (self.pending, self.col + self.pending);
        for c in self.rest.chars() {
            let w = match c {
                ' ' => 1,
                '\t' => 4 - col % 4,
                _ => break,
            };
            looked(1);
            cols += w;
            col += w;
        }
        cols
    }

    /// Consume `n` columns of whitespace.
    pub fn skip_cols(&mut self, mut n: usize) {
        let part = n.min(self.pending);
        self.pending -= part;
        self.col += part;
        n -= part;
        while n > 0 {
            let w = match self.rest.chars().next() {
                Some(' ') => 1,
                Some('\t') => 4 - self.col % 4,
                _ => return,
            };
            self.rest = &self.rest[1..];
            if w <= n {
                self.col += w;
                n -= w;
            } else {
                self.col += n;
                self.pending = w - n;
                n = 0;
            }
        }
    }

    /// Consume `n` bytes of non-whitespace (markers).
    fn skip_bytes(&mut self, n: usize) {
        self.col += self.pending + n;
        self.pending = 0;
        self.rest = &self.rest[n..];
    }

    /// Consume the `>` of a quote and one column of space after it.
    fn skip_quote_mark(&mut self) {
        self.skip_bytes(1);
        let anew = self.listed && self.rest.starts_with(' ');
        if self.indent() > 0 {
            self.skip_cols(1);
        }
        if anew {
            self.col = 0;
        }
    }

    /// Whether a quote goes on or starts here. Its mark is read then.
    pub fn quote_mark(&mut self) -> bool {
        let quoted = self.quoted();
        if quoted {
            let indent = self.indent();
            self.skip_cols(indent);
            if self.listed {
                self.col = indent;
            }
            self.skip_quote_mark();
        }
        quoted
    }

    /// Whether only a tab is left, or one after a few spaces.
    fn is_tab(&self) -> bool {
        let spaces = self.rest.run(' ');
        spaces <= 3 && &self.rest[spaces..] == "\t"
    }

    pub fn quoted(&self) -> bool {
        self.indent() <= 3 && self.body().starts_with('>')
    }

    /// The place after the mark of a quote or a list item here, whatever
    /// follows it.
    pub fn mark(&self) -> Option<Self> {
        let body = self.body();
        let marker = if body.starts_with(['-', '+', '*', '>']) {
            1
        } else {
            let digits = body.run(|c: char| c.is_ascii_digit());
            if !(1..=9).contains(&digits) || !body[digits..].starts_with(['.', ')']) {
                return None;
            }
            digits + 1
        };
        let mut after = *self;
        after.skip_cols(self.indent());
        after.skip_bytes(marker);
        // The UI counts the columns of a tab after it from the text around it.
        after.col = self.indent() + marker;
        (self.indent() <= 3).then_some(after)
    }

    /// The text after the whitespace ahead.
    pub fn body(&self) -> &'a str {
        self.rest.skip([' ', '\t'])
    }

    pub fn blank(&self) -> bool {
        only_spaces(self.rest)
    }
}

/// Containers in each other beyond this are read as text.
const MAX_DEPTH: usize = 64;

/// Whether the line at `c` is an item of a list right in a quote.
fn starts_list_in_quote(mut c: Cursor<'_>) -> bool {
    let mut quoted = false;
    while c.quote_mark() {
        quoted = true;
    }
    quoted && matches!(opens(&mut c, false), Some(Mark::Item(_)))
}

/// What starts a container.
#[derive(Clone, Copy)]
pub(super) enum Mark {
    Quote,
    /// A list item, with the column its text starts at.
    Item(usize),
}

/// Read the mark of a container at `c` if the line starts one there. In a
/// paragraph, only a quote, or an item with text that is numbered 1 or not at
/// all, does.
pub(super) fn opens(c: &mut Cursor<'_>, in_paragraph: bool) -> Option<Mark> {
    if c.quote_mark() {
        return Some(Mark::Quote);
    }
    let ind = c.indent();
    let mut after = c.mark().filter(|_| !c.quoted())?;
    let marker = c.body().len() - after.rest.len();
    let first = marker == 1 || c.body()[..marker - 1].parse() == Ok(1u32);
    if in_paragraph && (!first || after.blank()) {
        return None;
    }
    let space = after.indent();
    let used = if after.blank() || space > 4 {
        // An empty item, or text indented five or more (code): one column.
        1
    } else if space == 0 {
        return None;
    } else {
        space
    };
    after.skip_cols(used.min(space));
    *c = after;
    c.listed = true;
    Some(Mark::Item(ind + marker + used))
}

/// A fenced code block: its character, length and container depth.
#[derive(Clone, Copy)]
pub(super) struct Fence {
    pub mark: char,
    pub len: usize,
    pub depth: usize,
}

impl Fence {
    pub fn closes(&self, rel: usize, body: &str) -> bool {
        rel <= 3 && body.run(self.mark) >= self.len && only_spaces(body.skip(self.mark))
    }
}

/// A fence opening `body`: three or more backticks or tildes. A backtick
/// fence's info string cannot contain a backtick (CommonMark): such a line
/// is prose.
pub(super) fn fence_open(body: &str) -> Option<(char, usize)> {
    ['`', '~']
        .into_iter()
        .map(|c| (c, body.run(c)))
        .find_map(|(c, n)| (n >= 3 && !(c == '`' && body[n..].has('`'))).then_some((c, n)))
}

/// A stretch of Markdown that inline syntax does not reach out of.
#[derive(Clone, Copy)]
pub(crate) enum Block<'a> {
    /// A line of a code block, without the marks before it.
    Code(&'a str),
    /// A line of raw HTML, which is shown as it is written.
    Raw(&'a str),
    /// What is no text: the marks around it (`> `, `- `, `## `, the `|` between
    /// table cells), the fences of a code block, blank lines, the line under a
    /// heading or the head of a table, lines between blocks,
    /// those of our layout blocks.
    Marks(&'a str),
    /// A paragraph, or the words of a heading or a table cell.
    Prose(Prose<'a>),
    /// `::file[…]{…}`: see [`file_block`](super::layout::file_block).
    File(&'a str),
}

/// The text of one block.
#[derive(Clone, Copy)]
pub(crate) struct Prose<'a> {
    pub text: &'a str,
    /// It has so many delimiters that the UI shows them as they are.
    pub dense: bool,
    /// It is a paragraph, which can start with link definitions.
    pub paragraph: bool,
}

/// A line of a paragraph: where it starts, where its text starts after the
/// marks of its containers, and where it ends.
struct Line {
    start: usize,
    body: usize,
    end: usize,
    /// It is no `|---|` of a table: four or more columns of space come before the
    /// text, or it is the first line of a quote without the `>`, which the UI
    /// reads apart from those above.
    apart: bool,
    /// Four or more: no head of a table either.
    deep: bool,
}

type Each<'a, 'e> = &'e mut dyn FnMut(Block<'a>);

/// Call `each` with every block of `text`, in order. Together they are all
/// of it.
fn blocks<'a>(text: &'a str, mut each: impl FnMut(Block<'a>)) {
    let dense = dense_lines(text);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut starts = Vec::with_capacity(lines.len());
    let mut end = 0;
    for line in &lines {
        starts.push(end);
        end += line.len();
    }
    let all = Lines {
        text,
        each: &lines,
        starts: &starts,
        dense: &dense,
    };
    Reader::new(all).read(0..lines.len(), true, &mut each);
}

/// The lines of a text, and what is known of each.
#[derive(Clone, Copy)]
struct Lines<'a, 'l> {
    text: &'a str,
    each: &'l [&'a str],
    starts: &'l [usize],
    dense: &'l [bool],
}

/// Raw HTML that is still open.
struct Html {
    /// The container depth.
    depth: usize,
    ends: Ends,
}

/// What the UI takes for code is not known here, so all is.
#[derive(Clone, Copy, PartialEq)]
enum Lost {
    /// Up to a line that starts something new for sure: after a blank line,
    /// not indented, and no item of a list.
    Soon,
    /// Up to the end, or to one of our layout blocks: a fence or HTML came, and
    /// nothing tells whether it is still open.
    ToTheEnd,
}

/// What is open while the lines of a text are read. Each line is matched
/// against the open blockquotes and list items first, as GFM does; what it is,
/// is then decided inside them.
#[allow(clippy::struct_excessive_bools)] // each says something of its own
struct Reader<'a, 'l> {
    all: Lines<'a, 'l>,
    stack: Vec<Container<'a>>,
    fence: Option<Fence>,
    html: Option<Html>,
    paragraph: Vec<Line>,
    /// The paragraph has become a table: any list item ends it.
    table: bool,
    /// A list has started in the quote that is open around all.
    quoted_list: bool,
    /// This line is the first of a quote without the `>`.
    unquoted: bool,
    /// There is more in the paragraph than link definitions.
    prose: bool,
    /// So many of its lines go up to the last one like the `|---|` of a table.
    ruled: usize,
    /// Set by an indented `|---|` that makes no table.
    lost: Option<Lost>,
}

impl<'a, 'l> Reader<'a, 'l> {
    fn new(all: Lines<'a, 'l>) -> Self {
        Self {
            all,
            stack: Vec::new(),
            fence: None,
            html: None,
            paragraph: Vec::new(),
            table: false,
            quoted_list: false,
            unquoted: false,
            prose: false,
            ruled: 0,
            lost: None,
        }
    }

    /// Read the lines of `range`: all, or those of a column, in which there are
    /// no other `columns`.
    fn read(&mut self, range: Range<usize>, columns: bool, each: Each<'a, '_>) {
        let lines = &self.all.each[..range.end];
        // Our blocks are looked for before the text is read as Markdown, so
        // these are not `self.fence`.
        let mut fences = Fences::default();
        let mut n = range.start;
        while n < range.end {
            let block = (!fences.has(lines[n]) && colons(lines[n]).is_some())
                .then(|| layout(lines, n, columns).filter(|_| self.is_top(n)))
                .flatten();
            if let Some((block, to)) = block {
                self.finish(n, each);
                self.stack.clear();
                (self.fence, self.html, self.lost) = (None, None, None);
                self.layout(&block, n..to, each);
                n = to;
            } else {
                self.line(n, each);
                n += 1;
            }
        }
        self.finish(n, each);
    }

    /// Whether the line `n`, which starts with `::`, is in nothing that is open.
    fn is_top(&self, n: usize) -> bool {
        let mut c = Cursor::new(self.all.each[n]);
        !(self.stack.first().copied()).is_some_and(|mut k| k.takes(&mut c) == Some(Taken::Whole))
            && self.fence.as_ref().is_none_or(|f| f.depth > 0)
            && self.html.as_ref().is_none_or(|h| h.depth > 0)
    }

    fn layout(&self, block: &Layout, range: Range<usize>, each: Each<'a, '_>) {
        let Lines {
            each: lines, dense, ..
        } = self.all;
        // Lines of the block that are only marks, up to `to`.
        let mut at = range.start;
        let marks = |at: &mut usize, to: usize, each: Each<'a, '_>| {
            lines[*at..to].iter().for_each(|l| each(Block::Marks(l)));
            *at = to;
        };
        match block {
            Layout::File => {
                each(Block::File(lines[at]));
                at += 1;
            }
            Layout::Figure(image, caption) => {
                for part in [*image..*image + 1, caption.clone()] {
                    if part.is_empty() {
                        continue;
                    }
                    marks(&mut at, part.start, each);
                    at = part.end;
                    let last = part.end - 1;
                    let end = self.all.starts[last] + lines[last].len();
                    each(Block::Prose(Prose {
                        text: &self.all.text[self.all.starts[part.start]..end],
                        dense: dense[part.start],
                        paragraph: false,
                    }));
                }
            }
            Layout::Table(body) => {
                marks(&mut at, body.start, each);
                Self::new(self.all).read(body.clone(), false, each);
                at = body.end;
            }
            Layout::Columns(columns) => {
                for column in columns {
                    marks(&mut at, column.start, each);
                    Self::new(self.all).read(column.clone(), false, each);
                    at = column.end;
                }
            }
        }
        marks(&mut at, range.end, each);
    }

    /// The paragraph ends before the line `n`.
    fn finish(&mut self, n: usize, each: Each<'a, '_>) {
        let dense = n > 0 && self.all.dense[n - 1];
        let paragraph = std::mem::take(&mut self.paragraph);
        paragraph_blocks(self.all.text, &paragraph, dense, each);
        (self.table, self.prose, self.ruled) = (false, false, 0);
    }

    fn line(&mut self, n: usize, each: Each<'a, '_>) {
        let line = self.all.each[n];
        if self.lost == Some(Lost::Soon) && self.starts_anew(n) {
            *self = Self::new(self.all);
        }
        if self.lost.is_some() {
            self.lose(line);
            return each(Block::Code(line));
        }
        let mut c = Cursor::new(line.drop_end(['\n', '\r']));
        let in_quote = matches!(self.stack.first(), Some(Container::Quote(_)));
        self.quoted_list = in_quote && self.quoted_list
            || !(in_quote && self.fence.is_some()) && starts_list_in_quote(c);
        c.listed = self.quoted_list;
        let (kept, taken) = self.takes(n, &mut c, each);
        let whole = kept == self.stack.len() && taken == Taken::Whole;
        let mut defined = self.ends_definitions(&c);
        if defined {
            self.finish(n, each);
        }
        if whole && self.goes_on(n, &c) {
            return self.add(self.row(n, &c));
        }
        self.end_containers(n, kept, each);
        // Then such a line is text.
        defined &= c.indent() >= 4;
        let open = !self.paragraph.is_empty();
        let in_quote = matches!(self.stack.last(), Some(Container::Quote(_)));
        let underline = open
            && !self.table
            && is_underline(&c)
            && !(in_quote && taken == Taken::Lazy)
            && self.heading_from(&c).is_some();
        if self.fence.is_none() && self.html.is_none() && !underline {
            let interrupts = open && !self.table && (self.in_item() || !self.is_above_a_rule(n));
            while self.stack.len() < MAX_DEPTH
                && !is_rule(&c)
                && let Some(mark) = opens(&mut c, interrupts && !self.paragraph.is_empty())
            {
                self.finish(n, each);
                self.stack.push(match mark {
                    Mark::Quote => Container::Quote(Quote::new(&c)),
                    Mark::Item(width) => Container::Item(Item::new(width, c)),
                });
            }
        }
        if let Some(fence) = &self.fence {
            if fence.closes(c.indent(), c.body()) {
                self.fence = None;
                each(Block::Marks(line));
            } else {
                code_line(line, &c, each);
            }
        } else if self.html.is_some() {
            self.html_line(line, &c, each);
        } else if self.table && !self.in_item() && c.is_tab() {
            // The UI takes only spaces for a blank line under a table.
            self.add(self.row(n, &c));
        } else if c.blank() {
            self.finish(n, each);
            each(Block::Marks(line));
        } else {
            self.leaf(n, &c, underline, defined, each);
        }
    }

    /// How many of the open containers take the line `n`, from the outermost
    /// on, and how the last of them does.
    fn takes(&mut self, n: usize, c: &mut Cursor<'a>, each: Each<'a, '_>) -> (usize, Taken) {
        let (mut kept, mut last) = (0, Taken::Whole);
        // From this quote on, there are only quotes that have no `>`.
        let mut without = None;
        self.unquoted = false;
        while let Some(container) = self.stack.get_mut(kept) {
            let quote = match container {
                Container::Quote(quote) => Some(*quote),
                Container::Item(_) => None,
            };
            let Some(taken) = container.takes(c) else {
                return (without.unwrap_or(kept), last);
            };
            looked(1);
            let above = quote.filter(|_| taken == Taken::Lazy);
            without = above.map(|_| without.unwrap_or(kept));
            self.unquoted = above.is_some_and(Quote::is_marked);
            kept += 1;
            last = taken;
            if above.is_some_and(Quote::ends_in_space)
                && matches!(self.stack.get(kept), Some(Container::Item(_)))
            {
                // The UI makes a blank line of that space.
                let mut blank = Cursor::new("");
                let mut stay = kept;
                while (self.stack.get_mut(stay)).is_some_and(|k| k.takes(&mut blank).is_some()) {
                    stay += looked(1);
                }
                self.finish(n, each);
                self.end_containers(n, stay, each);
            }
        }
        // Such a line only goes on with a paragraph.
        if self.unquoted && (self.paragraph.is_empty() || self.table) {
            kept = without.unwrap_or(kept);
        }
        (kept, last)
    }

    /// The containers after the first `kept` end before the line `n`.
    fn end_containers(&mut self, n: usize, kept: usize, each: Each<'a, '_>) {
        if kept < self.stack.len() {
            self.finish(n, each);
            self.stack.truncate(kept);
            self.fence.take_if(|f| f.depth > kept);
            self.html.take_if(|h| h.depth > kept);
        }
    }

    /// The line `n`, read up to `c`.
    fn row(&self, n: usize, c: &Cursor<'_>) -> Line {
        let (start, line) = (self.all.starts[n], self.all.each[n]);
        Line {
            start,
            body: start + line.drop_end(['\n', '\r']).len() - c.body().len(),
            end: start + line.len(),
            apart: self.unquoted || c.indent() >= 4,
            deep: c.indent() >= 4,
        }
    }

    fn in_item(&self) -> bool {
        matches!(self.stack.last(), Some(Container::Item(_)))
    }

    /// The paragraph goes on with this line.
    fn add(&mut self, row: Line) {
        let text = self.all.text;
        self.table = self
            .paragraph
            .last()
            .is_some_and(|above| self.table || starts_table(text, above, &row));
        let line = &text[row.body..row.end];
        let tab = row.deep && text[row.start..row.body].has('\t');
        let rule =
            !tab && line.has('|') && line.run(['|', ':', '-', ' ', '\n', '\r']) == line.len();
        self.paragraph.push(row);
        if rule {
            self.ruled = self.paragraph.len();
        }
    }

    /// Whether the line belongs to the one above it, whatever it starts with:
    /// it is the address of a `[label]:`, even if it is a fence, or the
    /// `- | -` of a table.
    fn goes_on(&self, n: usize, c: &Cursor<'_>) -> bool {
        let text = self.all.text;
        let Some(above) = self.paragraph.last().filter(|_| !self.table && !c.blank()) else {
            return false;
        };
        let head = &text[above.body..above.end];
        if c.body().starts_with('-') && starts_table(text, above, &self.row(n, c)) {
            return c.body().has('|');
        }
        let end = self.all.starts[n] + self.all.each[n].len();
        self.paragraph.len() == 1
            && head.starts_with('[')
            && head.core().ends_with("]:")
            && reference_definition(&text[above.body..end])
                .is_some_and(|(_, to)| text[above.body + to..end].blank())
    }

    /// Whether the `|---|` of a table comes after this line: a paragraph ends
    /// before the two, even if they make no table.
    fn is_above_a_rule(&self, n: usize) -> bool {
        (self.all.each.get(n + 1)).is_some_and(|next| {
            let mut c = Cursor::new(next.drop_end(['\n', '\r']));
            for _ in &self.stack {
                looked(1);
                c.quote_mark();
            }
            c.indent() <= 3
                && (self.ruled > 0 || c.body().has(['|', ':']))
                && is_delimiter_row(c.body())
        })
    }

    /// Whether the line at `c` starts something that only a paragraph would keep
    /// it from, or is indented like code, and all above it are link definitions,
    /// which are no paragraph.
    fn ends_definitions(&mut self, c: &Cursor<'_>) -> bool {
        if self.paragraph.is_empty() || self.prose {
            return false;
        }
        let starts = is_underline(c)
            || c.body().has(['|', ':']) && is_delimiter_row(c.body())
            || c.indent() <= 3 && html::start(c.body(), true).is_some()
            || opens(&mut c.clone(), false).is_some()
            // No code. It can be a title, though.
            || c.indent() >= 4 && !c.blank() && !c.body().starts_with(['"', '\'', '(']);
        starts && self.only_defines()
    }

    /// From which line of the paragraph on the `===` or `---` at `c` makes a
    /// heading: no line like a `|---|` can be in that. Outside of lists, the UI
    /// then ends the paragraph only above the last line, and only for `---`.
    fn heading_from(&self, c: &Cursor<'_>) -> Option<usize> {
        let last = self.paragraph.len().checked_sub(1)?;
        match self.ruled {
            0 => Some(0),
            ruled if ruled > last => None,
            ruled if self.in_item() => Some(ruled),
            _ => c.body().starts_with('-').then_some(last),
        }
    }

    /// Whether the paragraph is all link definitions.
    fn only_defines(&mut self) -> bool {
        let (Some(first), Some(last)) = (self.paragraph.first(), self.paragraph.last()) else {
            return false;
        };
        let mut rest = &self.all.text[first.body..last.end];
        while let Some((_, end)) = reference_definition(rest) {
            rest = rest[end..].skip('\n');
        }
        self.prose = !rest.is_empty();
        !self.prose
    }

    /// A line of raw HTML, without its containers.
    fn html_line(&mut self, line: &'a str, c: &Cursor<'a>, each: Each<'a, '_>) {
        let ends = self.html.as_ref().map_or(&[][..], |h| h.ends);
        if ends.is_empty() && c.blank() {
            self.html = None;
            return each(Block::Marks(line));
        }
        let (marks, html) = line.split_at(line.drop_end(['\n', '\r']).len() - c.rest.len());
        each(Block::Marks(marks));
        each(Block::Raw(html));
        let low = html.to_ascii_lowercase();
        if ends.iter().any(|end| low.has_text(end)) {
            self.html = None;
        }
    }

    /// A line with something in it, in all its containers.
    fn leaf(
        &mut self,
        n: usize,
        c: &Cursor<'a>,
        underline: bool,
        defined: bool,
        each: Each<'a, '_>,
    ) {
        let line = self.all.each[n];
        let (rel, body) = (c.indent(), c.body());
        let depth = self.stack.len();
        let empty = self.paragraph.is_empty();
        if rel == 3 || rel > 3 && !empty {
            let row = self.row(n, c);
            if self.is_odd_rule(&row) {
                let paragraph = std::mem::take(&mut self.paragraph);
                let from = paragraph.first().map_or(row.start, |first| first.start);
                each(Block::Code(&self.all.text[from..row.end]));
                for line in paragraph {
                    self.lose(&self.all.text[line.body..line.end]);
                }
                return self.lose("");
            }
        }
        if rel >= 4 && (self.table || empty && !defined) {
            self.finish(n, each);
            return code_line(line, c, each);
        }
        if let Some((mark, len)) = fence_open(body).filter(|_| rel <= 3) {
            self.finish(n, each);
            self.fence = Some(Fence { mark, len, depth });
            return each(Block::Marks(line));
        }
        if let Some(ends) = html::start(body, empty).filter(|_| rel <= 3) {
            self.finish(n, each);
            self.html = Some(Html { depth, ends });
            return self.html_line(line, c, each);
        }
        let mut row = self.row(n, c);
        row.deep &= !defined;
        if underline || is_rule(c) {
            if underline && let Some(from) = self.heading_from(c) {
                let heading = self.paragraph.split_off(from);
                self.finish(n, each);
                self.paragraph = heading;
            }
            self.finish(n, each);
            each(Block::Marks(line));
        } else if rel <= 3 && is_heading(body) {
            self.finish(n, each);
            heading(self.all.text, &row, self.all.dense[n], each);
        } else {
            self.add(row);
        }
    }

    /// This line is code or not: nobody knows.
    fn lose(&mut self, line: &str) {
        let body = line.skip([' ', '\t', '>']);
        let stays = line.has_text("```")
            || line.has_text("~~~")
            || html::start(body, true).is_some_and(|ends| !ends.is_empty());
        if stays {
            self.lost = Some(Lost::ToTheEnd);
        }
        self.lost.get_or_insert(Lost::Soon);
    }

    /// Whether nothing before the line `n` can still be open, but a fence or HTML.
    fn starts_anew(&self, n: usize) -> bool {
        let line = self.all.each[n];
        let above = n.checked_sub(1).map_or("", |above| self.all.each[above]);
        !line.starts_with([' ', '\t'])
            && !line.blank()
            && above.run([' ', '\n', '\r']) == above.len()
            && !matches!(opens(&mut Cursor::new(line), false), Some(Mark::Item(_)))
    }

    /// Whether `row` is the `|---|` of a table, but the line above is no head
    /// for it. (A table that is only indented too far is just text to the UI.)
    fn is_odd_rule(&self, row: &Line) -> bool {
        let [rule, above] = [Some(row), self.paragraph.last()]
            .map(|line| line.map_or("", |line| &self.all.text[line.body..line.end]));
        let head = above.has('|')
            && !is_delimiter_row(above)
            && cells(above).count() == cells(rule).count();
        rule.has(['|', ':']) && is_delimiter_row(rule) && !head
    }
}

/// A line of code, read up to `c`: the marks before it, and the code.
fn code_line<'a>(line: &'a str, c: &Cursor<'a>, each: Each<'a, '_>) {
    let (marks, code) = line.split_at(line.drop_end(['\n', '\r']).len() - c.rest.len());
    each(Block::Marks(marks));
    each(Block::Code(code));
}

/// `# Heading`.
pub(super) fn is_heading(body: &str) -> bool {
    let level = body.run('#');
    (1..=6).contains(&level) && body[level..].chars().next().is_none_or(char::is_whitespace)
}

/// The words of a heading, and the `#` around them.
fn heading<'a>(text: &'a str, line: &Line, dense: bool, each: Each<'a, '_>) {
    let all = text[line.body..line.end].drop_end(char::is_whitespace);
    let words = all.skip('#').skip(char::is_whitespace);
    let start = line.body + all.len() - words.len();
    let open = words.drop_end('#');
    let words = if open.is_empty() || open.ends_with([' ', '\t']) {
        open.drop_end(char::is_whitespace)
    } else {
        words
    };
    let end = start + words.len();
    each(Block::Marks(&text[line.start..start]));
    each(Block::Prose(Prose {
        text: words,
        dense,
        paragraph: false,
    }));
    each(Block::Marks(&text[end..line.end]));
}

/// A line between blocks: `---`, `* * *`.
pub(super) fn is_rule(c: &Cursor<'_>) -> bool {
    let body = c.body().drop_end(char::is_whitespace);
    let Some(mark @ ('-' | '*' | '_')) = body.chars().next() else {
        return false;
    };
    c.indent() <= 3
        && body.run([mark, ' ', '\t']) == body.len()
        && body.bytes().filter(|b| char::from(*b) == mark).count() >= 3
}

/// `===` or `---` under a paragraph makes it a heading.
pub(super) fn is_underline(c: &Cursor<'_>) -> bool {
    let body = c.body().drop_end(char::is_whitespace);
    let all = |mark: char| !body.is_empty() && body.run(mark) == body.len();
    c.indent() <= 3 && (all('=') || all('-'))
}

/// The blocks in the lines of a paragraph: itself, or, from the line above a
/// `|---|---|` on, the cells of a table.
fn paragraph_blocks<'a>(text: &'a str, lines: &[Line], dense: bool, each: Each<'a, '_>) {
    let Some(first) = lines.first() else { return };
    let row = |l: &Line| &text[l.body..l.end];
    let mut above = 0;
    while let Some(line) = lines.get(above)
        && !lines
            .get(above + 1)
            .is_some_and(|next| starts_table(text, line, next))
    {
        above += 1;
    }
    if above > 0 {
        each(Block::Marks(&text[first.start..first.body]));
        each(Block::Prose(Prose {
            text: &text[first.body..lines[above - 1].end],
            dense,
            paragraph: true,
        }));
    }
    let heads = lines.get(above).map_or(0, |head| cells(row(head)).count());
    for (n, line) in lines[above..].iter().enumerate() {
        if n == 1 {
            // `|---|---|`
            each(Block::Marks(&text[line.start..line.end]));
            continue;
        }
        each(Block::Marks(&text[line.start..line.body]));
        let row = row(line);
        let lead = usize::from(row.starts_with('|'));
        each(Block::Marks(&row[..lead]));
        let mut at = lead;
        for (n, text) in cells(row).enumerate() {
            // A cell without a head is not shown.
            each(if n < heads {
                Block::Prose(Prose {
                    text,
                    dense,
                    paragraph: false,
                })
            } else {
                Block::Marks(text)
            });
            at += text.len();
            let bar = usize::from(row[at..].starts_with('|'));
            each(Block::Marks(&row[at..at + bar]));
            at += bar;
        }
        // Spaces and the end of the line, after the last bar.
        each(Block::Marks(&row[at..]));
    }
}

/// The cells of a table row: split at each `|` that is not escaped, in code
/// spans too. One at either end only marks the edge.
pub(super) fn cells(row: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(row.strip_prefix('|').unwrap_or(row));
    std::iter::from_fn(move || {
        let row = rest?;
        let bar = row.to(unescaped('|'));
        rest = bar.map(|at| &row[at + 1..]).filter(|r| !r.blank());
        Some(&row[..bar.unwrap_or(row.len())])
    })
}

/// The first of `these` that has no backslash before it.
pub(super) fn unescaped(these: impl Chars) -> impl Fn(char) -> bool {
    let escaped = Cell::new(false);
    move |c| {
        let was = escaped.replace(c == '\\' && !escaped.get());
        !was && these.is(c)
    }
}

/// Whether the line `rule`, under `head`, makes a table of the two. The UI reads
/// a link definition there first.
fn starts_table(text: &str, head: &Line, rule: &Line) -> bool {
    let apart = rule.apart || head.deep;
    let [head, rule] = [head, rule].map(|l| &text[l.body..l.end]);
    !apart
        && is_delimiter_row(rule)
        && rule.has(['|', ':'])
        && cells(head).count() == cells(rule).count()
        && reference_definition(head).is_none()
}

/// `|---|:-:|`
pub(super) fn is_delimiter_row(row: &str) -> bool {
    cells(row).all(|cell| {
        let cell = cell.core();
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        !cell.is_empty() && cell.run('-') == cell.len()
    })
}

/// For each line, whether it is in a paragraph with more delimiters than the
/// UI matches: there, a backtick is only a backtick. The rule is that of
/// `ui/src/lib/denseText.js`, line for line.
fn dense_lines(text: &str) -> Vec<bool> {
    const MOST: usize = 300;
    let (mut out, mut start, mut count) = (Vec::new(), 0, 0);
    let mut fences = Fences::default();
    let finish = |out: &mut Vec<bool>, start: &mut usize, count: &mut usize| {
        if *count > MOST {
            out[*start..].fill(true);
        }
        (*start, *count) = (out.len(), 0);
    };
    for line in text.split('\n') {
        let (cols, bytes) = indent(line);
        let body = &line[bytes..];
        let marks = cols <= 3 && line.run(' ') == bytes;
        if fences.has(line) {
            finish(&mut out, &mut start, &mut count);
            out.push(false);
            start = out.len();
            continue;
        }
        let heading = marks && is_heading(body) && body.has_text("# ");
        let item = ["- ", "* ", "+ ", "1. ", "1) "]
            .iter()
            .any(|m| marks && body.strip_prefix(m).is_some_and(|b| !b.blank()));
        if heading || item || body.blank() {
            finish(&mut out, &mut start, &mut count);
        }
        let mut escaped = false;
        count += body[usize::from(item)..]
            .bytes()
            .filter(|b| {
                let found = !escaped && matches!(b, b'_' | b'*' | b'~' | b'`');
                escaped = *b == b'\\' && !escaped;
                found
            })
            .count();
        out.push(false);
        if heading {
            finish(&mut out, &mut start, &mut count);
        }
    }
    finish(&mut out, &mut start, &mut count);
    out
}

/// A stretch of inline Markdown.
#[derive(Clone, Copy)]
pub(crate) enum Piece<'a> {
    Prose(&'a str),
    /// A code span with its backticks.
    Code(&'a str),
    /// An autolink or a bare URL.
    Link(&'a str),
    /// Where a link goes: `(…)` after its text, or what follows `[label]:`.
    Target(&'a str),
    /// What an image shows if it cannot be loaded.
    Label(&'a str),
    /// The `[label]:` of a link definition.
    Name(&'a str),
}

#[cfg(test)]
impl<'a> Piece<'a> {
    pub fn text(self) -> &'a str {
        match self {
            Self::Prose(text)
            | Self::Code(text)
            | Self::Link(text)
            | Self::Target(text)
            | Self::Label(text)
            | Self::Name(text) => text,
        }
    }
}

/// Split the text of a block into its code spans, link targets, autolinks and
/// bare URLs, and the prose between them. Together the pieces are all of it.
/// What is looked up ahead is found once for the whole text, so the time grows
/// with its length and not faster.
pub(crate) fn inline<'a>(prose: Prose<'a>, mut each: impl FnMut(Piece<'a>)) {
    type Kind<'a> = fn(&'a str) -> Piece<'a>;
    let Prose {
        text,
        dense,
        paragraph,
    } = prose;
    let bytes = text.as_bytes();
    let ahead = Ahead::new(text);
    let (mut start, mut i) = (0, 0);
    // The pieces, and by how much the number of images that they are in changes
    // at each of them.
    let (mut pieces, mut images) = (Vec::new(), HashMap::<usize, isize>::new());
    // The `[` before here without their `]` (of an image: its first piece), and
    // the place after a `]` that had one, with that.
    let (mut open, mut closed) = (Vec::new(), None);
    // The place after a `!` that is not escaped.
    let mut bang = None;
    let mut local = Local::default();
    // Definitions come before the text of a paragraph.
    let mut definitions = paragraph;
    // So many of the open brackets start no image.
    // Backticks came that are no code.
    let (mut no_image, mut alone) = (0, false);
    while i < bytes.len() {
        let line_start = i == 0 || bytes[i - 1] == b'\n';
        let definition = (line_start && definitions)
            .then(|| reference_definition(&text[i..]))
            .flatten();
        definitions &= !line_start || definition.is_some();
        let special: Option<(usize, usize, Kind<'a>)> = definition
            .map(|(from, to)| (i + from, i + to, Piece::Target as Kind<'a>))
            .or_else(|| match bytes[i] {
                b'`' if !dense => ahead
                    .code_span(i, !open.is_empty(), alone)
                    .map(|to| (i, to, Piece::Code as Kind<'a>)),
                b'<' => autolink(&text[i..]).map(|n| (i, i + n, Piece::Link as Kind<'a>)),
                b'(' if closed.is_some_and(|(at, _)| at == i) => ahead
                    .destination(i)
                    .map(|to| (i, to, Piece::Target as Kind<'a>)),
                _ => address(text, i, &local, !open.is_empty()).map(|(from, to)| {
                    let kind: Kind<'a> = match (leads_somewhere(&text[from..to]), &definition) {
                        (true, _) => Piece::Link,
                        (false, None) => Piece::Prose,
                        (false, Some(_)) => Piece::Name,
                    };
                    (from, to, kind)
                }),
            });
        local.step(bytes[i], i);
        match special {
            Some((from, to, kind)) => {
                let before = &text[start..from];
                pieces.push(if definition.is_some() {
                    Piece::Name(before)
                } else {
                    Piece::Prose(before)
                });
                if let (b'(', Some((_, Some(image)))) = (bytes[i], closed) {
                    *images.entry(image).or_default() += 1;
                    *images.entry(pieces.len()).or_default() -= 1;
                }
                pieces.push(kind(&text[from..to]));
                start = to;
                i = to;
                local.from = None;
            }
            None if bytes[i] == b'`' => {
                let run = text[i..].run('`');
                i += run;
                alone = true;
                // An image does not have a lone backtick in its words.
                if run == 1 || bytes.get(i) != Some(&b']') {
                    no_image = open.len();
                }
            }
            // An escaped character starts nothing.
            None if bytes[i] == b'\\' && bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => {
                i += 2;
            }
            None if bytes[i] == b'[' => {
                let image = bang == Some(i);
                if image {
                    pieces.push(Piece::Prose(&text[start..i]));
                    start = i;
                }
                open.push(image.then_some(pieces.len()));
                i += 1;
            }
            None if bytes[i] == b']' => {
                i += 1;
                let image = open.pop();
                let whole = open.len() >= no_image;
                no_image = no_image.min(open.len());
                closed = image.map(|image| (i, image.filter(|_| whole)));
            }
            None => {
                bang = (bytes[i] == b'!').then_some(i + 1);
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    pieces.push(Piece::Prose(&text[start..]));
    let mut inside = 0;
    for (n, piece) in pieces.into_iter().enumerate() {
        inside += images.get(&n).copied().unwrap_or(0);
        each(match piece {
            Piece::Prose(text) if inside > 0 => Piece::Label(text),
            piece => piece,
        });
    }
}

/// What the text of a block has further on, found in one pass each.
struct Ahead<'a> {
    text: &'a str,
    bytes: &'a [u8],
    /// Where each run of backticks starts, by its length.
    ticks: HashMap<usize, Vec<usize>>,
    /// The place after the last backtick.
    last_tick: usize,
    /// For each `(`, the `)` that balances it.
    parens: HashMap<usize, usize>,
    /// Where whitespace is, and the last `(` still open there.
    spaces: Vec<(usize, Option<usize>)>,
}

impl<'a> Ahead<'a> {
    fn new(text: &'a str) -> Self {
        let bytes = text.as_bytes();
        let mut ticks: HashMap<usize, Vec<usize>> = HashMap::new();
        let (mut parens, mut spaces, mut open) = (HashMap::new(), Vec::new(), Vec::new());
        let (mut i, mut last_tick) = (0, 0);
        // Backslashes escape nothing in a code span: its end is found first.
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let run = text[i..].run('`');
                ticks.entry(run).or_default().push(i);
                i += run;
                last_tick = i;
            } else {
                i += 1;
            }
        }
        if !text.has_text("](") {
            // No links: what else is ahead does not matter.
            return Self {
                text,
                bytes,
                ticks,
                last_tick,
                parens,
                spaces,
            };
        }
        i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 1,
                b'(' => open.push(i),
                b')' => {
                    if let Some(from) = open.pop() {
                        parens.insert(from, i);
                    }
                }
                b if b.is_ascii_whitespace() => spaces.push((i, open.last().copied())),
                _ => {}
            }
            i += 1;
        }
        Self {
            text,
            bytes,
            ticks,
            last_tick,
            parens,
            spaces,
        }
    }

    /// The end of the code span that starts at `i`: a run of backticks up to
    /// the next run of the same length. If the words of a link (`open`) may end
    /// in it, the UI pairs two backticks with one, and those after the link anew.
    /// What is code then is not known here, so all is, up to the last backtick.
    /// `alone` tells of backticks before `i` that are no code.
    fn code_span(&self, i: usize, open: bool, alone: bool) -> Option<usize> {
        let run = self.text[i..].run('`');
        let same = self.ticks.get(&run)?;
        let next = same.get(same.partition_point(|at| *at < i + run))?;
        let inside = &self.text[i + run..*next];
        let unsure =
            run > 1 && inside.starts_with(']') || inside.has(']') && (alone || inside.has('`'));
        Some(if open && unsure {
            self.last_tick
        } else {
            next + run
        })
    }

    /// The end of a link's `(address "title")` that starts at `i`.
    fn destination(&self, i: usize) -> Option<usize> {
        let mut at = self.skip_space(i + 1);
        if self.bytes.get(at) == Some(&b'<') {
            at += 1 + self.text[at + 1..].to(['<', '>', '\n'])?;
            at += 1;
            if self.bytes[at - 1] != b'>' {
                return None;
            }
        } else {
            let next = self.spaces.partition_point(|(space, _)| *space < at);
            let end = (self.bytes.len(), None);
            let (space, open) = self.spaces.get(next).copied().unwrap_or(end);
            if let Some(close) = self.parens.get(&i).filter(|close| **close < space) {
                return Some(close + 1);
            }
            // An address has as many `(` as `)`.
            if open != Some(i) {
                return None;
            }
            at = space;
        }
        let title = self.skip_space(at);
        let close = match self.bytes.get(title)? {
            b')' => return Some(title + 1),
            _ if title == at => return None,
            b'(' => b')',
            quote @ (b'"' | b'\'') => *quote,
            _ => return None,
        };
        let mut end = title + 1;
        while *self.bytes.get(end)? != close {
            // A title in parentheses has none inside.
            if close == b')' && self.bytes[end] == b'(' {
                return None;
            }
            end += looked(1 + usize::from(self.bytes[end] == b'\\'));
        }
        let end = self.skip_space(end + 1);
        (self.bytes.get(end) == Some(&b')')).then_some(end + 1)
    }

    fn skip_space(&self, i: usize) -> usize {
        let rest = self.text.get(i..).unwrap_or_default();
        i + rest.run(|c: char| c.is_ascii_whitespace())
    }
}

/// `<scheme:…>` or `<user@example.com>`: its length.
fn autolink(s: &str) -> Option<usize> {
    let end = 1 + s[1..].to(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))?;
    let inner = &s[1..end];
    if inner.is_empty() || !s[end..].starts_with('>') {
        return None;
    }
    let uri = inner.to(':').is_some_and(|end| {
        (2..=32).contains(&end)
            && inner.starts_with(|c: char| c.is_ascii_alphabetic())
            && inner.run(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) == end
    });
    let mail = inner.to('@').is_some_and(|at| {
        let domain = &inner[at + 1..];
        let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.');
        at > 0
            && inner[..at].is_ascii()
            && domain.run(part) == domain.len()
            && domain.has('.')
            && domain.starts_with(|c: char| c.is_ascii_alphanumeric())
            && domain.ends_with(|c: char| c.is_ascii_alphanumeric())
    });
    (uri || mail).then_some(end + 1)
}

/// The characters that can come before the `@` of an address, as far as they
/// are read.
#[derive(Default)]
struct Local {
    from: Option<usize>,
    /// The URLs up to here have no more `)`.
    open: Cell<usize>,
}

impl Local {
    /// The character at `i` is read.
    fn step(&mut self, c: u8, i: usize) {
        let part = c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'+' | b'-');
        self.from = part.then(|| self.from.unwrap_or(i));
    }
}

/// The address in the text that `i` is in: a URL starts there, or its `@` is
/// there. `within`: see [`bare_url`].
fn address(text: &str, i: usize, local: &Local, within: bool) -> Option<(usize, usize)> {
    match text.as_bytes()[i] {
        b'h' | b'H' => {
            let before = text[..i].bytes().next_back();
            (!before.is_some_and(|c| c.is_ascii_alphabetic()))
                .then(|| bare_url(text, i, local, within).map(|to| (i, to)))
                .flatten()
        }
        b'w' | b'W' => {
            let before = text[..i].bytes().next_back();
            before
                .is_none_or(|c| {
                    c.is_ascii_whitespace() || matches!(c, b'*' | b'_' | b'~' | b'(' | b'[')
                })
                .then(|| bare_url(text, i, local, within).map(|to| (i, to)))
                .flatten()
        }
        b'@' => {
            // `_ada@x.io_` is an address with marks around it.
            let from = local.from.map(|from| from + text[from..i].run('_'))?;
            let rest = &text[i + 1..];
            let domain = rest[..rest.run(username_char)].drop_end(['.', '_', '-']);
            let whole = from < i && !domain.starts_with('.') && domain.has('.');
            whole.then_some((from, i + 1 + domain.len()))
        }
        _ => None,
    }
}

/// Whether an address that [`address`] found has a host that a browser takes.
/// The UI shows any other as plain text, with the references in it.
fn leads_somewhere(address: &str) -> bool {
    let rest = match address.to(':') {
        Some(at) if address[at..].starts_with("://") => &address[at + 3..],
        _ if address.has('@') && !is_url(address) => return true,
        _ => address,
    };
    let host = &rest[..rest.run(|c: char| !matches!(c, '/' | '?' | '#' | '\\'))];
    let name = &host[..host.run(|c: char| c != ':')];
    let port = &host[name.len()..];
    !name.is_empty()
        && name.run(|c: char| !matches!(c, '[' | ']' | '|' | '^' | '%' | '@' | '>')) == name.len()
        && port.bytes().skip(1).all(|b| b.is_ascii_digit())
}

/// Call `each` with the parts of `text`, which is no Markdown, that are no
/// addresses, and where they start.
pub(crate) fn words(text: &str, mut each: impl FnMut(&str, usize)) {
    let mut local = Local::default();
    let (mut start, mut i) = (0, 0);
    while i < text.len() {
        if let Some((from, to)) = address(text, i, &local, false) {
            if leads_somewhere(&text[from..to]) {
                each(&text[start..from], start);
                start = to;
            }
            i = to;
            local.from = None;
        } else {
            local.step(text.as_bytes()[i], i);
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    each(&text[start..], start);
}

/// Whether a bare URL starts here: `http://`, `https://`, `www.`
fn is_url(s: &str) -> bool {
    let starts = |p: &str| {
        s.get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
    };
    ["http://", "https://", "www."].into_iter().any(starts)
}

/// Where the bare URL that starts at `i` ends, as GFM autolinks it: before
/// whitespace, `<` or a `(` without a `)`, or, `within` the words of a link,
/// with those, and then as [`backpedal`] says.
fn bare_url(text: &str, i: usize, local: &Local, within: bool) -> Option<usize> {
    let s = &text[i..];
    if !is_url(s) {
        return None;
    }
    let goes_on = |c: char| !(c.is_whitespace() || c == '<' || within && matches!(c, '[' | ']'));
    // What is in parentheses stays.
    let (mut end, mut group) = (0, 0);
    loop {
        end += s[end..].run(|c: char| goes_on(c) && c != '(');
        let rest = &s[end..];
        if rest.starts_with('(') && i + end >= local.open.get() {
            let inner = rest.run(|c: char| goes_on(c) && c != ')');
            if !rest[inner..].starts_with(')') {
                local.open.set(i + end + inner);
                break;
            }
            end += inner + 1;
            group = end;
        } else if rest.starts_with(']') && !rest.starts_with("](") {
            end += 1;
        } else {
            break;
        }
    }
    // `*https://x.example/*` is an address in an emphasis.
    let emphasized = text[..i].ends_with('*').then(|| closing(s, end)).flatten();
    Some(
        i + backpedal(
            &s[..emphasized.unwrap_or(end)],
            group.min(emphasized.unwrap_or(end)),
        ),
    )
}

/// Where the first `*` in `s`, before `end`, is that ends an emphasis: not
/// between punctuation and a word.
fn closing(s: &str, end: usize) -> Option<usize> {
    let word = |c: char| !c.is_whitespace() && !c.is_ascii_punctuation();
    let mut at = 0;
    while let Some(n) = s[at..end].to('*') {
        let star = at + n;
        at = star + s[star..end].run('*');
        if s[..star].ends_with(word) || !s[at..].starts_with(word) {
            return Some(star);
        }
    }
    None
}

/// The length of a URL without the punctuation, the `)` and the `&…;` that it
/// ends with, down to `group`.
fn backpedal(mut url: &str, group: usize) -> usize {
    const ENDS: [char; 12] = ['?', '!', '.', ',', ':', ';', '*', '_', '\'', '"', '~', ')'];
    loop {
        let rest = url[group..].drop_end(ENDS);
        let entity = url[group..]
            .strip_suffix(';')
            .map(|rest| rest.drop_end(|c: char| c.is_ascii_alphanumeric()))
            .filter(|start| url[group + start.len()..].len() > 1)
            .and_then(|start| start.strip_suffix('&'));
        let shorter = group + entity.unwrap_or(rest).len();
        if shorter == url.len() {
            return shorter;
        }
        url = &url[..shorter];
    }
}

/// Whether an address has a `)` for each `(`.
fn balanced(address: &str) -> bool {
    let paren = unescaped(['(', ')']);
    let mut open = 0_usize;
    for c in address.chars().filter(|c| paren(*c)) {
        if c == '(' {
            open += 1;
        } else if open == 0 {
            return false;
        } else {
            open -= 1;
        }
    }
    open == 0
}

/// `[label]: address "title"` at the start of a line, with nothing more: the
/// part after `]:`, which can go on on the next lines.
fn reference_definition(s: &str) -> Option<(usize, usize)> {
    // Lines after the first still have the `>` of a quote.
    const MARKS: [char; 3] = [' ', '\t', '>'];
    let marks = s.run(MARKS);
    let body = s[marks..].strip_prefix('[')?;
    if indent(s).0 > 3 {
        return None;
    }
    let close = body.to(unescaped(['[', ']']))?;
    if !body[close..].starts_with("]:") || body[..close].blank() {
        return None;
    }
    let from = marks + 1 + close + 2;
    // Spaces, and at most one end of a line.
    let gap = |at: usize| {
        let at = at + s[at..].run([' ', '\t']);
        let next = s[at..].starts_with('\n').then_some(at + 1);
        next.map_or(at, |next| next + s[next..].run(MARKS))
    };
    let ended = |at: usize| {
        let at = at + s[at..].run(' ');
        (at == s.len() || s[at..].starts_with('\n')).then_some(at)
    };
    let address = gap(from);
    let rest = &s[address..];
    let to = address
        + if let Some(rest) = rest.strip_prefix('<') {
            let end = rest.to(unescaped(['<', '>', '\n']))?;
            rest[end..].starts_with('>').then_some(end + 2)?
        } else {
            let end = rest.run(|c: char| !c.is_whitespace());
            balanced(&rest[..end]).then_some(end)?
        };
    if to == address {
        return None;
    }
    let title = gap(to);
    let titled = s[title..].chars().next().filter(|_| title > to);
    let end = titled.and_then(|open| {
        let close = match open {
            '"' | '\'' => open,
            '(' => ')',
            _ => return None,
        };
        let inside = &s[title + 1..];
        let end = inside.to(unescaped([close, open]))?;
        inside[end..]
            .starts_with(close)
            .then_some(title + 1 + end + 1)
    });
    // What only looks like a title on the next line is text.
    let end = end.and_then(ended).or_else(|| ended(to))?;
    Some((from, end))
}

/// The character that `text` starts with, which starts with `&`, and how many
/// bytes that is. Only what people need to write is known by name, and what can
/// be in a reference. One that stands for part of a reference to a personal
/// value stays as written: it would be taken for one.
pub(crate) fn entity(text: &str) -> (char, usize) {
    // As many digits as there can be, and the `;`.
    if let Some(number) = text.strip_prefix("&#").map(|text| text.first(9))
        && let Some(end) = number.to(';')
    {
        let number = &number[..end];
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        let c = code.ok().and_then(char::from_u32);
        if let Some(c) = c.filter(|c| *c != '\0' && !reference::is_part(*c)) {
            return (c, "&#;".len() + number.len());
        }
    }
    [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&nbsp;", '\u{a0}'),
        ("&commat;", '@'),
        ("&lowbar;", '_'),
        ("&period;", '.'),
        ("&sol;", '/'),
        ("&bsol;", '\\'),
    ]
    .into_iter()
    .find_map(|(name, shown)| text.starts_with(name).then_some((shown, name.len())))
    .unwrap_or(('&', 1))
}
