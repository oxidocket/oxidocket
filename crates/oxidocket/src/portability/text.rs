// SPDX-License-Identifier: MPL-2.0

//! Rewriting references inside imported Markdown: `@username` mentions of
//! people who arrive under another username, and `KEY-12` issue keys of
//! projects imported under a new key.
//!
//! Both are rewritten in one pass: each `@name` or `KEY-12` is looked up
//! once, as a whole, and replaced text is never read again, so renames that
//! chain (`ada` -> `ada-imported` while `ada-imported` -> `ada-imported-2`)
//! cannot pass a mention on to someone else.
//!
//! Only prose is touched, the way the web UI renders it (GFM, `marked`):
//! code blocks (fenced, or indented by four columns more than the list item
//! they are in), inline code spans, link destinations, autolinks, bare URLs
//! and link reference definitions stay as written. Link text is prose.

use std::collections::HashMap;

/// `@old` -> `@new`, whole usernames only, ignoring case (usernames are
/// case-insensitive) and writing `new` as given. A `.` that ends a sentence
/// (`ask @bob.`) does not belong to the name.
pub fn rewrite_mentions(text: &str, pairs: &[(String, String)]) -> String {
    if pairs.is_empty() || !text.contains('@') {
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
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let prev = rest[..at].chars().next_back().or(before);
        let tail = &rest[at + 1..];
        let run = tail.len() - tail.trim_start_matches(username_char).len();
        // A trailing `.` ends the sentence, not the name.
        let name = tail[..run].trim_end_matches('.');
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
        let project = key.split_once('-').map_or(key, |(project, _)| project);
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
            let word = rest.len() - rest.trim_start_matches(key_char).len();
            let after = &rest[word..];
            let digits = after
                .strip_prefix('-')
                .map_or(0, |d| d.bytes().take_while(u8::is_ascii_digit).count());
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
    (
        c.indent(),
        line.len() - line.trim_start_matches([' ', '\t']).len(),
    )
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
        self.rest.trim_start_matches([' ', '\t'])
    }

    fn blank(&self) -> bool {
        self.rest.trim().is_empty()
    }
}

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

/// Open a container at `c` if the line starts one there.
fn opens(c: &mut Cursor<'_>) -> Option<Container> {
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
        let digits = after.rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) || !after.rest[digits..].starts_with(['.', ')']) {
            return None;
        }
        digits + 1
    };
    after.skip_bytes(marker);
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

/// A fence opening `body`: three or more backticks or tildes. A backtick
/// fence's info string cannot contain a backtick (CommonMark): such a line
/// is prose.
fn fence_open(body: &str) -> Option<(char, usize)> {
    ['`', '~']
        .into_iter()
        .map(|c| (c, body.chars().take_while(|x| *x == c).count()))
        .find(|(c, n)| *n >= 3 && !(*c == '`' && body[*n..].contains('`')))
}

/// Apply `f` to the prose of a Markdown text (see the module docs).
fn outside_code(text: &str, f: impl Fn(&str, &mut String)) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prose = String::new();
    let flush = |prose: &mut String, out: &mut String| {
        inline(&std::mem::take(prose), |piece| match piece {
            Piece::Prose(text) => f(text, out),
            Piece::Code(text) | Piece::Link(text) | Piece::Target(text) => out.push_str(text),
        });
    };
    lines(text, |line, place| {
        if place == Place::Code {
            flush(&mut prose, &mut out);
            out.push_str(line);
        } else {
            prose.push_str(line);
        }
    });
    flush(&mut prose, &mut out);
    out
}

/// Where a line of Markdown stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// In a code block, its fences included.
    Code,
    /// Prose inside a blockquote or a list item.
    Nested,
    /// Prose outside any container.
    Top,
}

/// Call `each` with every line of `text` (line end included) and where it
/// stands. Each line is matched against the open blockquotes and list items
/// first, as GFM does; whether it is code is then decided inside them.
pub(crate) fn lines<'a>(text: &'a str, mut each: impl FnMut(&'a str, Place)) {
    let mut stack: Vec<Container> = Vec::new();
    let mut fence: Option<Fence> = None;
    let (mut after_blank, mut indented, mut paragraph) = (true, false, false);
    for line in text.split_inclusive('\n') {
        let mut c = Cursor::new(line.trim_end_matches(['\n', '\r']));
        let matched = stack.iter().take_while(|k| continues(&mut c, **k)).count();
        let lazy = matched < stack.len() && paragraph && !c.blank();
        let code = if lazy {
            // A paragraph continued without its markers: still prose.
            false
        } else {
            if matched < stack.len() {
                stack.truncate(matched);
                fence = fence.filter(|fc| fc.depth <= matched);
                indented = false;
            }
            if fence.is_none() {
                while let Some(k) = opens(&mut c) {
                    stack.push(k);
                    indented = false;
                    after_blank = true;
                }
            }
            let rel = c.indent();
            let body = c.body();
            if let Some(fc) = &fence {
                if rel <= 3
                    && body.chars().take_while(|x| *x == fc.mark).count() >= fc.len
                    && body.trim_matches(fc.mark).trim().is_empty()
                {
                    fence = None;
                }
                true
            } else if c.blank() {
                false
            } else if rel >= 4 && (after_blank || indented) {
                indented = true;
                true
            } else if let Some((mark, len)) = fence_open(body).filter(|_| rel <= 3) {
                fence = Some(Fence {
                    mark,
                    len,
                    depth: stack.len(),
                });
                indented = false;
                true
            } else {
                indented = false;
                false
            }
        };
        after_blank = c.blank();
        paragraph = !code && !after_blank;
        let place = if code {
            Place::Code
        } else if matched == 0 && (lazy || stack.is_empty()) {
            Place::Top
        } else {
            Place::Nested
        };
        each(line, place);
    }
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
}

