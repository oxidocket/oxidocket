// SPDX-License-Identifier: MPL-2.0

//! A basic Jira wiki markup to Markdown converter: headings, emphasis,
//! monospace, code and noformat blocks, quotes and panels, lists, tables,
//! links, mentions, images, rules and escapes. Unknown macros pass through as
//! text. Links other than http(s), mailto and relative ones are dropped
//! (their text is kept) and raw HTML is escaped; the output is still stored
//! raw like any Markdown and rendered sanitized by clients.

/// Resolves a Jira user reference (account id or user name) to a username.
pub type Mentions<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Convert Jira wiki markup to Markdown.
pub fn to_markdown(input: &str, mentions: Mentions<'_>) -> String {
    let text = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = Out::default();
    // The closing tag of the open code/noformat block.
    let mut code: Option<&'static str> = None;
    for line in text.split('\n') {
        if let Some(close) = code {
            if let Some(pos) = line.find(close) {
                if !line[..pos].is_empty() {
                    out.raw(&line[..pos]);
                }
                out.raw("```");
                code = None;
                let rest = line[pos + close.len()..].trim();
                if !rest.is_empty() {
                    out.line(&block(rest, mentions));
                }
            } else {
                out.raw(line);
            }
            continue;
        }
        let trimmed = line.trim_start();
        if let Some((close, lang, rest)) = open_code(trimmed) {
            out.raw(&out.quoted(&format!("```{lang}")));
            if let Some(pos) = rest.find(close) {
                if !rest[..pos].is_empty() {
                    out.raw(&rest[..pos]);
                }
                out.raw("```");
            } else {
                if !rest.is_empty() {
                    out.raw(rest);
                }
                code = Some(close);
            }
            continue;
        }
        if trimmed.contains("{quote}") || trimmed.contains("{panel") {
            out.toggles(trimmed, mentions);
            continue;
        }
        out.line(&block(line, mentions));
    }
    if code.is_some() {
        out.raw("```");
    }
    out.lines.join("\n").trim().to_owned()
}

/// Output lines, with blank lines kept around quotes and rules so Markdown
/// does not merge them into the surrounding paragraphs.
#[derive(Default)]
struct Out {
    lines: Vec<String>,
    quote: bool,
    gap: bool,
}

impl Out {
    fn quoted(&self, line: &str) -> String {
        if self.quote {
            format!("> {line}")
        } else {
            line.to_owned()
        }
    }

    fn separate(&mut self) {
        if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
            self.lines.push(String::new());
        }
    }

    fn raw(&mut self, line: &str) {
        self.lines.push(line.to_owned());
    }

    fn line(&mut self, md: &str) {
        if md.trim().is_empty() && !self.quote {
            self.separate();
            self.gap = false;
            return;
        }
        let standalone = md == "---" || md.starts_with("> ");
        if self.gap || standalone {
            self.separate();
        }
        self.gap = standalone;
        let quoted = self.quoted(md);
        self.lines.push(quoted);
    }

    /// `{quote}` and `{panel}` toggle a quote; text between them keeps its side.
    fn toggles(&mut self, line: &str, mentions: Mentions<'_>) {
        let mut rest = line;
        loop {
            let next = [rest.find("{quote}"), rest.find("{panel")]
                .into_iter()
                .flatten()
                .min();
            let Some(at) = next else { break };
            let before = rest[..at].trim();
            if !before.is_empty() {
                let md = block(before, mentions);
                self.line(&md);
            }
            let tag_end = rest[at..].find('}').map_or(rest.len(), |e| at + e + 1);
            let tag = &rest[at..tag_end];
            self.separate();
            self.quote = !self.quote;
            self.gap = !self.quote;
            if self.quote
                && let Some(title) = tag.split(['|', ':']).find_map(|p| p.strip_prefix("title="))
            {
                let title = title.trim_end_matches('}');
                self.lines
                    .push(format!("> **{}**", inline(title, mentions)));
            }
            rest = &rest[tag_end..];
        }
        if !rest.trim().is_empty() {
            let md = block(rest.trim(), mentions);
            self.line(&md);
        }
    }
}

