// SPDX-License-Identifier: MPL-2.0

//! Our layout blocks in Markdown: figures, columns, files and sortable tables.
//! The same strict grammar as in the UI (`ui/src/lib/layoutBlocks.js`): what is
//! not exactly a block is ordinary text. Both sides test against
//! `tests/fixtures/markdown_blocks.json`.

use std::{collections::BTreeSet, ops::Range};

use uuid::Uuid;

use super::{
    look::Look,
    text::{cells, fence_open, is_delimiter_row, unescaped},
};

/// A block, by the numbers of its lines.
pub(crate) enum Layout {
    File,
    /// The line of the image, and those of the caption.
    Figure(usize, Range<usize>),
    Table(Range<usize>),
    /// What is in each column.
    Columns(Vec<Range<usize>>),
}

/// Follows fenced code blocks from line to line, whatever they are in.
#[derive(Default)]
pub(crate) struct Fences(Option<(char, usize)>);

impl Fences {
    /// Whether `line`, the next one, is code or a fence.
    pub fn has(&mut self, line: &str) -> bool {
        let body = line.skip(' ');
        let near = line.len() - body.len() <= 3;
        if let Some((mark, len)) = self.0 {
            let run = body.run(mark);
            if near && run >= len && is_blank(&body[run..]) {
                self.0 = None;
            }
            return true;
        }
        self.0 = fence_open(body).filter(|_| near);
        self.0.is_some()
    }
}

/// Nothing but spaces and tabs.
fn is_blank(line: &str) -> bool {
    !line.has(|c| !matches!(c, ' ' | '\t' | '\n'))
}

/// `line` from its `::` on, if it starts with that.
pub(crate) fn colons(line: &str) -> Option<&str> {
    let body = line.skip(' ');
    (line.len() - body.len() <= 3 && body.starts_with("::"))
        .then(|| body.drop_end([' ', '\t', '\n']))
}

/// The kind that a line opens, and its attributes: `:::figure{width=50}`.
fn opening(line: &str) -> Option<(&str, &str)> {
    let body = colons(line)?;
    let name = body.skip(':');
    let kind = name.until('{');
    let known = match body.len() - name.len() {
        3 => matches!(kind, "figure" | "table" | "column"),
        4 => kind == "columns",
        _ => false,
    };
    if !known {
        return None;
    }
    if kind.len() == name.len() {
        return Some((kind, ""));
    }
    let attrs = name[kind.len()..].strip_prefix('{')?.strip_suffix('}')?;
    (!attrs.has(['{', '}'])).then_some((kind, attrs))
}

/// The attributes of a `kind`, each once and valid.
fn attributes<'a>(kind: &str, text: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    let mut seen = BTreeSet::new();
    for pair in text.split([' ', '\t']).filter(|p| !p.is_empty()) {
        let end = pair.to('=')?;
        let (name, value) = (&pair[..end], &pair[end + 1..]);
        let valid = match (kind, name) {
            ("figure" | "file", "width") => {
                matches!(value, "25" | "33" | "50" | "66" | "75" | "100")
            }
            ("figure" | "file", "align") => matches!(value, "left" | "center" | "right" | "full"),
            ("file", "ref") => uuid(value).is_some(),
            ("file", "view") => matches!(value, "card" | "preview"),
            ("table", "sort") => {
                value.len() <= 3
                    && !value.starts_with('0')
                    && !value.is_empty()
                    && value.run(|c: char| c.is_ascii_digit()) == value.len()
            }
            ("table", "dir") => matches!(value, "asc" | "desc"),
            ("table", "type") => matches!(value, "text" | "number" | "date"),
            _ => false,
        };
        if !valid || !seen.insert(name) {
            return None;
        }
        found.push((name, value));
    }
    let sorts =
        kind != "table" || found.is_empty() || found.iter().any(|(name, _)| *name == "sort");
    sorts.then_some(found)
}

/// A UUID in its hyphenated form only.
pub(crate) fn uuid(text: &str) -> Option<Uuid> {
    (text.len() == 36)
        .then(|| Uuid::try_parse(text).ok())
        .flatten()
}

/// The attachment and the label (as written) of a valid
/// `::file[label]{ref=<uuid> …}` line. Any mistake in it makes the line
/// ordinary text.
pub(crate) fn file_block(line: &str) -> Option<(Uuid, &str)> {
    let rest = colons(line)?.strip_prefix("::file[")?;
    let label = rest.to(unescaped(['[', ']']))?;
    let attrs = rest[label..].strip_prefix("]{")?.strip_suffix('}')?;
    if label == 0 || attrs.has(['{', '}']) {
        return None;
    }
    let attrs = attributes("file", attrs)?;
    let id = attrs
        .iter()
        .find_map(|(name, id)| (*name == "ref").then_some(id))?;
    Some((uuid(id)?, &rest[..label]))
}

