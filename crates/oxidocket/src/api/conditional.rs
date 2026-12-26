// SPDX-License-Identifier: MPL-2.0

//! Conditional and partial requests (RFC 9110): `If-None-Match`, `Range`.
//! Decide who may read the resource first: a 304 or 416 says that it exists.

use std::ops::Range;

use axum::http::{HeaderMap, HeaderName, header};

fn text(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// `If-None-Match` matches `etag`.
pub fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    text(headers, header::IF_NONE_MATCH).is_some_and(|v| {
        v.split(',').any(|t| {
            t.trim() == "*" || t.trim().trim_start_matches("W/") == etag.trim_start_matches("W/")
        })
    })
}

/// What to send of a resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// All of it (200).
    Whole,
    /// These bytes (206).
    Bytes(Range<u64>),
    /// It has no such bytes (416).
    Unsatisfiable,
}

/// The part of a resource of `size` bytes that a GET asks for. Several ranges
/// in one request, or a header that is not valid, get the whole resource, and
/// so does an `If-Range` that is not exactly `etag` (a strong one).
pub fn part(headers: &HeaderMap, etag: &str, size: u64) -> Part {
    if headers.contains_key(header::IF_RANGE) && text(headers, header::IF_RANGE) != Some(etag) {
        return Part::Whole;
    }
    let Some((first, last)) = text(headers, header::RANGE)
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.trim().split_once('-'))
    else {
        return Part::Whole;
    };
    // `parse` alone would accept a sign.
    let number = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let range = match (number(first), number(last)) {
        (Some(first), Some(last)) if first <= last => first..size.min(last.saturating_add(1)),
        (Some(first), None) if last.is_empty() => first..size,
        (None, Some(length)) if first.is_empty() => size.saturating_sub(length)..size,
        _ => return Part::Whole,
    };
    if range.is_empty() {
        Part::Unsatisfiable
    } else {
        Part::Bytes(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(HeaderName, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(n, v)| (n.clone(), v.parse().unwrap()))
            .collect()
    }

    #[test]
    fn ranges() {
        for (range, expected) in [
            ("bytes=0-0", Part::Bytes(0..1)),
            ("bytes=2-5", Part::Bytes(2..6)),
            ("bytes=2-", Part::Bytes(2..10)),
            ("bytes=9-99", Part::Bytes(9..10)),
            ("bytes=0-18446744073709551615", Part::Bytes(0..10)),
            ("bytes=-3", Part::Bytes(7..10)),
            ("bytes=-99", Part::Bytes(0..10)),
            ("bytes=10-", Part::Unsatisfiable),
            ("bytes=10-12", Part::Unsatisfiable),
            ("bytes=-0", Part::Unsatisfiable),
            ("bytes=5-2", Part::Whole),
            ("bytes=0-1,3-4", Part::Whole),
            ("bytes=-", Part::Whole),
            ("bytes=+1-2", Part::Whole),
            ("bytes=1-x", Part::Whole),
            ("bytes=99999999999999999999-", Part::Whole),
            ("items=0-1", Part::Whole),
        ] {
            assert_eq!(
                part(&headers(&[(header::RANGE, range)]), "\"e\"", 10),
                expected,
                "{range}"
            );
        }
        assert_eq!(part(&HeaderMap::new(), "\"e\"", 10), Part::Whole);
    }

    #[test]
    fn a_range_of_another_version_gets_the_whole() {
        for (tag, expected) in [
            ("\"e\"", Part::Bytes(1..2)),
            ("\"other\"", Part::Whole),
            ("W/\"e\"", Part::Whole),
            ("Fri, 25 Dec 2026 00:00:00 GMT", Part::Whole),
        ] {
            let h = headers(&[(header::RANGE, "bytes=1-1"), (header::IF_RANGE, tag)]);
            assert_eq!(part(&h, "\"e\"", 10), expected, "{tag}");
        }
    }

    #[test]
    fn if_none_match() {
        for (sent, expected) in [
            ("\"e\"", true),
            ("W/\"e\"", true),
            ("\"a\", \"e\"", true),
            ("*", true),
            ("\"a\"", false),
            ("e", false),
        ] {
            let h = headers(&[(header::IF_NONE_MATCH, sent)]);
            assert_eq!(not_modified(&h, "\"e\""), expected, "{sent}");
        }
        assert!(!not_modified(&HeaderMap::new(), "\"e\""));
    }
}
