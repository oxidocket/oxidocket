// SPDX-License-Identifier: MPL-2.0

//! The words of a page, kept next to it for the search (`page_words`).
//!
//! **What is found.** A word of a query finds words that *begin* with it, not
//! ones that hold it: `turb` finds "turbine", `bine` does not. Case does not
//! matter, nor do accents (`cafe` and "Café"), nor whether a letter is written
//! with separate ones: every character is taken apart first. A word is a
//! run of letters and digits, so `OXI-42`, `src/search/pages.rs`, `10.0.0.1`
//! and `page_text_usage` are several, which must follow one another in the
//! text as they do in the query (each two of them: `a.b.c` also finds a page
//! with `a.b` and `b.c`); the last one may go on. In `pageScopeSql`,
//! words also begin at `Scope` and at `Sql`. Only the first [`MAX_WORD`] characters of a word
//! count.
//!
//! **Text without spaces** (Chinese, Japanese, Thai, Lao, Khmer, Burmese,
//! Tibetan) has no beginnings of words to go by. Each two neighboring
//! characters are a word there, so any part of a sentence is found, from one
//! character up. A page is also found when it has all the pairs of a query, but
//! in different places: rare, and it finds too much, never too little.
//!
//! **What is kept** is made from the text as stored, where an email address is
//! a reference (`crate::pi`): it separates words, and nothing of it is kept.
//!
//! Of a Markdown text only what a reader sees is kept (`search::seen`): the name
//! of a file or image and the words of a link, not where they lead. The address
//! of a file is left out also where it stands in the text: a move to another
//! project changes it.
//!
//! The words are made here rather than by `to_tsvector`, whose parser keeps
//! `src/search` whole, drops words over 2 KB, does not split Chinese, and
//! fails a save when a text has more than 1 MB of words. Ours go into as many
//! vectors as they need.

use std::collections::HashSet;

use unicode_normalization::char::decompose_canonical;

use crate::attachments;

/// Characters of a word that count.
const MAX_WORD: usize = 64;
/// Characters between two words that still belong together (`::`, `://`).
const MAX_JOINT: usize = 3;
/// Bytes of words in one `tsvector`. Postgres cannot address more than 1 MB,
/// and `array_to_tsvector` does not check it.
const PART_BYTES: usize = 900_000;

/// Letters (or digits) that follow one another.
struct Run {
    /// Where it is in the text, in bytes.
    at: usize,
    /// Only a few characters, and no space, after the run before it.
    joined: bool,
    kind: Kind,
}

enum Kind {
    Word {
        /// As compared.
        folded: String,
        /// Where a new part begins (`pageScope`), in bytes of `folded`.
        parts: Vec<usize>,
    },
    /// In a script without spaces.
    Dense(Vec<(usize, char)>),
}

/// A letter or mark of a script that does not put spaces between words.
fn is_dense(c: char) -> bool {
    matches!(c,
        '\u{0E01}'..='\u{0E3A}' | '\u{0E40}'..='\u{0E4E}' | '\u{0E81}'..='\u{0ECD}'
        | '\u{0F40}'..='\u{0FBC}' | '\u{1000}'..='\u{103F}' | '\u{1780}'..='\u{17D3}'
        | '\u{3005}'..='\u{3007}' | '\u{3041}'..='\u{309F}' | '\u{30A1}'..='\u{30FA}'
        | '\u{30FC}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}' | '\u{FF66}'..='\u{FF9F}' | '\u{20000}'..='\u{3FFFF}')
}

fn is_accent(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}')
}

/// The plain letter of one with a stroke or the like, which is not an accent
/// that can be taken off.
fn plain(c: char) -> char {
    match c {
        'đ' => 'd',
        'ħ' => 'h',
        'ı' => 'i',
        'ŀ' | 'ł' => 'l',
        'ŉ' => 'n',
        'ø' => 'o',
        'ŧ' => 't',
        c => c,
    }
}

/// Add `c` as compared. Returns how many characters that is.
fn fold(c: char, out: &mut String) -> usize {
    let lower = c.to_lowercase().filter(|c| !is_accent(*c)).map(plain);
    lower.inspect(|c| out.push(*c)).count()
}

