// SPDX-License-Identifier: MPL-2.0

//! Clients that do not read their answers cannot make the server keep any number
//! of them, and lock nobody else out: over real connections, with small limits.
#![allow(clippy::unwrap_used)]

mod common;
mod work_support;

use std::{fmt::Write, net::SocketAddr, time::Duration};

use common::{TestApp, TestUser, own_pool};
use oxidocket::{
    answers::{self, Rooms},
    attachments::store::MAX_PARALLEL,
    auth::password,
    connections::{self, Limits},
    pieces::{Pace, Sent},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
};
use uuid::Uuid;
use work_support::{issue, team};

/// Bytes of [`Server::page`].
const LONG: usize = 780_000;
/// For what hangs. (Files are opened slowly here, without optimization: 90 of
/// them take a slow computer more than 20 seconds.)
const LONG_ENOUGH: Duration = Duration::from_mins(1);

struct Server {
    app: TestApp,
    addr: SocketAddr,
}

/// A request that was sent, on a connection of its own.
struct Asked(TcpStream);

impl Server {
    /// With connections to the database of its own: many of these tests hold some
    /// for seconds. The pool that is handed out is closed, so that all of them
    /// together stay below the 100 connections of a PostgreSQL.
    async fn new(pool: PgPool, limits: Limits, rooms: answers::Limits) -> Self {
        let mut app = TestApp::new(own_pool(pool.clone()).await);
        pool.close().await;
        app.state.answers = Rooms::new(rooms);
        app.router = oxidocket::app::build(&app.state);
        let listener = connections::listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(connections::serve(
            listener,
            app.router.clone(),
            app.state.answers.clone(),
            limits,
            std::future::pending(),
        ));
        Self { app, addr }
    }

    /// At the end of a test, so that its database can be deleted.
    async fn end(self) {
        let closed = tokio::time::timeout(LONG_ENOUGH, self.app.db().close()).await;
        closed.expect("a connection is still in use");
    }

    /// Ask, with little room for the answer on this side.
    async fn ask(&self, by: Option<&TestUser>, what: &str, body: Option<&Value>) -> Asked {
        let body = body.map(Value::to_string).unwrap_or_default();
        self.begin(by, what, &body, body.len()).await
    }

    /// The same, but send only `sent` bytes of the body.
    async fn begin(&self, by: Option<&TestUser>, what: &str, body: &str, sent: usize) -> Asked {
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(4096).unwrap();
        let mut stream = socket.connect(self.addr).await.unwrap();
        let mut head = format!(
            "{what} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nx-requested-with: oxidocket\r\n"
        );
        if let Some(by) = by {
            let (name, value) = by.credential();
            write!(head, "{name}: {value}\r\n").unwrap();
        }
        if !body.is_empty() {
            head += "content-type: application/json\r\n";
        }
        let now = &body[..sent];
        write!(head, "content-length: {}\r\n\r\n{now}", body.len()).unwrap();
        stream.write_all(head.as_bytes()).await.unwrap();
        Asked(stream)
    }

    async fn status(&self, by: Option<&TestUser>, what: &str, body: Option<&Value>) -> u16 {
        self.ask(by, what, body).await.status().await
    }

    /// The path of a page that is longer than what the systems of both sides
    /// keep of an answer.
    async fn page(&self, by: &TestUser) -> String {
        let project = json!({ "key": "OXI", "name": "Oxi" });
        let created = self.app.post("/api/v1/projects").token(by).json(project);
        created.send().await.assert_status(201);
        let page = json!({ "title": "Page", "body": "\u{1f600}".repeat(195_000) });
        let created = self.app.post("/api/v1/projects/OXI/pages").token(by);
        let created = created.json(page).send().await;
        created.assert_status(201);
        format!("/api/v1/pages/{}", created.json["id"].as_str().unwrap())
    }
}

impl Asked {
    /// Read the first line only.
    async fn status(&mut self) -> u16 {
        let mut line = [0; 12];
        let read = self.0.read_exact(&mut line);
        let read = tokio::time::timeout(LONG_ENOUGH, read).await;
        read.expect("an answer").unwrap();
        std::str::from_utf8(&line[9..]).unwrap().parse().unwrap()
    }

