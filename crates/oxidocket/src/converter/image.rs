// SPDX-License-Identifier: MPL-2.0

//! The pictures in a document, by their first bytes. The preview pictures of
//! embedded objects are mostly EMF, WMF or the metafiles of `LibreOffice`.

use super::zip::{Refused, Unpacked};

pub struct Image {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
    pub media_type: &'static str,
}

/// `None`: not a picture of a type we know. SVG is not one of them: documents
/// have the same picture as PNG next to it.
pub fn read(input: Unpacked) -> Result<Option<Image>, Refused> {
    let bytes = input.bytes(usize::MAX)?;
    Ok(kind(&bytes).map(|(extension, media_type)| Image {
        bytes,
        extension,
        media_type,
    }))
}

fn kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    let begins = |with: &[u8]| bytes.starts_with(with);
    Some(if begins(b"\x89PNG\r\n\x1a\n") {
        ("png", "image/png")
    } else if begins(b"\xff\xd8\xff") {
        ("jpeg", "image/jpeg")
    } else if begins(b"GIF87a") || begins(b"GIF89a") {
        ("gif", "image/gif")
    } else if begins(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        ("webp", "image/webp")
    } else if begins(b"II*\0") || begins(b"MM\0*") {
        ("tiff", "image/tiff")
    } else if begins(b"BM") && bytes.get(6..10) == Some(&[0; 4]) {
        ("bmp", "image/bmp")
    } else if begins(b"\x01\0\0\0") && bytes.get(40..44) == Some(b" EMF") {
        ("emf", "image/x-emf")
    } else if begins(b"\xd7\xcd\xc6\x9a") || begins(b"\x01\0\x09\0\0") || begins(b"\x02\0\x09\0\0")
    {
        ("wmf", "image/x-wmf")
    } else if begins(b"VCLMTF") {
        (
            "svm",
            "application/x-openoffice-gdimetafile;windows_formatname=\"GDIMetaFile\"",
        )
    } else {
        return None;
    })
}
