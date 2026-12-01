//! A basic Jira wiki markup to Markdown converter: headings, emphasis,
//! monospace, code and noformat blocks, quotes, lists, tables, links,
//! mentions, images and rules. Unknown macros pass through as text. The
//! output is stored raw like any Markdown and rendered sanitized by clients.

/// Convert Jira wiki markup to Markdown.
pub fn to_markdown(input: &str) -> String {
    let text = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = Vec::new();
    // The closing tag of the open code/noformat block.
    let mut code: Option<&'static str> = None;
    let mut quote = false;
    for line in text.split('\n') {
        if let Some(close) = code {
            if let Some(pos) = line.find(close) {
                if !line[..pos].is_empty() {
                    out.push(line[..pos].to_owned());
                }
                out.push("```".to_owned());
                code = None;
                let rest = line[pos + close.len()..].trim();
                if !rest.is_empty() {
                    out.push(prefix(quote, &block(rest)));
                }
            } else {
                out.push(line.to_owned());
            }
            continue;
        }
        let trimmed = line.trim_start();
        if let Some((close, lang, rest)) = open_code(trimmed) {
            out.push(prefix(quote, &format!("```{lang}")));
            if let Some(pos) = rest.find(close) {
                if !rest[..pos].is_empty() {
                    out.push(rest[..pos].to_owned());
                }
                out.push("```".to_owned());
            } else {
                if !rest.is_empty() {
                    out.push(rest.to_owned());
                }
                code = Some(close);
            }
            continue;
        }
        if line.contains("{quote}") {
            // Each {quote} toggles; text between them keeps its side.
            for (i, part) in line.split("{quote}").enumerate() {
                if i > 0 {
                    quote = !quote;
                }
                if !part.trim().is_empty() {
                    out.push(prefix(quote, &block(part.trim())));
                }
            }
            continue;
        }
        out.push(prefix(quote, &block(line)));
    }
    if code.is_some() {
        out.push("```".to_owned());
    }
    out.join("\n").trim_end().to_owned()
}

fn prefix(quote: bool, line: &str) -> String {
    if quote {
        format!("> {line}")
    } else {
        line.to_owned()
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

/// One line outside code blocks.
fn block(line: &str) -> String {
    let trimmed = line.trim_start();
    let b = trimmed.as_bytes();
    if b.len() >= 3 && b[0] == b'h' && (b'1'..=b'6').contains(&b[1]) && b[2] == b'.' {
        let level = usize::from(b[1] - b'0');
        return format!("{} {}", "#".repeat(level), inline(trimmed[3..].trim()));
    }
    if let Some(rest) = trimmed.strip_prefix("bq.") {
        return format!("> {}", inline(rest.trim()));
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
            inline(trimmed[depth..].trim())
        );
    }
    if let Some(rest) = trimmed.strip_prefix("||") {
        let cells: Vec<String> = rest
            .trim_end()
            .trim_end_matches("||")
            .split("||")
            .map(|c| inline(c.trim()))
            .collect();
        return format!(
            "| {} |\n|{}",
            cells.join(" | "),
            " --- |".repeat(cells.len())
        );
    }
    if let Some(rest) = trimmed.strip_prefix('|') {
        let cells: Vec<String> = rest
            .trim_end()
            .trim_end_matches('|')
            .split('|')
            .map(|c| inline(c.trim()))
            .collect();
        return format!("| {} |", cells.join(" | "));
    }
    inline(line)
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

/// Markup that starts at `chars[at]`: its Markdown and the index after it.
fn token(chars: &[char], at: usize) -> Option<(String, usize)> {
    let rest = &chars[at..];
    if rest.starts_with(&['{', '{']) {
        let end = find_from(chars, at + 2, "}}")?;
        return Some((format!("`{}`", collect(chars, at + 2, end)), end + 2));
    }
    if rest.starts_with(&['{', 'c', 'o', 'l', 'o', 'r']) {
        let end = find_from(chars, at, "}")?;
        return Some((String::new(), end + 1));
    }
    if rest.starts_with(&['\\', '\\']) {
        return Some(("  \n".to_owned(), at + 2));
    }
    if rest[0] == '[' {
        let end = find_from(chars, at + 1, "]")?;
        let inner = collect(chars, at + 1, end);
        let md = if let Some(user) = inner.strip_prefix('~') {
            format!("@{}", user.trim_start_matches("accountid:"))
        } else if let Some((label, url)) = inner.rsplit_once('|') {
            format!("[{}]({})", inline(label), url.trim())
        } else if inner.contains("://") || inner.starts_with("mailto:") {
            format!("<{}>", inner.trim())
        } else {
            format!("[{inner}]")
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
        return Some((format!("![{name}]({name})"), end + 1));
    }
    emphasis(chars, at)
}

/// `*bold*`, `_italic_`, `-strike-`, ... starting at a word boundary.
fn emphasis(chars: &[char], at: usize) -> Option<(String, usize)> {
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
            && (j + width == len || !chars[j + width].is_alphanumeric())
    })?;
    let inner = inline(&collect(chars, at + width, close));
    Some((format!("{wrap}{inner}{wrap}"), close + width))
}

/// Inline markup within one line.
fn inline(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while at < chars.len() {
        if let Some((md, next)) = token(&chars, at) {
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
    use super::to_markdown as md;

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
    }

    #[test]
    fn links_mentions_and_images() {
        assert_eq!(
            md("see [the docs|https://ex.com/a]"),
            "see [the docs](https://ex.com/a)"
        );
        assert_eq!(md("[https://ex.com]"), "<https://ex.com>");
        assert_eq!(
            md("ping [~jdoe] and [~accountid:5b10]"),
            "ping @jdoe and @5b10"
        );
        assert_eq!(md("!shot.png|thumbnail!"), "![shot.png](shot.png)");
        assert_eq!(md("wow! nice!"), "wow! nice!");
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
            md("{quote}\nwise words\n{quote}\nafter"),
            "> wise words\nafter"
        );
        assert_eq!(md("bq. quoted"), "> quoted");
        assert_eq!(
            md("* one\n** two\n# first\n## second"),
            "- one\n   - two\n1. first\n   1. second"
        );
        assert_eq!(
            md("||A||B||\n|1|*2*|"),
            "| A | B |\n| --- | --- |\n| 1 | **2** |"
        );
        assert_eq!(md("----"), "---");
        assert_eq!(md("line\\\\next"), "line  \nnext");
        assert_eq!(md("{code}\nunterminated"), "```\nunterminated\n```");
    }
}