/// The characters of `text`, taken apart (한 is ᄒ, ᅡ and ᆫ), with where each was.
fn apart(text: &str) -> impl Iterator<Item = (usize, char)> {
    text.char_indices().flat_map(|(at, c)| {
        let mut parts = [None; 4]; // no character has more
        let mut n = 0;
        if c.is_ascii() {
            parts[0] = Some((at, c));
        } else {
            decompose_canonical(c, |part| {
                if let Some(slot) = parts.get_mut(n) {
                    *slot = Some((at, part));
                }
                n += 1;
            });
        }
        parts.into_iter().flatten()
    })
}

fn runs(text: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    // Separators since the last run; `None` if a space was among them.
    let mut gap = None;
    // Characters in the current word, and the last letter of them.
    let (mut length, mut last) = (0, None::<char>);
    let mut files = attachments::addresses(text).into_iter().peekable();
    for (at, c) in apart(text) {
        while files.next_if(|f| f.end <= at).is_some() {}
        if files.peek().is_some_and(|f| f.start <= at) {
            (gap, last) = (None, None);
            continue;
        }
        let dense = is_dense(c);
        let letter = c.is_alphanumeric() || (is_accent(c) && last.is_some());
        if !dense && !letter {
            // A reference to an address is longer than any joint, so nothing
            // goes on across it.
            gap = gap.filter(|_| !c.is_whitespace());
            gap = gap.map(|n| n + 1).filter(|n| *n <= MAX_JOINT);
            last = None;
            continue;
        }
        // The run goes on if nothing separates it from this character.
        let current = runs.last_mut().filter(|_| gap == Some(0));
        match current.map(|r| &mut r.kind) {
            Some(Kind::Dense(chars)) if dense => chars.push((at, c)),
            Some(Kind::Word { folded, parts }) if !dense && last.is_some() => {
                if length < MAX_WORD {
                    if last.is_some_and(char::is_lowercase) && c.is_uppercase() {
                        parts.push(folded.len());
                    }
                    length += fold(c, folded);
                }
            }
            _ => {
                let kind = if dense {
                    Kind::Dense(vec![(at, c)])
                } else {
                    let mut folded = String::new();
                    length = fold(c, &mut folded);
                    Kind::Word {
                        folded,
                        parts: Vec::new(),
                    }
                };
                let joined = gap.is_some();
                runs.push(Run { at, joined, kind });
            }
        }
        gap = Some(0);
        last = if dense {
            None
        } else {
            Some(last.filter(|_| is_accent(c)).unwrap_or(c))
        };
    }
    runs
}

/// Two words that belong together.
fn pair(a: &str, b: &str) -> String {
    format!("{a}-{b}")
}

/// Call `found` with each word to keep and where it is, until it says stop.
fn each_word(text: &str, mut found: impl FnMut(usize, &str) -> bool) {
    let mut before: Option<(usize, String)> = None;
    for run in runs(text) {
        match run.kind {
            Kind::Dense(chars) => {
                before = None;
                for (n, (at, c)) in chars.iter().enumerate() {
                    let word: String = [Some(*c), chars.get(n + 1).map(|(_, c)| *c)]
                        .into_iter()
                        .flatten()
                        .collect();
                    if !found(*at, &word) {
                        return;
                    }
                }
            }
            Kind::Word { folded, parts } => {
                if !found(run.at, &folded) {
                    return;
                }
                for from in parts {
                    if !found(run.at, &folded[from..]) {
                        return;
                    }
                }
                if let Some((at, before)) = before.filter(|_| run.joined)
                    && !found(at, &pair(&before, &folded))
                {
                    return;
                }
                before = Some((run.at, folded));
            }
        }
    }
}

/// The words of `texts` (as stored), in as many parts as they need.
pub fn of(texts: &[&str]) -> Vec<Vec<String>> {
    let mut all = HashSet::new();
    for text in texts {
        each_word(text, |_, word| {
            if !word.is_empty() && !all.contains(word) {
                all.insert(word.to_owned());
            }
            true
        });
    }
    let mut parts = vec![Vec::new()];
    let mut bytes = 0;
    for word in all {
        if bytes + word.len() > PART_BYTES {
            parts.push(Vec::new());
            bytes = 0;
        }
        bytes += word.len();
        parts.last_mut().expect("there is one").push(word);
    }
    parts
}

/// One word that a page must have.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    word: String,
    /// Or one that begins with it.
    prefix: bool,
}

/// What a text must have to be found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query(Vec<Term>);

