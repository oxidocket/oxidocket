// SPDX-License-Identifier: MPL-2.0

//! Rewriting references inside imported Markdown: `@username` mentions of
//! people who arrive under another username, `KEY-12` issue keys of projects
//! imported under a new key, and links to pages that get a new short id.
//!
//! Each is rewritten in one pass: each `@name` or `KEY-12` is looked up
//! once, as a whole, and replaced text is never read again, so renames that
//! chain (`ada` -> `ada-imported` while `ada-imported` -> `ada-imported-2`)
//! cannot pass a mention on to someone else.
//!
//! Only prose is touched, the way the web UI renders it (GFM, `marked`):
//! code blocks (fenced, or indented by four columns more than the list item
//! they are in), inline code spans, link destinations, autolinks, bare URLs
//! and link reference definitions stay as written, except where one leads to a
//! page. Link text is prose.

use std::{cell::Cell, collections::HashMap, hash::BuildHasher};

#[cfg(test)]
pub(crate) use super::look::steps;
use super::look::{Chars, Look, looked};

/// What a link to a page starts with, before its short id.
pub(crate) const PAGE_PATH: &str = "/p/";

/// `@old` -> `@new`, whole usernames only, ignoring case (usernames are
/// case-insensitive) and writing `new` as given. A `.` that ends a sentence
/// (`ask @bob.`) does not belong to the name.
pub fn rewrite_mentions(text: &str, pairs: &[(String, String)]) -> String {
    if pairs.is_empty() || !text.has('@') {
        return text.to_owned();
    }
    let names: HashMap<String, &str> = pairs
        .iter()
        .map(|(old, new)| (old.to_lowercase(), new.as_str()))
        .collect();
    outside_code(text, |prose, out| mentions(prose, &names, out))
}

/// `OLD-12` -> `NEW-12` for each renamed project key. Only whole issue keys
/// count: `XOLD-1`, `OLD-`, `OLD-1a` and `OLD_1` stay as written.
pub fn rekey_references(text: &str, renamed: &[(String, String)]) -> String {
    if renamed.is_empty() {
        return text.to_owned();
    }
    let keys: HashMap<&str, &str> = renamed
        .iter()
        .map(|(old, new)| (old.as_str(), new.as_str()))
        .collect();
    outside_code(text, |prose, out| issue_keys(prose, &keys, out))
}

/// Links to `/p/<old short id>` lead to the page's new one.
pub fn relink_pages<S: BuildHasher>(text: &str, renamed: &HashMap<String, String, S>) -> String {
    if renamed.is_empty() || !text.has_text(PAGE_PATH) {
        return text.to_owned();
    }
    rewrite_pieces(text, |piece, out| match piece {
        Piece::Target(target) => page_target(target, renamed, out),
        other => out.push_str(other.text()),
    })
}

