// SPDX-License-Identifier: MPL-2.0

//! What the document converter gets of a document: a new one, made from the
//! parts we know. In each test `SECRET` marks what must not get there.
#![allow(clippy::unwrap_used)]

mod common;
mod converter_support;

use std::collections::BTreeMap;

use converter_support::{
    Answer, Fake, OFFICE, OPEN, docx, open_document, package, pdf, pptx, relations, unzip, word,
    zip,
};
use oxidocket::{
    attachments::media,
    converter::{Converter, Document, Failure, Safety, safety},
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe picture";

/// The members of the document that is made from `bytes`.
fn rebuilt(bytes: Vec<u8>) -> Result<BTreeMap<String, String>, Failure> {
    let media_type = media::detect(&bytes);
    assert_eq!(safety(media_type), Some(Safety::Rebuilt), "{media_type}");
    Document::new(media_type, bytes).map(|document| {
        let members = unzip(&document.bytes);
        for (name, content) in &members {
            assert!(!content.contains("SECRET"), "{name}: {content}");
        }
        members
    })
}

fn names(members: &BTreeMap<String, String>) -> Vec<&str> {
    members.keys().map(String::as_str).collect()
}

/// What an XML part has after the declaration and the first tag.
fn inside(xml: &str) -> &str {
    let start = xml.find("?>").unwrap() + 2;
    let start = start + xml[start..].find('>').unwrap() + 1;
    &xml[start..xml.rfind("</").unwrap()]
}

#[test]
fn an_ordinary_text_keeps_what_readers_see() {
    let main = relations(&[
        ("rId1", "styles", "styles.xml"),
        ("rId2", "image", "media/image%201.png"),
        ("rId3", "header", "/word/header1.xml"),
        ("rId4", "chart", "charts/chart1.xml"),
        ("rId5", "hyperlink", "https://SECRET.example/"),
    ]);
    let header = relations(&[("rId1", "image", "media/image 1.png")]);
    let chart = relations(&[("rId1", "package", "../embeddings/SECRET.xlsx")]);
    let part = |name: &str, content: &str| format!("<{name} {OFFICE}>{content}</{name}>");
    let chart_xml = part(
        "c:chartSpace",
        "<c:v>cached</c:v><c:externalData r:id=\"rId1\"><c:autoUpdate/></c:externalData>",
    );
    let members = rebuilt(word(
        "<w:p><a:blip r:embed=\"rId2\"/><w:hyperlink r:id=\"rId5\"><w:r><w:t>a link</w:t></w:r></w:hyperlink><c:chart r:id=\"rId4\"/></w:p><w:headerReference w:type=\"default\" r:id=\"rId3\"/>",
        &[
            ("word/_rels/document.xml.rels", main.as_bytes()),
            ("word/styles.xml", part("w:styles", "<w:style/>").as_bytes()),
            ("word/media/image 1.png", PNG),
            ("word/header1.xml", part("w:hdr", "<v:imagedata r:id=\"rId1\" src=\"SECRET\"/>").as_bytes()),
            ("word/_rels/header1.xml.rels", header.as_bytes()),
            ("word/charts/chart1.xml", chart_xml.as_bytes()),
            ("word/charts/_rels/chart1.xml.rels", chart.as_bytes()),
            ("word/embeddings/SECRET.xlsx", b"PK\x03\x04SECRET"),
        ],
    ))
    .unwrap();
    assert_eq!(
        names(&members),
        [
            "[Content_Types].xml",
            "_rels/.rels",
            "charts/chart.xml",
            "media/image.png",
            "word/_rels/document.xml.rels",
            "word/_rels/header.xml.rels",
            "word/document.xml",
            "word/header.xml",
            "word/styles.xml",
        ]
    );
    assert_eq!(
        inside(&members["word/document.xml"]),
        "<w:body><w:p><a:blip r:embed=\"rId2\"/><w:hyperlink><w:r><w:t>a link</w:t></w:r></w:hyperlink><c:chart r:id=\"rId4\"/></w:p><w:headerReference w:type=\"default\" r:id=\"rId3\"/></w:body>"
    );
    assert_eq!(
        inside(&members["word/header.xml"]),
        "<v:imagedata r:id=\"rId1\"/>"
    );
    assert_eq!(inside(&members["charts/chart.xml"]), "<c:v>cached</c:v>");
    assert!(members["word/_rels/document.xml.rels"].contains("Target=\"/media/image.png\""));
    assert!(members["media/image.png"].contains("the picture"));
    let types = &members["[Content_Types].xml"];
    assert_eq!(types.matches("<Override").count(), 5);
    assert!(types.contains("<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>"));
}

/// The three ways in which a workbook got through when we looked for them.
#[test]
fn no_workbook_gets_through() {
    // 1. The types in an encoding that we did not know, and a decoy.
    let types = br#"<?xml version="1.0" encoding="UTF-7"?><Types><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.+AHM-preadsheetml.sheet.main+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let workbook = format!("<x:workbook {OFFICE}>SECRET</x:workbook>");
    let root = relations(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let disguised = |decoy: &str| {
        zip(&[
            ("[Content_Types].xml", types, true),
            ("_rels/.rels", root.as_bytes(), true),
            ("word/document.xml", decoy.as_bytes(), true),
            ("xl/workbook.xml", workbook.as_bytes(), true),
        ])
    };
    let decoy = format!("<w:document {OFFICE}/>");
    assert_eq!(rebuilt(disguised(&decoy)), Err(Failure::Unreadable));
    // The root names both: only what is a text counts.
    let both = relations(&[
        ("rId1", "officeDocument", "xl/workbook.xml"),
        ("rId2", "officeDocument", "word/document.xml"),
    ]);
    let two = zip(&[
        ("_rels/.rels", both.as_bytes(), true),
        ("word/document.xml", decoy.as_bytes(), true),
        ("xl/workbook.xml", workbook.as_bytes(), true),
    ]);
    assert_eq!(rebuilt(two), Err(Failure::Unreadable));

    // 2. Embedded in an ordinary text, under any name and with any relation.
    let picture = [PNG, b"PK\x03\x04SECRET"].concat();
    for (relation, name) in [
        ("package", "embeddings/a.xlsx"),
        ("oleObject", "embeddings/a.bin"),
        ("aFChunk", "a.docx"),
        ("image", "media/a.png"),
        ("chart", "charts/a.xml"),
        ("subDocument", "a.docx"),
        ("attachedTemplate", "a.dotx"),
        (
            "http://schemas.microsoft.com/office/2006/relationships/vbaProject",
            "vbaProject.bin",
        ),
        ("control", "activeX/a.xml"),
        ("font", "fonts/a.odttf"),
        ("customXml", "../customXml/a.xml"),
    ] {
        let list = relations(&[
            ("rId1", relation, name),
            ("rId2", "image", "media/preview.png"),
        ]);
        let members = rebuilt(word(
            "<w:p><w:object><v:shape><v:imagedata r:id=\"rId2\"/></v:shape><o:OLEObject ProgID=\"Excel.Sheet.12\" r:id=\"rId1\"/></w:object><w:altChunk r:id=\"rId1\"/><w:control r:id=\"rId1\"/><w:subDoc r:id=\"rId1\"/></w:p>",
            &[
                ("word/_rels/document.xml.rels", list.as_bytes()),
                (&format!("word/{name}"), b"PK\x03\x04SECRET"),
                ("customXml/a.xml", b"SECRET"),
                ("word/media/preview.png", PNG),
            ],
        ))
        .unwrap();
        assert_eq!(
            names(&members),
            [
                "[Content_Types].xml",
                "_rels/.rels",
                "media/image.png",
                "word/_rels/document.xml.rels",
                "word/document.xml",
            ],
            "{relation}"
        );
        assert_eq!(
            inside(&members["word/document.xml"]),
            "<w:body><w:p><w:object><v:shape><v:imagedata r:id=\"rId2\"/></v:shape></w:object></w:p></w:body>",
            "{relation}"
        );
    }
    // A picture with a workbook behind it is a picture. Nothing that would
    // open it as something else may name it.
    let list = relations(&[("rId1", "image", "media/a.png")]);
    let members = Document::new(
        media::detect(&docx("")),
        word(
            "<o:OLEObject r:id=\"rId1\"/><p:oleObj r:id=\"rId1\"><p:pic/></p:oleObj><w:altChunk r:id=\"rId1\"/><c:chart r:id=\"rId1\"/><a:blip r:link=\"rId1\"/>",
            &[
                ("word/_rels/document.xml.rels", list.as_bytes()),
                ("word/media/a.png", &picture),
            ],
        ),
    )
    .map(|d| unzip(&d.bytes))
    .unwrap();
    assert_eq!(
        inside(&members["word/document.xml"]),
        "<w:body><p:oleObj><p:pic/></p:oleObj><a:blip/></w:body>"
    );

    // 3. An old one is never taken for anything else: the whole format is unsafe.
    let old = converter_support::ole(&["WORKBOOK", "WordDocument"]);
    assert_eq!(safety(media::detect(&old)), Some(Safety::Unsafe));
}

#[test]
fn a_presentation_is_made_of_its_slides() {
    let main = format!(
        "<p:presentation {OFFICE}><p:sldMasterIdLst><p:sldMasterId r:id=\"m\"/></p:sldMasterIdLst><p:sldIdLst><p:sldId r:id=\"a\"/><p:sldId r:id=\"b\"/><p:sldId r:id=\"m\"/></p:sldIdLst></p:presentation>"
    );
    let list = relations(&[
        ("a", "slide", "slides/slide1.xml"),
        ("b", "slide", "slides/missing.xml"),
        ("m", "slideMaster", "slideMasters/m.xml"),
        ("n", "notesMaster", "SECRET.xml"),
    ]);
    // A master and its layout name each other.
    let master = relations(&[("rId1", "slideLayout", "../slideLayouts/l.xml")]);
    let layout = relations(&[("rId1", "slideMaster", "../slideMasters/m.xml")]);
    let slide = relations(&[
        ("rId1", "slideLayout", "../slideLayouts/l.xml"),
        ("rId2", "oleObject", "../embeddings/SECRET.xlsx"),
        ("rId3", "video", "SECRET:video"),
        ("rId4", "comments", "../comments/c.xml"),
    ]);
    let part = |name: &str| format!("<p:{name} {OFFICE}/>");
    let members = rebuilt(package(
        "ppt/presentation.xml",
        &main,
        &[
            ("ppt/_rels/presentation.xml.rels", list.as_bytes()),
            ("ppt/slides/slide1.xml", part("sld").as_bytes()),
            ("ppt/slides/_rels/slide1.xml.rels", slide.as_bytes()),
            ("ppt/slideMasters/m.xml", part("sldMaster").as_bytes()),
            ("ppt/slideMasters/_rels/m.xml.rels", master.as_bytes()),
            ("ppt/slideLayouts/l.xml", part("sldLayout").as_bytes()),
            ("ppt/slideLayouts/_rels/l.xml.rels", layout.as_bytes()),
            // Not what a relation of this type leads to in Word.
            ("ppt/comments/c.xml", part("cmLst").as_bytes()),
            ("ppt/embeddings/SECRET.xlsx", b"PK\x03\x04SECRET"),
        ],
    ))
    .unwrap();
    assert_eq!(members.len(), 10, "{:?}", names(&members));
    assert_eq!(
        inside(&members["ppt/presentation.xml"]),
        "<p:sldMasterIdLst><p:sldMasterId r:id=\"m\"/></p:sldMasterIdLst><p:sldIdLst><p:sldId r:id=\"a\"/></p:sldIdLst>"
    );
    assert!(rebuilt(pptx()).is_ok());
    // One that says it is a text.
    let wrong = package("word/document.xml", &main, &[]);
    assert_eq!(rebuilt(wrong), Err(Failure::Unreadable));
}

/// What names nothing, or something that we leave out, does not take what
/// readers see with it.
#[test]
fn drawings_keep_what_readers_see() {
    let slide = format!(
        "<p:sld {OFFICE}><a:hlinkClick r:id=\"\"/><p:control r:id=\"rId1\"/><p:oleObj r:id=\"rId1\"><p:pic><a:blip r:embed=\"rId2\"/></p:pic></p:oleObj><dgm:relIds xmlns:dgm=\"http://schemas.openxmlformats.org/drawingml/2006/diagram\" r:lo=\"rId3\"/><lc:lockedCanvas xmlns:lc=\"http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas\"><a:sp/></lc:lockedCanvas></p:sld>"
    );
    let layout = "<dgm:layoutDef xmlns:dgm=\"http://schemas.openxmlformats.org/drawingml/2006/diagram\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><dgm:shape type=\"rect\" r:blip=\"\"><dgm:adjLst/></dgm:shape><dgm:shape r:blip=\"SECRET\"/></dgm:layoutDef>";
    let main = format!("<p:presentation {OFFICE}><p:sldId r:id=\"a\"/></p:presentation>");
    let list = relations(&[("a", "slide", "slide.xml")]);
    let parts = relations(&[
        ("rId1", "control", "SECRET.xml"),
        ("rId2", "image", "a.png"),
        ("rId3", "diagramLayout", "layout.xml"),
    ]);
    let members = rebuilt(package(
        "ppt/presentation.xml",
        &main,
        &[
            ("ppt/_rels/presentation.xml.rels", list.as_bytes()),
            ("ppt/slide.xml", slide.as_bytes()),
            ("ppt/_rels/slide.xml.rels", parts.as_bytes()),
            ("ppt/a.png", PNG),
            ("ppt/layout.xml", layout.as_bytes()),
            ("ppt/SECRET.xml", b"SECRET"),
        ],
    ))
    .unwrap();
    let slide = inside(&members["ppt/slides/slide.xml"]);
    assert!(
        slide.starts_with("<a:hlinkClick/><p:oleObj><p:pic><a:blip r:embed=\"rId2\"/></p:pic></p:oleObj><dgm:relIds"),
        "{slide}"
    );
    assert!(slide.contains("<a:sp/></lc:lockedCanvas>"), "{slide}");
    assert_eq!(
        inside(&members["diagrams/layout.xml"]),
        "<dgm:shape type=\"rect\"><dgm:adjLst/></dgm:shape>"
    );
}

/// Programs take the first alternative whose namespaces they know. We must not
/// leave out what makes it work and keep the rest.
#[test]
fn an_alternative_with_unknown_parts_is_left_out() {
    let members = rebuilt(word(
        "<mc:AlternateContent xmlns:n=\"urn:new\"><mc:Choice Requires=\"n\"><n:new>SECRET</n:new></mc:Choice><mc:Choice Requires=\"v n\">SECRET</mc:Choice><mc:Choice Requires=\"v\"><v:rect/></mc:Choice><mc:Fallback><w:t>old</w:t></mc:Fallback></mc:AlternateContent><w:p mc:Ignorable=\"n v w\" xmlns:n=\"urn:new\" n:id=\"SECRET\"/>",
        &[],
    ))
    .unwrap();
    assert_eq!(
        inside(&members["word/document.xml"]),
        "<w:body><mc:AlternateContent><mc:Choice Requires=\"v\"><v:rect/></mc:Choice><mc:Fallback><w:t>old</w:t></mc:Fallback></mc:AlternateContent><w:p mc:Ignorable=\"v w\"/></w:body>"
    );
}

#[test]
fn an_open_document_keeps_only_its_text_and_pictures() {
    let body = concat!(
        "<text:p>text <text:a xlink:href=\"https://SECRET.example\">a link</text:a><text:a xlink:href=\"#here\">here</text:a></text:p>",
        "<draw:frame><draw:object xlink:href=\"./Object 1\"/><draw:image xlink:href=\"./ObjectReplacements/Object%201\"/></draw:frame>",
        "<draw:frame><draw:object><office:document office:mimetype=\"application/vnd.oasis.opendocument.spreadsheet\">SECRET</office:document></draw:object></draw:frame>",
        "<draw:frame><draw:object-ole><office:binary-data>SECRET</office:binary-data></draw:object-ole><draw:plugin xlink:href=\"SECRET\"/><draw:applet/><draw:floating-frame xlink:href=\"SECRET\"/></draw:frame>",
        "<draw:frame><draw:image xlink:href=\"Object 1/content.xml\"/><draw:image><office:binary-data>SECRET</office:binary-data></draw:image></draw:frame>",
        "<text:section><text:section-source xlink:href=\"SECRET.ods\"/><office:dde-source office:dde-application=\"SECRET\"/></text:section>",
        "<table:table><table:table-source xlink:href=\"SECRET.ods\"/></table:table>",
        "<office:forms><form:form xlink:href=\"SECRET\"/></office:forms><office:spreadsheet>SECRET</office:spreadsheet>",
        "<office:event-listeners>SECRET</office:event-listeners>",
        "<text:p><text:script>SECRET</text:script><loext:page-name>1</loext:page-name></text:p>",
        "<loext:table><loext:table-column/><loext:table-row><loext:table-cell>a cell</loext:table-cell><loext:covered-table-cell/></loext:table-row></loext:table>",
    );
    let settings = format!(
        "<office:document-settings {OPEN}><office:settings><config:config-item config:name=\"a\" config:type=\"int\">1</config:config-item><config:config-item config:type=\"base64Binary\">SECRET</config:config-item></office:settings></office:document-settings>"
    );
    let members = rebuilt(open_document(
        "text",
        body,
        &[
            ("settings.xml", settings.as_bytes()),
            ("ObjectReplacements/Object 1", PNG),
            ("Object 1/content.xml", b"SECRET"),
            ("Basic/script.xml", b"SECRET"),
            ("META-INF/manifest.xml", b"SECRET"),
        ],
    ))
    .unwrap();
    assert_eq!(
        names(&members),
        [
            "META-INF/manifest.xml",
            "Pictures/1.png",
            "content.xml",
            "mimetype",
            "settings.xml"
        ]
    );
    assert_eq!(
        inside(&members["content.xml"]),
        concat!(
            "<office:body><office:text>",
            "<text:p>text <text:a>a link</text:a><text:a xlink:href=\"#here\">here</text:a></text:p>",
            "<draw:frame><draw:image xlink:href=\"Pictures/1.png\"/></draw:frame><draw:frame></draw:frame><draw:frame></draw:frame>",
            "<draw:frame><draw:image></draw:image></draw:frame>",
            "<text:section><text:section-source/></text:section><table:table><table:table-source/></table:table>",
            "<text:p><loext:page-name>1</loext:page-name></text:p>",
            "<loext:table><loext:table-column/><loext:table-row><loext:table-cell>a cell</loext:table-cell><loext:covered-table-cell/></loext:table-row></loext:table>",
            "</office:text></office:body>",
        )
    );
    assert_eq!(
        inside(&members["settings.xml"]),
        "<office:settings><config:config-item config:name=\"a\" config:type=\"int\">1</config:config-item></office:settings>"
    );
    assert_eq!(
        members["META-INF/manifest.xml"]
            .matches("<manifest:file-entry")
            .count(),
        4
    );
}

/// A name has a meaning, not a spelling: two addresses on one element are never
/// told apart by the prefix.
#[test]
fn a_second_address_cannot_hide_behind_another_prefix() {
    const LINK: &str = "xmlns:y=\"http://www.w3.org/1999/xlink\"";
    let picture: &[(&str, &[u8])] = &[("Pictures/a.png", PNG)];
    for element in [
        format!("<draw:image {LINK} xlink:href=\"Pictures/a.png\" y:href=\"file:///SECRET\"/>"),
        format!("<draw:image {LINK} y:href=\"file:///SECRET\" xlink:href=\"Pictures/a.png\"/>"),
        format!("<text:section-source {LINK} xlink:href=\"#a\" y:href=\"SECRET\"/>"),
    ] {
        let bytes = open_document("text", &element, picture);
        assert_eq!(rebuilt(bytes), Err(Failure::Unreadable), "{element}");
    }
    // Alone it is what it means, and is written with our prefix.
    let element =
        format!("<draw:image {LINK} y:href=\"Pictures/a.png\"/><text:a {LINK} y:href=\"SECRET\"/>");
    let members = rebuilt(open_document("text", &element, picture)).unwrap();
    assert_eq!(
        inside(&members["content.xml"]),
        "<office:body><office:text><draw:image xlink:href=\"Pictures/1.png\"/><text:a/></office:text></office:body>"
    );
    // The same in Office files, also with the other URI of a namespace.
    let list = relations(&[("rId1", "image", "a.png")]);
    for uri in [
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
    ] {
        let blip = |attributes: &str| {
            rebuilt(word(
                &format!("<a:blip xmlns:y=\"{uri}\" {attributes}/>"),
                &[
                    ("word/_rels/document.xml.rels", list.as_bytes()),
                    ("word/a.png", PNG),
                ],
            ))
        };
        let both = blip("r:embed=\"rId1\" y:embed=\"SECRET\"");
        assert_eq!(both, Err(Failure::Unreadable));
        let members = blip("y:embed=\"rId1\"").unwrap();
        assert_eq!(
            inside(&members["word/document.xml"]),
            "<w:body><a:blip r:embed=\"rId1\"/></w:body>"
        );
    }
}

/// Files within an attribute or a value, and addresses outside that look as if
/// they were in the package.
#[test]
fn nothing_hides_in_attributes_values_or_relations() {
    let list = relations(&[
        ("rId1", "image", "media/a.png"),
        ("rId2", "image", "media/b.png"),
    ])
    .replace("media/b.png\"", "media/b.png\" TargetMode=\"External\"");
    let custom = "<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/custom-properties\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\"><property name=\"a\"><vt:blob>SECRET</vt:blob><vt:stream>SECRET</vt:stream><vt:vstream>SECRET</vt:vstream><vt:oblob>SECRET</vt:oblob><vt:cf>SECRET</vt:cf><vt:lpwstr>text</vt:lpwstr></property></Properties>";
    let root = relations(&[
        ("rId1", "officeDocument", "word/document.xml"),
        ("rId2", "custom-properties", "custom.xml"),
    ]);
    let main = format!(
        "<w:document {OFFICE}><v:shape o:gfxdata=\"SECRET\" o:href=\"SECRET\" o:spid=\"a\"><v:imagedata r:id=\"rId1\" o:relid=\"SECRET\"/></v:shape><o:OLEObject ProgID=\"SECRET\"/><a:blip r:embed=\"rId2\"/></w:document>"
    );
    let members = rebuilt(zip(&[
        ("_rels/.rels", root.as_bytes(), true),
        ("word/document.xml", main.as_bytes(), true),
        ("word/_rels/document.xml.rels", list.as_bytes(), true),
        ("word/media/a.png", PNG, true),
        ("word/media/b.png", b"\x89PNG\r\n\x1a\nSECRET", true),
        ("custom.xml", custom.as_bytes(), true),
    ]))
    .unwrap();
    assert_eq!(
        inside(&members["word/document.xml"]),
        "<v:shape o:spid=\"a\"><v:imagedata r:id=\"rId1\"/></v:shape><a:blip/>"
    );
    assert_eq!(
        inside(&members["docProps/custom.xml"]),
        "<cust:property name=\"a\"><vt:lpwstr>text</vt:lpwstr></cust:property>"
    );
}

/// People should know if a preview lacks something, and not be bothered if it
/// does not.
#[test]
fn it_is_known_when_readers_miss_something() {
    let list = relations(&[
        ("rId1", "image", "a.png"),
        ("rId2", "chart", "SECRET.xml"),
        ("rId3", "oleObject", "SECRET.bin"),
    ]);
    let files: &[(&str, &[u8])] = &[
        ("word/_rels/document.xml.rels", list.as_bytes()),
        ("word/a.png", PNG),
        ("word/SECRET.bin", b"SECRET"),
        ("Pictures/a.png", PNG),
        ("Object 1/content.xml", b"SECRET"),
    ];
    let incomplete = |bytes: Vec<u8>| {
        Document::new(media::detect(&bytes), bytes)
            .unwrap()
            .incomplete
    };
    for (body, expected) in [
        ("<w:hyperlink r:id=\"rId9\"/>", false),
        (
            "<w:object><v:imagedata r:id=\"rId1\"/><o:OLEObject r:id=\"rId3\"/></w:object>",
            false,
        ),
        (
            "<w:object><v:imagedata r:id=\"rId9\"/><o:OLEObject r:id=\"rId3\"/></w:object>",
            true,
        ),
        ("<a:blip r:embed=\"rId1\" r:link=\"rId9\"/>", false),
        ("<a:blip r:embed=\"rId9\"/>", true),
        ("<c:chart r:id=\"rId2\"/>", true),
        ("<p:control r:id=\"rId3\"/>", true),
        (
            "<mc:Choice xmlns:cx1=\"http://schemas.microsoft.com/office/drawing/2015/9/8/chartex\" Requires=\"cx1\"/>",
            true,
        ),
        (
            "<a:graphicData uri=\"http://schemas.microsoft.com/office/drawing/2014/chartex\"><cx:chart xmlns:cx=\"http://schemas.microsoft.com/office/drawing/2014/chartex\" r:id=\"rId2\"/></a:graphicData>",
            true,
        ),
        (
            "<a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl/></a:graphicData>",
            false,
        ),
        ("<mc:Choice xmlns:n=\"urn:new\" Requires=\"n\"/>", false),
    ] {
        assert_eq!(incomplete(word(body, files)), expected, "{body}");
    }
    // The comments on slides are never shown.
    let list = relations(&[("rId1", "comments", "c.xml")]);
    assert!(!incomplete(word(
        "",
        &[
            ("word/_rels/document.xml.rels", list.as_bytes()),
            ("word/c.xml", b"<cmLst/>"),
        ]
    )));
    // A part that is there, but damaged.
    let damaged = [files, &[("word/SECRET.xml", b"SECRET")]].concat();
    assert!(incomplete(word("<c:chart r:id=\"rId2\"/>", &damaged)));
    let object = "<draw:object xlink:href=\"Object 1\"/>";
    let picture = |name: &str| format!("<draw:image xlink:href=\"Pictures/{name}\"/>");
    let frame = |inside: &str| format!("<draw:frame>{inside}</draw:frame>");
    for (body, expected) in [
        (frame("<draw:text-box/>"), false),
        (frame(&format!("{object}{}", picture("a.png"))), false),
        (
            frame(&format!("{}{}", picture("a.svg"), picture("a.png"))),
            false,
        ),
        (
            frame(&format!("{}{}", picture("a.png"), picture("a.svg"))),
            false,
        ),
        (frame(object), true),
        (frame(object) + &frame(&picture("a.png")), true),
        (frame(&picture("a.svg")), true),
        ("<draw:control/>".to_owned(), true),
    ] {
        let bytes = open_document("text", &body, files);
        assert_eq!(incomplete(bytes), expected, "{body}");
    }
}

/// It begins like a picture, so it has a place in the text before the damage is
/// found.
#[test]
fn a_damaged_picture_is_left_out_and_missed() {
    let mut n = 1u32;
    let mut noise = || {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        n.to_be_bytes()[0]
    };
    let rest: Vec<u8> = (0..200_000).map(|_| noise() % 16).collect();
    let picture = [PNG, &rest].concat();
    let content = format!(
        "<office:document-content {OPEN}><office:body><office:text><draw:frame><draw:image xlink:href=\"a.png\"/></draw:frame></office:text></office:body></office:document-content>"
    );
    let whole = zip(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.text",
            false,
        ),
        ("content.xml", content.as_bytes(), true),
        ("a.png", &picture, true),
    ]);
    let mut damaged = whole.clone();
    let end = damaged.len() - 1000;
    damaged[end - 50_000..end].fill_with(noise);
    for (bytes, incomplete) in [(whole, false), (damaged, true)] {
        let document = Document::new(media::detect(&bytes), bytes).unwrap();
        assert_eq!(document.incomplete, incomplete);
        let members = unzip(&document.bytes);
        assert_eq!(members.contains_key("Pictures/1.png"), !incomplete);
        assert_eq!(
            members["META-INF/manifest.xml"].contains("Pictures/1.png"),
            !incomplete
        );
    }
}

