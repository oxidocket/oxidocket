//! Rewriting references inside imported Markdown: `@username` mentions of
//! renamed people and `KEY-12` issue keys of projects imported under a new
//! key. Code is left alone, as the web UI renders it (GFM): fenced and
//! indented code blocks and inline code spans are never rewritten.

/// `@old` -> `@new` for each pair, whole usernames only, outside code. A
/// `.` that ends a sentence (`ask @bob.`) does not belong to the name.
pub fn rewrite_mentions(text: &str, pairs: &[(String, String)]) -> String {
    if pairs.is_empty() || !text.contains('@') {
        return text.to_owned();
    }
    outside_code(text, |prose| {
        pairs.iter().fold(prose.to_owned(), |t, (old, new)| {
            replace_word(&t, old, new, "@", username_char, true)
        })
    })
}

/// `OLD-12` -> `NEW-12` for each renamed project key, outside code. Only
/// whole issue keys count: `XOLD-1`, `OLD-` and `OLD-1a` stay as written.
pub fn rekey_references(text: &str, renamed: &[(String, String)]) -> String {
    if renamed.is_empty() {
        return text.to_owned();
    }
    outside_code(text, |prose| {
        renamed.iter().fold(prose.to_owned(), |t, (old, new)| {
            rekey_issue_keys(&t, old, new)
        })
    })
}

/// Replace `prefix` + `old` with `prefix` + `new` where `old` stands as a
/// whole word, `word` deciding which characters belong to words. With
/// `sentence_dot`, a `.` that is followed by a non-word character ends a
/// word (a mention at the end of a sentence).
fn replace_word(
    text: &str,
    old: &str,
    new: &str,
    prefix: &str,
    word: fn(char) -> bool,
    sentence_dot: bool,
) -> String {
    let needle = format!("{prefix}{old}");
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(&needle) {
        let before_ok = rest[..at].chars().next_back().is_none_or(|c| !word(c));
        let after = &rest[at + needle.len()..];
        let after_ok = after
            .chars()
            .next()
            .is_none_or(|c| !word(c) || sentence_dot && c == '.' && !after[1..].starts_with(word));
        result.push_str(&rest[..at]);
        result.push_str(prefix);
        result.push_str(if before_ok && after_ok { new } else { old });
        rest = after;
    }
    result.push_str(rest);
    result
}

fn username_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn rekey_issue_keys(text: &str, old: &str, new: &str) -> String {
    let needle = format!("{old}-");
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(&needle) {
        let after = &rest[at + needle.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let whole = rest[..at].chars().next_back().is_none_or(|c| !key_char(c))
            && digits > 0
            && after[digits..].chars().next().is_none_or(|c| !key_char(c));
        result.push_str(&rest[..at]);
        result.push_str(if whole { new } else { old });
        result.push('-');
        rest = after;
    }
    result.push_str(rest);
    result
}

/// Apply `f` to the prose of a Markdown text, keeping code as written:
/// fenced blocks (```` ``` ```` or `~~~`, up to three spaces of indent),
/// indented blocks (four spaces or a tab after a blank line) and inline
/// code spans (a run of backticks up to the next run of the same length).
fn outside_code(text: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prose = String::new();
    let mut fence: Option<(char, usize)> = None;
    let mut after_blank = true;
    let mut indented = false;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let lead = body.len() - body.trim_start_matches(' ').len();
        let marker = |c: char| {
            let run = body[lead..].chars().take_while(|x| *x == c).count();
            (lead <= 3 && run >= 3).then_some(run)
        };
        let code = if let Some((c, n)) = fence {
            if marker(c).is_some_and(|run| run >= n)
                && body[lead..].trim_matches(c).trim().is_empty()
            {
                fence = None;
            }
            true
        } else if let Some((c, n)) = ['`', '~']
            .into_iter()
            .find_map(|c| marker(c).map(|n| (c, n)))
        {
            fence = Some((c, n));
            true
        } else {
            let blank = body.trim().is_empty();
            indented = !blank
                && (body.starts_with("    ") || body.starts_with('\t'))
                && (after_blank || indented);
            indented
        };
        after_blank = body.trim().is_empty();
        if code {
            out.push_str(&inline(&std::mem::take(&mut prose), &f));
            out.push_str(line);
        } else {
            prose.push_str(line);
        }
    }
    out.push_str(&inline(&prose, &f));
    out
}

/// Apply `f` outside the inline code spans of `prose`.
fn inline(prose: &str, f: &impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(prose.len());
    let (mut start, mut i) = (0, 0);
    let bytes = prose.as_bytes();
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
        let close = find_run(&bytes[i + run..], run).map(|at| i + run + at);
        match close {
            Some(close) => {
                out.push_str(&f(&prose[start..i]));
                out.push_str(&prose[i..close + run]);
                i = close + run;
                start = i;
            }
            None => i += run,
        }
    }
    out.push_str(&f(&prose[start..]));
    out
}

/// The offset of the next run of exactly `n` backticks.
fn find_run(bytes: &[u8], n: usize) -> Option<usize> {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
            if run == n {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(a: &str, b: &str) -> [(String, String); 1] {
        [(a.to_owned(), b.to_owned())]
    }

    #[test]
    fn words_are_replaced_whole_only() {
        let bob = pairs("bob", "bobby");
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
    fn code_is_left_as_written() {
        let bob = pairs("bob", "bob-imported");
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
    fn issue_keys_follow_a_new_project_key() {
        let oxi = pairs("OXI", "NEW");
        assert_eq!(
            rekey_references(
                "OXI-1, (OXI-22). XOXI-3 OXI-4a OXI- OXI `OXI-5` OXI_1 OXI-6",
                &oxi
            ),
            "NEW-1, (NEW-22). XOXI-3 OXI-4a OXI- OXI `OXI-5` OXI_1 NEW-6"
        );
        assert_eq!(rekey_references("ünï OXI-7", &oxi), "ünï NEW-7");
    }
}
