// SPDX-License-Identifier: MPL-2.0

//! A local server that stands in for the document converter. It answers as
//! Gotenberg 9.16.0 was seen to: 200 with a PDF, 400 for a document it cannot
//! read, 422 for too much memory, 429 when busy, 500 when `LibreOffice` broke
//! and 503 after its time limit. And documents to give it.
#![allow(dead_code, clippy::unwrap_used)]

use std::{
    io::Write as _,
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

/// The list of types in an Office document whose main part has this type.
pub fn content_types(main: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/><Override PartName="/a.xml" ContentType="application/vnd.openxmlformats-officedocument.{main}+xml"/></Types>"#
    )
}

/// An Office document: the type of the main part, and the directory of its
/// parts, which decides the detected type. `mark` is found in the request.
pub fn office(main: &str, dir: &str, mark: &str) -> Vec<u8> {
    zip(&[
        ("[Content_Types].xml", content_types(main).as_bytes(), true),
        (&format!("{dir}/a.xml"), mark.as_bytes(), false),
    ])
}

pub fn docx(mark: &str) -> Vec<u8> {
    office("wordprocessingml.document.main", "word", mark)
}

pub fn xlsx(mark: &str) -> Vec<u8> {
    office("spreadsheetml.sheet.main", "xl", mark)
}

pub fn pptx(mark: &str) -> Vec<u8> {
    office("presentationml.presentation.main", "ppt", mark)
}

/// An `OpenDocument` file (`text`, `spreadsheet` or `presentation`).
pub fn open_document(kind: &str) -> Vec<u8> {
    let kind = format!("application/vnd.oasis.opendocument.{kind}");
    zip(&[
        ("mimetype", kind.as_bytes(), false),
        ("content.xml", b"<x/>", true),
    ])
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
