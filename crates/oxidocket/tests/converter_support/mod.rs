// SPDX-License-Identifier: MPL-2.0

//! A local server that stands in for the document converter. It answers as
//! Gotenberg 9.16.0 was seen to: 200 with a PDF, 400 for a document it cannot
//! read, 422 for too much memory, 429 when busy, 500 when `LibreOffice` broke
//! and 503 after its time limit. And documents to give it.
#![allow(dead_code, clippy::unwrap_used)]

use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Response, Uri},
};
use oxidocket::{config::Config, converter::Converter};
use sqlx::PgPool;
use tokio::sync::Semaphore;

use crate::common::TestApp;

/// How the fake converter answers.
#[derive(Clone)]
pub enum Answer {
    /// This status and body.
    Now(u16, Vec<u8>),
    /// The same after a while.
    After(Duration, u16, Vec<u8>),
    /// 200, and then a byte now and then, without end.
    Drip,
    /// 429 so many times, then a PDF.
    Busy(usize),
    /// A redirect to this address.
    Redirect(String),
    /// Close the connection halfway through the answer.
    HangUp,
    /// A PDF, once [`Fake::go_on`] allows it.
    Wait,
}

#[derive(Clone, Debug)]
pub struct Received {
    pub path: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Received {
    /// The members of the document that was sent.
    pub fn members(&self) -> BTreeMap<String, String> {
        let start = self.body.windows(4).position(|w| w == b"PK\x03\x04");
        unzip(&self.body[start.unwrap()..])
    }
}

#[derive(Clone)]
pub struct Fake {
    pub url: String,
    received: Arc<Mutex<Vec<Received>>>,
    answer: Arc<Mutex<Answer>>,
    gate: Arc<Semaphore>,
}

impl Fake {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            received: Arc::default(),
            answer: Arc::new(Mutex::new(Answer::Now(200, pdf(1)))),
            gate: Arc::new(Semaphore::new(0)),
        };
        let router = Router::new().fallback(receive).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        fake
    }

    /// An app that uses this converter.
    pub fn app(&self, pool: PgPool) -> TestApp {
        self.app_with(pool, |_| {})
    }

    pub fn app_with(&self, pool: PgPool, change: impl FnOnce(&mut Converter)) -> TestApp {
        let mut config = Config::for_tests("postgres://unused");
        let mut converter = Converter::new(&self.url, 1).unwrap();
        change(&mut converter);
        config.converter = Some(converter);
        TestApp::with_config(pool, config)
    }

    pub fn answer(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }

    /// Let `n` conversions that [`Answer::Wait`] end.
    pub fn go_on(&self, n: usize) {
        self.gate.add_permits(n);
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    /// Wait until it has received `n` requests.
    pub async fn has_received(&self, n: usize) {
        let enough = async {
            while self.received.lock().unwrap().len() < n {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), enough)
            .await
            .expect("the converter was not asked");
    }
}

async fn receive(
    State(fake): State<Fake>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    let respond = |status: u16, body: Body| {
        Response::builder()
            .status(status)
            .header("content-type", "application/pdf")
            .body(body)
            .unwrap()
    };
    if uri.path() == "/health" {
        return respond(200, "{}".into());
    }
    fake.received.lock().unwrap().push(Received {
        path: uri.path().to_owned(),
        headers,
        body: body.to_vec(),
    });
    let answer = fake.answer.lock().unwrap().clone();
    match answer {
        Answer::Now(status, body) => respond(status, body.into()),
        Answer::After(wait, status, body) => {
            tokio::time::sleep(wait).await;
            respond(status, body.into())
        }
        Answer::Drip => {
            let pieces = futures_util::stream::unfold(0, |n| async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let piece = if n == 0 { "%PDF-1.7\n" } else { " " };
                Some((Ok::<_, std::io::Error>(Bytes::from(piece)), n + 1))
            });
            respond(200, Body::from_stream(pieces))
        }
        Answer::Busy(0) => respond(200, pdf(1).into()),
        Answer::Busy(n) => {
            *fake.answer.lock().unwrap() = Answer::Busy(n - 1);
            respond(429, Body::empty())
        }
        Answer::Redirect(to) => Response::builder()
            .status(307)
            .header("location", to)
            .body(Body::empty())
            .unwrap(),
        Answer::HangUp => {
            let pieces = [
                Ok(Bytes::from("%PDF-1.7\n")),
                Err(std::io::Error::other("gone")),
            ];
            respond(200, Body::from_stream(futures_util::stream::iter(pieces)))
        }
        Answer::Wait => {
            fake.gate.acquire().await.unwrap().forget();
            respond(200, pdf(1).into())
        }
    }
}

/// Something that begins like a PDF and has this many page objects.
pub fn pdf(pages: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n<</Type/Pages/Count 1>>\n".to_vec();
    for _ in 0..pages {
        out.extend(b"<</Type/Page/Parent 1 0 R>>\n");
    }
    out.extend(b"%%EOF\n");
    out
}

// ----------------------------------------------------------------- documents

