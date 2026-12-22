// SPDX-License-Identifier: MPL-2.0

//! A local server that stands in for SendGrid and Amazon SES: it records
//! every request and answers what the test asked for (by default, success).
#![allow(dead_code, clippy::unwrap_used)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;

use crate::common::{TestApp, TestResponse, TestUser};

pub const EMAIL: &str = "/api/v1/admin/email";
pub const FROM: &str = "noreply@acme.example";
pub const API_KEY: &str = "SG.stub-key-never-real";
pub const KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";
pub const SECRET: &str = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";
pub const RECIPIENT: &str = "ada@example.org";

/// One request the stub received.
#[derive(Clone, Debug)]
pub struct Received {
    pub path: String,
    pub headers: HeaderMap,
    pub raw: Vec<u8>,
    pub body: Value,
}

impl Received {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub struct EmailStub {
    received: Arc<Mutex<Vec<Received>>>,
    answer: Arc<Mutex<(u16, Value)>>,
}

impl EmailStub {
    /// Start a stub and send the app's email to it.
    pub async fn start(app: &TestApp) -> Self {
        let stub = Self {
            received: Arc::default(),
            answer: Arc::new(Mutex::new((202, json!({ "MessageId": "stub" })))),
        };
        let router = Router::new().fallback(receive).with_state(stub.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        app.state.email_stub.set(url).expect("one stub per app");
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        stub
    }

    /// What to answer from now on.
    pub fn answer(&self, status: u16, body: Value) {
        *self.answer.lock().unwrap() = (status, body);
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    #[track_caller]
    pub fn last(&self) -> Received {
        self.received().pop().expect("a request to the provider")
    }
}

/// Send the app's email to a server that reads each request and then closes
/// the connection without an answer. Returns the number of requests it read.
pub async fn start_hanging_up(app: &TestApp) -> Arc<AtomicUsize> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    app.state.email_stub.set(url).expect("one stub per app");
    let read = Arc::new(AtomicUsize::new(0));
    let count = read.clone();
    tokio::spawn(async move {
        loop {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            while !is_whole_request(&got) {
                assert_ne!(connection.read_buf(&mut got).await.unwrap(), 0);
            }
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    read
}

/// Whether `got` has the headers and as much body as they announce.
fn is_whole_request(got: &[u8]) -> bool {
    let text = String::from_utf8_lossy(got).to_lowercase();
    text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
        let (_, rest) = head.split_once("content-length: ").unwrap();
        body.len() >= rest.lines().next().unwrap().parse().unwrap()
    })
}

async fn receive(
    State(stub): State<EmailStub>,
    uri: Uri,
    headers: HeaderMap,
    raw: Bytes,
) -> (
    StatusCode,
    [(&'static str, &'static str); 1],
    axum::Json<Value>,
) {
    stub.received.lock().unwrap().push(Received {
        path: uri.path().to_owned(),
        headers,
        body: serde_json::from_slice(&raw).unwrap_or_default(),
        raw: raw.to_vec(),
    });
    let (status, body) = stub.answer.lock().unwrap().clone();
    // Only a client that follows redirects looks at it.
    let location = [("location", "/followed")];
    (
        StatusCode::from_u16(status).unwrap(),
        location,
        axum::Json(body),
    )
}

pub async fn patch_email(app: &TestApp, admin: &TestUser, body: Value) -> TestResponse {
    app.patch(EMAIL).token(admin).json(body).send().await
}

/// Set up SendGrid with [`FROM`] and [`API_KEY`], turned on.
pub async fn configure_sendgrid(app: &TestApp, admin: &TestUser) {
    patch_email(
        app,
        admin,
        json!({
            "provider": "sendgrid", "from_address": FROM, "from_name": "Acme",
            "secrets": { "api_key": API_KEY },
        }),
    )
    .await
    .assert_status(200);
}

/// Settings for Amazon SES, turned on.
pub fn ses() -> Value {
    json!({
        "provider": "ses", "from_address": FROM, "from_name": "Acmé", "reply_to": "help@acme.example",
        "config": { "region": "eu-west-1", "access_key_id": KEY_ID, "configuration_set": "main" },
        "secrets": { "secret_access_key": SECRET },
    })
}

/// Send the test message to [`RECIPIENT`].
pub async fn test_message(app: &TestApp, admin: &TestUser) -> TestResponse {
    app.post(&format!("{EMAIL}/test"))
        .token(admin)
        .json(json!({ "to": RECIPIENT }))
        .send()
        .await
}