    /// All that comes, and whether it ended well.
    async fn rest(&mut self) -> (Vec<u8>, bool) {
        let mut all = Vec::new();
        let read = self.0.read_to_end(&mut all);
        let read = tokio::time::timeout(LONG_ENOUGH, read).await;
        let ended = read.expect("an end").is_ok();
        (all, ended)
    }
}

fn rooms() -> answers::Limits {
    answers::Limits {
        patience: Duration::from_millis(100),
        ..answers::Limits::default()
    }
}

/// Wait until `done`.
async fn until(what: &str, done: impl AsyncFn() -> bool) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(LONG_ENOUGH, wait).await;
    waited.unwrap_or_else(|_| panic!("{what}"));
}

/// A change takes its place before it begins, and long answers to changes keep
/// it until they are read: over the limit, nothing is changed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_change_without_a_place_changes_nothing(pool: PgPool) {
    let limits = Limits {
        changes: (2, 2),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.admin("bob").await;
    let page = server.page(&ada).await;
    let rename = async |by: &TestUser, version: u8, name: &str| {
        let body = json!({ "title": name, "version": version });
        let change = format!("PATCH {page}");
        server.ask(Some(by), &change, Some(&body)).await
    };
    let mut unread = Vec::new();
    for (version, name) in [(1, "one"), (2, "two")] {
        let mut asked = rename(&ada, version, name).await;
        assert_eq!(asked.status().await, 200);
        unread.push(asked);
    }
    assert_eq!(rename(&ada, 3, "three").await.status().await, 503);
    // A search changes nothing, although it is sent like a change.
    let (search, all) = ("POST /api/v1/search/issues", json!({ "oql": "" }));
    assert_eq!(server.status(Some(&ada), search, Some(&all)).await, 200);
    let pages = server.app.get("/api/v1/projects/OXI/pages").token(&ada);
    let pages = pages.send().await.text();
    assert!(pages.contains("\"two\""), "{pages}");
    // What is short is sent at once and keeps no place, others have their own,
    // and reading needs none.
    let me = "GET /api/v1/me";
    assert_eq!(server.status(Some(&ada), me, None).await, 200);
    let project = json!({ "key": "BOB", "name": "Bob" });
    let create = "POST /api/v1/projects";
    assert_eq!(server.status(Some(&bob), create, Some(&project)).await, 201);
    // Who reads, or goes away, gives it back.
    let (all, ended) = unread.pop().unwrap().rest().await;
    assert!(ended && all.len() > LONG, "{}", all.len());
    drop(unread);
    until("a place", async || {
        rename(&ada, 3, "four").await.status().await == 200
    })
    .await;
    server.end().await;
}

/// Whoever is still sending takes no place from others, and nothing is changed
/// before all of it is here, not even by a request that needs no body.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_request_that_is_not_here_yet_takes_no_place(pool: PgPool) {
    let limits = Limits {
        always: 0,
        unfinished: (2, 2),
        changes: (1, 1),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.admin("bob").await;
    let project = json!({ "key": "OXI", "name": "Oxi" });
    let created = server.app.post("/api/v1/projects").token(&ada);
    created.json(project).send().await.assert_status(201);
    let rename = json!({ "name": "Renamed" }).to_string();
    let mut sending = Vec::new();
    for (what, body) in [
        ("PATCH", rename.as_str()),
        ("PATCH", rename.as_str()),
        ("PATCH", rename.as_str()),
        ("DELETE", "{}"),
    ] {
        let what = format!("{what} /api/v1/projects/OXI");
        sending.push(server.begin(Some(&ada), &what, body, 1).await);
    }
    // (Long enough for all of them to be known.)
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mine = json!({ "name": "Mine" });
    let change = "PATCH /api/v1/projects/OXI";
    let own = server.status(Some(&ada), change, Some(&mine)).await;
    assert_eq!(own, 200);
    let create = "POST /api/v1/projects";
    let other = json!({ "key": "BOB", "name": "Bob" });
    assert_eq!(server.status(Some(&bob), create, Some(&other)).await, 201);
    let there = server.app.get("/api/v1/projects/OXI").token(&ada);
    let there = there.send().await;
    there.assert_status(200);
    assert_eq!(there.json["name"], "Mine");
    // And then it is done like any other.
    let mut first = sending.swap_remove(0);
    first.0.write_all(&rename.as_bytes()[1..]).await.unwrap();
    assert_eq!(first.status().await, 200);
    server.end().await;
}