/// `target` is `(/p/<id> "title")` or what follows `[label]:`.
fn page_target<S: BuildHasher>(
    target: &str,
    renamed: &HashMap<String, String, S>,
    out: &mut String,
) {
    let path = target_path(target);
    let new = path.strip_prefix(PAGE_PATH).and_then(|rest| {
        let id = rest.until(['?', '#']);
        Some((renamed.get(id)?, id.len()))
    });
    let Some((new, end)) = new else {
        return out.push_str(target);
    };
    // `path` is a part of `target`.
    let at = path.as_ptr().addr() - target.as_ptr().addr() + PAGE_PATH.len();
    out.push_str(&target[..at]);
    out.push_str(new);
    out.push_str(&target[at + end..]);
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

fn username_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// One pass over `prose`: every `@name` is looked up once.
fn mentions(prose: &str, names: &HashMap<String, &str>, out: &mut String) {
    let mut rest = prose;
    let mut before: Option<char> = None;
    while let Some(at) = rest.to('@') {
        out.push_str(&rest[..at]);
        let prev = rest[..at].chars().next_back().or(before);
        let tail = &rest[at + 1..];
        let run = tail.run(username_char);
        // A trailing `.` ends the sentence, not the name.
        let name = tail[..run].drop_end('.');
        let found = names
            .get(&name.to_lowercase())
            .filter(|_| !name.is_empty() && prev.is_none_or(|c| !username_char(c)));
        out.push('@');
        out.push_str(found.copied().unwrap_or(name));
        out.push_str(&tail[name.len()..run]);
        before = tail[..run].chars().next_back().or(Some('@'));
        rest = &tail[run..];
    }
    out.push_str(rest);
}

/// One pass over `prose`: every `KEY-12` is looked up once.
fn issue_keys(prose: &str, keys: &HashMap<&str, &str>, out: &mut String) {
    let mut copied = 0;
    for (from, key) in issue_key_words(prose) {
        let project = key.until('-');
        if let Some(new) = keys.get(project) {
            out.push_str(&prose[copied..from]);
            out.push_str(new);
            copied = from + project.len();
        }
    }
    out.push_str(&prose[copied..]);
}

/// Every whole word of the shape `KEY-12` in `prose`, with its position.
/// `KEY` is any run of key characters; the caller decides whether it is one.
pub(crate) fn issue_key_words(prose: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < prose.len() {
            let rest = &prose[i..];
            let c = rest.chars().next()?;
            if !key_char(c) {
                i += c.len_utf8();
                continue;
            }
            // A word starts here (the character before is not a key character).
            let from = i;
            let word = rest.run(key_char);
            let after = &rest[word..];
            let digits = after
                .strip_prefix('-')
                .map_or(0, |d| d.run(|c: char| c.is_ascii_digit()));
            let whole = digits > 0
                && after[1 + digits..]
                    .chars()
                    .next()
                    .is_none_or(|c| !key_char(c));
            i += word + if whole { 1 + digits } else { 0 };
            if whole {
                return Some((from, &prose[from..i]));
            }
        }
        None
    })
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
struct Cursor<'a> {
    rest: &'a str,
    col: usize,
    pending: usize,
}

impl<'a> Cursor<'a> {
    fn new(line: &'a str) -> Self {
        Self {
            rest: line,
            col: 0,
            pending: 0,
        }
    }

