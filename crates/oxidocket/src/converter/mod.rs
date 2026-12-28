// SPDX-License-Identifier: MPL-2.0

//! The seam to the optional document converter (Gotenberg, which runs
//! `LibreOffice`): one document goes in, one PDF comes out. Nothing else in the
//! server knows how it is reached. Who asks for a conversion, and where the
//! result goes, is in [`crate::attachments::previews`].
//!
//! Neither side is trusted. `LibreOffice` reads files from anyone, so whoever
//! sends a crafted one may control the converter:
//!
//! * It learns nothing: a request has the bytes of one document and a neutral
//!   name. No file name, person, address, cookie or key goes along.
//! * It cannot lead us elsewhere: its address comes from the environment only,
//!   never from a setting. Redirects are not followed, no proxy is used.
//! * Its answer is an untrusted file: read up to a size, within a time, and
//!   only if it begins like a PDF. Its error texts are neither stored nor shown.

mod document;
mod image;
mod odf;
mod ooxml;
mod xml;
mod zip;

use std::{
    fmt,
    sync::LazyLock,
    time::{Duration, Instant},
};

use axum::body::Bytes;
use openidconnect::reqwest::{self, StatusCode, header};
use uuid::Uuid;

pub use document::{Document, Safety, safety};

/// The largest document that is converted. It is held in memory.
pub const MAX_SOURCE: u64 = 25 << 20;
/// The largest PDF that is taken back. It is held in memory, too.
pub const MAX_RESULT: usize = 32 << 20;
/// The pages of a preview. One more is asked for, to know that there are more.
pub const MAX_PAGES: usize = 200;
/// How long a conversion may take, with sending and receiving. The converter
/// has a shorter limit of its own (`API_TIMEOUT`, 60 s), so that it is the one
/// that gives up, and stops its `LibreOffice`.
pub const TIMEOUT: Duration = Duration::from_secs(90);

const CONNECT: Duration = Duration::from_secs(5);
const HEALTH: Duration = Duration::from_secs(2);
/// How long to look for a converter that is free: a part of the time limit.
const BUSY: u32 = 3;
const BUSY_PAUSE: Duration = Duration::from_millis(500);

/// Where the converter is (`OXIDOCKET_CONVERTER_URL`), and how many documents
/// it gets at once (`OXIDOCKET_CONVERTER_PARALLEL`).
#[derive(Debug, Clone)]
pub struct Converter {
    base: String,
    /// For all pods together. One converter converts one document at a time.
    pub parallel: u16,
    /// [`TIMEOUT`]; only tests have another value.
    pub timeout: Duration,
}

/// Why there is no PDF. The first four are about the document: another try
/// ends the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Damaged, protected, or not what it seems.
    Unreadable,
    Timeout,
    OutOfMemory,
    ResultTooLarge,
    /// The converter broke while it had the document, or answered nonsense:
    /// because of the document, or by chance.
    Broken,
    /// The converter is away, busy, or not one.
    Unavailable,
}

pub struct Pdf {
    pub bytes: Vec<u8>,
    /// The document has more than [`MAX_PAGES`] pages.
    pub truncated: bool,
}

impl fmt::Debug for Pdf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pdf({} bytes)", self.bytes.len())
    }
}

/// No redirects, no proxy (`HTTP_PROXY` would get the documents), no cookies.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::ClientBuilder::new()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        // A new connection for each document: a kept one can be dead, or lead to
        // the same replica again.
        .pool_max_idle_per_host(0)
        .connect_timeout(CONNECT)
        .build()
        .expect("static reqwest client configuration is valid")
});