/// Cut or changed anywhere, it never panics, and nothing gets through.
#[test]
fn damaged_documents_do_no_harm() {
    let hidden: &[(&str, &[u8])] = &[("word/embeddings/a.xlsx", b"PK\x03\x04SECRET")];
    for whole in [
        word("<w:p/>", hidden),
        open_document("text", "<text:p/>", &[("Object 1", b"SECRET")]),
    ] {
        let media_type = media::detect(&whole);
        for at in 0..whole.len() {
            for byte in [0, 0xff, b'<', whole[at] ^ 1] {
                let mut changed = whole.clone();
                changed[at] = byte;
                for bytes in [changed, whole[..at].to_vec()] {
                    if let Ok(document) = Document::new(media_type, bytes) {
                        assert!(!document.bytes.windows(6).any(|w| w == b"SECRET"));
                    }
                }
            }
        }
    }
}

#[test]
fn a_document_that_unpacks_to_too_much_is_given_up() {
    let long = "a".repeat(1 << 20);
    let text = format!("<w:t>{long}</w:t>").repeat(300);
    assert_eq!(rebuilt(word(&text, &[])), Err(Failure::OutOfMemory));
    // Nor is one sent that the converter would refuse for its size.
    let mut noise = PNG.to_vec();
    let mut n = 1u32;
    while noise.len() < 29 << 20 {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        noise.push(n.to_be_bytes()[0]);
    }
    let list = relations(&[("rId1", "image", "media/a.png")]);
    let large = word(
        "",
        &[
            ("word/_rels/document.xml.rels", list.as_bytes()),
            ("word/media/a.png", &noise),
        ],
    );
    assert_eq!(rebuilt(large), Err(Failure::OutOfMemory));
}

/// A proxy from the environment would get every document. The client is made
/// once per process, so this looks at another one.
#[tokio::test(flavor = "multi_thread")]
async fn no_proxy_gets_a_document() {
    const TARGET: &str = "TEST_CONVERTER_URL";
    if let Ok(url) = std::env::var(TARGET) {
        let bytes = docx("");
        let document = Document::new(media::detect(&bytes), bytes).unwrap();
        let result = Converter::new(&url, 1).unwrap().convert(document).await;
        assert_eq!(result.unwrap().bytes, pdf(1));
        return;
    }
    let (converter, proxy) = (Fake::start().await, Fake::start().await);
    proxy.answer(Answer::Now(200, pdf(2)));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "no_proxy_gets_a_document"]);
    child
        .env(TARGET, &converter.url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        child.env(name, &proxy.url);
    }
    let done = tokio::task::spawn_blocking(move || child.output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stdout)
    );
    assert_eq!((converter.received().len(), proxy.received().len()), (1, 0));
}
