// SPDX-License-Identifier: MPL-2.0

//! What a file is, from its first bytes. A name or a header is never believed,
//! and nothing is decoded or unpacked. The result is always one of the types
//! named here, so it is safe in a header. HTML and SVG are plain text.

pub const PDF: &str = "application/pdf";
const OCTETS: &str = "application/octet-stream";

/// The types a browser may show by itself. Everything else is a download.
const INLINE: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/avif",
];

pub fn is_inline(media_type: &str) -> bool {
    INLINE.contains(&media_type)
}

/// The media type of a file that begins with `head` (its first chunk).
pub fn detect(head: &[u8]) -> &'static str {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if head.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        "image/gif"
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else if is_avif(head) {
        "image/avif"
    } else if head.starts_with(b"%PDF-") {
        PDF
    } else if head.starts_with(b"PK\x03\x04") {
        zip_kind(head)
    } else if head.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        // Office documents before 2007.
        "application/x-ole-storage"
    } else if head.starts_with(b"{\\rtf") {
        "application/rtf"
    } else if is_text(head) {
        "text/plain"
    } else {
        OCTETS
    }
}

/// An ISO media file whose `ftyp` box names an AVIF brand.
fn is_avif(head: &[u8]) -> bool {
    let Some((size, rest)) = head.split_first_chunk::<4>() else {
        return false;
    };
    let size = usize::try_from(u32::from_be_bytes(*size)).unwrap_or(usize::MAX);
    let Some(brands) = rest.strip_prefix(b"ftyp") else {
        return false;
    };
    let brands = &brands[..brands.len().min(size.saturating_sub(8))];
    // The major brand, its version (no brand), then the compatible ones.
    brands
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .any(|(i, brand)| i != 1 && matches!(brand, b"avif" | b"avis"))
}

/// Office documents are zip files: tell them by the names of their members.
fn zip_kind(head: &[u8]) -> &'static str {
    const OOXML: [(&[u8], &str); 3] = [
        (
            b"word/",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        (
            b"xl/",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        (
            b"ppt/",
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
    ];
    const OPEN_DOCUMENT: [&str; 3] = [
        "application/vnd.oasis.opendocument.text",
        "application/vnd.oasis.opendocument.spreadsheet",
        "application/vnd.oasis.opendocument.presentation",
    ];
    // An OpenDocument file starts with a member `mimetype`, stored as it is.
    if let Some(rest) = head
        .get(30..)
        .and_then(|name| name.strip_prefix(b"mimetype"))
    {
        return OPEN_DOCUMENT
            .into_iter()
            .find(|kind| {
                rest.strip_prefix(kind.as_bytes())
                    .is_some_and(|after| after.starts_with(b"PK"))
            })
            .unwrap_or("application/zip");
    }
    head.windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"PK\x03\x04")
        .filter_map(|(at, _)| head.get(at + 30..))
        .find_map(|name| OOXML.iter().find(|(dir, _)| name.starts_with(dir)))
        .map_or("application/zip", |(_, kind)| kind)
}

/// UTF-8 without control characters that no text has. The last character may
/// be cut off by the end of the chunk.
fn is_text(head: &[u8]) -> bool {
    let text = match std::str::from_utf8(head) {
        Ok(text) => text,
        Err(e) if e.error_len().is_none() => {
            std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return false,
    };
    !text.is_empty()
        && !text
            .chars()
            .any(|c| c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c' | '\x1b'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(members: &[(&str, &str)]) -> Vec<u8> {
        members
            .iter()
            .flat_map(|(name, content)| {
                let mut out = b"PK\x03\x04".to_vec();
                out.extend([0; 26]);
                out.extend(name.as_bytes());
                out.extend(content.as_bytes());
                out
            })
            .collect()
    }

    #[test]
    fn types_come_from_the_content() {
        let docx = zip(&[
            ("[Content_Types].xml", "<Types/>"),
            ("word/document.xml", "x"),
        ]);
        let odt = zip(&[
            ("mimetype", "application/vnd.oasis.opendocument.text"),
            ("content.xml", "x"),
        ]);
        let odd = zip(&[("mimetype", "text/html"), ("a", "x")]);
        for (head, expected) in [
            (&b"\x89PNG\r\n\x1a\n<html><script>"[..], "image/png"),
            (b"\xff\xd8\xff\xe0JFIF", "image/jpeg"),
            (b"GIF89a<script>", "image/gif"),
            (b"{\\rtf1\\ansi", "application/rtf"),
            (b"RIFF\0\0\0\0WEBPVP8 ", "image/webp"),
            (b"RIFF\0\0\0\0WAVE", OCTETS),
            (b"\0\0\0\x1cftypavif\0\0\0\0mif1", "image/avif"),
            (b"\0\0\0\x18ftypmif1\0\0\0\0avif", "image/avif"),
            (b"\0\0\0\x10ftypmif1\0\0\0\0avif", OCTETS),
            (b"\0\0\0\x14ftypmif1avifheic", OCTETS),
            (b"\0\0\0\x18ftypisom\0\0\0\0mp42", OCTETS),
            (b"%PDF-1.7", "application/pdf"),
            (b" %PDF-1.7", "text/plain"),
            (b"<!DOCTYPE html><script>alert(1)</script>", "text/plain"),
            (
                b"<svg xmlns='http://www.w3.org/2000/svg' onload='x()'/>",
                "text/plain",
            ),
            ("caf\u{e9}".as_bytes(), "text/plain"),
            (b"caf\xc3", "text/plain"),
            (b"caf\xe9 x", OCTETS),
            (b"a\0b", OCTETS),
            (b"", OCTETS),
            (b"MZ\x90\0", OCTETS),
            (
                b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",
                "application/x-ole-storage",
            ),
            (b"PK\x03\x04", "application/zip"),
            (&odd, "application/zip"),
            (
                &docx,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            (&odt, "application/vnd.oasis.opendocument.text"),
        ] {
            assert_eq!(detect(head), expected, "{}", head.escape_ascii());
        }
    }

    #[test]
    fn only_the_five_image_types_are_inline() {
        for kind in [
            "text/plain",
            "application/pdf",
            "image/svg+xml",
            "text/html",
            OCTETS,
        ] {
            assert!(!is_inline(kind), "{kind}");
        }
        assert!(INLINE.into_iter().all(is_inline));
    }
}
