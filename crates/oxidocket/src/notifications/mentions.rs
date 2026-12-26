// SPDX-License-Identifier: MPL-2.0

//! `@username` mentions in Markdown. Mentions stay plain text in the stored
//! Markdown (portable); this finds them. Code, link targets and URLs are
//! skipped, as are e-mail addresses (`a@b.c`) and escaped `\@`. So is what no
//! reader of the text sees as part of it: the description of an image, and the
//! label of a link definition.

use std::collections::BTreeSet;

use crate::portability::text::{Block, Piece, blocks, inline};

/// Lowercased usernames mentioned in `markdown`, deduplicated and sorted.
pub fn usernames(markdown: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    blocks(markdown, |block| match block {
        Block::Code(_) | Block::Marks(_) => {}
        Block::Prose(prose) | Block::Fence(prose) => inline(prose, |piece| {
            if let Piece::Prose(text) = piece {
                scan(text, &mut out);
            }
        }),
    });
    out
}

fn scan(text: &str, out: &mut BTreeSet<String>) {
    let mut before = None;
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let prev = rest[..at].chars().next_back().or(before);
        let boundary = prev.is_none_or(|p| {
            !(p.is_alphanumeric() || matches!(p, '_' | '.' | '-' | '@' | '\\' | '/'))
        });
        let tail = &rest[at + 1..];
        let run = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
            .unwrap_or(tail.len());
        // A trailing '.', '-' or '_' is punctuation ("thanks @ana.").
        let name = tail[..run].trim_end_matches(['.', '-', '_']);
        if boundary && name.len() >= 2 && name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            out.insert(name.to_ascii_lowercase());
        }
        before = tail[..run].chars().next_back().or(Some('@'));
        rest = &tail[run..];
    }
}

#[cfg(test)]
mod tests {
    use super::usernames;

    fn names(md: &str) -> Vec<String> {
        usernames(md).into_iter().collect()
    }

    /// The vectors the UI parser tests too (ui/src/lib/mentions.test.js).
    #[test]
    fn shared_vectors() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/mentions.json")).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let md = case["markdown"].as_str().unwrap();
            let want: Vec<String> = serde_json::from_value(case["mentions"].clone()).unwrap();
            assert_eq!(names(md), want, "{md:?}");
        }
    }

    #[test]
    fn finds_mentions() {
        assert_eq!(
            names("hi @Ana and @bob.smith, see @ana"),
            ["ana", "bob.smith"]
        );
        assert_eq!(names("@carol: thanks @dave."), ["carol", "dave"]);
        assert_eq!(names("(@erin) [@frank](x)"), ["erin", "frank"]);
    }

    #[test]
    fn ignores_what_is_not_part_of_the_text() {
        let nobody = Vec::<String>::new();
        assert_eq!(names("![by @ana](/a.png)"), nobody);
        assert_eq!(names("![by `x` @ana [@bob](/b)](/a.png)"), nobody);
        assert_eq!(names("![a ![@ana](/b) @bob](/a.png)"), nobody);
        assert_eq!(names("[![@ana](/a.png) @bob](/b)"), ["bob"]);
        assert_eq!(names("![x](/a.png) @ana ![@bob](/b.png)"), ["ana"]);
        assert_eq!(names("[@ana]: /a\n[see @bob]: /b\n@carol"), ["carol"]);
        // These are shown as text.
        assert_eq!(names("![@ana]"), ["ana"]);
        assert_eq!(names("![@ana] (/a.png)"), ["ana"]);
        assert_eq!(names("\\![@ana](/a.png)"), ["ana"]);
        assert_eq!(names("[@ana][r]\n\n[r]: /a"), ["ana"]);
    }

    #[test]
    fn ignores_code_emails_and_escapes() {
        assert_eq!(
            names("mail ana@example.com or \\@bob"),
            Vec::<String>::new()
        );
        assert_eq!(names("run `@ana` or ``a `@b` c``"), Vec::<String>::new());
        assert_eq!(names("```\n@ana\n```\n@bob"), ["bob"]);
        assert_eq!(names("~~~rust\n@ana\n~~~"), Vec::<String>::new());
        assert_eq!(names("    @indented\n@x"), Vec::<String>::new());
        assert_eq!(names("@a @-no"), Vec::<String>::new());
    }
}
