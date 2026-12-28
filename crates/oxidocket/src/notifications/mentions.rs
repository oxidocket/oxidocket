// SPDX-License-Identifier: MPL-2.0

//! `@username` mentions in Markdown. Mentions stay plain text in the stored
//! Markdown (portable); this finds them. Code, link targets and URLs are
//! skipped, as are e-mail addresses (`a@b.c`) and escaped `\@`. So is what no
//! reader of the text sees as part of it: the description of an image, and the
//! label of a link definition.

use std::collections::BTreeSet;

use crate::portability::{
    references::{Reference, Spot, references},
    text::Markdown,
};

/// Lowercased usernames mentioned in `markdown`, deduplicated and sorted.
pub fn usernames(markdown: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    references(&Markdown::read(markdown), |what, spot, _| {
        if let (Reference::Mention(name), Spot::Text) = (what, spot) {
            out.insert(name.to_ascii_lowercase());
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::usernames;
    use crate::portability::examples;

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
    fn finds_whom_the_reading_view_shows() {
        examples::compare(
            |example| example.mentions.clone(),
            |example| (usernames(&example.markdown).iter().map(|n| format!("@{n}"))).collect(),
        );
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