/// Split `prose` into its code spans, link targets, autolinks and bare URLs,
/// and the prose between them. Together the pieces are all of `prose`.
pub(crate) fn inline<'a>(prose: &'a str, mut each: impl FnMut(Piece<'a>)) {
    type Kind<'a> = fn(&'a str) -> Piece<'a>;
    let bytes = prose.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        let line_start = i == 0 || bytes[i - 1] == b'\n';
        let special: Option<(usize, usize, Kind<'a>)> = if line_start {
            reference_definition(&prose[i..])
                .map(|(from, to)| (i + from, i + to, Piece::Target as Kind<'a>))
        } else {
            None
        }
        .or_else(|| match bytes[i] {
            b'`' => code_span(bytes, i).map(|(from, to)| (from, to, Piece::Code as Kind<'a>)),
            b'<' => autolink(&prose[i..]).map(|n| (i, i + n, Piece::Link as Kind<'a>)),
            b'(' if i > 0 && bytes[i - 1] == b']' => {
                destination(bytes, i).map(|(from, to)| (from, to, Piece::Target as Kind<'a>))
            }
            b'h' | b'H' | b'w' | b'W'
                if i == 0 || !(bytes[i - 1] as char).is_ascii_alphanumeric() =>
            {
                bare_url(&prose[i..]).map(|n| (i, i + n, Piece::Link as Kind<'a>))
            }
            _ => None,
        });
        match special {
            Some((from, to, kind)) => {
                each(Piece::Prose(&prose[start..from]));
                each(kind(&prose[from..to]));
                start = to;
                i = to;
            }
            None if bytes[i] == b'`' => i += bytes[i..].iter().take_while(|b| **b == b'`').count(),
            None => i += prose[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    each(Piece::Prose(&prose[start..]));
}

/// A code span starting at `i`: a run of backticks up to the next run of
/// the same length.
fn code_span(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
    let mut j = i + run;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let n = bytes[j..].iter().take_while(|b| **b == b'`').count();
            if n == run {
                return Some((i, j + n));
            }
            j += n;
        } else {
            j += 1;
        }
    }
    None
}

/// `<scheme:…>` or `<user@host>`: its length.
fn autolink(s: &str) -> Option<usize> {
    let end = s.find('>')?;
    let inner = &s[1..end];
    if inner.is_empty() || inner.contains(|c: char| c.is_whitespace() || c == '<') {
        return None;
    }
    let uri = inner.split_once(':').is_some_and(|(scheme, _)| {
        (2..=32).contains(&scheme.len())
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    (uri || inner.contains('@')).then_some(end + 1)
}

/// A link destination `(…)` after `]`, up to its balancing `)`.
fn destination(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    for (j, b) in bytes.iter().enumerate().skip(i) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((i, j + 1));
                }
            }
            b'\n' if bytes.get(j + 1) == Some(&b'\n') => return None,
            _ => {}
        }
    }
    None
}

/// A bare URL (`http://`, `https://`, `www.`) as GFM autolinks it: up to
/// whitespace or `<`, without trailing punctuation or an unbalanced `)`.
fn bare_url(s: &str) -> Option<usize> {
    let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    if !["http://", "https://", "www."]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return None;
    }
    let mut end = s
        .find(|c: char| c.is_whitespace() || c == '<')
        .unwrap_or(s.len());
    loop {
        let url = &s[..end];
        let trimmed = url.trim_end_matches(['?', '!', '.', ',', ':', '*', '_', '~', '\'', '"']);
        let unbalanced =
            trimmed.ends_with(')') && trimmed.matches(')').count() > trimmed.matches('(').count();
        end = if unbalanced {
            trimmed.len() - 1
        } else {
            trimmed.len()
        };
        if end == url.len() {
            return Some(end);
        }
    }
}

/// `[label]: destination …` at the start of a line: the part after `]:`.
fn reference_definition(s: &str) -> Option<(usize, usize)> {
    let (cols, bytes) = indent(s);
    let body = s[bytes..].strip_prefix('[').filter(|_| cols <= 3)?;
    let close = body.find("]:")?;
    if body[..close].contains(['[', ']', '\n']) {
        return None;
    }
    let from = bytes + 1 + close + 2;
    let to = s.find('\n').unwrap_or(s.len());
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
}