/// `![words](address "title")` alone on its line.
fn is_image(line: &str) -> bool {
    let rest = || {
        let words = line.core().strip_prefix("![")?;
        let end = words.to(unescaped(['[', ']']))?;
        let target = words[end..].strip_prefix("](")?;
        let rest = if let Some(address) = target.strip_prefix('<') {
            address[address.to(['<', '>'])?..].strip_prefix('>')?
        } else {
            let end = target.to(unescaped(|c: char| {
                c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>')
            }))?;
            (end > 0).then(|| &target[end..])?
        };
        let title = rest.skip([' ', '\t']);
        let rest = match title.strip_prefix('"').filter(|_| title.len() < rest.len()) {
            Some(title) => &title[title.to(unescaped('"'))? + 1..],
            None => rest,
        };
        (rest == ")").then_some(())
    };
    rest().is_some()
}

/// `range` without the blank lines at both ends.
fn without_blank(lines: &[&str], mut range: Range<usize>) -> Range<usize> {
    while !range.is_empty() && is_blank(lines[range.start]) {
        range.start += 1;
    }
    while !range.is_empty() && is_blank(lines[range.end - 1]) {
        range.end -= 1;
    }
    range
}

/// The block that starts at the line `from`, and the line after it. In a column
/// there are no `columns`.
pub(crate) fn layout(lines: &[&str], from: usize, columns: bool) -> Option<(Layout, usize)> {
    if file_block(lines[from]).is_some() {
        return Some((Layout::File, from + 1));
    }
    let (kind, attrs) = opening(lines[from])?;
    let attrs = attributes(kind, attrs)?;
    if kind == "columns" {
        return columns.then(|| in_columns(lines, from)).flatten();
    }
    // Up to `:::`, with no other such line before it.
    let end = (from + 1..lines.len()).find_map(|n| colons(lines[n]).map(|_| n))?;
    if kind == "column" || colons(lines[end]) != Some(":::") {
        return None;
    }
    let body = without_blank(lines, from + 1..end);
    let layout = if kind == "figure" {
        let caption = without_blank(lines, body.start + 1..body.end.max(body.start + 1));
        let whole = caption.clone().all(|n| !is_blank(lines[n]));
        (!body.is_empty() && is_image(lines[body.start]) && whole)
            .then_some(Layout::Figure(body.start, caption))
    } else {
        let row = |n: usize| {
            let line = lines[n];
            line.has(unescaped('|')) && !line.starts_with("    ") && !line.starts_with('\t')
        };
        let sort = attrs
            .iter()
            .find_map(|(name, n)| (*name == "sort").then_some(n));
        let sort = sort.map_or(0, |n| n.parse().unwrap_or(usize::MAX));
        let width = |n: usize| cells(lines[n].core()).count();
        (body.len() >= 2
            && body.clone().all(row)
            && is_delimiter_row(lines[body.start + 1].core())
            && width(body.start) == width(body.start + 1)
            && sort <= width(body.start))
        .then_some(Layout::Table(body))
    };
    Some((layout?, end + 1))
}

fn in_columns(lines: &[&str], from: usize) -> Option<(Layout, usize)> {
    let mut found = Vec::new();
    let mut n = from + 1;
    while n < lines.len() && colons(lines[n]) != Some("::::") {
        if !is_blank(lines[n]) {
            let (kind, attrs) = opening(lines[n])?;
            if kind != "column" || !attrs.blank() || found.len() == 4 {
                return None;
            }
            let end = column_end(lines, n)?;
            found.push(without_blank(lines, n + 1..end));
            n = end;
        }
        n += 1;
    }
    (n < lines.len() && found.len() >= 2).then_some((Layout::Columns(found), n + 1))
}

/// The `:::` of the column that starts at `from`: outside of code and of the
/// blocks in it.
fn column_end(lines: &[&str], from: usize) -> Option<usize> {
    let mut fences = Fences::default();
    let mut n = from + 1;
    while n < lines.len() {
        if !fences.has(lines[n])
            && let Some(line) = colons(lines[n])
        {
            if line == ":::" {
                return Some(n);
            }
            if let Some((_, to)) = layout(lines, n, false) {
                n = to;
                continue;
            }
            // Columns do not nest, and a stray `::::` means that this one never closed.
            let kind = opening(line).map(|(kind, _)| kind);
            if line == "::::" || matches!(kind, Some("column" | "columns")) {
                return None;
            }
        }
        n += 1;
    }
    None
}
