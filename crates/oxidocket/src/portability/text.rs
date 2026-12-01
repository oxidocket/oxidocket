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
    let mut i = 0;
    let mut copied = 0;
    while i < prose.len() {
        let rest = &prose[i..];
        let Some(c) = rest.chars().next() else { break };
        if !key_char(c) {
            i += c.len_utf8();
            continue;
        }
        // A word starts here (the character before is not a key character).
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
        if whole && let Some(new) = keys.get(&rest[..word]) {
            out.push_str(&prose[copied..i]);
            out.push_str(new);
            copied = i + word;
        }
        i += word + if whole { 1 + digits } else { 0 };
    }
    out.push_str(&prose[copied..]);
}

/// Leading whitespace in columns (a tab advances to the next multiple of 4)
/// and in bytes.
fn indent(line: &str) -> (usize, usize) {
    let (mut cols, mut bytes) = (0, 0);
    for c in line.chars() {
        match c {
            ' ' => cols += 1,
            '\t' => cols += 4 - cols % 4,
            _ => break,
        }
        bytes += 1;
    }
    (cols, bytes)
}

/// The content column of a list item starting on this line (after its
/// indent of `cols` columns), if `body` starts with a list marker.
fn list_item(body: &str, cols: usize) -> Option<usize> {
    let marker = if body.starts_with(['-', '+', '*']) {
        1
    } else {
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        (1..=9).contains(&digits).then_some(())?;
        body[digits..]
            .starts_with(['.', ')'])
            .then_some(digits + 1)?
    };
    let after = &body[marker..];
    if after.trim().is_empty() {
        return Some(cols + marker + 1);
    }
    let (space, _) = indent(after);
    match space {
        0 => None,
        // Five or more: the item's text is code, one column in.
        5.. => Some(cols + marker + 1),
        n => Some(cols + marker + n),
    }
}

/// Apply `f` to the prose of a Markdown text (see the module docs).
fn outside_code(text: &str, f: impl Fn(&str, &mut String)) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prose = String::new();
    // (fence character, its length, the column the block is relative to)
    let mut fence: Option<(char, usize, usize)> = None;
    // The content column of the list item we are in.
    let mut item: Option<usize> = None;
    let mut after_blank = true;
    let mut indented = false;
    for line in text.split_inclusive('\n') {
        let full = line.trim_end_matches(['\n', '\r']);
        let blank = full.trim().is_empty();
        let (cols, bytes) = indent(full);
        let body = &full[bytes..];
        let fence_run = |c: char| body.chars().take_while(|x| *x == c).count();
        let code = if let Some((c, n, base)) = fence {
            if cols <= base + 3 && fence_run(c) >= n && body.trim_matches(c).trim().is_empty() {
                fence = None;
            }
            true
        } else if blank {
            indented && after_blank
        } else {
            // Leave the list item when a line after a blank one is indented
            // less than its content.
            if item.is_some_and(|w| cols < w) && after_blank {
                item = None;
            }
            let base = item.filter(|w| cols >= *w).unwrap_or(0);
            let rel = cols - base;
            if rel >= 4 && (after_blank || indented) {
                indented = true;
                true
            } else {
                indented = false;
                if let Some((c, n)) = ['`', '~']
                    .into_iter()
                    .map(|c| (c, fence_run(c)))
                    .find(|(_, n)| *n >= 3)
                {
                    fence = Some((c, n, base));
                    true
                } else {
                    if let Some(w) = list_item(body, cols) {
                        item = Some(w);
                    }
                    false
                }
            }
        };
        after_blank = blank;
        if code {
            inline(&std::mem::take(&mut prose), &f, &mut out);
            out.push_str(line);
        } else {
            prose.push_str(line);
        }
    }
    inline(&prose, &f, &mut out);
    out
}

/// Apply `f` to `prose` outside its code spans, link destinations,
/// autolinks, bare URLs and link reference definitions.
fn inline(prose: &str, f: &impl Fn(&str, &mut String), out: &mut String) {
    let bytes = prose.as_bytes();
    let (mut start, mut i) = (0, 0);
    let keep = |from: usize, to: usize, start: &mut usize, out: &mut String| {
        f(&prose[*start..from], out);
        out.push_str(&prose[from..to]);
        *start = to;
    };
    while i < bytes.len() {
        let line_start = i == 0 || bytes[i - 1] == b'\n';
        let protected = if line_start {
            reference_definition(&prose[i..]).map(|(from, to)| (i + from, i + to))
        } else {
            None
        }
        .or_else(|| match bytes[i] {
            b'`' => code_span(bytes, i),
            b'<' => autolink(&prose[i..]).map(|n| (i, i + n)),
            b'(' if i > 0 && bytes[i - 1] == b']' => destination(bytes, i),
            b'h' | b'H' | b'w' | b'W'
                if i == 0 || !(bytes[i - 1] as char).is_ascii_alphanumeric() =>
            {
                bare_url(&prose[i..]).map(|n| (i, i + n))
            }
            _ => None,
        });
        match protected {
            Some((from, to)) => {
                keep(from, to, &mut start, out);
                i = to;
            }
            None if bytes[i] == b'`' => i += bytes[i..].iter().take_while(|b| **b == b'`').count(),
            None => i += prose[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    f(&prose[start..], out);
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
