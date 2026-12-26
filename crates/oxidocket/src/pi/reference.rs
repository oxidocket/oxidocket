// SPDX-License-Identifier: MPL-2.0

//! The reference syntax: how a stored text points at a `pi_values` row.
//!
//! A reference is `OPEN`, the 32 hex digits of the row's UUID each written as
//! one private-use character (`U+E010` for 0 up to `U+E01F` for f), and
//! `CLOSE`. Why not something readable such as `{{pi:<uuid>}}`:
//!
//! * Private-use characters never occur in text people write, so a reference
//!   cannot collide with Markdown, code or prose, and it is inert in JSON,
//!   HTML and SQL.
//! * It contains no letters or digits, so text search (`ILIKE`, trigrams)
//!   never matches inside a reference: searching for `pi` or `e5` does not
//!   find every issue that mentions an address.
//!
//! **References are never accepted from clients.** [`escape`] doubles every
//! `OPEN` of incoming text (`OPEN OPEN` stands for a literal `OPEN`), so a
//! single `OPEN` in stored text was written by the server, and [`split`]
//! gives the text back byte for byte.

use std::borrow::Cow;

use uuid::Uuid;

/// Starts a reference; doubled, it is a literal.
pub const OPEN: char = '\u{E000}';
/// Ends a reference.
pub const CLOSE: char = '\u{E001}';
/// The character for hex digit 0.
const DIGIT0: u32 = 0xE010;
/// Characters in a reference: `OPEN`, 32 digits, `CLOSE`.
const LEN: usize = 34;

/// Whether `c` can be part of a reference.
pub fn is_part(c: char) -> bool {
    c == OPEN || c == CLOSE || nibble(c).is_some()
}

/// The text for the stored reference to row `id`.
pub fn encode(id: Uuid) -> String {
    let mut out = String::with_capacity(LEN * 3);
    out.push(OPEN);
    for byte in id.as_bytes() {
        for nibble in [byte >> 4, byte & 15] {
            out.push(char::from_u32(DIGIT0 + u32::from(nibble)).unwrap_or(OPEN));
        }
    }
    out.push(CLOSE);
    out
}

/// The row a reference at the start of `s` points at, if `s` starts with a
/// well-formed one.
fn decode(s: &str) -> Option<Uuid> {
    let mut chars = s.chars();
    if chars.next()? != OPEN {
        return None;
    }
    let mut bytes = [0u8; 16];
    for byte in &mut bytes {
        let hi = nibble(chars.next()?)?;
        let lo = nibble(chars.next()?)?;
        *byte = hi << 4 | lo;
    }
    (chars.next()? == CLOSE).then(|| Uuid::from_bytes(bytes))
}

fn nibble(c: char) -> Option<u8> {
    let n = u32::from(c).checked_sub(DIGIT0)?;
    u8::try_from(n).ok().filter(|n| *n < 16)
}

/// Incoming text made safe to store next to references: every `OPEN` doubled.
pub fn escape(text: &str) -> Cow<'_, str> {
    if text.contains(OPEN) {
        Cow::Owned(text.replace(OPEN, "\u{E000}\u{E000}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// A piece of stored text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Literal text (already un-escaped).
    Text(String),
    /// A reference to a `pi_values` row.
    Ref(Uuid),
}

/// Split stored text into literal text and references. A lone `OPEN` that
/// does not start a well-formed reference stays literal.
pub fn split(stored: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut rest = stored;
    while let Some(at) = rest.find(OPEN) {
        literal.push_str(&rest[..at]);
        rest = &rest[at..];
        let after = &rest[OPEN.len_utf8()..];
        if after.starts_with(OPEN) {
            literal.push(OPEN);
            rest = &after[OPEN.len_utf8()..];
        } else if let Some(id) = decode(rest) {
            if !literal.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut literal)));
            }
            pieces.push(Piece::Ref(id));
            let len: usize = rest.chars().take(LEN).map(char::len_utf8).sum();
            rest = &rest[len..];
        } else {
            literal.push(OPEN);
            rest = after;
        }
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_round_trips_and_has_no_letters_or_digits() {
        let id = Uuid::now_v7();
        let stored = encode(id);
        assert_eq!(stored.chars().count(), LEN);
        assert!(
            stored
                .chars()
                .all(|c| !c.is_alphanumeric() && !c.is_ascii())
        );
        assert_eq!(decode(&stored), Some(id));
        assert_eq!(split(&format!("a{stored}b")).len(), 3);
    }

    #[test]
    fn forged_or_broken_references_stay_text() {
        let id = Uuid::now_v7();
        let forged = encode(id);
        // Anything a client sends is escaped: it can never decode.
        let escaped = escape(&forged).into_owned();
        assert_eq!(split(&escaped), vec![Piece::Text(forged.clone())]);
        // A lone opener, a truncated reference, a bad digit.
        for broken in [
            OPEN.to_string(),
            forged[..forged.len() - CLOSE.len_utf8()].to_owned(),
            forged.replace('\u{E011}', "x"),
            format!("{OPEN}{OPEN}"),
        ] {
            assert!(
                split(&broken).iter().all(|p| matches!(p, Piece::Text(_))),
                "{broken:?}"
            );
        }
    }

    #[test]
    fn escaping_is_reversible_for_any_text() {
        for text in [
            "plain",
            "\u{E000}",
            "\u{E000}\u{E000}",
            "\u{E000}\u{E001}\u{E010}",
            &encode(Uuid::nil()),
            "a\u{E000}b\u{E000}\u{E000}c",
            "",
        ] {
            let pieces = split(&escape(text));
            let back: String = pieces
                .into_iter()
                .map(|p| match p {
                    Piece::Text(t) => t,
                    Piece::Ref(_) => panic!("{text:?} produced a reference"),
                })
                .collect();
            assert_eq!(back, text);
        }
    }
}