    /// Columns of whitespace ahead.
    fn indent(&self) -> usize {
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
    fn skip_cols(&mut self, mut n: usize) {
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

    /// The text after the whitespace ahead.
    fn body(&self) -> &'a str {
        self.rest.skip([' ', '\t'])
    }

    fn blank(&self) -> bool {
        only_spaces(self.rest)
    }
}

/// Containers in each other beyond this are read as text. (The UI flattens
/// them sooner.)
const MAX_DEPTH: usize = 64;

/// Block containers: a blockquote, or a list item with the column its
/// content starts at (relative to the container around it).
#[derive(Clone, Copy)]
enum Container {
    Quote,
    Item(usize),
}

/// Continue `container` on this line: `> ` for a quote, the item's indent
/// (or a blank line) for a list item.
fn continues(c: &mut Cursor<'_>, container: Container) -> bool {
    match container {
        Container::Quote => {
            let ind = c.indent();
            let mut after = *c;
            after.skip_cols(ind);
            if ind > 3 || !after.rest.starts_with('>') {
                return false;
            }
            after.skip_bytes(1);
            if after.indent() > 0 {
                after.skip_cols(1);
            }
            *c = after;
            true
        }
        Container::Item(w) => {
            if c.blank() {
                return true;
            }
            if c.indent() < w {
                return false;
            }
            c.skip_cols(w);
            true
        }
    }
}

/// Open a container at `c` if the line starts one there. In a paragraph, only
/// a quote, or an item with text that is numbered 1 or not at all, does.
fn opens(c: &mut Cursor<'_>, in_paragraph: bool) -> Option<Container> {
    let ind = c.indent();
    if ind > 3 {
        return None;
    }
    let mut after = *c;
    after.skip_cols(ind);
    if after.rest.starts_with('>') {
        after.skip_bytes(1);
        if after.indent() > 0 {
            after.skip_cols(1);
        }
        *c = after;
        return Some(Container::Quote);
    }
    let marker = if after.rest.starts_with(['-', '+', '*']) {
        1
    } else {
        let digits = after.rest.run(|c: char| c.is_ascii_digit());
        if !(1..=9).contains(&digits) || !after.rest[digits..].starts_with(['.', ')']) {
            return None;
        }
        digits + 1
    };
    let first = marker == 1 || after.rest[..marker - 1].parse() == Ok(1u32);
    after.skip_bytes(marker);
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
    Some(Container::Item(ind + marker + used))
}

/// A fenced code block: its character, length and container depth.
struct Fence {
    mark: char,
    len: usize,
    depth: usize,
}

impl Fence {
    fn closes(&self, rel: usize, body: &str) -> bool {
        rel <= 3 && body.run(self.mark) >= self.len && only_spaces(body.skip(self.mark))
    }
}

/// A fence opening `body`: three or more backticks or tildes. A backtick
/// fence's info string cannot contain a backtick (CommonMark): such a line
/// is prose.
fn fence_open(body: &str) -> Option<(char, usize)> {
    ['`', '~']
        .into_iter()
        .map(|c| (c, body.run(c)))
        .find_map(|(c, n)| (n >= 3 && !(c == '`' && body[n..].has('`'))).then_some((c, n)))
}

/// Apply `f` to the prose of a Markdown text (see the module docs).
fn outside_code(text: &str, f: impl Fn(&str, &mut String)) -> String {
    rewrite_pieces(text, |piece, out| match piece {
        Piece::Prose(text) | Piece::Label(text) | Piece::Name(text) => f(text, out),
        Piece::Code(text) | Piece::Link(text) | Piece::Target(text) => out.push_str(text),
    })
}

/// The text with each piece outside of code blocks written by `f`.
fn rewrite_pieces(text: &str, f: impl Fn(Piece<'_>, &mut String)) -> String {
    let mut out = Rewritten::of(text);
    blocks(text, |block| match block {
        // As it is, like all that comes before the next piece.
        Block::Code(_) | Block::Marks(_) => {}
        Block::Prose(prose) | Block::Fence(prose) => inline(prose, |piece| out.put(piece, &f)),
    });
    out.finish()
}

/// A text in which some pieces are written anew. All that is not in a piece is
/// taken from the text itself: whatever a reader of Markdown leaves out, it stays.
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

    /// Write `piece`, a part of the text, with `f`.
    fn put(&mut self, piece: Piece<'a>, f: impl Fn(Piece<'_>, &mut String)) {
        let part = piece.text();
        if part.is_empty() {
            return;
        }
        let start = (part.as_ptr().addr()).wrapping_sub(self.text.as_ptr().addr());
        if let Some(before) = self.text.get(self.at..start) {
            self.out.push_str(before);
            f(piece, &mut self.out);
            self.at = start + part.len();
        } else {
            self.in_order = false;
        }
    }

    /// The text as it was, if a piece came twice: better an old link than a
    /// damaged text.
    fn finish(mut self) -> String {
        if !self.in_order {
            tracing::error!("a text is not rewritten: its pieces are not in order");
            return self.text.to_owned();
        }
        self.out.push_str(&self.text[self.at..]);
        self.out
    }
}

