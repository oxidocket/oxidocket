// SPDX-License-Identifier: MPL-2.0

//! Raw HTML in Markdown. The reading view shows it letter by letter, so there
//! is no code in it, no link and no emphasis. As `marked` finds it.

use super::look::Look;

/// What is in the last line of the HTML. Without any it ends before a blank
/// line.
pub(super) type Ends = &'static [&'static str];

/// The tags that are blocks: they also end a paragraph.
const TAGS: &str = "address article aside base basefont blockquote body caption center col colgroup dd details dialog dir div dl dt fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu menuitem meta nav noframes ol optgroup option p param search section summary table tbody td tfoot th thead title tr track ul";

/// Whether `body` starts raw HTML, and what ends that. A tag
/// that is no block needs a line of its own, not in a paragraph.
pub(super) fn start(body: &str, new: bool) -> Option<Ends> {
    let rest = body.strip_prefix('<')?;
    if rest.starts_with("!--") {
        return Some(&["-->"]);
    }
    if rest.starts_with('?') {
        return Some(&["?>"]);
    }
    if rest.starts_with("![CDATA[") {
        return Some(&["]]>"]);
    }
    let name = |s: &str| s.run(|c: char| c.is_ascii_alphanumeric() || c == '-');
    if let Some(rest) = rest.strip_prefix('!') {
        return (name(rest.first(1)) > 0
            && !rest.starts_with(|c: char| c.is_ascii_digit() || c == '-'))
        .then_some(&[">"]);
    }
    let close = rest.strip_prefix('/');
    let tag = close.unwrap_or(rest);
    if !tag.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let after = &tag[name(tag)..];
    let tag = tag[..name(tag)].to_ascii_lowercase();
    let ended = after.is_empty() || after.starts_with([' ', '\t', '\n', '>']);
    if matches!(&*tag, "script" | "pre" | "style" | "textarea") {
        let ends = &["</script>", "</pre>", "</style>", "</textarea>"][..];
        return (close.is_none() && ended).then_some(ends);
    }
    if TAGS.split(' ').any(|block| block == tag) && (ended || after.starts_with("/>")) {
        return Some(&[]);
    }
    let rest = if close.is_some() {
        after.skip([' ', '\t']).strip_prefix('>')
    } else {
        after_attributes(after)
    };
    (new && rest.is_some_and(Look::blank)).then_some(&[])
}

/// What follows the end of a tag, after its `attributes`.
fn after_attributes(attributes: &str) -> Option<&str> {
    let space = |s: &str| s.run([' ', '\t']);
    let mut rest = attributes;
    loop {
        let next = &rest[space(rest)..];
        if let Some(end) = next.strip_prefix("/>").or_else(|| next.strip_prefix('>')) {
            return Some(end);
        }
        if next.len() == rest.len()
            || !next.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, ':' | '_'))
        {
            return None;
        }
        rest = next.skip(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'));
        let Some(value) = rest[space(rest)..].strip_prefix('=') else {
            continue;
        };
        let value = &value[space(value)..];
        rest = if let Some(quote @ ('"' | '\'')) = value.chars().next() {
            &value[1..][value[1..].to(quote)? + 1..]
        } else {
            let end = value.run(|c: char| {
                !(c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '<' | '>' | '`'))
            });
            (end > 0).then(|| &value[end..])?
        };
    }
}
