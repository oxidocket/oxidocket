// SPDX-License-Identifier: MPL-2.0

//! Finding personal information in free text: one registry of detectors.
//!
//! A detector scans text and reports byte ranges. Scanning is linear in the
//! length of the text (no backtracking engine): each candidate is expanded
//! from its anchor over a bounded number of characters, so a megabyte of
//! hostile input costs a megabyte of work. Today there is one kind, `email`;
//! a phone number or IBAN detector is one more entry in [`DETECTORS`] (the
//! stored rows carry the kind, so nothing in the schema changes).

use std::ops::Range;

use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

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
    /// Other normalised values the same text is also known by (searching,
    /// erasing): an address glued to the next word is found as the address.
    pub aliases: fn(&str) -> Vec<String>,
}

/// Every kind of personal information that is tokenised.
pub const DETECTORS: &[Detector] = &[EMAIL];

const EMAIL: Detector = Detector {
    kind: "email",
    bidx_context: "pi.email.bidx.v1",
    redacted: "[email]",
    find: find_emails,
    normalise: normalise_email,
    aliases: email_aliases,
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

/// The blind indexes of the other values `value` is also known by (usually
/// none).
pub fn alias_indexes(key: &SecretKey, kind: &str, value: &str) -> Vec<[u8; 32]> {
    detector(kind).map_or_else(Vec::new, |d| {
        (d.aliases)(value)
            .iter()
            .map(|a| key.mac(d.bidx_context, a.as_bytes()))
            .collect()
    })
}

/// `text` with every value replaced by its kind's placeholder (`[email]`),
/// for diagnostics that must never carry personal data and need nothing
/// recovered (job errors, audit copies).
pub fn redact(text: &str) -> String {
    replace_all(text, |f| {
        detector(f.kind).map_or("[removed]", |d| d.redacted)
    })
}

/// Whether `text` still has a letter or digit once every value is taken out.
pub fn says_more(text: &str) -> bool {
    replace_all(text, |_| "").contains(char::is_alphanumeric)
}

fn replace_all(text: &str, with: impl Fn(&Found) -> &'static str) -> String {
    let found = find_all(text);
    if found.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for f in found {
        out.push_str(&text[at..f.range.start]);
        out.push_str(with(&f));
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

/// A combining mark: the virama of Devanagari, Thai tone marks, an accent
/// written as a separate character.
fn is_mark(c: char) -> bool {
    !c.is_ascii() && c.general_category_group() == GeneralCategoryGroup::Mark
}

/// A letter, a digit or a combining mark of any script. Marks are not
/// "alphanumeric" to Rust but are part of a name. Punctuation, symbols and
/// emoji (`📧ada@example.com`, `1` plus U+FE0F U+20E3 before `ada@example.com`: a keycap is an
/// enclosing mark), spaces and format characters are not.
pub fn is_word(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric()
    } else {
        matches!(
            c.general_category_group(),
            GeneralCategoryGroup::Letter
                | GeneralCategoryGroup::Number
                | GeneralCategoryGroup::Mark
        ) && c.general_category() != GeneralCategory::EnclosingMark
    }
}

/// Invisible characters that change nothing a reader sees and that can be put
/// anywhere in an address to hide it from a scanner: format characters
/// (zero-width space and joiners, the soft hyphen, bidirectional marks, the
/// byte order mark), the combining grapheme joiner, Mongolian and standard
/// variation selectors. Detection looks at the text without them.
fn is_ignorable(c: char) -> bool {
    !c.is_ascii()
        && (c.general_category() == GeneralCategory::Format
            || matches!(u32::from(c), 0x034F | 0x180B..=0x180F | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF))
}

/// `text` without its [ignorable](is_ignorable) characters.
fn strip_ignorable(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().any(is_ignorable) {
        text.chars()
            .filter(|&c| !is_ignorable(c))
            .collect::<String>()
            .into()
    } else {
        text.into()
    }
}

/// The normalised spelling of an address: without invisible characters, then
/// as for a user's own address.
fn normalise_email(address: &str) -> String {
    crate::users::email::normalize(&strip_ignorable(address))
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
/// * Invisible characters ([`is_ignorable`]) inside an address do not hide it:
///   it is found as if they were not there and the range covers them.
/// * Not detected: obfuscated forms (`ada at example dot com`), full-width
///   `@`, addresses in quoted-printable or other encodings.
fn find_emails(text: &str) -> Vec<Range<usize>> {
    if !text.chars().any(is_ignorable) {
        return scan_emails(text);
    }
    // Scan the text without the invisible characters, then map the ranges
    // back to the text as written (which keeps what is inside them).
    let mut seen = String::with_capacity(text.len());
    let mut origin: Vec<usize> = Vec::with_capacity(text.len() + 1);
    for (i, c) in text.char_indices().filter(|&(_, c)| !is_ignorable(c)) {
        seen.push(c);
        origin.extend(std::iter::repeat_n(i, c.len_utf8()));
    }
    origin.push(text.len());
    scan_emails(&seen)
        .into_iter()
        .map(|r| {
            let last = seen[..r.end].chars().next_back().map_or(0, char::len_utf8);
            origin[r.start]..origin[r.end - last] + last
        })
        .collect()
}

fn scan_emails(text: &str) -> Vec<Range<usize>> {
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
        // A name starts with a letter or digit (a mark has nothing to mark).
        kept = kept.trim_start_matches(|c: char| !((is_word(c) && !is_mark(c)) || c == '_'));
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
    if c.is_ascii() {
        c.is_ascii_alphabetic()
    } else {
        is_word(c) && c.general_category_group() != GeneralCategoryGroup::Number
    }
}

/// A label written like a sentence-ending word rather than a top-level
/// domain: `Thanks` after a lowercase label, or five or more ASCII letters.
/// (Short real top-level domains are `com`, `net`, `org`, two-letter country
/// codes; a glued word of up to four letters cannot be told from one.)
fn is_glued_word(label: &str, before: &str) -> bool {
    let capitalised = |l: &str| {
        let mut chars = l.chars();
        chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.any(|c| c.is_ascii_lowercase())
    };
    label.chars().all(|c| c.is_ascii_alphabetic())
        && (label.len() >= 5 || (capitalised(label) && !capitalised(before)))
}

/// The other spellings (normalised) an address captured with its surroundings
/// is also known by, so it is also found, erased and searched as the address
/// it really is:
///
/// * a word glued to the end of the domain, after a dot
///   (`ada@example.com.Thanks`, `ada@example.com.thanks`) or in another
///   script (`ada@example.comです`, `ada@example.com谢谢`);
/// * the Latin letters of the local part after a word in another script
///   (`連絡先はada@example.com`, no space in that script).
///
/// All combinations, without the spelling itself. What remains: a word of up
/// to four ASCII letters glued behind a dot (it reads as a top-level
/// domain), and a lowercase word glued without a dot (`ada@example.comthanks`).
/// A real address with a long top-level domain (`ada@mail.example.technology`)
/// is also known as `ada@mail.example`.
fn email_aliases(spelling: &str) -> Vec<String> {
    let spelling = strip_ignorable(spelling);
    let Some((local, domain)) = spelling.rsplit_once('@') else {
        return Vec::new();
    };
    let mut locals = vec![local];
    locals.extend(glued_local_tail(local));
    let mut domains = vec![domain.to_owned()];
    domains.extend(glued_domain_head(domain));
    let own = crate::users::email::normalize(&spelling);
    let mut aliases: Vec<String> = Vec::new();
    for local in &locals {
        for domain in &domains {
            let alias = crate::users::email::normalize(&format!("{local}@{domain}"));
            if alias != own && !aliases.contains(&alias) {
                aliases.push(alias);
            }
        }
    }
    aliases
}

/// The ASCII tail of a local part that follows a word with no separator in a
/// script written without spaces between words (`jp.name` of `連絡先はjp.name`,
/// the `ada` of `请ada`). Words in scripts that are written with spaces (Latin,
/// Greek, Cyrillic) are not glued to what follows: `Σam`, `Яna`, `ünal` are
/// names, not a word and `am`. The tail is at least two characters (`中x` is
/// not read as `x`).
fn glued_local_tail(local: &str) -> Option<&str> {
    let (i, c) = local.char_indices().rev().find(|(_, c)| !c.is_ascii())?;
    let (head, tail) = local.split_at(i + c.len_utf8());
    (tail.starts_with(|t: char| t.is_ascii_alphanumeric())
        && tail.chars().count() >= 2
        && head.chars().all(is_unspaced_script))
    .then_some(tail)
}

/// Whether a character is of a script whose words are not separated by spaces
/// (Han, Hiragana, Katakana, Hangul, Thai, Lao, Khmer, Myanmar), marks included.
fn is_unspaced_script(c: char) -> bool {
    matches!(u32::from(c),
        0x0E00..=0x0EFF   // Thai, Lao
        | 0x1000..=0x109F // Myanmar
        | 0x1100..=0x11FF // Hangul Jamo
        | 0x1780..=0x17FF // Khmer
        | 0x3005..=0x3007 | 0x3040..=0x30FF // iteration marks, Hiragana, Katakana
        | 0x3130..=0x318F | 0xAC00..=0xD7AF // Hangul
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF // Han
        | 0x20000..=0x323AF) // Han, extensions
}

/// The domain without a word glued to its end: `example.com` of
/// `example.com.Thanks` and of `example.comです`.
fn glued_domain_head(domain: &str) -> Option<String> {
    let labels: Vec<&str> = domain.split('.').collect();
    let (last, init) = labels.split_last()?;
    if let Some(n) = last.find(|c: char| !c.is_ascii()) {
        // The last label starts with letters of the Latin script (two or
        // more) and goes on in another.
        let latin = &last[..n];
        return (!init.is_empty() && n >= 2 && latin.chars().all(|c| c.is_ascii_alphabetic()))
            .then(|| {
                init.iter()
                    .copied()
                    .chain([latin])
                    .collect::<Vec<_>>()
                    .join(".")
            });
    }
    let before = init.last()?;
    (init.len() >= 2 && is_glued_word(last, before)).then(|| init.join("."))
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

    /// What was written and the address it really holds: the text is found as
    /// one value, and that value is also known as the address.
    const GLUED: &[(&str, &str)] = &[
        (
            "Mail glued.person@zz-miss.example.Thanks for the help",
            "glued.person@zz-miss.example",
        ),
        (
            "Mail lowercase.person@zz-miss.example.thanks for the help",
            "lowercase.person@zz-miss.example",
        ),
        (
            "Mail Upper.Person@zz-miss.example.THANKS for the help",
            "upper.person@zz-miss.example",
        ),
        (
            "連絡先はjp.person@zz-miss.exampleです。",
            "jp.person@zz-miss.example",
        ),
        (
            "请联系cn.person@zz-miss.example谢谢",
            "cn.person@zz-miss.example",
        ),
        ("请ada.person@zz-miss.example", "ada.person@zz-miss.example"),
    ];

    #[test]
    fn a_glued_word_is_an_alias_of_the_address() {
        let key = SecretKey::from_bytes([1; 32]);
        for (text, address) in GLUED {
            let found = emails(text);
            assert_eq!(found.len(), 1, "{text:?}: {found:?}");
            let real = blind_index(&key, "email", address).unwrap();
            let aliases = alias_indexes(&key, "email", found[0]);
            assert!(aliases.contains(&real), "{text:?} is not also {address}");
            // Found as that address by a search word, too.
            assert_eq!(emails(address), [*address], "{address}");
        }
        for none in [
            "ada@example.COM",
            "ada@mail.example.co.uk",
            "ada@Example.Com",
            // Both labels capitalised: a domain written in title case.
            "ada@mail.Example.Com",
            "ada@example.com",
            "josé.nfd@zz-miss.example",
            "ünal@zz-miss.example",
            "müller@zz-miss.example",
            "日本.taro@zz-miss.example",
            // A name in a script written with spaces is not a word glued to a tail.
            "Σam@zz-miss.example",
            "Яna@zz-miss.example",
            "ωmega@zz-miss.example",
            "ʃon@zz-miss.example",
            "Привет,спросиada@zz-miss.example",
            // One character glued to one character is not enough to say.
            "中x@zz-miss.example",
        ] {
            assert_eq!(
                alias_indexes(&key, "email", none),
                Vec::<[u8; 32]>::new(),
                "{none}"
            );
        }
    }

    #[test]
    fn symbols_and_emoji_are_not_part_of_an_address() {
        for (text, address) in [
            ("📧ada@example.com", "ada@example.com"),
            ("❤\u{fe0f}ada@example.com", "ada@example.com"),
            ("ada@example.com🙂", "ada@example.com"),
            ("©ada@example.com™", "ada@example.com"),
            ("→ada@example.com←", "ada@example.com"),
            ("✉ada@example.com", "ada@example.com"),
            ("1\u{fe0f}\u{20e3}ada@example.com", "ada@example.com"),
            ("#\u{20e3}ada@example.com", "ada@example.com"),
        ] {
            assert_eq!(emails(text), [address], "{text:?}");
        }
    }

    #[test]
    fn invisible_characters_do_not_hide_an_address() {
        let key = SecretKey::from_bytes([1; 32]);
        let plain = blind_index(&key, "email", "zw.person@zz-miss.example").unwrap();
        for text in [
            "zw.person\u{200b}@zz-miss.example",
            "zw.pe\u{200d}rson@zz-miss.example",
            "zw.person@zz-miss.exam\u{ad}ple",
            "zw.person@zz-miss.example\u{200b}",
            "\u{feff}zw.person@zz-miss.example",
            "zw.pe\u{2060}rson@zz-m\u{200c}iss.example",
            "zw.pe\u{fe0f}rson@zz-miss.example",
            "zw.person@zz-miss.exam\u{180b}ple",
        ] {
            let found = emails(text);
            assert_eq!(found.len(), 1, "{text:?}: {found:?}");
            // The range keeps what is inside it (a round trip is byte for byte),
            // and the spelling is the same address as the plain one.
            assert!(text.contains(found[0]), "{text:?}: {found:?}");
            assert_eq!(
                blind_index(&key, "email", found[0]),
                Some(plain),
                "{text:?}"
            );
            assert!(!redact(text).contains("zw.pe"), "{text:?}");
            assert!(!redact(text).contains("zz-m"), "{text:?}");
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
            "zw.addr\u{200b}@zz-miss.example",
            "ada@exam\u{ad}ple.example",
            "ad\u{200d}a@zz-miss.example",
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
            "📧",
            "\u{200b}",
            "\u{ad}",
            "連絡先は",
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
    fn hostile_text_is_scanned_in_linear_time() {
        // Of `n` characters or a little less. Seconds would say more about the
        // computer and what else it does.
        let scan = |n: usize| {
            let texts = [
                "a@".repeat(n / 2),
                "a".repeat(n),
                format!("{}@{}", "a".repeat(n / 2), "b".repeat(n / 2)),
                "a.".repeat(n / 2) + "@x",
                "@a.b.c.d.".repeat(n / 9),
                "ada@example.com ".repeat(n / 16),
            ];
            texts.map(|text| {
                let started = std::time::Instant::now();
                let _ = find_all(&text);
                started.elapsed()
            })
        };
        // Ten times the text takes about ten times as long, not a hundred times.
        // The computer can be busy with something else for one of them.
        let linear = || {
            let [few, many] = [scan(100_000), scan(1_000_000)];
            many.iter().zip(few).all(|(many, few)| *many < few * 40)
        };
        assert!(linear() || linear() || linear());
    }
}