/// What has arrived of a request takes memory, so one person has only so many
/// of these.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_person_sends_only_so_many_requests_at_a_time(pool: PgPool) {
    let limits = Limits {
        always: 1,
        arriving: (1, 1),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let (ada, bob) = (server.app.admin("ada").await, server.app.admin("bob").await);
    let create = "POST /api/v1/projects";
    let project = |key: &str| json!({ "key": key, "name": key });
    let text = project("OXI").to_string();
    let mut first = server.begin(Some(&ada), create, &text, 1).await;
    let _second = server.begin(Some(&ada), create, &text, 1).await;
    until("both are known", async || {
        let more = server.status(Some(&ada), create, Some(&json!({}))).await;
        more == 503
    })
    .await;
    // (Who has the last place of all takes none from those who send one request.)
    let other = project("BOB");
    assert_eq!(server.status(Some(&bob), create, Some(&other)).await, 201);
    let _third = server.begin(Some(&bob), create, &text, 1).await;
    until("bob's is known", async || {
        let more = server.status(Some(&bob), create, Some(&json!({}))).await;
        more == 503
    })
    .await;
    first.0.write_all(&text.as_bytes()[1..]).await.unwrap();
    assert_eq!(first.status().await, 201);
    let next = project("ADA");
    assert_eq!(server.status(Some(&ada), create, Some(&next)).await, 201);
    server.end().await;
}