impl Query {
    pub fn new(q: &str) -> Self {
        let mut terms: Vec<Term> = Vec::new();
        let mut add = |word: String, prefix| {
            let term = Term { word, prefix };
            if !term.word.is_empty() && !terms.contains(&term) {
                terms.push(term);
            }
        };
        let mut runs = runs(q).into_iter().peekable();
        let mut before: Option<String> = None;
        while let Some(run) = runs.next() {
            match run.kind {
                Kind::Dense(chars) if chars.len() == 1 => add(chars[0].1.into(), true),
                Kind::Dense(chars) => {
                    for two in chars.windows(2) {
                        add(two.iter().map(|(_, c)| *c).collect(), false);
                    }
                }
                Kind::Word { folded, .. } => {
                    let goes_on = runs
                        .peek()
                        .is_some_and(|r| r.joined && matches!(r.kind, Kind::Word { .. }));
                    match before.take() {
                        Some(before) => add(pair(&before, &folded), !goes_on),
                        None if !goes_on => add(folded.clone(), true),
                        None => {}
                    }
                    before = goes_on.then_some(folded);
                }
            }
        }
        Self(terms)
    }

    /// Nothing to look for: the query is all punctuation.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each of what must be there, as a `tsquery`.
    pub fn terms(&self) -> Vec<String> {
        // Letters, digits and `-` only: nothing to escape inside the quotes.
        let term = |t: &Term| format!("'{}'{}", t.word, if t.prefix { ":*" } else { "" });
        self.0.iter().map(term).collect()
    }

    /// Where the first word of the query that is in `text` begins.
    pub fn find(&self, text: &str) -> Option<usize> {
        let mut first = None;
        each_word(text, |at, word| {
            if self.0.iter().any(|t| t.matches(word)) {
                first = Some(at);
            }
            first.is_none()
        });
        first
    }

    /// Whether everything is in `text`.
    pub fn matches(&self, text: &str) -> bool {
        let mut left: Vec<&Term> = self.0.iter().collect();
        each_word(text, |_, word| {
            left.retain(|t| !t.matches(word));
            !left.is_empty()
        });
        left.is_empty()
    }
}

impl Term {
    fn matches(&self, word: &str) -> bool {
        if self.prefix {
            word.starts_with(&self.word)
        } else {
            word == self.word
        }
    }
}