impl Converter {
    /// Check a configured address. The error never repeats it: it may have a
    /// password in it.
    pub fn new(url: &str, parallel: u16) -> Result<Self, &'static str> {
        let parsed = reqwest::Url::parse(url.trim()).map_err(|_| "is not a URL")?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err("must be an http:// or https:// URL");
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("must not have a user name or password in it");
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err("must not have a query or a fragment");
        }
        Ok(Self {
            base: parsed.as_str().trim_end_matches('/').to_owned(),
            parallel: parallel.max(1),
            timeout: TIMEOUT,
        })
    }

    /// Whether the converter answers and is well.
    pub async fn is_healthy(&self) -> bool {
        CLIENT
            .get(format!("{}/health", self.base))
            .timeout(HEALTH)
            .send()
            .await
            .is_ok_and(|res| res.status() == StatusCode::OK)
    }

    /// Convert `document` to PDF. Holds the document and the PDF in memory.
    ///
    /// A converter does one document at a time and refuses others at once (429),
    /// so its time limit is never used up by someone else's. Behind the address
    /// there can be several, and one of them is free: ask again.
    pub async fn convert(&self, document: Document) -> Result<Pdf, Failure> {
        let failed = |e: &reqwest::Error| {
            if e.is_connect() {
                Failure::Unavailable
            } else if e.is_timeout() {
                Failure::Timeout
            } else {
                Failure::Broken
            }
        };
        // Nobody can know it, so no document can end its part of the form and
        // add another file or field.
        let boundary = Uuid::now_v7().simple().to_string();
        let form = Bytes::from(form(&boundary, &document));
        drop(document);
        let asked = Instant::now();
        let (mut res, started) = loop {
            let started = Instant::now();
            let res = CLIENT
                .post(format!("{}/forms/libreoffice/convert", self.base))
                .timeout(self.timeout)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(form.clone())
                .send()
                .await
                .map_err(|e| failed(&e))?;
            if res.status() != StatusCode::TOO_MANY_REQUESTS
                || asked.elapsed() * BUSY > self.timeout
            {
                break (res, started);
            }
            tokio::time::sleep(BUSY_PAUSE).await;
        };
        match res.status() {
            StatusCode::OK => {}
            StatusCode::BAD_REQUEST => return Err(Failure::Unreadable),
            StatusCode::UNPROCESSABLE_ENTITY => return Err(Failure::OutOfMemory),
            StatusCode::INTERNAL_SERVER_ERROR => return Err(Failure::Broken),
            // Its own time limit. What answers so at once is something else: a
            // proxy without a converter behind it, or one that is starting.
            StatusCode::SERVICE_UNAVAILABLE if started.elapsed() * 3 > self.timeout => {
                return Err(Failure::Timeout);
            }
            _ => return Err(Failure::Unavailable),
        }
        let mut bytes = Vec::new();
        // Its `Content-Length` may be a lie: count.
        while let Some(piece) = res.chunk().await.map_err(|e| failed(&e))? {
            if bytes.len() + piece.len() > MAX_RESULT {
                return Err(Failure::ResultTooLarge);
            }
            bytes.extend_from_slice(&piece);
            if !b"%PDF-".starts_with(&bytes[..bytes.len().min(5)]) {
                return Err(Failure::Broken);
            }
        }
        if bytes.len() < 5 {
            return Err(Failure::Broken);
        }
        Ok(Pdf {
            truncated: pages(&bytes) > MAX_PAGES,
            bytes,
        })
    }
}

/// A part of a package named in a URL: `%20` is a space.
fn percent_decoded(text: &str) -> String {
    percent_encoding::percent_decode_str(text)
        .decode_utf8_lossy()
        .into_owned()
}

/// The form with the document, and how to convert it.
fn form(boundary: &str, document: &Document) -> Vec<u8> {
    use std::fmt::Write as _;

    let pages = format!("1-{}", MAX_PAGES + 1);
    let mut head = String::new();
    for (name, value) in [
        ("nativePages", pages.as_str()),
        // As saved: do not compute the table of contents again.
        ("updateIndexes", "false"),
        // Text, not fields that someone could fill in.
        ("exportFormFields", "false"),
        ("nativeReduceImageResolution", "true"),
        ("nativeMaxImageResolution", "150"),
        // Headings, lists and tables for screen readers.
        ("nativeTaggedPdf", "true"),
    ] {
        let _ = write!(
            head,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _ = write!(
        head,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"document.{}\"\r\nContent-Type: application/octet-stream\r\n\r\n",
        document.extension
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(head.len() + document.bytes.len() + tail.len());
    body.extend_from_slice(head.as_bytes());
    body.extend_from_slice(&document.bytes);
    body.extend_from_slice(tail.as_bytes());
    body
}

/// The number of page objects in a PDF as `LibreOffice` writes it. A converter
/// that lies only makes the note below the preview wrong.
fn pages(pdf: &[u8]) -> usize {
    pdf.windows(6)
        .enumerate()
        .filter(|(_, w)| w == b"/Type/")
        .filter(|(at, _)| {
            pdf.get(at + 6..)
                .and_then(|rest| rest.strip_prefix(b"Page"))
                .is_some_and(|after| !after.first().is_some_and(u8::is_ascii_alphanumeric))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_checked_and_never_repeated() {
        for (given, base) in [
            ("http://converter:3000", "http://converter:3000"),
            (" https://c.example/office/ ", "https://c.example/office"),
        ] {
            assert_eq!(Converter::new(given, 1).unwrap().base, base);
        }
        for bad in [
            "converter:3000",
            "ftp://converter",
            "file:///etc/passwd",
            "http://",
            "http://me:hunter2@converter",
            "http://me@converter",
            "http://converter/?a=b",
            "http://converter/#a",
        ] {
            let error = Converter::new(bad, 1).unwrap_err();
            assert!(!error.contains("hunter2"), "{bad}: {error}");
        }
        assert_eq!(Converter::new("http://c", 0).unwrap().parallel, 1);
    }

    #[test]
    fn pages_are_counted_not_the_page_tree() {
        let pdf = b"%PDF-1.7\n<</Type/Pages/Count 2>> <</Type/Page/Parent 1 0 R>> <</Type/Page>> /Type/PageLabel /Type/Page";
        assert_eq!(pages(pdf), 3);
        assert_eq!(pages(b""), 0);
    }
}