/// Whoever waits for the hash of a password does not keep others from changing
/// something.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn changes_that_wait_for_a_hash_have_no_slot(pool: PgPool) {
    let limits = Limits {
        changes: (1, 1),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let root = server.app.admin("root").await;
    let ada = server.app.user("ada").await;
    let eve = server.app.user("eve").await;
    let eve = server.app.in_person(&eve).await;
    // Someone who is signed on has the only turn, and the next ones wait.
    let hash = async || {
        let by = password::By::Person(uuid::Uuid::new_v4());
        password::hash(by, "correct horse battery".into()).await
    };
    // (So many that they take longer than the requests below, on any computer.)
    let hashes = (0..100).map(move |_| hash());
    let busy = tokio::spawn(futures_util::future::join_all(hashes));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let reset = format!("POST /api/v1/users/{}/reset-password", ada.id);
    let change = json!({ "current_password": "password123!", "new_password": "correct horse" });
    let mut waiting = Vec::new();
    for (by, what, body) in [
        (&root, reset.as_str(), json!({})),
        (&root, "POST /api/v1/users", json!({ "username": "bob" })),
        (&eve, "POST /api/v1/me/password", change),
    ] {
        waiting.push(server.ask(Some(by), what, Some(&body)).await);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let project = json!({ "key": "OXI", "name": "Oxi" });
    let created = server.status(Some(&ada), "POST /api/v1/projects", Some(&project));
    assert_eq!(created.await, 201);
    assert!(!busy.is_finished(), "nothing had to wait");
    busy.abort();
    for (mut asked, status) in waiting.into_iter().zip([200, 201, 204]) {
        assert_eq!(asked.status().await, status);
    }
    server.end().await;
}

/// Changes that wait for their turn in a project do not keep others from
/// changing something elsewhere.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn changes_that_wait_for_a_project_have_no_slot(pool: PgPool) {
    let limits = Limits {
        changes: (1, 1),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let busy = team(&server.app, "BSY").await;
    for summary in ["One", "Two"] {
        issue(&server.app, &busy.member, "BSY", summary).await;
    }
    let bob = server.app.admin("bob").await;
    let board = server.app.post("/api/v1/projects/BSY/boards");
    let board = board.token(&busy.admin);
    let board = board.json(json!({ "name": "Flow", "kind": "kanban" }));
    let board = board.send().await.json;
    let path = format!("POST /api/v1/boards/{}", board["id"].as_str().unwrap());
    let project = busy.id().parse().unwrap();
    let turn = server
        .app
        .state
        .turns
        .acquire_project(busy.outsider.id, project);
    let turn = turn.await.unwrap();
    let mut waiting = Vec::new();
    for (by, what, body) in [
        (
            &busy.member,
            "POST /api/v1/issues/BSY-1/rank".to_owned(),
            json!({ "after": "BSY-2" }),
        ),
        (
            &busy.member,
            "POST /api/v1/projects/BSY/issues/bulk-update".to_owned(),
            json!({ "issues": ["BSY-1"], "changes": { "priority": "high" } }),
        ),
        (
            &busy.admin,
            format!("{path}/move"),
            json!({ "issue": "BSY-1", "to_column": board["columns"][1]["id"] }),
        ),
        (
            &busy.admin,
            format!("{path}/rank"),
            json!({ "issues": ["BSY-2"], "before": "BSY-1" }),
        ),
    ] {
        let asked = server.ask(Some(by), &what, Some(&body)).await;
        waiting.push((what, asked));
        // (Long enough to be waiting.)
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let own = json!({ "key": "BOB", "name": "Bob" });
    let create = "POST /api/v1/projects";
    assert_eq!(server.status(Some(&bob), create, Some(&own)).await, 201);
    drop(turn);
    for (what, mut asked) in waiting {
        assert_eq!(asked.status().await, 200, "{what}");
    }
    server.end().await;
}

/// If there is no room left for the unread answers of changes, they do not keep others
/// from changing something for longer than those wait.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_unread_change_without_room_gives_way(pool: PgPool) {
    let limits = Limits {
        changes: (1, 1),
        changed: (0, 0),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.admin("bob").await;
    let rename = json!({ "title": "one", "version": 1 });
    let change = format!("PATCH {}", server.page(&ada).await);
    let mut unread = server.ask(Some(&ada), &change, Some(&rename)).await;
    assert_eq!(unread.status().await, 200);
    let own = json!({ "key": "BOB", "name": "Bob" });
    let create = "POST /api/v1/projects";
    assert_eq!(server.status(Some(&bob), create, Some(&own)).await, 201);
    let (all, _) = unread.rest().await;
    assert!(all.len() < LONG, "{}", all.len());
    server.end().await;
}

/// However many requests others have, a few of each person pass.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_few_requests_of_each_person_always_pass(pool: PgPool) {
    let limits = Limits {
        always: 1,
        unfinished: (1, 1),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.user("bob").await;
    let page = format!("GET {}", server.page(&ada).await);
    let mut unread = Vec::new();
    for _ in 0..2 {
        let mut asked = server.ask(Some(&ada), &page, None).await;
        assert_eq!(asked.status().await, 200);
        unread.push(asked);
    }
    let me = "GET /api/v1/me";
    assert_eq!(server.status(Some(&ada), me, None).await, 503);
    assert_eq!(server.status(Some(&bob), me, None).await, 200);
    server.end().await;
}

/// Nobody can take the long answers that need no sign-on, such as the files of
/// the UI, from others: too many at a time are only not compressed.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn long_answers_to_strangers_always_come(pool: PgPool) {
    let api = "GET /api/v1/openapi.json HTTP/1.1\r\naccept-encoding: gzip\r\nx-rest:";
    for (encoders, encoding) in [(0, "identity"), (1, "gzip")] {
        let limits = Limits {
            encoders,
            ..Limits::default()
        };
        let server = Server::new(pool.clone(), limits, rooms()).await;
        let (answer, ended) = server.ask(None, api, None).await.rest().await;
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = std::str::from_utf8(&answer[..end]).unwrap().to_lowercase();
        assert!(ended && head.starts_with("http/1.1 200"), "{head}");
        let expected = format!("content-encoding: {encoding}");
        assert!(head.contains(&expected), "{head}");
        server.end().await;
    }
}

/// A long answer keeps its room until it is sent, not until the server has
/// built it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_answer_keeps_its_room_until_it_is_read(pool: PgPool) {
    let limits = answers::Limits {
        each: 4 * 1024 * 1024,
        ..rooms()
    };
    let server = Server::new(pool, Limits::default(), limits).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.admin("bob").await;
    let page = format!("GET {}", server.page(&ada).await);
    let mut unread = Vec::new();
    loop {
        let mut asked = server.ask(Some(&ada), &page, None).await;
        if asked.status().await == 503 {
            break;
        }
        unread.push(asked);
        assert!(unread.len() < 8, "no limit");
    }
    assert!(!unread.is_empty());
    let own = json!({ "key": "BOB", "name": "Bob" });
    let create = "POST /api/v1/projects";
    assert_eq!(server.status(Some(&bob), create, Some(&own)).await, 201);
    // Slowly, but all of it.
    for asked in &mut unread {
        let (all, ended) = asked.rest().await;
        assert!(ended && all.len() > LONG, "{}", all.len());
    }
    assert_eq!(server.status(Some(&ada), &page, None).await, 200);
    server.end().await;
}

