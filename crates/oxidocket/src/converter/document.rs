// SPDX-License-Identifier: MPL-2.0

//! What the converter gets.
//!
//! `LibreOffice` chooses its importer by the content, and some importers are
//! more dangerous than others. Looking for what is dangerous always misses a
//! disguise. So texts and presentations in the open formats are taken apart and
//! made again from the parts we know ([`ooxml`], [`odf`]): what comes out
//! cannot be a spreadsheet, or have one inside. All other formats cannot be
//! treated so. They are sent as they are, and only if an administrator allowed
//! that (`unsafe_previews_enabled`).

use super::{
    Failure, odf, ooxml,
    zip::{Archive, Budget, Refused},
};

/// What a rebuilt document may take. The converter accepts 30 MB.
const MAX_REBUILT: usize = 28 << 20;

const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const ODT: &str = "application/vnd.oasis.opendocument.text";
const ODP: &str = "application/vnd.oasis.opendocument.presentation";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";
const RTF: &str = "application/rtf";
const OLE: &str = "application/x-ole-storage";

/// How files of a type are converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Safety {
    /// Made again from known parts.
    Rebuilt,
    /// Spreadsheets, and the formats before 2007: sent as they are.
    Unsafe,
}

/// What a detected media type (`attachments::media`) says; `None` if such
/// files are not converted.
pub fn safety(media_type: &str) -> Option<Safety> {
    match media_type {
        DOCX | PPTX | ODT | ODP => Some(Safety::Rebuilt),
        XLSX | ODS | RTF | OLE => Some(Safety::Unsafe),
        _ => None,
    }
}

/// A document to convert.
pub struct Document {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
    /// Something was left out that readers would see.
    pub incomplete: bool,
}

/// A document made again.
pub struct Rebuilt {
    pub bytes: Vec<u8>,
    /// See [`Document::incomplete`].
    pub incomplete: bool,
}

impl Document {
    /// Get `bytes`, detected as `media_type`, ready for the converter. Takes
    /// time and memory: not for an async thread.
    pub fn new(media_type: &str, bytes: Vec<u8>) -> Result<Self, Failure> {
        let extension = match media_type {
            DOCX => return rebuilt("docx", ooxml::rebuild, false, &bytes),
            PPTX => return rebuilt("pptx", ooxml::rebuild, true, &bytes),
            ODT => return rebuilt("odt", odf::rebuild, false, &bytes),
            ODP => return rebuilt("odp", odf::rebuild, true, &bytes),
            XLSX => "xlsx",
            ODS => "ods",
            RTF => "rtf",
            OLE => ole(&bytes).ok_or(Failure::Unreadable)?,
            _ => return Err(Failure::Unreadable),
        };
        Ok(Self {
            bytes,
            extension,
            incomplete: false,
        })
    }
}

type Rebuild = fn(&Archive, &Budget, bool, usize) -> Result<Rebuilt, Refused>;

fn rebuilt(
    extension: &'static str,
    rebuild: Rebuild,
    presentation: bool,
    bytes: &[u8],
) -> Result<Document, Failure> {
    let made = Archive::new(bytes)
        .and_then(|archive| rebuild(&archive, &Budget::new(), presentation, MAX_REBUILT))
        .map_err(|refused| match refused {
            Refused::Broken => Failure::Unreadable,
            Refused::TooMuch => Failure::OutOfMemory,
            Refused::TooLong => Failure::Timeout,
        })?;
    Ok(Document {
        bytes: made.bytes,
        extension,
        incomplete: made.incomplete,
    })
}

/// The extension for a file from before 2007: a small file system, whose
/// entries have 128 bytes each and start with the name. Only a hint, nothing is
/// kept away by it. `None`: protected by a password (`LibreOffice` takes that
/// for text, and makes many pages of noise), or another program's.
fn ole(bytes: &[u8]) -> Option<&'static str> {
    let (entries, _) = bytes.as_chunks::<128>();
    let has = |name: &str| {
        let wanted: Vec<u8> = name
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        entries
            .iter()
            .any(|entry| entry[..wanted.len()].eq_ignore_ascii_case(&wanted))
    };
    if has("EncryptedPackage") || has("EncryptionInfo") {
        None
    } else if has("Workbook") || has("Book") {
        Some("xls")
    } else if has("WordDocument") {
        Some("doc")
    } else if has("PowerPoint Document") {
        Some("ppt")
    } else {
        None
    }
}