/// `{code}`, `{code:java}`, `{code:title=x|language=go}`, `{noformat}`:
/// returns (closing tag, language, text after the tag).
fn open_code(line: &str) -> Option<(&'static str, String, &str)> {
    let (close, tag) = if line.starts_with("{code") {
        ("{code}", "{code")
    } else if line.starts_with("{noformat") {
        ("{noformat}", "{noformat")
    } else {
        return None;
    };
    let end = line.find('}')?;
    let params = line[tag.len()..end].trim_start_matches(':');
    let lang = params
        .split('|')
        .find_map(|p| match p.split_once('=') {
            Some(("language", l)) => Some(l),
            Some(_) => None,
            None => Some(p),
        })
        .filter(|_| close == "{code}")
        .unwrap_or("")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    Some((close, lang, &line[end + 1..]))
}

/// Split table cells on `sep`, but not inside `[links]` or `{macros}`.
fn split_cells(s: &str, sep: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if depth == 0 && rest.starts_with(sep) {
            cells.push(std::mem::take(&mut current));
            rest = &rest[sep.len()..];
            continue;
        }
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => depth = (depth - 1).max(0),
            _ => {}
        }
        current.push(c);
        rest = &rest[c.len_utf8()..];
    }
    cells.push(current);
    cells
}

/// One line outside code blocks.
fn block(line: &str, mentions: Mentions<'_>) -> String {
    let trimmed = line.trim_start();
    let b = trimmed.as_bytes();
    if b.len() >= 3 && b[0] == b'h' && (b'1'..=b'6').contains(&b[1]) && b[2] == b'.' {
        let level = usize::from(b[1] - b'0');
        return format!(
            "{} {}",
            "#".repeat(level),
            inline(trimmed[3..].trim(), mentions)
        );
    }
    if let Some(rest) = trimmed.strip_prefix("bq.") {
        return format!("> {}", inline(rest.trim(), mentions));
    }
    if trimmed.trim_end() == "----" {
        return "---".to_owned();
    }
    let depth = trimmed
        .chars()
        .take_while(|c| matches!(c, '*' | '#' | '-'))
        .count();
    if depth > 0 && trimmed[depth..].starts_with(' ') {
        let bullet = if trimmed[..depth].ends_with('#') {
            "1."
        } else {
            "-"
        };
        return format!(
            "{}{bullet} {}",
            "   ".repeat(depth - 1),
            inline(trimmed[depth..].trim(), mentions)
        );
    }
    if let Some(rest) = trimmed.strip_prefix("||") {
        let cells: Vec<String> = split_cells(rest.trim_end().trim_end_matches("||"), "||")
            .iter()
            .map(|c| inline(c.trim(), mentions))
            .collect();
        return format!(
            "| {} |\n|{}",
            cells.join(" | "),
            " --- |".repeat(cells.len())
        );
    }
    if let Some(rest) = trimmed.strip_prefix('|') {
        let cells: Vec<String> = split_cells(rest.trim_end().trim_end_matches('|'), "|")
            .iter()
            .map(|c| inline(c.trim(), mentions))
            .collect();
        return format!("| {} |", cells.join(" | "));
    }
    inline(line, mentions)
}

/// Jira's emoticons (at the start of a word).
const EMOTICONS: &[(&str, &str)] = &[
    ("(/)", "✅"),
    ("(x)", "❌"),
    ("(!)", "⚠️"),
    ("(?)", "❓"),
    ("(i)", "ℹ️"),
    ("(y)", "👍"),
    ("(n)", "👎"),
    ("(on)", "💡"),
    ("(off)", "💡"),
    ("(*)", "⭐"),
    (":)", "🙂"),
    (":(", "🙁"),
    (";)", "😉"),
    (":D", "😀"),
    (":P", "😛"),
];

/// The text left where an attachment was (attachments are not imported).
pub fn attachment(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        "[attachment not imported]".to_owned()
    } else {
        format!(
            "[attachment not imported: {}]",
            name.replace(['[', ']'], "")
        )
    }
}

/// Markdown for an emphasis marker (empty: drop the marker, keep the text).
fn wrapper(marker: &str) -> Option<&'static str> {
    Some(match marker {
        "*" => "**",
        "_" | "??" => "*",
        "-" => "~~",
        "+" | "^" | "~" => "",
        _ => return None,
    })
}

fn find_from(chars: &[char], from: usize, pat: &str) -> Option<usize> {
    let pat: Vec<char> = pat.chars().collect();
    (from..chars.len()).find(|&i| chars[i..].starts_with(&pat))
}