/// A zip file with a list of its members, as every program writes it.
pub fn zip(members: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    let u16 = |n: usize| u16::try_from(n).unwrap().to_le_bytes();
    let u32 = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
    for &(name, content, deflate) in members {
        let packed = if deflate {
            let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(content).unwrap();
            z.finish().unwrap()
        } else {
            content.to_vec()
        };
        // The part that the header of the member and its entry in the list share.
        let mut common = Vec::new();
        common.extend(u16(20));
        common.extend(u16(0));
        common.extend(u16(if deflate { 8 } else { 0 }));
        common.extend([0; 4]);
        common.extend([0; 4]);
        common.extend(u32(packed.len()));
        common.extend(u32(content.len()));
        common.extend(u16(name.len()));
        common.extend(u16(0));
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&common);
        list.extend([0; 10]);
        list.extend(u32(out.len()));
        list.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(packed);
    }
    let start = out.len();
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(u16(members.len()));
    out.extend(u16(members.len()));
    out.extend(u32(list.len()));
    out.extend(u32(start));
    out.extend([0, 0]);
    out
}

/// The members of a zip file that has their sizes before each, as text.
pub fn unzip(mut zip: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    while zip.starts_with(b"PK\x03\x04") {
        let n = |at: usize| usize::from(u16::from_le_bytes([zip[at], zip[at + 1]]));
        let (deflated, packed, name) = (n(8) == 8, n(18) + (n(20) << 16), n(26));
        let data = &zip[30 + name..30 + name + packed];
        let mut content = Vec::new();
        if deflated {
            let mut unpacked = flate2::read::DeflateDecoder::new(data);
            unpacked.read_to_end(&mut content).unwrap();
        } else {
            content.extend(data);
        }
        let name = String::from_utf8(zip[30..30 + name].to_vec()).unwrap();
        let content = String::from_utf8_lossy(&content).into_owned();
        assert!(out.insert(name, content).is_none());
        zip = &zip[30 + n(26) + packed..];
    }
    out
}

const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// The namespaces that the documents here use.
pub const OFFICE: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#;
pub const OPEN: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:form="urn:oasis:names:tc:opendocument:xmlns:form:1.0" xmlns:config="urn:oasis:names:tc:opendocument:xmlns:config:1.0" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0" xmlns:xlink="http://www.w3.org/1999/xlink""#;

/// A list of relations: id, type, target. A type without `:` is one of Office,
/// a target with one is outside.
pub fn relations(list: &[(&str, &str, &str)]) -> String {
    use std::fmt::Write as _;

    let mut out = String::from(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (id, kind, target) in list {
        let kind = if kind.contains(':') {
            (*kind).to_owned()
        } else {
            format!("{RELATIONS}/{kind}")
        };
        let mode = if target.contains(':') {
            " TargetMode=\"External\""
        } else {
            ""
        };
        write!(
            out,
            r#"<Relationship Id="{id}" Type="{kind}" Target="{target}"{mode}/>"#
        )
        .unwrap();
    }
    out + "</Relationships>"
}

/// A Word file with this body, and more members.
pub fn word(body: &str, more: &[(&str, &[u8])]) -> Vec<u8> {
    let main = format!("<w:document {OFFICE}><w:body>{body}</w:body></w:document>");
    package("word/document.xml", &main, more)
}

/// An Office file with this main part.
pub fn package(name: &str, main: &str, more: &[(&str, &[u8])]) -> Vec<u8> {
    let root = relations(&[("rId1", "officeDocument", name)]);
    let mut members = vec![
        ("[Content_Types].xml", &b"<Types/>"[..], true),
        ("_rels/.rels", root.as_bytes(), true),
        (name, main.as_bytes(), true),
    ];
    members.extend(more.iter().map(|(name, content)| (*name, *content, false)));
    zip(&members)
}

/// Word, with the text `mark`.
pub fn docx(mark: &str) -> Vec<u8> {
    let mark = mark.replace('<', "&lt;");
    word(&format!("<w:p><w:r><w:t>{mark}</w:t></w:r></w:p>"), &[])
}

pub fn pptx() -> Vec<u8> {
    let main = format!("<p:presentation {OFFICE}/>");
    package("ppt/presentation.xml", &main, &[])
}

pub fn xlsx(mark: &str) -> Vec<u8> {
    let main = format!("<x:workbook {OFFICE}>{mark}</x:workbook>");
    package("xl/workbook.xml", &main, &[])
}

/// An `OpenDocument` file (`text`, `spreadsheet` or `presentation`) with this
/// in its body, and more members.
pub fn open_document(kind: &str, body: &str, more: &[(&str, &[u8])]) -> Vec<u8> {
    let mimetype = format!("application/vnd.oasis.opendocument.{kind}");
    let content = format!(
        "<office:document-content {OPEN}><office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"
    );
    let mut members = vec![
        ("mimetype", mimetype.as_bytes(), false),
        ("content.xml", content.as_bytes(), true),
    ];
    members.extend(more.iter().map(|(name, content)| (*name, *content, false)));
    zip(&members)
}

/// A document from before 2007 with these streams in it.
pub fn ole(streams: &[&str]) -> Vec<u8> {
    let mut out = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".to_vec();
    out.resize(1024, 0);
    for name in streams {
        let at = out.len();
        out.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        out.resize(at + 128, 0);
    }
    out
}