/// A stretch of Markdown that inline syntax does not reach out of.
#[derive(Clone, Copy)]
pub(crate) enum Block<'a> {
    /// A line of a code block, without the marks before it.
    Code(&'a str),
    /// What is no text: the marks around it (`> `, `- `, `## `, the `|` between
    /// table cells), the fences of a code block, blank lines, the line under a
    /// heading or the head of a table, lines between blocks.
    Marks(&'a str),
    /// A paragraph, or the words of a heading or a table cell.
    Prose(Prose<'a>),
    /// A line outside any container that starts with `::`, as our layout
    /// blocks do.
    Fence(Prose<'a>),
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
}

/// Call `each` with every block of `text`, in order. Together they are all
/// of it. Each line is matched against the open blockquotes and list items
/// first, as GFM does; what it is, is then decided inside them.
pub(crate) fn blocks<'a>(text: &'a str, mut each: impl FnMut(Block<'a>)) {
    let dense = dense_lines(text);
    let mut stack: Vec<Container> = Vec::new();
    let mut fence: Option<Fence> = None;
    // After an empty item, or a `::` line that may turn out to be no block of
    // ours, an indented line can be text or code: it is read as text.
    let mut unsure = false;
    let mut paragraph: Vec<Line> = Vec::new();
    // The paragraph has become a table: any list item ends it.
    let mut table = false;
    let mut end = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let start = end;
        end += line.len();
        let mut c = Cursor::new(line.drop_end(['\n', '\r']));
        let mut matched = 0;
        while stack.get(matched).is_some_and(|k| continues(&mut c, *k)) {
            matched += looked(1);
        }
        let mut finish = |paragraph: &mut Vec<Line>| {
            let dense = n > 0 && dense[n - 1];
            paragraph_blocks(text, &std::mem::take(paragraph), dense, &mut each);
        };
        // A paragraph goes on without the marks of its containers, unless
        // the line starts something of its own.
        let open = !paragraph.is_empty();
        table &= open;
        let lazy = matched < stack.len() && open && !c.blank() && !starts_block(c);
        let underline = matched == stack.len() && open && !table && is_underline(&c);
        if lazy && stack.len() > 1 {
            // The UI starts a new paragraph after a list in a quote.
            finish(&mut paragraph);
        }
        if !lazy {
            if matched < stack.len() {
                finish(&mut paragraph);
                stack.truncate(matched);
                fence = fence.filter(|fc| fc.depth <= matched);
            }
            if fence.is_none() && !underline && !is_rule(&c) {
                while stack.len() < MAX_DEPTH
                    && let Some(k) = opens(&mut c, !paragraph.is_empty() && !table)
                {
                    finish(&mut paragraph);
                    stack.push(k);
                    unsure = c.blank();
                }
            }
        }
        let rel = c.indent();
        let body = c.body();
        let here = || Prose {
            text: line,
            dense: dense[n],
            paragraph: true,
        };
        if let Some(fc) = &fence {
            if fc.closes(rel, body) {
                fence = None;
                each(Block::Marks(line));
            } else {
                code_line(line, &c, &mut each);
            }
        } else if c.blank() {
            finish(&mut paragraph);
            each(Block::Marks(line));
        } else if rel >= 4 && paragraph.is_empty() && !lazy {
            if unsure {
                each(Block::Prose(here()));
            } else {
                code_line(line, &c, &mut each);
            }
        } else if let Some((mark, len)) = fence_open(body).filter(|_| rel <= 3) {
            finish(&mut paragraph);
            fence = Some(Fence {
                mark,
                len,
                depth: stack.len(),
            });
            unsure = false;
            each(Block::Marks(line));
        } else if rel <= 3 && stack.is_empty() && body.starts_with("::") {
            finish(&mut paragraph);
            unsure = true;
            each(Block::Fence(here()));
        } else {
            unsure = false;
            let row = Line {
                start,
                body: start + line.drop_end(['\n', '\r']).len() - body.len(),
                end,
            };
            if underline || is_rule(&c) {
                finish(&mut paragraph);
                each(Block::Marks(line));
            } else if rel <= 3 && is_heading(body) {
                finish(&mut paragraph);
                heading(text, &row, dense[n], &mut each);
            } else {
                let above = paragraph.last().map(|l| &text[l.body..l.end]);
                table = above.is_some_and(|above| table || starts_table(above, body));
                paragraph.push(row);
            }
        }
    }
    let dense = dense.last().copied().unwrap_or_default();
    paragraph_blocks(text, &paragraph, dense, &mut each);
}

/// A line of code, read up to `c`: the marks before it, and the code.
fn code_line<'a>(line: &'a str, c: &Cursor<'a>, each: &mut impl FnMut(Block<'a>)) {
    let (marks, code) = line.split_at(line.drop_end(['\n', '\r']).len() - c.rest.len());
    each(Block::Marks(marks));
    each(Block::Code(code));
}

/// Whether a line without the marks of a paragraph's containers starts
/// something of its own, instead of going on with the paragraph.
fn starts_block(mut c: Cursor<'_>) -> bool {
    let (rel, body) = (c.indent(), c.body());
    rel <= 3
        && (is_rule(&c)
            || is_heading(body)
            || fence_open(body).is_some()
            || body.starts_with("::")
            || opens(&mut c, false).is_some())
}

/// `# Heading`.
fn is_heading(body: &str) -> bool {
    let level = body.run('#');
    (1..=6).contains(&level) && body[level..].chars().next().is_none_or(char::is_whitespace)
}

