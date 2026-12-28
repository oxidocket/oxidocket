// SPDX-License-Identifier: MPL-2.0

//! Percent-encoding of one path segment.

/// `value` as one path segment: everything but unreserved characters encoded.
pub fn encode_segment(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The text of a path segment, or `None` if it is not valid.
pub fn decode_segment(segment: &str) -> Option<String> {
    let mut out = Vec::with_capacity(segment.len());
    let mut bytes = segment.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let digit = |b: Option<u8>| char::from(b?).to_digit(16);
            let (high, low) = (digit(bytes.next())?, digit(bytes.next())?);
            out.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_round_trip() {
        for s in ["install", "a/b?c#d %", "café", "見出し"] {
            assert_eq!(decode_segment(&encode_segment(s)).as_deref(), Some(s));
        }
        assert_eq!(encode_segment("é/"), "%C3%A9%2F");
        // Typed or pasted unencoded.
        assert_eq!(decode_segment("café").as_deref(), Some("café"));
        for bad in ["%", "%4", "%zz", "%+1", "%ff"] {
            assert_eq!(decode_segment(bad), None, "{bad}");
        }
    }
}
