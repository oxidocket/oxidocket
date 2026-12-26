// SPDX-License-Identifier: MPL-2.0

//! File names: chosen by whoever uploads, so cleaned before they are stored
//! and encoded before they are sent. A name can hold personal data. It is
//! sealed at rest and never part of a log, an audit entry or an error.

use std::fmt::Write;

use axum::http::{HeaderMap, HeaderValue, header};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

use crate::users::sealed::Column;

pub const NAME: Column = Column {
    name: "attachments.name",
};
const MAX_CHARS: usize = 200;
const MAX_EXTENSION: usize = 20;
const UNNAMED: &str = "file";

/// A name without folders, line breaks or characters that change how the rest
/// is displayed (bidi controls), at most 200 characters with its extension.
pub fn clean(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let visible: String = last.chars().filter(|c| is_visible(*c)).collect();
    let name = visible.trim();
    if name.chars().all(|c| c == '.') {
        return UNNAMED.to_owned();
    }
    if name.chars().count() <= MAX_CHARS {
        return name.to_owned();
    }
    let (stem, extension) = name
        .rsplit_once('.')
        .filter(|(_, e)| e.chars().count() <= MAX_EXTENSION)
        .map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    let room = MAX_CHARS - extension.chars().count();
    stem.chars().take(room).collect::<String>() + &extension
}

fn is_visible(c: char) -> bool {
    // The two joiners are needed to write some languages and emoji.
    matches!(c, '\u{200C}' | '\u{200D}')
        || !matches!(
            c.general_category(),
            GeneralCategory::Control
                | GeneralCategory::Format
                | GeneralCategory::LineSeparator
                | GeneralCategory::ParagraphSeparator
                | GeneralCategory::PrivateUse
        )
}

/// The file name in a request's `Content-Disposition` (RFC 6266), if any:
/// `filename*=UTF-8''...` before `filename="..."`.
pub fn from_headers(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::CONTENT_DISPOSITION)?;
    let value = String::from_utf8_lossy(value.as_bytes());
    let params = params(&value);
    let find = |name: &str| {
        params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    find("filename*")
        .and_then(extended)
        .or_else(|| find("filename").map(str::to_owned))
}

/// The `name=value` parameters after the disposition type, unquoted.
fn params(value: &str) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let (mut quoted, mut chars) = (false, value.chars());
    loop {
        match chars.next() {
            Some('"') => quoted = !quoted,
            Some('\\') if quoted => part.extend(chars.next()),
            Some(c) if quoted || c != ';' => part.push(c),
            end => {
                parts.push(std::mem::take(&mut part));
                if end.is_none() {
                    break;
                }
            }
        }
    }
    parts
        .iter()
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// Decode `UTF-8'<language>'<percent-encoded>` (RFC 8187).
fn extended(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let (charset, _, encoded) = (parts.next()?, parts.next()?, parts.next()?);
    if !charset.eq_ignore_ascii_case("utf-8") {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut rest = encoded.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        rest = after;
        if b == b'%' {
            let (digits, after) = rest.split_at_checked(2)?;
            bytes.extend(hex::decode(digits).ok()?);
            rest = after;
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).ok()
}

/// The `Content-Disposition` of a download: an ASCII `filename` for old
/// clients and the exact name in `filename*`. Every character that could end
/// the value or start another header is replaced or percent-encoded.
pub fn disposition(inline: bool, name: &str) -> HeaderValue {
    let kind = if inline { "inline" } else { "attachment" };
    let mut value = format!("{kind}; filename=\"");
    value.extend(name.chars().map(|c| match c {
        '"' | '\\' | '%' => '_',
        ' '..='~' => c,
        _ => '_',
    }));
    value.push_str("\"; filename*=UTF-8''");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            value.push(char::from(b));
        } else {
            let _ = write!(value, "%{b:02X}");
        }
    }
    HeaderValue::from_str(&value).unwrap_or(HeaderValue::from_static("attachment"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        for (raw, expected) in [
            ("report.pdf", "report.pdf"),
            ("  Ünïcode 報告.pdf ", "Ünïcode 報告.pdf"),
            ("C:\\fakepath\\a.png", "a.png"),
            ("../../etc/passwd", "passwd"),
            ("a\r\nSet-Cookie: x=y.png", "aSet-Cookie: x=y.png"),
            ("invoice\u{202E}gnp.exe", "invoicegnp.exe"),
            ("a\u{2066}b\u{2028}c\0.txt", "abc.txt"),
            ("👩\u{200D}💻.png", "👩\u{200D}💻.png"),
            ("", "file"),
            ("..", "file"),
            ("a/", "file"),
            ("\u{202E}", "file"),
        ] {
            assert_eq!(clean(raw), expected, "{raw:?}");
        }
        let long = clean(&format!("{}.jpeg", "é".repeat(300)));
        assert_eq!(long.chars().count(), MAX_CHARS);
        assert!(long.ends_with("é.jpeg"));
        assert_eq!(clean(&"x".repeat(300)).len(), MAX_CHARS);
        assert_eq!(clean(&format!("a.{}", "x".repeat(300))).len(), MAX_CHARS);
    }

    #[test]
    fn names_are_read_from_content_disposition() {
        let read = |v: &[u8]| {
            let value = HeaderValue::from_bytes(v).unwrap();
            from_headers(&HeaderMap::from_iter([(
                header::CONTENT_DISPOSITION,
                value,
            )]))
        };
        for (value, expected) in [
            ("attachment; filename=a.png", Some("a.png")),
            (
                r#"attachment; FileName="a; \"b\".png""#,
                Some("a; \"b\".png"),
            ),
            ("attachment; filename=\"ü.png\"", Some("ü.png")),
            (
                "attachment; filename=\"x\"; filename*=utf-8'en'%e2%82%ac%20r.txt",
                Some("€ r.txt"),
            ),
            // A broken or foreign encoding falls back to the plain name.
            ("a; filename=x; filename*=UTF-8''%zz", Some("x")),
            ("a; filename=x; filename*=UTF-8''%e", Some("x")),
            ("a; filename=x; filename*=UTF-8''%ff", Some("x")),
            ("a; filename=x; filename*=ISO-8859-1''%e9", Some("x")),
            ("attachment", None),
            ("filename=x", None),
            ("", None),
        ] {
            assert_eq!(read(value.as_bytes()).as_deref(), expected, "{value}");
        }
        assert_eq!(from_headers(&HeaderMap::new()), None);
    }

    #[test]
    fn dispositions_cannot_be_escaped() {
        for (name, expected) in [
            (
                "a b.png",
                "inline; filename=\"a b.png\"; filename*=UTF-8''a%20b.png",
            ),
            (
                "\"; filename=evil.exe; x=\"",
                "inline; filename=\"_; filename=evil.exe; x=_\"; filename*=UTF-8''%22%3B%20filename%3Devil.exe%3B%20x%3D%22",
            ),
            (
                "a\r\nX: y\\%41é",
                "inline; filename=\"a__X: y__41_\"; filename*=UTF-8''a%0D%0AX%3A%20y%5C%2541%C3%A9",
            ),
        ] {
            assert_eq!(disposition(true, name).to_str().unwrap(), expected);
        }
        let name = "Ünï \"q\"; 報告\u{202E}.pdf";
        let headers =
            HeaderMap::from_iter([(header::CONTENT_DISPOSITION, disposition(false, name))]);
        assert_eq!(from_headers(&headers).as_deref(), Some(name));
    }
}