/// The words of a heading, and the `#` around them.
fn heading<'a>(text: &'a str, line: &Line, dense: bool, each: &mut impl FnMut(Block<'a>)) {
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
fn is_rule(c: &Cursor<'_>) -> bool {
    let body = c.body().drop_end(char::is_whitespace);
    let Some(mark @ ('-' | '*' | '_')) = body.chars().next() else {
        return false;
    };
    c.indent() <= 3
        && body.run([mark, ' ', '\t']) == body.len()
        && body.bytes().filter(|b| char::from(*b) == mark).count() >= 3
}

/// `===` or `---` under a paragraph makes it a heading.
fn is_underline(c: &Cursor<'_>) -> bool {
    let body = c.body().drop_end(char::is_whitespace);
    let all = |mark: char| !body.is_empty() && body.run(mark) == body.len();
    c.indent() <= 3 && (all('=') || all('-'))
}

/// The blocks in the lines of a paragraph: itself, or, from the line above a
/// `|---|---|` on, the cells of a table.
fn paragraph_blocks<'a>(
    text: &'a str,
    lines: &[Line],
    dense: bool,
    each: &mut impl FnMut(Block<'a>),
) {
    let Some(first) = lines.first() else { return };
    let row = |l: &Line| &text[l.body..l.end];
    let mut above = 0;
    while let Some(line) = lines.get(above)
        && !lines
            .get(above + 1)
            .is_some_and(|next| starts_table(row(line), row(next)))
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
        for text in cells(row) {
            each(Block::Prose(Prose {
                text,
                dense,
                paragraph: false,
            }));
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
fn cells(row: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(row.strip_prefix('|').unwrap_or(row));
    std::iter::from_fn(move || {
        let row = rest?;
        let bar = row.to(unescaped('|'));
        rest = bar.map(|at| &row[at + 1..]).filter(|r| !r.blank());
        Some(&row[..bar.unwrap_or(row.len())])
    })
}

/// The first of `these` that has no backslash before it.
fn unescaped(these: impl Chars) -> impl Fn(char) -> bool {
    let escaped = Cell::new(false);
    move |c| {
        let was = escaped.replace(c == '\\' && !escaped.get());
        !was && these.is(c)
    }
}

/// Whether `rule`, under `head`, makes a table of the two.
fn starts_table(head: &str, rule: &str) -> bool {
    is_delimiter_row(rule)
        && (head.has('|') || rule.has('|'))
        && cells(head).count() == cells(rule).count()
}

/// `|---|:-:|`
fn is_delimiter_row(row: &str) -> bool {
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
    let mut fence: Option<(char, usize)> = None;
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
        if let Some((mark, len)) = fence {
            let run = body.run(mark);
            if marks && run >= len && only_spaces(&body[run..]) {
                fence = None;
            }
        } else if let Some(open) = fence_open(body).filter(|_| marks) {
            finish(&mut out, &mut start, &mut count);
            fence = Some(open);
        } else {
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
            continue;
        }
        out.push(false);
        start = out.len();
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

impl<'a> Piece<'a> {
    fn text(self) -> &'a str {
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
    // Definitions come before the text of a paragraph.
    let mut definitions = paragraph;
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
                    .code_span(i)
                    .map(|to| (i, to, Piece::Code as Kind<'a>)),
                b'<' => autolink(&text[i..]).map(|n| (i, i + n, Piece::Link as Kind<'a>)),
                b'(' if closed.is_some_and(|(at, _)| at == i) => ahead
                    .destination(i)
                    .map(|to| (i, to, Piece::Target as Kind<'a>)),
                b'h' | b'H' | b'w' | b'W'
                    if i == 0 || !(bytes[i - 1] as char).is_ascii_alphanumeric() =>
                {
                    bare_url(&text[i..]).map(|n| (i, i + n, Piece::Link as Kind<'a>))
                }
                _ => None,
            });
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
            }
            None if bytes[i] == b'`' => i += text[i..].run('`'),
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
                closed = open.pop().map(|image| (i, image));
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
        let mut i = 0;
        // Backslashes escape nothing in a code span: its end is found first.
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let run = text[i..].run('`');
                ticks.entry(run).or_default().push(i);
                i += run;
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
            parens,
            spaces,
        }
    }

    /// The end of the code span that starts at `i`: a run of backticks up to
    /// the next run of the same length.
    fn code_span(&self, i: usize) -> Option<usize> {
        let run = self.text[i..].run('`');
        let same = self.ticks.get(&run)?;
        let next = same.get(same.partition_point(|at| *at < i + run))?;
        Some(next + run)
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

/// `<scheme:…>` or `<user@host>`: its length.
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
    (uri || inner.has('@')).then_some(end + 1)
}

/// A bare URL (`http://`, `https://`, `www.`) as GFM autolinks it: up to
/// whitespace, `<`, another link or the end of this one's text, without trailing punctuation
/// or an unbalanced `)`.
fn bare_url(s: &str) -> Option<usize> {
    let starts = |p: &str| {
        s.get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
    };
    if !["http://", "https://", "www."].into_iter().any(starts) {
        return None;
    }
    let mut end = 0;
    loop {
        end += s[end..].run(|c: char| !(c.is_whitespace() || matches!(c, '<' | '[' | ']')));
        if !s[end..].starts_with(']') || s[end..].starts_with("](") {
            break;
        }
        end += 1;
    }
    let mut url = &s[..end];
    let count = |mark| url.bytes().filter(|b| *b == mark).count();
    let mut extra = count(b')').saturating_sub(count(b'('));
    loop {
        let trimmed = url.drop_end(['?', '!', '.', ',', ':', '*', '_', '~', '\'', '"']);
        url = match trimmed.strip_suffix(')') {
            Some(rest) if extra > 0 => rest,
            _ => return Some(trimmed.len()),
        };
        extra -= 1;
    }
}

/// `[label]: destination …` at the start of a line: the part after `]:`,
/// which may be on the next line.
fn reference_definition(s: &str) -> Option<(usize, usize)> {
    // Lines after the first still have the `>` of a quote.
    let marks = s.run([' ', '\t', '>']);
    let body = s[marks..].strip_prefix('[')?;
    if indent(s).0 > 3 {
        return None;
    }
    let close = body.to(unescaped(['[', ']']))?;
    if !body[close..].starts_with("]:") || body[..close].blank() {
        return None;
    }
    let from = marks + 1 + close + 2;
    let address = from + s[from..].to(|c: char| !c.is_whitespace())?;
    let to = address + s[address..].until('\n').len();
    Some((from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// The blocks of `text` one after the other, and the pieces of each.
    fn put_together(text: &str) -> [String; 2] {
        let [mut all, mut pieces] = [String::new(), String::new()];
        blocks(text, |block| match block {
            Block::Code(raw) | Block::Marks(raw) => {
                all.push_str(raw);
                pieces.push_str(raw);
            }
            Block::Prose(prose) | Block::Fence(prose) => {
                all.push_str(prose.text);
                inline(prose, |piece| pieces.push_str(piece.text()));
            }
        });
        [all, pieces]
    }

    /// Nothing of `text` is left out, and rewriting changes what it is told to
    /// and nothing else. (`NEW` and `bea` are not in it.)
    fn stays_whole(text: &str) {
        let [all, pieces] = put_together(text);
        assert_eq!(all, text, "blocks");
        assert_eq!(pieces, text, "pieces");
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

    /// Even if the blocks are wrong.
    #[test]
    fn what_no_piece_has_stays_in_the_text() {
        let text = "| é | OXI-1 |\n| - | - |";
        let loud = |piece: Piece<'_>, out: &mut String| out.push_str(&piece.text().to_uppercase());
        let mut out = Rewritten::of(text);
        out.put(Piece::Prose(&text[2..4]), loud);
        assert_eq!(out.finish(), "| É | OXI-1 |\n| - | - |");
        for again in [2..4, 0..4] {
            let mut out = Rewritten::of(text);
            out.put(Piece::Prose(&text[2..4]), loud);
            out.put(Piece::Prose(&text[again]), loud);
            assert_eq!(out.finish(), text);
        }
        let mut out = Rewritten::of(text);
        out.put(Piece::Prose("from elsewhere"), loud);
        assert_eq!(out.finish(), text);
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
