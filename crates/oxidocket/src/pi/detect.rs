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
    /// Another normalised value the same text is also known by (searching,
    /// erasing): an address glued to the next word is found as the address.
    pub alias: fn(&str) -> Option<String>,
}

/// Every kind of personal information that is tokenised.
pub const DETECTORS: &[Detector] = &[EMAIL];

const EMAIL: Detector = Detector {
    kind: "email",
    bidx_context: "pi.email.bidx.v1",
    redacted: "[email]",
    find: find_emails,
    normalise: crate::users::email::normalize,
    alias: email_alias,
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

/// The blind index of the other value `value` is also known by, if any.
pub fn alias_index(key: &SecretKey, kind: &str, value: &str) -> Option<[u8; 32]> {
    let d = detector(kind)?;
    (d.alias)(value).map(|a| key.mac(d.bidx_context, a.as_bytes()))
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

/// Longest local part kept (RFC 5321). A longer run of local characters is
/// clamped to its last 64 (never discarded: what a scanner skips stays in
/// plaintext).
const MAX_LOCAL: usize = 64;
const MAX_DOMAIN: usize = 253;
const MAX_LABEL: usize = 63;
/// How far from the `@` a run is followed: bounds the work per candidate.
const MAX_RUN: usize = 512;

/// Non-ASCII punctuation and symbols that end an address (general
/// punctuation, CJK punctuation, full-width forms, Latin-1 signs).
fn is_unicode_punctuation(c: char) -> bool {
    matches!(u32::from(c),
        0x00A1..=0x00BF | 0x00D7 | 0x00F7 | 0x2000..=0x206F | 0x20A0..=0x20CF
        | 0x2190..=0x2BFF | 0x2E00..=0x2E7F | 0x3000..=0x3004 | 0x3008..=0x3020
        | 0x3030 | 0xFE10..=0xFE1F | 0xFE30..=0xFE6F | 0xFF01..=0xFF0F
        | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65)
}

/// A letter, a digit or a mark of any script. Combining marks (the virama of
/// Devanagari, Thai tone marks, accents written as separate characters) are
/// not "alphanumeric" to Rust but are part of a name: everything non-ASCII
/// that is not white space, a control character or punctuation counts.
fn is_word(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric()
    } else {
        !c.is_whitespace() && !c.is_control() && !is_unicode_punctuation(c)
    }
}

fn is_local_char(c: char) -> bool {
    is_word(c) || matches!(c, '.' | '_' | '%' | '+' | '-' | '\'')
}

fn is_domain_char(c: char) -> bool {
    is_word(c) || c == '-' || c == '.'
}

/// Email addresses: `local@domain.tld`, anchored at each `@`.
///
/// * The local part is the run of word characters and ``._%+-'`` just before
///   the `@`, without leading punctuation, clamped to its last 64 characters,
///   ending in a word character or `_`; the domain is the run of word
///   characters, `-` and `.` just after, without trailing `.` or `-`, each
///   label 1-63 characters without a leading or trailing `-`, at most 253
///   characters in all.
/// * At least two labels, and the last is letters only (two or more) or
///   punycode (`xn--`): `user@host`, `pkg@1.0.2` and `pkg@1.0.0-beta` are not
///   addresses. Any script is fine, in the local part and in the domain.
/// * What looks like an address but is too long is clamped, not skipped, so
///   it never stays in plaintext.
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
    for (count, (i, c)) in text[floor..at].char_indices().rev().enumerate() {
        if !is_local_char(c) || count >= MAX_RUN {
            break;
        }
        start = floor + i;
    }
    clamp_local(&text[start..at]).map(|kept| at - kept.len())
}

/// The part of a local-part run that is kept: no leading punctuation, at most
/// 64 characters, ending in a word character or `_`.
fn clamp_local(run: &str) -> Option<&str> {
    let mut kept = run;
    loop {
        let before = kept.len();
        kept = kept.trim_start_matches(|c: char| !(is_word(c) || c == '_'));
        let excess = kept.chars().count().saturating_sub(MAX_LOCAL);
        if excess > 0 {
            let cut = kept
                .char_indices()
                .nth(excess)
                .map_or(kept.len(), |(i, _)| i);
            kept = &kept[cut..];
        }
        if kept.len() == before {
            break;
        }
    }
    let last = kept.chars().next_back()?;
    (is_word(last) || last == '_').then_some(kept)
}