/// One person has only so many requests at a time, whatever they are. Health
/// checks and those who sign on do not count.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_person_has_only_so_many_unfinished_requests(pool: PgPool) {
    let limits = Limits {
        always: 0,
        unfinished: (6, 3),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.user("bob").await;
    let page = server.page(&ada).await;
    let mut unread = Vec::new();
    for _ in 0..3 {
        let page = format!("GET {page}");
        let mut asked = server.ask(Some(&ada), &page, None).await;
        assert_eq!(asked.status().await, 200);
        unread.push(asked);
    }
    let me = "GET /api/v1/me";
    assert_eq!(server.status(Some(&ada), me, None).await, 503);
    assert_eq!(server.status(Some(&bob), me, None).await, 200);
    for path in ["GET /healthz", "GET /readyz", "GET /api/v1/openapi.json"] {
        assert_eq!(server.status(None, path, None).await, 200, "{path}");
    }
    let wrong = json!({ "username": "ada", "password": "wrong" });
    let sign_on = "POST /api/v1/auth/login";
    assert_eq!(server.status(None, sign_on, Some(&wrong)).await, 401);
    drop(unread);
    until("a place", async || {
        server.status(Some(&ada), me, None).await == 200
    })
    .await;
    server.end().await;
}

/// Who takes nothing is disconnected.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_client_that_takes_nothing_is_disconnected(pool: PgPool) {
    let limits = Limits {
        always: 0,
        unfinished: (6, 1),
        stalled: Duration::from_millis(500),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let page = format!("GET {}", server.page(&ada).await);
    let mut unread = server.ask(Some(&ada), &page, None).await;
    assert_eq!(unread.status().await, 200);
    let me = "GET /api/v1/me";
    assert_eq!(server.status(Some(&ada), me, None).await, 503);
    until("a place", async || {
        server.status(Some(&ada), me, None).await == 200
    })
    .await;
    let (all, _) = unread.rest().await;
    assert!(all.len() < LONG, "{}", all.len());
    server.end().await;
}

/// Each archive that arrives has a connection to the database: only so many at a
/// time. Who sends one more is told what to do, even in the middle of it.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_person_sends_only_so_many_archives_at_a_time(pool: PgPool) {
    const FILE: usize = 5_000_000;
    let server = Server::new(pool, Limits::default(), rooms()).await;
    let ada = server.app.admin("ada").await;
    let import = async |sent: usize| {
        let mut asked = Asked(TcpStream::connect(server.addr).await.unwrap());
        let (name, value) = ada.credential();
        let head = format!(
            "POST /api/v1/projects/import HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\
             content-type: application/zstd\r\ncontent-length: {FILE}\r\n{name}: {value}\r\n\r\n"
        );
        asked.0.write_all(head.as_bytes()).await.unwrap();
        asked.0.write_all(&vec![b'x'; sent]).await.unwrap();
        asked
    };
    let whole = async || {
        let (answer, ended) = import(FILE).await.rest().await;
        assert!(ended);
        String::from_utf8(answer).unwrap()
    };
    // (One that is tried out can take the place of one of these.)
    let arriving = tokio::sync::Mutex::new(Vec::new());
    until("a refusal", async || {
        arriving.lock().await.push(import(0).await);
        let answer = whole().await;
        answer.starts_with("HTTP/1.1 503") && answer.contains("Upload the archive again")
    })
    .await;
    drop(arriving);
    until("a place", async || {
        whole().await.starts_with("HTTP/1.1 422")
    })
    .await;
    server.end().await;
}

