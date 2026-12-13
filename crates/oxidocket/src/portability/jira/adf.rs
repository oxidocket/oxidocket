// SPDX-License-Identifier: MPL-2.0

//! A basic Atlassian Document Format (Jira Cloud REST API v3 bodies) to
//! Markdown converter: paragraphs, headings, emphasis, code, links, lists,
//! quotes, panels, rules, tables, mentions and emoji. Other nodes keep their
//! text and are reported, so nothing is dropped silently.

use std::collections::BTreeSet;

use serde_json::Value;

use super::wiki::Mentions;

/// Whether a JSON value is an ADF document.
pub fn is_adf(v: &Value) -> bool {
    v["type"] == "doc" && v["content"].is_array()
}

/// Convert an ADF document. Node types without a Markdown equivalent are
/// added to `unknown`.
pub fn to_markdown(doc: &Value, mentions: Mentions<'_>, unknown: &mut BTreeSet<String>) -> String {
    let mut c = Converter { mentions, unknown };
    c.blocks(doc, "").trim_end().to_owned()
}

struct Converter<'a, 'm> {
    mentions: Mentions<'m>,
    unknown: &'a mut BTreeSet<String>,
}

fn children(node: &Value) -> &[Value] {
    node["content"].as_array().map_or(&[], Vec::as_slice)
}

fn safe(href: &str) -> bool {
    let h = href.trim().to_ascii_lowercase();
    h.starts_with("http://")
        || h.starts_with("https://")
        || h.starts_with("mailto:")
        || h.starts_with('/')
}

impl Converter<'_, '_> {
    /// Block children separated by blank lines, each line prefixed.
    fn blocks(&mut self, node: &Value, prefix: &str) -> String {
        children(node)
            .iter()
            .map(|b| self.block(b, prefix))
            .filter(|b| !b.is_empty())
            .collect::<Vec<_>>()
            .join(&format!("\n{}\n", prefix.trim_end()))
    }

