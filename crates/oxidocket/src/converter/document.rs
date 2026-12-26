// SPDX-License-Identifier: MPL-2.0

//! What an office file really is.
//!
//! LibreOffice chooses its importer by the content, whatever name or type we
//! give, and some importers are more dangerous than others: spreadsheets have
//! a switch of their own. So a document is only sent if its content says what
//! it is without a doubt. It is a spreadsheet if anything says so.
//!
//! This reads the list of members of a zip file, and unpacks a single one (the
//! list of types) up to a small size. It is the only place where the server
//! looks into a file.

use std::io::Read as _;

const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const ODT: &str = "application/vnd.oasis.opendocument.text";
const ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";
const ODP: &str = "application/vnd.oasis.opendocument.presentation";
const OLE: &str = "application/x-ole-storage";

/// The list of the types of an Office document, and the most it may unpack to.
const CONTENT_TYPES: &str = "[content_types].xml";
const MAX_CONTENT_TYPES: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Spreadsheet,
    Presentation,
    /// Office before 2007: only the whole file tells.
    Unknown,
}

/// What a detected media type (`attachments::media`) says; `None` if such
/// files are not converted.
pub fn kind_of_type(media_type: &str) -> Option<Kind> {
    Some(match media_type {
        DOCX | ODT => Kind::Text,
        XLSX | ODS => Kind::Spreadsheet,
        PPTX | ODP => Kind::Presentation,
        OLE => Kind::Unknown,
        _ => return None,
    })
}

/// A document to convert.
pub struct Document {
    pub(super) bytes: Vec<u8>,
    pub(super) extension: &'static str,
    pub kind: Kind,
}

impl Document {
    /// `None`: damaged, protected by a password, or not a document. (Without
    /// the check LibreOffice takes a protected one for text, and makes many
    /// pages of noise.)
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let (kind, extension) = if bytes.starts_with(b"PK\x03\x04") {
            zip(&bytes)?
        } else {
            ole(&bytes)?
        };
        Some(Self {
            bytes,
            extension,
            kind,
        })
    }
}

/// Word, Excel and PowerPoint before 2007: a small file system, whose entries
/// have 128 bytes each and start with the name.
fn ole(bytes: &[u8]) -> Option<(Kind, &'static str)> {
    let has = |name: &str| {
        let mut wanted: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        wanted.extend([0, 0]);
        bytes
            .chunks_exact(128)
            .any(|entry| entry.starts_with(&wanted))
    };
    if has("EncryptedPackage") || has("EncryptionInfo") {
        None
    } else if has("Workbook") || has("Book") {
        // Also a text with a spreadsheet inside.
        Some((Kind::Spreadsheet, "xls"))
    } else if has("WordDocument") {
        Some((Kind::Text, "doc"))
    } else if has("PowerPoint Document") {
        Some((Kind::Presentation, "ppt"))
    } else {
        None
    }
}

fn zip(bytes: &[u8]) -> Option<(Kind, &'static str)> {
    let members = members(bytes)?;
    let named = |name: &str| {
        let mut found = members.iter().filter(|m| m.name.eq_ignore_ascii_case(name));
        (found.next(), found.next().is_some())
    };
    match (named("mimetype"), named(CONTENT_TYPES)) {
        ((Some(mimetype), false), (None, _)) => {
            let mimetype = mimetype.read(bytes)?;
            [
                (ODT, Kind::Text, "odt"),
                (ODS, Kind::Spreadsheet, "ods"),
                (ODP, Kind::Presentation, "odp"),
            ]
            .into_iter()
            .find(|(name, _, _)| name.as_bytes() == mimetype)
            .map(|(_, kind, extension)| (kind, extension))
        }
        ((None, _), (Some(types), false)) => {
            let types = String::from_utf8(types.read(bytes)?).ok()?;
            main_type(&types)
        }
        // Neither, both, or one of them twice: programs differ in what they take.
        _ => None,
    }
}

/// The type of the main part of an Office document.
fn main_type(types: &str) -> Option<(Kind, &'static str)> {
    let types = types.to_ascii_lowercase();
    // A type could be spelled with entities, or defined elsewhere.
    if types.contains('&') || types.contains("<!") {
        return None;
    }
    let main = |family: &str| {
        types
            .split(['"', '\''])
            .any(|value| value.contains(family) && value.contains(".main"))
    };
    if main("spreadsheetml") || main("ms-excel") {
        Some((Kind::Spreadsheet, "xlsx"))
    } else if main("wordprocessingml") || main("ms-word") {
        Some((Kind::Text, "docx"))
    } else if main("presentationml") || main("ms-powerpoint") {
        Some((Kind::Presentation, "pptx"))
    } else {
        None
    }
}

struct Member {
    name: String,
    deflated: bool,
    packed: usize,
    /// Where its local header is.
    at: usize,
}

impl Member {
    /// The content, if it is not too long.
    fn read(&self, zip: &[u8]) -> Option<Vec<u8>> {
        let header = zip.get(self.at..)?;
        if !header.starts_with(b"PK\x03\x04") {
            return None;
        }
        let start = 30 + usize::from(u16_at(header, 26)?) + usize::from(u16_at(header, 28)?);
        let packed = header.get(start..start.checked_add(self.packed)?)?;
        let mut out = Vec::new();
        if self.deflated {
            flate2::read::DeflateDecoder::new(packed)
                .take(MAX_CONTENT_TYPES + 1)
                .read_to_end(&mut out)
                .ok()?;
        } else {
            out.extend_from_slice(packed);
        }
        (out.len() as u64 <= MAX_CONTENT_TYPES).then_some(out)
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?)).ok()
}

/// The members a zip file lists at its end. Strict: whatever another program
/// could read differently (a second list, something after the list, an
/// encrypted member, 64-bit sizes) is not a document.
fn members(zip: &[u8]) -> Option<Vec<Member>> {
    const END: &[u8] = b"PK\x05\x06";
    let tail = zip.len().saturating_sub(22 + usize::from(u16::MAX));
    let mut ends = zip[tail..]
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == END);
    let end = tail + ends.next()?.0;
    if ends.next().is_some() || end + 22 + usize::from(u16_at(zip, end + 20)?) != zip.len() {
        return None;
    }
    let count = u16_at(zip, end + 10)?;
    let (size, start) = (u32_at(zip, end + 12)?, u32_at(zip, end + 16)?);
    if start.checked_add(size)? != end {
        return None;
    }
    let mut list = zip.get(start..end)?;
    let mut members = Vec::new();
    while !list.is_empty() {
        let encrypted = u16_at(list, 8)? & 1 == 1;
        let method = u16_at(list, 10)?;
        if !list.starts_with(b"PK\x01\x02") || encrypted || !matches!(method, 0 | 8) {
            return None;
        }
        let name = usize::from(u16_at(list, 28)?);
        let rest = usize::from(u16_at(list, 30)?) + usize::from(u16_at(list, 32)?);
        members.push(Member {
            name: String::from_utf8_lossy(list.get(46..46 + name)?).into_owned(),
            deflated: method == 8,
            packed: u32_at(list, 20)?,
            at: u32_at(list, 42)?,
        });
        list = list.get(46 + name + rest..)?;
    }
    (members.len() == usize::from(count)).then_some(members)
}
