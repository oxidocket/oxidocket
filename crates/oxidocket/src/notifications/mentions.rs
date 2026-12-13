// SPDX-License-Identifier: MPL-2.0

//! `@username` mentions in Markdown. Mentions stay plain text in the stored
//! Markdown (portable); this finds them. Code spans and fenced code blocks
//! are skipped, as are e-mail addresses (`a@b.c`) and escaped `\@`.

use std::collections::BTreeSet;

/// Lowercased usernames mentioned in `markdown`, deduplicated and sorted.
pub fn usernames(markdown: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut fence: Option<&str> = None;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(f) = fence {
            if trimmed.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        if line.starts_with("    ") || line.starts_with('\t') {
            continue; // indented code block
        }
        scan_line(line, &mut out);
    }
    out
}

fn scan_line(line: &str, out: &mut BTreeSet<String>) {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut in_code = 0usize; // length of the backtick run that opened a code span
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            let run = chars[i..].iter().take_while(|c| **c == '`').count();
            if in_code == 0 {
                in_code = run;
            } else if run == in_code {
                in_code = 0;
            }
            i += run;
            continue;
        }
        if in_code == 0 && c == '@' {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let boundary = prev.is_none_or(|p| {
                !(p.is_alphanumeric() || matches!(p, '_' | '.' | '-' | '@' | '\\' | '/'))
            });
            let name: String = chars[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .collect();
            // A trailing '.', '-' or '_' is punctuation ("thanks @ana.").
            let name = name.trim_end_matches(['.', '-', '_']);
            if boundary && name.len() >= 2 && name.starts_with(|c: char| c.is_ascii_alphanumeric())
            {
                out.insert(name.to_ascii_lowercase());
            }
            i += 1 + name.len();
            continue;
        }
        i += 1;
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