/// Whether `q` is worth searching for though it is short: it has a character of
/// a script without spaces, or two syllables of Korean, where many words have
/// no more.
pub fn short_word(q: &str) -> bool {
    let syllables = q.chars().filter(|c| matches!(c, '가'..='힣')).count();
    syllables > 1 || q.chars().any(is_dense)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::pi::reference;

    fn found(q: &str, text: &str) -> bool {
        let query = Query::new(q);
        assert!(query.find(text).is_some() || !query.matches(text));
        query.matches(text)
    }

    #[test]
    fn the_address_of_a_file_is_not_words() {
        let id = Uuid::from_u128(0xabcd_ef01 << 96);
        let text = format!(
            "before{}after trace {}",
            attachments::content_url(id),
            Uuid::from_u128(0x1234_5678 << 96)
        );
        assert!(found("before after trace 12345678-0000", &text));
        for no in ["api", "attachments", "abcdef01", "content", "before-after"] {
            assert!(!found(no, &text), "{no}");
        }
    }

    #[test]
    fn beginnings_of_words_in_any_case() {
        let text = "The Turbine needs *oil*; Café Ångström, cafe\u{301}s, STRASSE";
        for q in [
            "turb",
            "TURBINE oil",
            "cafe",
            "café angst",
            "strasse",
            "oil turbine",
        ] {
            assert!(found(q, text), "{q}");
        }
        for q in ["bine", "turbines", "oil water"] {
            assert!(!found(q, text), "{q}");
        }
        assert!(Query::new("*** --").is_empty());
    }

    /// Text from a Mac often has its accents apart.
    #[test]
    fn letters_with_separate_marks_are_the_same() {
        for (text, apart) in [
            ("Việt", "Vie\u{323}\u{302}t"),
            ("йод", "и\u{306}од"),
            (
                "한국어",
                "\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}\u{110b}\u{1165}",
            ),
            ("ガス", "カ\u{3099}ス"),
            ("क़लम", "क\u{93c}लम"),
            ("ÅngströmÉcole", "A\u{30a}ngstro\u{308}mE\u{301}cole"),
        ] {
            let words = |text: &str| of(&[text]).concat().into_iter().collect::<HashSet<_>>();
            assert_eq!(words(text), words(apart));
            assert!(found(text, apart) && found(apart, text), "{text}");
        }
        assert!(found("viet", "Việt") && found("ecole", "ÅngströmÉcole"));
        assert!(found("lodz", "Łódź") && !found("한국", "한글"));
        // Not an accent, but few people can type them.
        for (q, text) in [
            ("dang", "Đặng"),
            ("hamrun", "Ħamrun"),
            ("isik", "Işık"),
            ("smorrebrod", "Smørrebrød"),
            ("tevla", "Ŧevla"),
        ] {
            assert!(found(q, text), "{q}");
        }
        // The longest that a character can be.
        let longest = (0..=0x10_FFFF).filter_map(char::from_u32).map(|c| {
            let mut n = 0;
            decompose_canonical(c, |_| n += 1);
            n
        });
        assert_eq!(longest.max(), Some(4));
    }

    #[test]
    fn short_words_worth_a_search() {
        for q in ["한국", "国", "ไท"] {
            assert!(short_word(q), "{q}");
        }
        for q in ["ab", "한", "йо", ""] {
            assert!(!short_word(q), "{q}");
        }
    }

    #[test]
    fn names_keys_paths_and_addresses_with_dots() {
        let text = "See OXI-42 (src/search/pages.rs:17, std::fmt) at 10.0.0.12 or \
                    https://example.com/a_b?x=1, page_text_usage, pageScopeSql, don't";
        for q in [
            "OXI-42",
            "oxi-4",
            "oxi",
            "42",
            "search/pages.rs",
            "pages.rs",
            "src/search/pages.rs:17",
            "std::fmt",
            "10.0.0.1",
            "example.com/a_b",
            "text_usage",
            "pagescope",
            "ScopeSql",
            "scope",
            "sql",
            "don't",
            "(pages",
        ] {
            assert!(found(q, text), "{q}");
        }
        for q in ["OXI-17", "oxi-2", "src/pages", "10.12", "42 43"] {
            assert!(!found(q, text), "{q}");
        }
    }

    #[test]
    fn text_without_spaces() {
        let text = "東京都の天気はOXI-7です。ภาษาไทยง่าย 한국어를";
        for q in [
            "東京都",
            "京都",
            "天気",
            "気",
            "都の天",
            "ภาษา",
            "ไทย",
            "한국",
            "oxi-7",
            "東京 天気",
        ] {
            assert!(found(q, text), "{q}");
        }
        for q in ["京東", "都気", "国", "어를"] {
            assert!(!found(q, text), "{q}");
        }
    }

    #[test]
    fn nothing_of_a_reference_is_kept() {
        let text = format!("mail:{}.next", reference::encode(Uuid::now_v7()));
        let mut words = of(&[&text]).concat();
        words.sort();
        assert_eq!(words, ["mail", "next"]);
    }

    /// Whatever is written: every word fits, and so does every part.
    #[test]
    fn long_words_and_long_texts() {
        use std::fmt::Write as _;
        let long = "x".repeat(200_000);
        assert_eq!(of(&[&long]), [["x".repeat(MAX_WORD)]]);
        assert!(found(&"x".repeat(100), &long));
        let mut worst = [String::new(), String::new(), String::new()];
        for n in 0..100_000_u32 {
            // Different pairs of characters of 4 bytes, letters of 3 and of 2.
            worst[0].extend(
                [
                    char::from_u32(0x20000 + n % 40_000),
                    char::from_u32(0x20000 + n / 7),
                ]
                .into_iter()
                .flatten(),
            );
            write!(
                worst[1],
                "{}.",
                char::from_u32(0xAC00 + n % 11_000).unwrap()
            )
            .unwrap();
            write!(worst[2], "é{n:x}É").unwrap();
        }
        for text in &worst {
            let text: String = text.chars().take(200_000).collect();
            for part in of(&[&text]) {
                assert!(part.iter().map(String::len).sum::<usize>() <= PART_BYTES);
                assert!(part.iter().all(|w| w.len() < 2_046));
            }
        }
        assert!(of(&[&worst[0]]).len() > 1);
    }
}