/// Where the domain after an `@` (whose domain starts at `from`) ends.
fn domain_end(text: &str, from: usize) -> Option<usize> {
    let mut end = from;
    for (count, (i, c)) in text[from..].char_indices().enumerate() {
        if !is_domain_char(c) || count >= MAX_RUN {
            break;
        }
        end = from + i + c.len_utf8();
    }
    let mut domain = text[from..end].trim_end_matches(['.', '-']);
    // An over-long domain keeps the labels that fit.
    while domain.len() > MAX_DOMAIN {
        domain = domain.rsplit_once('.')?.0;
    }
    // The longest run of well-formed labels (what follows a malformed label is
    // not part of the address), then the last label that can end an address.
    let mut labels: Vec<(usize, &str)> = Vec::new();
    let mut offset = 0;
    for label in domain.split('.') {
        let ok = (1..=MAX_LABEL).contains(&label.chars().count())
            && !label.starts_with('-')
            && !label.ends_with('-');
        // A malformed label still ends the address with its leading letters
        // (`भारत----`), but nothing after it belongs to it.
        labels.push((offset, label));
        if !ok {
            break;
        }
        offset += label.len() + 1;
    }
    (1..labels.len()).rev().find_map(|i| {
        let (at, label) = labels[i];
        let letters = label
            .find(|c: char| !is_letter_or_mark(c))
            .map_or(label, |n| &label[..n]);
        if label.len() > 4
            && label
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case("xn--"))
        {
            Some(from + at + label.len())
        } else if letters.chars().count() >= 2 {
            Some(from + at + letters.len())
        } else {
            None
        }
    })
}

/// Part of a top-level domain: a letter, or a mark of a script written with
/// them (not a digit, not `-`).
fn is_letter_or_mark(c: char) -> bool {
    c.is_alphabetic() || (!c.is_ascii() && !c.is_numeric() && is_word(c))
}

/// The normalised address an address glued to the next sentence
/// (`ada@example.com.Thanks`, captured whole) is also known as
/// (`ada@example.com`), so it is also found, erased and searched as that.
fn email_alias(address: &str) -> Option<String> {
    let (local, domain) = address.rsplit_once('@')?;
    let labels: Vec<&str> = domain.split('.').collect();
    let capitalised = |l: &str| {
        let mut chars = l.chars();
        chars.next().is_some_and(char::is_uppercase) && chars.any(char::is_lowercase)
    };
    match labels.as_slice() {
        [init @ .., last] if init.len() >= 2 && capitalised(last) => Some(
            crate::users::email::normalize(&format!("{local}@{}", init.join("."))),
        ),
        _ => None,
    }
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
        // Scripts whose letters carry combining marks, and decomposed accents.
        ("ติดต่อ@ตัวอย่าง.ไทย", &["ติดต่อ@ตัวอย่าง.ไทย"]),
        ("सम्पर्क@उदाहरण.भारत", &["सम्पर्क@उदाहरण.भारत"]),
        (
            "jose\u{301}.nfd@zz-miss.example",
            &["jose\u{301}.nfd@zz-miss.example"],
        ),
        // Glued to the next sentence: captured whole (and also known as the address).
        (
            "Mail glued.person@zz-miss.example.Thanks for",
            &["glued.person@zz-miss.example.Thanks"],
        ),
        ("ada@Example.Com", &["ada@Example.Com"]),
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
    fn a_glued_word_is_an_alias_of_the_address() {
        let key = SecretKey::from_bytes([1; 32]);
        let plain = blind_index(&key, "email", "glued.person@zz-miss.example").unwrap();
        let alias = alias_index(&key, "email", "glued.person@zz-miss.example.Thanks");
        assert_eq!(alias, Some(plain));
        for none in [
            "ada@example.COM",
            "ada@mail.example.co.uk",
            "ada@Example.Com",
        ] {
            assert_eq!(alias_index(&key, "email", none), None, "{none}");
        }
    }

    /// Whatever surrounds an address (dots, dashes, runs of letters, other
    /// scripts, glued words), nothing shaped like it is left after `redact`,
    /// and redacting twice changes nothing.
    #[test]
    fn nothing_shaped_like_an_address_survives_redaction() {
        const CORES: &[&str] = &[
            "leader.addr@zz-miss.example",
            "ติดต่อ@ตัวอย่าง.ไทย",
            "सम्पर्क@उदाहरण.भारत",
            "jose\u{301}.nfd@zz-miss.example",
            "Ada@Example.COM",
        ];
        const PIECES: &[&str] = &[
            "",
            " ",
            ".",
            "-",
            "'",
            "..........",
            "----------",
            "Thanks",
            ".Thanks",
            ",",
            "\n",
            "ติดต่อ",
            "सम्पर्क",
            "jose\u{301}",
            "Contact",
            "…",
            "(",
            ")",
            "<",
            ">",
            "mailto:",
        ];
        let long_run = "a".repeat(70);
        let long_dots = ".".repeat(300);
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };
        for _ in 0..4000 {
            let mut text = String::new();
            for _ in 0..next(4) {
                text.push_str(PIECES[next(PIECES.len())]);
            }
            if next(6) == 0 {
                text.push_str(&long_run);
            }
            if next(6) == 0 {
                text.push_str(&"-".repeat(70));
            }
            let core = CORES[next(CORES.len())];
            text.push_str(core);
            if next(6) == 0 {
                text.push_str(&long_dots);
            }
            for _ in 0..next(3) {
                text.push_str(PIECES[next(PIECES.len())]);
            }
            let out = redact(&text);
            assert!(!out.contains(core), "{text:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{text:?}");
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
        // A run that is too long is clamped to its last 64 characters.
        let long_local = format!("{}@example.com", "a".repeat(65));
        let found = emails(&long_local);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].split('@').next().unwrap().chars().count(), 64);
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
