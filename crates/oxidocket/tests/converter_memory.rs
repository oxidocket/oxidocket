// SPDX-License-Identifier: MPL-2.0

//! How much memory the server needs to make a document again. A small file can
//! unpack to very much, and grow when it is written: it must not matter. All in
//! one test, because the counter is one for the process.
#![allow(clippy::unwrap_used, clippy::format_collect)]

mod common;
mod converter_support;

use converter_support::{OFFICE, open_document, relations, word, zip};
use oxidocket::{
    attachments::media,
    converter::{Document, Failure},
};
use peak_alloc::PeakAlloc;

#[global_allocator]
static MEMORY: PeakAlloc = PeakAlloc;

const MIB: usize = 1 << 20;
/// Besides the file itself and the result: the largest tag, a few times over.
const MOST: usize = 24 * MIB;

/// Make `bytes` again, and say what that took besides them.
fn peak(bytes: Vec<u8>) -> (Result<usize, Failure>, usize) {
    let media_type = media::detect(&bytes);
    let before = MEMORY.current_usage();
    MEMORY.reset_peak_usage();
    let made = Document::new(media_type, bytes).map(|document| document.bytes.len());
    (made, MEMORY.peak_usage() - before)
}

#[test]
fn a_small_file_never_takes_much_memory() {
    // Written, each of these characters is 4 to 6 times as long.
    let quotes = format!("<w:p w:a='{}'/>", "\"".repeat(3 * MIB)).repeat(40);
    let text = format!("<w:t>{}</w:t>", ">".repeat(3 * MIB)).repeat(40);
    // Things of which there can be very many.
    let relation = |n: u32| format!("<Relationship Id='a{n}' Type='t' Target='u{n}'/>");
    let many: String = (0..500_000).map(relation).collect();
    let many = format!(
        "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>{many}</Relationships>"
    );
    let missing: String = (0..500_000)
        .map(|n| format!("<draw:image xlink:href='u{n}'/>"))
        .collect();
    // Names that stay open, each with what is in the next one.
    let names: Vec<String> = (0..60)
        .map(|n| format!("w:a{n}{}", "a".repeat(3 * MIB)))
        .collect();
    let open: String = names.iter().map(|name| format!("<{name}>")).collect();
    let close: String = names
        .iter()
        .rev()
        .map(|name| format!("</{name}>"))
        .collect();
    // One picture that is almost all of what may be unpacked.
    let list = relations(&[("rId1", "image", "a.png")]);
    let picture = [&b"\x89PNG\r\n\x1a\n"[..], &vec![0; 240 * MIB]].concat();
    let long = "a".repeat(60_000);
    let entries: Vec<String> = (0..400).map(|n| format!("{n}{long}")).collect();
    let members: Vec<_> = entries
        .iter()
        .map(|n| (n.as_str(), &b""[..], true))
        .collect();

    let files = [
        ("quotes", word(&quotes, &[]), None),
        ("text", word(&text, &[]), None),
        (
            "relations",
            word("", &[("word/_rels/document.xml.rels", many.as_bytes())]),
            None,
        ),
        (
            "missing pictures",
            open_document("text", &missing, &[]),
            None,
        ),
        ("open names", word(&format!("{open}{close}"), &[]), None),
        (
            "picture",
            word(
                "<a:blip r:embed=\"rId1\"/>",
                &[
                    ("word/_rels/document.xml.rels", list.as_bytes()),
                    ("word/a.png", &picture),
                ],
            ),
            None,
        ),
        (
            "ordinary",
            word(
                &format!("<w:p {OFFICE}><w:t>a</w:t></w:p>").repeat(20_000),
                &[],
            ),
            Some(()),
        ),
    ];
    drop((quotes, text, many, missing, open, close, names, picture));
    for (name, bytes, good) in files {
        let size = bytes.len();
        let (made, peak) = peak(bytes);
        println!("{name}: {size} bytes, {} MiB, {made:?}", peak / MIB);
        assert!(peak < MOST, "{name}: {} MiB", peak / MIB);
        if good.is_some() {
            assert!(made.is_ok(), "{name}");
        }
    }
    // Long names in the list of members. It has no type that we would detect.
    let bytes = zip(&members);
    let before = MEMORY.current_usage();
    MEMORY.reset_peak_usage();
    let made = Document::new(media::detect(&word("", &[])), bytes);
    assert_eq!(made.err(), Some(Failure::Unreadable));
    assert!(MEMORY.peak_usage() - before < 8 * MIB);
}