fn collect(chars: &[char], from: usize, to: usize) -> String {
    chars[from..to].iter().collect()
}

/// Only web, mail and relative links survive (no `javascript:` and friends).
fn safe_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let scheme_end = lower.find(':');
    let path_start = lower.find(['/', '?', '#']).unwrap_or(lower.len());
    match scheme_end {
        Some(i) if i < path_start => {
            lower.starts_with("http://")
                || lower.starts_with("https://")
                || lower.starts_with("mailto:")
        }
        _ => !lower.contains(['<', '>', ' ', '"']),
    }
}

/// Markup that starts at `chars[at]`: its Markdown and the index after it.
fn token(chars: &[char], at: usize, mentions: Mentions<'_>) -> Option<(String, usize)> {
    let rest = &chars[at..];
    if at == 0 || chars[at - 1].is_whitespace() {
        for (code, emoji) in EMOTICONS {
            let code: Vec<char> = code.chars().collect();
            let ends = rest
                .get(code.len())
                .is_none_or(|c| c.is_whitespace() || c.is_ascii_punctuation());
            if rest.starts_with(&code) && ends {
                return Some(((*emoji).to_owned(), at + code.len()));
            }
        }
    }
    if rest.starts_with(&['\\', '\\']) {
        return Some(("  \n".to_owned(), at + 2));
    }
    if rest[0] == '\\' && rest.get(1).is_some_and(char::is_ascii_punctuation) {
        // An escaped markup character stays literal (and escaped in Markdown).
        return Some((format!("\\{}", rest[1]), at + 2));
    }
    if rest[0] == '<' {
        return Some(("&lt;".to_owned(), at + 1));
    }
    if rest.starts_with(&['{', '{']) {
        let end = find_from(chars, at + 2, "}}")?;
        return Some((format!("`{}`", collect(chars, at + 2, end)), end + 2));
    }
    if rest.starts_with(&['{', 'c', 'o', 'l', 'o', 'r']) {
        let end = find_from(chars, at, "}")?;
        return Some((String::new(), end + 1));
    }
    if rest[0] == '[' {
        let end = find_from(chars, at + 1, "]")?;
        let inner = collect(chars, at + 1, end);
        let md = if let Some(user) = inner.strip_prefix('~') {
            let id = user.trim_start_matches("accountid:");
            format!("@{}", mentions(id).unwrap_or_else(|| id.to_owned()))
        } else if let Some((label, url)) = inner.rsplit_once('|') {
            if safe_url(url) {
                format!("[{}]({})", inline(label, mentions), url.trim())
            } else {
                inline(label, mentions)
            }
        } else if inner.contains("://") || inner.starts_with("mailto:") {
            if safe_url(&inner) {
                format!("<{}>", inner.trim())
            } else {
                String::new()
            }
        } else {
            format!("\\[{}\\]", inline(&inner, mentions))
        };
        return Some((md, end + 1));
    }
    if rest[0] == '!' {
        let end = find_from(chars, at + 1, "!")?;
        let inner = collect(chars, at + 1, end);
        if inner.is_empty() || inner.contains(char::is_whitespace) {
            return None;
        }
        let name = inner.split('|').next().unwrap_or_default();
        let web = name.starts_with("https://") || name.starts_with("http://");
        if !web {
            // A Jira attachment: attachments are not imported.
            return Some((attachment(name), end + 1));
        }
        return Some((format!("![image]({name})"), end + 1));
    }
    emphasis(chars, at, mentions)
}

/// `*bold*`, `_italic_`, `-strike-`, ... starting at a word boundary.
fn emphasis(chars: &[char], at: usize, mentions: Mentions<'_>) -> Option<(String, usize)> {
    let marker: Vec<char> = if chars[at..].starts_with(&['?', '?']) {
        vec!['?', '?']
    } else {
        vec![chars[at]]
    };
    let wrap = wrapper(&marker.iter().collect::<String>())?;
    let (len, width) = (chars.len(), marker.len());
    let boundary_before = at == 0 || !chars[at - 1].is_alphanumeric();
    let opens = at + width < len && !chars[at + width].is_whitespace();
    if !(boundary_before && opens) {
        return None;
    }
    let close = (at + width + 1..=len.saturating_sub(width)).find(|&j| {
        chars[j..].starts_with(&marker)
            && !chars[j - 1].is_whitespace()
            && chars[j - 1] != '\\'
            && (j + width == len || !chars[j + width].is_alphanumeric())
    })?;
    let inner = inline(&collect(chars, at + width, close), mentions);
    Some((format!("{wrap}{inner}{wrap}"), close + width))
}

