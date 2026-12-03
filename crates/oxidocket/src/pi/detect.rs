//! Finding personal information in free text: one registry of detectors.
//!
//! A detector scans text and reports byte ranges. Scanning is linear in the
//! length of the text (no backtracking engine): each candidate is expanded
//! from its anchor over a bounded number of characters, so a megabyte of
//! hostile input costs a megabyte of work. Today there is one kind, `email`;
//! a phone number or IBAN detector is one more entry in [`DETECTORS`] (the
//! stored rows carry the kind, so nothing in the schema changes).

use std::ops::Range;

use crate::crypto::SecretKey;

/// What one detector knows about its kind of value.
pub struct Detector {
    /// Stored in `pi_values.kind`.
    pub kind: &'static str,
    /// Domain separation of the blind index (a MAC context).
    pub bidx_context: &'static str,
    /// What [`redact`] writes in place of a value.
    pub redacted: &'static str,
    /// Byte ranges of the values in the text, ascending and disjoint.
    pub find: fn(&str) -> Vec<Range<usize>>,
    /// The one spelling under which two spellings of a value are the same
    /// value (searching, erasing).
    pub normalise: fn(&str) -> String,
}

/// Every kind of personal information that is tokenised.
pub const DETECTORS: &[Detector] = &[EMAIL];

const EMAIL: Detector = Detector {
    kind: "email",
    bidx_context: "pi.email.bidx.v1",
    redacted: "[email]",
    find: find_emails,
    normalise: crate::users::email::normalize,
};

/// The detector of a stored kind.
pub fn detector(kind: &str) -> Option<&'static Detector> {
    DETECTORS.iter().find(|d| d.kind == kind)
}

/// A value found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub kind: &'static str,
    pub range: Range<usize>,
}

/// Every value of every kind in `text`, in order. Where two kinds overlap
/// the earlier (then the first registered) wins.
pub fn find_all(text: &str) -> Vec<Found> {
    let mut all: Vec<Found> = DETECTORS
        .iter()
        .flat_map(|d| {
            (d.find)(text).into_iter().map(|range| Found {
                kind: d.kind,
                range,
            })
        })
        .collect();
    all.sort_by_key(|f| (f.range.start, std::cmp::Reverse(f.range.end)));
    let mut end = 0;
    all.retain(|f| {
        let keep = f.range.start >= end;
        if keep {
            end = f.range.end;
        }
        keep
    });
    all
}

/// The blind index of `value` of `kind`: what search and erasure look up.
pub fn blind_index(key: &SecretKey, kind: &str, value: &str) -> Option<[u8; 32]> {
    let d = detector(kind)?;
    Some(key.mac(d.bidx_context, (d.normalise)(value).as_bytes()))
}

/// `text` with every value replaced by its kind's placeholder (`[email]`),
/// for diagnostics that must never carry personal data and need nothing
/// recovered (job errors, audit copies).
pub fn redact(text: &str) -> String {
    let found = find_all(text);
    if found.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for f in found {
        out.push_str(&text[at..f.range.start]);
        out.push_str(detector(f.kind).map_or("[removed]", |d| d.redacted));
        at = f.range.end;
    }
    out.push_str(&text[at..]);
    out
}

// ------------------------------------------------------------------- email

const MAX_LOCAL: usize = 64;
const MAX_DOMAIN: usize = 253;
const MAX_LABEL: usize = 63;

fn is_local_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-' | '\'')
}

fn is_domain_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '.'
}

/// Email addresses: `local@domain.tld`, anchored at each `@`.
///
/// * The local part is the run of letters, digits and ``._%+-'`` just before
///   the `@` (at most 64 characters, starting and ending with a letter,
///   digit or `_`); the domain is the run of letters, digits, `-` and `.`
///   just after (at most 253 characters), each label 1-63 characters without
///   a leading or trailing `-`.
/// * At least two labels, and the last is alphabetic with two or more
///   characters (or punycode, `xn--`): `user@host`, `pkg@1.0.2` and
///   `pkg@1.0.0-beta` are not addresses. Unicode letters are fine, in the
///   local part and in internationalised domains.
/// * A trailing `.` or `-` is punctuation, not part of the address.
/// * Not detected: obfuscated forms (`ada at example dot com`), full-width
///   `@`, addresses in quoted-printable or other encodings.
fn find_emails(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut taken = 0;
    for (at, _) in text.match_indices('@') {
        if at < taken {
            continue;
        }
        let Some(start) = local_start(text, at, taken) else {
            continue;
        };
        let Some(end) = domain_end(text, at + 1) else {
            continue;
        };
        found.push(start..end);
        taken = end;
    }
    found
}

/// Where the local part before the `@` at `at` begins (not before `floor`).
fn local_start(text: &str, at: usize, floor: usize) -> Option<usize> {
    let mut start = at;
    let mut count = 0;
    for (i, c) in text[floor..at].char_indices().rev() {
        if !is_local_char(c) {
            break;
        }
        count += 1;
        if count > MAX_LOCAL {
            return None;
        }
        start = floor + i;
    }
    // Leading punctuation (a quote, a dot) is not part of the address.
    let trimmed = text[start..at].trim_start_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
    let start = at - trimmed.len();
    let last = trimmed.chars().next_back()?;
    (last.is_alphanumeric() || last == '_').then_some(start)
}