    fn prefixed(text: &str, prefix: &str) -> String {
        text.lines()
            .map(|l| format!("{prefix}{l}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn block(&mut self, node: &Value, prefix: &str) -> String {
        let text = match node["type"].as_str().unwrap_or_default() {
            "paragraph" => self.inlines(node),
            "heading" => {
                let level = node["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6);
                format!(
                    "{} {}",
                    "#".repeat(usize::try_from(level).unwrap_or(1)),
                    self.inlines(node)
                )
            }
            "rule" => "---".to_owned(),
            "codeBlock" => {
                let lang: String = node["attrs"]["language"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect();
                let body: String = children(node)
                    .iter()
                    .filter_map(|t| t["text"].as_str())
                    .collect();
                format!("```{lang}\n{body}\n```")
            }
            "blockquote" | "panel" => self.blocks(node, "> "),
            "bulletList" | "orderedList" => self.list(node),
            "table" => self.table(node),
            "mediaSingle" | "mediaGroup" => self.blocks(node, ""),
            "media" => {
                self.unknown.insert("attachments".into());
                super::wiki::attachment(node["attrs"]["alt"].as_str().unwrap_or_default())
            }
            other => {
                self.unknown.insert(other.to_owned());
                if children(node).iter().any(|c| c["type"] == "text") {
                    self.inlines(node)
                } else {
                    self.blocks(node, "")
                }
            }
        };
        if prefix.is_empty() {
            text
        } else {
            Self::prefixed(&text, prefix)
        }
    }

    fn list(&mut self, node: &Value) -> String {
        let ordered = node["type"] == "orderedList";
        children(node)
            .iter()
            .map(|item| {
                let body = self.blocks(item, "");
                let bullet = if ordered { "1. " } else { "- " };
                let indent = " ".repeat(bullet.len());
                body.lines()
                    .enumerate()
                    .map(|(i, l)| {
                        if i == 0 {
                            format!("{bullet}{l}")
                        } else if l.is_empty() {
                            String::new()
                        } else {
                            format!("{indent}{l}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn table(&mut self, node: &Value) -> String {
        let mut out = Vec::new();
        for (i, row) in children(node).iter().enumerate() {
            let cells: Vec<String> = children(row)
                .iter()
                .map(|cell| self.blocks(cell, "").replace('\n', " ").replace('|', "\\|"))
                .collect();
            out.push(format!("| {} |", cells.join(" | ")));
            if i == 0 {
                out.push(format!("|{}", " --- |".repeat(cells.len())));
            }
        }
        out.join("\n")
    }

    fn inlines(&mut self, node: &Value) -> String {
        children(node).iter().map(|n| self.inline(n)).collect()
    }

    fn inline(&mut self, node: &Value) -> String {
        match node["type"].as_str().unwrap_or_default() {
            "text" => {
                let mut text = node["text"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('<', "&lt;");
                for mark in node["marks"].as_array().map_or(&[][..], Vec::as_slice) {
                    text = match mark["type"].as_str().unwrap_or_default() {
                        "strong" => format!("**{text}**"),
                        "em" => format!("*{text}*"),
                        "strike" => format!("~~{text}~~"),
                        "code" => format!("`{text}`"),
                        "link" => match mark["attrs"]["href"].as_str() {
                            Some(href) if safe(href) => format!("[{text}]({href})"),
                            _ => text,
                        },
                        _ => text,
                    };
                }
                text
            }
            "hardBreak" => "  \n".to_owned(),
            "mention" => {
                let id = node["attrs"]["id"].as_str().unwrap_or_default();
                let fallback = node["attrs"]["text"]
                    .as_str()
                    .unwrap_or(id)
                    .trim_start_matches('@')
                    .to_owned();
                format!("@{}", (self.mentions)(id).unwrap_or(fallback))
            }
            "emoji" => node["attrs"]["text"]
                .as_str()
                .or(node["attrs"]["shortName"].as_str())
                .unwrap_or_default()
                .to_owned(),
            "inlineCard" => match node["attrs"]["url"].as_str() {
                Some(url) if safe(url) => format!("<{url}>"),
                _ => String::new(),
            },
            other => {
                self.unknown.insert(other.to_owned());
                self.inlines(node)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn converts_common_nodes_and_reports_the_rest() {
        let doc = json!({ "type": "doc", "version": 1, "content": [
            { "type": "heading", "attrs": { "level": 2 }, "content": [{ "type": "text", "text": "Goal" }] },
            { "type": "paragraph", "content": [
                { "type": "text", "text": "Use " },
                { "type": "text", "text": "tokens", "marks": [{ "type": "strong" }] },
                { "type": "text", "text": " via " },
                { "type": "text", "text": "docs", "marks": [{ "type": "link", "attrs": { "href": "https://ex.com" } }] },
                { "type": "text", "text": " not ", "marks": [] },
                { "type": "text", "text": "this", "marks": [{ "type": "link", "attrs": { "href": "javascript:x" } }] },
                { "type": "text", "text": " " },
                { "type": "mention", "attrs": { "id": "acc-1", "text": "@Bob" } }
            ]},
            { "type": "bulletList", "content": [
                { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "one" }] }] },
                { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "two" }] }] }
            ]},
            { "type": "codeBlock", "attrs": { "language": "sql" }, "content": [{ "type": "text", "text": "SELECT 1;" }] },
            { "type": "blockquote", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "quoted" }] }] },
            { "type": "rule" },
            { "type": "expand", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "hidden" }] }] }
        ]});
        assert!(is_adf(&doc));
        let mut unknown = BTreeSet::new();
        let md = to_markdown(
            &doc,
            &|id: &str| (id == "acc-1").then(|| "bob".to_owned()),
            &mut unknown,
        );
        assert_eq!(
            md,
            "## Goal\n\nUse **tokens** via [docs](https://ex.com) not this @bob\n\n- one\n- two\n\n```sql\nSELECT 1;\n```\n\n> quoted\n\n---\n\nhidden"
        );
        assert_eq!(unknown.into_iter().collect::<Vec<_>>(), ["expand"]);
    }
}