/// Inline markup within one line.
fn inline(s: &str, mentions: Mentions<'_>) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while at < chars.len() {
        if let Some((md, next)) = token(&chars, at, mentions) {
            out.push_str(&md);
            at = next;
        } else {
            out.push(chars[at]);
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    fn md(s: &str) -> String {
        super::to_markdown(s, &|id: &str| (id == "5b10").then(|| "bob".to_owned()))
    }

    #[test]
    fn headings_emphasis_and_monospace() {
        assert_eq!(md("h1. Title"), "# Title");
        assert_eq!(md("h3. Sub *bold*"), "### Sub **bold**");
        assert_eq!(
            md("a *bold* and _it_ and -gone- and {{code()}}"),
            "a **bold** and *it* and ~~gone~~ and `code()`"
        );
        assert_eq!(md("+under+ ^sup^ ??cite??"), "under sup *cite*");
        assert_eq!(
            md("well-known x-y-z 2*3*4 a - b"),
            "well-known x-y-z 2*3*4 a - b"
        );
        assert_eq!(md("{color:red}alert{color}"), "alert");
        assert_eq!(md("literal \\*stars\\* here"), "literal \\*stars\\* here");
    }

    #[test]
    fn links_mentions_images_and_unsafe_content() {
        assert_eq!(
            md("see [the docs|https://ex.com/a]"),
            "see [the docs](https://ex.com/a)"
        );
        assert_eq!(md("[https://ex.com]"), "<https://ex.com>");
        assert_eq!(
            md("ping [~accountid:5b10] and [~jdoe]"),
            "ping @bob and @jdoe"
        );
        assert_eq!(
            md("!shot.png|thumbnail!"),
            "[attachment not imported: shot.png]"
        );
        assert_eq!(
            md("!https://ex.com/a.png!"),
            "![image](https://ex.com/a.png)"
        );
        assert_eq!(
            md("done (/) failed (x) f(x) :) ok"),
            "done ✅ failed ❌ f(x) 🙂 ok"
        );
        assert_eq!(md("wow! nice!"), "wow! nice!");
        assert_eq!(md("[click|javascript:alert(1)]"), "click");
        assert_eq!(md("[JavaScript:alert(1)]"), "\\[JavaScript:alert(1)\\]");
        assert_eq!(
            md("<script>alert(1)</script>"),
            "&lt;script>alert(1)&lt;/script>"
        );
        assert_eq!(md("[relative|/issues/OXI-1]"), "[relative](/issues/OXI-1)");
    }

    #[test]
    fn blocks() {
        assert_eq!(
            md("{code:java}\nint x = 1;\n*not bold*\n{code}"),
            "```java\nint x = 1;\n*not bold*\n```"
        );
        assert_eq!(md("{noformat}raw *x*{noformat}"), "```\nraw *x*\n```");
        assert_eq!(
            md("{code:title=A.go|language=go}\nx\n{code}"),
            "```go\nx\n```"
        );
        assert_eq!(
            md("before\n{quote}\nwise words\n{quote}\nafter"),
            "before\n\n> wise words\n\nafter"
        );
        assert_eq!(md("text\nbq. quoted\nmore"), "text\n\n> quoted\n\nmore");
        assert_eq!(
            md("{panel:title=Note|borderStyle=dashed}\nCareful\n{panel}"),
            "> **Note**\n> Careful"
        );
        assert_eq!(
            md("* one\n** two\n# first\n## second"),
            "- one\n   - two\n1. first\n   1. second"
        );
        assert_eq!(
            md("||A||B||\n|1|*2*|"),
            "| A | B |\n| --- | --- |\n| 1 | **2** |"
        );
        assert_eq!(
            md("|[a link|https://x.io]|b|"),
            "| [a link](https://x.io) | b |"
        );
        assert_eq!(md("para\n----\nnext"), "para\n\n---\n\nnext");
        assert_eq!(md("line\\\\next"), "line  \nnext");
        assert_eq!(md("{code}\nunterminated"), "```\nunterminated\n```");
    }
}