/// Bytes that no two places of a file share.
fn picture(size: usize) -> Vec<u8> {
    let mixed = (0..size as u64).map(|n| (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8);
    b"\x89PNG\r\n\x1a\n".iter().copied().chain(mixed).collect()
}

impl Server {
    /// Upload a file to `OXI`, of which only `sent` bytes are here.
    async fn upload(&self, by: &TestUser, file: &[u8], sent: usize) -> Asked {
        let mut asked = Asked(TcpStream::connect(self.addr).await.unwrap());
        let (name, value) = by.credential();
        let head = format!(
            "POST /api/v1/projects/OXI/attachments?name=x HTTP/1.1\r\nhost: localhost\r\n\
             connection: close\r\ncontent-length: {}\r\n{name}: {value}\r\n\r\n",
            file.len()
        );
        asked.0.write_all(head.as_bytes()).await.unwrap();
        asked.0.write_all(&file[..sent]).await.unwrap();
        asked
    }
}

/// Whoever takes too little of a file is cut off as soon as others have none, and can go
/// on where it stopped. While nobody waits they may take their time.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn unread_files_give_way_to_others(pool: PgPool) {
    // (A few of each person always pass.)
    let limits = Limits {
        downloads: (0, 0),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    server.page(&ada).await;
    let file = picture(3 << 20);
    let mut sent = server.upload(&ada, &file, file.len()).await;
    assert_eq!(sent.status().await, 201);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM attachments")
        .fetch_one(server.app.db())
        .await
        .unwrap();
    let get = format!("GET /api/v1/attachments/{id}/content");
    let mut unread = server.ask(Some(&ada), &get, None).await;
    assert_eq!(unread.status().await, 200);
    let pieces = server.app.state.answers.pieces.clone();
    // Others take what is left, a piece each, until the next gets nothing.
    let (mut kept, sent) = (Vec::new(), Sent::default());
    let next = async |person: Uuid| {
        let read = async |size: usize| Ok::<_, ()>(vec![0; size].into());
        let mut pace = Pace::default();
        let piece = pieces.next(person, &sent, &mut pace, 1 << 20, read);
        tokio::time::timeout(Duration::from_millis(100), piece).await
    };
    tokio::time::sleep(Duration::from_secs(6)).await;
    // (It is late, but nobody waits.)
    while let Ok(piece) = next(Uuid::now_v7()).await {
        kept.push(piece);
    }
    // Now somebody waits, until it is cut off.
    let read = async |size: usize| Ok::<_, ()>(vec![0; size].into());
    let mut pace = Pace::default();
    let piece = pieces.next(Uuid::now_v7(), &sent, &mut pace, 1 << 20, read);
    let piece = tokio::time::timeout(LONG_ENOUGH, piece).await;
    assert!(piece.expect("a turn").is_ok());
    drop(kept);
    let (got, _) = unread.rest().await;
    assert!(got.len() < file.len(), "{}", got.len());
    // The rest of it, with `Range`.
    let start = file.len() - 1_000_000;
    let rest = format!("{get} HTTP/1.1\r\nrange: bytes={start}-\r\nx-rest:");
    let mut rest = server.ask(Some(&ada), &rest, None).await;
    assert_eq!(rest.status().await, 206);
    let (all, _) = rest.rest().await;
    assert!(all.ends_with(&file[start..]));
    server.end().await;
}

/// Files that arrive slowly keep nobody from saving, and other people none from
/// uploading. (One change at a time is let through here.)
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saving_goes_on_beside_uploads(pool: PgPool) {
    let limits = Limits {
        changes: (1, 1),
        files: (MAX_PARALLEL + 1, MAX_PARALLEL),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let bob = server.app.admin("bob").await;
    let path = server.page(&ada).await;
    // More than one part of a body that is counted, so it has to be passed on.
    let file = picture(3 << 20);
    let mut arriving = Vec::new();
    for _ in 0..MAX_PARALLEL {
        arriving.push(server.upload(&ada, &file, 2 << 20).await);
    }
    let arrive = async |uploads: u32| {
        until("all arrive", async || {
            let running: i64 =
                sqlx::query_scalar("SELECT count(*) FROM attachments WHERE state = 'uploading'")
                    .fetch_one(server.app.db())
                    .await
                    .unwrap();
            running == i64::from(uploads)
        })
        .await;
    };
    arrive(MAX_PARALLEL).await;
    for version in 1..4 {
        let change = json!({ "version": version, "body": format!("saved {version}") });
        let patch = format!("PATCH {path}");
        assert_eq!(server.status(Some(&ada), &patch, Some(&change)).await, 200);
    }
    // (All of it is sent, or the answer could be lost.)
    let mut more = server.upload(&ada, &file, file.len()).await;
    assert_eq!(more.status().await, 429);
    let join = json!({ "user_id": bob.id, "role": "member" });
    let members = "POST /api/v1/projects/OXI/members";
    assert_eq!(server.status(Some(&ada), members, Some(&join)).await, 201);
    let mut other = server.upload(&bob, &file, file.len()).await;
    // (Read to the end: only then its place is free for the next one.)
    let (answer, _) = other.rest().await;
    assert!(answer.starts_with(b"HTTP/1.1 201"));
    // A server takes only so many from all people.
    arriving.push(server.upload(&bob, &file, 2 << 20).await);
    arrive(MAX_PARALLEL + 1).await;
    until("the server has all it takes", async || {
        let mut more = server.upload(&bob, &file, file.len()).await;
        more.status().await == 429
    })
    .await;
    for mut upload in arriving {
        upload.0.write_all(&file[2 << 20..]).await.unwrap();
        assert_eq!(upload.status().await, 201);
    }
    server.end().await;
}

/// Three tabs with a page of 30 large pictures, all asked for at once by someone who
/// takes them slowly: they take turns, and all come whole.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_page_of_pictures_comes_whole(pool: PgPool) {
    let server = Server::new(pool, Limits::default(), rooms()).await;
    let ada = server.app.user("ada").await;
    server.page(&ada).await;
    // (Larger ones would only take the time of this test.)
    let file = picture(500_000);
    let (answer, _) = server.upload(&ada, &file, file.len()).await.rest().await;
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 201"), "{answer}");
    let made: Value = serde_json::from_str(body).unwrap();
    let get = format!("GET {}", made["content_url"].as_str().unwrap());
    let mut tabs = Vec::new();
    for _ in 0..90 {
        let mut asked = Asked(TcpStream::connect(server.addr).await.unwrap());
        let (name, value) = ada.credential();
        let head = format!(
            "{get} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n{name}: {value}\r\n\r\n"
        );
        asked.0.write_all(head.as_bytes()).await.unwrap();
        tabs.push(asked);
    }
    // Longer than anyone would wait for a room.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(server.status(Some(&ada), "GET /api/v1/me", None).await, 200);
    let mut reading = tokio::task::JoinSet::new();
    for mut picture in tabs {
        reading.spawn(async move { picture.rest().await });
    }
    while let Some(read) = reading.join_next().await {
        let (answer, ended) = read.unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 200") && ended);
        assert!(answer.ends_with(&file), "whole");
    }
    server.end().await;
}

/// Streams of events stay for hours: they have places of their own.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn streams_of_events_do_not_use_up_requests(pool: PgPool) {
    let limits = Limits {
        always: 0,
        unfinished: (6, 1),
        events: (6, 2),
        ..Limits::default()
    };
    let server = Server::new(pool, limits, rooms()).await;
    let ada = server.app.user("ada").await;
    let events = format!("GET /api/v1/events/stream?topics=user:{}", ada.id);
    let mut open = Vec::new();
    for _ in 0..2 {
        let mut asked = server.ask(Some(&ada), &events, None).await;
        assert_eq!(asked.status().await, 200);
        open.push(asked);
    }
    assert_eq!(server.status(Some(&ada), &events, None).await, 503);
    assert_eq!(server.status(Some(&ada), "GET /api/v1/me", None).await, 200);
    server.end().await;
}

/// A compressed answer tells no length, and is complete.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn answers_arrive_whole(pool: PgPool) {
    let server = Server::new(pool, Limits::default(), rooms()).await;
    let ada = server.app.user("ada").await;
    let page = server.page(&ada).await;
    let expected = server.app.get(&page).token(&ada);
    let expected = expected.send().await.bytes;
    let split = |all: &[u8]| {
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(all[..at].to_vec()).unwrap();
        (head.to_lowercase(), all[at + 4..].to_vec())
    };
    let page = format!("GET {page}");
    let (plain, ended) = server.ask(Some(&ada), &page, None).await.rest().await;
    let (head, body) = split(&plain);
    assert!(ended && body == expected);
    assert!(head.contains(&format!("content-length: {}", expected.len())));
    let zipped = format!("{page} HTTP/1.1\r\naccept-encoding: gzip, br\r\nx-rest:");
    let (zipped, ended) = server.ask(Some(&ada), &zipped, None).await.rest().await;
    let (head, body) = split(&zipped);
    assert!(ended && head.contains("content-encoding: gzip"), "{head}");
    assert!(!head.contains("content-length") && body.len() < expected.len());
    server.end().await;
}