/// Where the domain after an `@` (whose domain starts at `from`) ends.
fn domain_end(text: &str, from: usize) -> Option<usize> {
    let mut end = from;
    let mut count = 0;
    for (i, c) in text[from..].char_indices() {
        if !is_domain_char(c) {
            break;
        }
        count += 1;
        if count > MAX_DOMAIN {
            return None;
        }
        end = from + i + c.len_utf8();
    }
    let domain = text[from..end].trim_end_matches(['.', '-']);
    let end = from + domain.len();
    let labels: Vec<&str> = domain.split('.').collect();
    let well_formed = labels.len() >= 2
        && labels.iter().all(|l| {
            (1..=MAX_LABEL).contains(&l.chars().count()) && !l.starts_with('-') && !l.ends_with('-')
        });
    let tld = labels.last()?;
    let tld_ok = (tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic))
        || (tld.len() > 4 && tld[..4].eq_ignore_ascii_case("xn--"));
    (well_formed && tld_ok).then_some(end)
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)]
mod tests {
    use super::*;

    fn emails(text: &str) -> Vec<&str> {
        find_all(text).into_iter().map(|f| &text[f.range]).collect()
    }

    /// (text, the addresses found)
    const CASES: &[(&str, &[&str])] = &[
        // Plain prose.
        ("mail ada@example.com now", &["ada@example.com"]),
        ("Ada@Example.COM", &["Ada@Example.COM"]),
        (
            "first.last+tag@sub.example.co.uk.",
            &["first.last+tag@sub.example.co.uk"],
        ),
        ("two a@x.org and b@y.net, done", &["a@x.org", "b@y.net"]),
        ("ends with dot: ada@example.com.", &["ada@example.com"]),
        ("(ada@example.com)", &["ada@example.com"]),
        ("\"ada@example.com\"", &["ada@example.com"]),
        ("'ada@example.com'", &["ada@example.com"]),
        ("o'brien@example.ie", &["o'brien@example.ie"]),
        ("ada@163.com", &["ada@163.com"]),
        // Markdown, links, code.
        ("[write](mailto:ada@example.com)", &["ada@example.com"]),
        (
            "[ada@example.com](mailto:ada@example.com)",
            &["ada@example.com", "ada@example.com"],
        ),
        ("<ada@example.com>", &["ada@example.com"]),
        ("use `ada@example.com` here", &["ada@example.com"]),
        ("```\ncontact: ada@example.com\n```", &["ada@example.com"]),
        ("**ada@example.com**", &["ada@example.com"]),
        // Quoted headers.
        (
            "From: Ada Lovelace <ada@example.com>\nTo: bob@example.org",
            &["ada@example.com", "bob@example.org"],
        ),
        ("> On Monday, ada@example.com wrote:", &["ada@example.com"]),
        // Unicode and IDN.
        ("josé@example.com", &["josé@example.com"]),
        ("пользователь@пример.рф", &["пользователь@пример.рф"]),
        ("ada@bücher.example", &["ada@bücher.example"]),
        ("ada@xn--bcher-kva.example", &["ada@xn--bcher-kva.example"]),
        ("ada@example.xn--p1ai", &["ada@example.xn--p1ai"]),
        // A service address: tokenised on purpose (it is not worth telling
        // apart from a person's, and a shared mailbox is still personal data).
        ("git clone git@github.com:org/repo.git", &["git@github.com"]),
        // False positives that are kept: they round trip, so tokenising them
        // costs nothing, and telling them apart would need lists that go stale.
        ("logo@2x.png", &["logo@2x.png"]),
        ("pkg@1.0.0-rc.next", &["pkg@1.0.0-rc.next"]),
        ("https://u:p@host.example.com/x", &["p@host.example.com"]),
        // Not addresses.
        ("user@host", &[]),
        ("ssh root@server -p 22", &[]),
        ("@scope/pkg@1.0.2", &[]),
        ("npm i @types/node@18.2.0 react@18.2.0", &[]),
        ("pkg@1.0.0-beta and pkg@2.0.0-rc", &[]),
        ("lodash@4.17.21 and left-pad@1.3.0", &[]),
        ("ada@example.c", &[]),
        ("ada@-example.com", &[]),
        ("ada@example..com", &[]),
        ("@ada", &[]),
        ("ada@", &[]),
        ("a @ b", &[]),
        ("ada at example dot com", &[]),
        ("ada＠example.com", &[]),
        (".@example.com", &[]),
        ("", &[]),
    ];

    #[test]
    fn detection_table() {
        for (text, expected) in CASES {
            assert_eq!(&emails(text), expected, "{text:?}");
        }
    }

    #[test]
    fn addresses_are_found_in_order_without_overlap() {
        assert_eq!(emails("a@b.com@c.org"), ["a@b.com"]);
        let found = find_all("a@b.com x@y.io z@w.org");
        for pair in found.windows(2) {
            assert!(pair[0].range.end <= pair[1].range.start, "{found:?}");
        }
    }

    #[test]
    fn redaction_replaces_each_address() {
        assert_eq!(redact("no personal data"), "no personal data");
        assert_eq!(
            redact("failed for ada@example.com (cc bob@example.org)"),
            "failed for [email] (cc [email])"
        );
    }

    #[test]
    fn local_and_domain_lengths_are_bounded() {
        let long_local = format!("{}@example.com", "a".repeat(65));
        assert!(emails(&long_local).is_empty());
        let ok_local = format!("{}@example.com", "a".repeat(64));
        assert_eq!(emails(&ok_local).len(), 1);
        let long_label = format!("ada@{}.com", "a".repeat(64));
        assert!(emails(&long_label).is_empty());
    }

    #[test]
    fn a_megabyte_of_hostile_text_is_scanned_in_linear_time() {
        let started = std::time::Instant::now();
        for text in [
            "a@".repeat(500_000),
            "a".repeat(1_000_000),
            format!("{}@{}", "a".repeat(500_000), "b".repeat(500_000)),
            "a.".repeat(500_000) + "@x",
            "@a.b.c.d.".repeat(110_000),
            "ada@example.com ".repeat(65_000),
        ] {
            let _ = find_all(&text);
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }
}
