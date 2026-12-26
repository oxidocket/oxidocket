// SPDX-License-Identifier: MPL-2.0

//! One rule for the answers on all connections, so that clients that do not
//! read cannot fill the memory of a pod, whatever they asked for.
//!
//! * **Requests that are not finished** ([`Limits::unfinished`]): a request
//!   counts from when its sender is known until its answer is *sent*, that is
//!   handed to the system for the last byte. Over the limit it gets 503 before
//!   anything is done.
//! * **Changes** ([`Limits::changes`]) take a slot before they begin, so that 503
//!   means that nothing was changed. While a long answer is not sent, it
//!   counts as one of the person's changes, but not as one of all, unless there is
//!   too much of these ([`Limits::changed`]).
//! * **Long answers** keep their [`Room`] until they are sent. One that comes
//!   without a room gets one here, or 503.
//! * **Streams of events** ([`Limits::events`]) and **archives** that are sent to
//!   the server ([`Limits::uploads`]) have limits of their own.
//! * **People who are not signed on** share few long answers
//!   ([`Limits::strangers`]).
//! * The server holds one [`PART`] of an answer for a connection at most
//!   ([`in_parts`]), and the system [`SEND_BUFFER`].
//! * A client that takes nothing for [`STALLED`] is disconnected
//!   ([`Connection`]), and one that takes its time when there is no room for
//!   others.
//!
//! What a tool calls has no connection and does not count: its request does.

use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, ready},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, BodyDataStream, Bytes, HttpBody},
    extract::{ConnectInfo, Request, State, connect_info::Connected},
    http::{Extensions, HeaderValue, Method, header},
    middleware::Next,
    response::{IntoResponse, Response},
    serve::{IncomingStream, Listener},
};
use futures_util::{StreamExt, stream};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::Notify,
    time::{Instant, Sleep},
};
use uuid::Uuid;

use crate::{
    answers::{self, Room, Rooms, Share, Taken},
    api::portability,
    bodies::{self, SMALL},
    error::{ApiError, ApiResult},
};

/// Bytes of an answer that are handed to a connection at once.
const PART: usize = 64 * 1024;
/// Bytes that the system keeps for a client. (Linux doubles it.)
const SEND_BUFFER: u32 = 64 * 1024;
/// How long a client may take nothing of what is there for it.
const STALLED: Duration = Duration::from_secs(60);
/// How long a change waits for its slot. It holds no connection of the database.
const PATIENCE: Duration = Duration::from_secs(5);
/// The longest answer that people who are not signed on get without a place.
const SHORT: u64 = 16 * 1024;

/// Why an archive is refused.
const UPLOADS: &str = "The server is receiving as many files as it can now. Wait until your other uploads are done, or a minute, then upload the file again.";

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Requests of all people and of one that are not finished.
    pub unfinished: (u32, u32),
    /// Changes of all people and of one at a time.
    pub changes: (u32, u32),
    /// Bytes of long answers to changes, of all people and of one.
    pub changed: (u32, u32),
    /// Archives that are sent to the server, by all people and by one. Each has a
    /// connection to the database while it arrives.
    pub uploads: (u32, u32),
    /// Streams of events of all people and of one.
    pub events: (u32, u32),
    /// Long answers to people who are not signed on.
    pub strangers: u32,
    pub stalled: Duration,
}

impl Limits {
    /// For a server with so many connections to the database: changes and
    /// uploads leave some to others, such as health checks.
    pub fn for_database(connections: u32) -> Self {
        let all = (connections - connections / 4).max(1);
        Self {
            changes: (all, all.div_ceil(4)),
            uploads: ((connections / 5).clamp(1, 4), 2),
            ..Self::default()
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            unfinished: (1024, 64),
            changes: (15, 4),
            changed: (128 << 20, 10 << 20),
            uploads: (4, 2),
            events: (4096, 32),
            strangers: 128,
            stalled: STALLED,
        }
    }
}

struct Gates {
    unfinished: Share,
    changes: Share,
    changed: Rooms,
    uploads: Share,
    events: Share,
    strangers: Share,
    rooms: Rooms,
    stalled: Duration,
}

/// A request with a connection, in its extensions.
#[derive(Clone)]
struct Ticket(Arc<Inner>);

struct Inner {
    gates: Arc<Gates>,
    /// Takes a slot for a change when its sender is known.
    changes: bool,
    upload: bool,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    person: Option<Uuid>,
    unfinished: Option<Taken>,
    change: Option<Taken>,
}

impl Ticket {
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.0.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn change(&self, person: Uuid) -> ApiResult<()> {
        if self.held().change.is_some() {
            return Ok(());
        }
        let slot = self.0.gates.changes.take(person, 1, PATIENCE).await;
        self.held().change = Some(slot.ok_or(ApiError::Overloaded)?);
        Ok(())
    }
}

/// Count this request as this person's. Call it when the caller is known, before
/// the body is read. (The master key is nobody: the nil id.)
pub async fn admit(request: &Extensions, person: Uuid) -> ApiResult<()> {
    bodies::belongs_to(request, person);
    let Some(ticket) = request.get::<Ticket>() else {
        return Ok(());
    };
    if ticket.held().person.is_some() {
        return Ok(());
    }
    let Inner { gates, upload, .. } = &*ticket.0;
    let share = if *upload {
        &gates.uploads
    } else {
        &gates.unfinished
    };
    let place = share.take(person, 1, Duration::ZERO).await;
    let place = place.ok_or(if *upload {
        ApiError::OverloadedWith(UPLOADS)
    } else {
        ApiError::Overloaded
    })?;
    {
        let mut held = ticket.held();
        held.person = Some(person);
        held.unfinished = Some(place);
    }
    if ticket.0.changes {
        ticket.change(person).await?;
    }
    Ok(())
}

/// The same for a tool that changes something: all tools come by one route.
pub async fn admit_change(request: &Extensions, person: Uuid) -> ApiResult<()> {
    match request.get::<Ticket>() {
        Some(ticket) => ticket.change(person).await,
        None => Ok(()),
    }
}

/// What to give back when the last part of an answer is sent.
struct Keep {
    places: Vec<Taken>,
    room: Option<Room>,
}

impl Keep {
    /// Whether others could be waiting for something of this.
    fn is_needed(&self) -> bool {
        self.room.as_ref().is_some_and(Room::is_needed) || self.places.iter().any(Taken::is_needed)
    }
}

/// How long an answer is before it is compressed, in its extensions.
#[derive(Clone, Copy)]
struct Built(Option<u64>);

/// Layer inside compression: [`answer`] cannot see this any more.
pub async fn measure(mut res: Response) -> Response {
    let built = Built(res.body().size_hint().exact());
    res.extensions_mut().insert(built);
    res
}

/// The outermost layer: see the module.
async fn answer(State(gates): State<Arc<Gates>>, mut req: Request, next: Next) -> Response {
    if let Some(ConnectInfo(Peer(addr))) = req.extensions().get().copied() {
        req.extensions_mut().insert(ConnectInfo(addr));
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let path = req.uri().path();
    let upload = portability::is_upload(req.method(), path);
    let ticket = Ticket(Arc::new(Inner {
        gates: gates.clone(),
        // (An archive can take minutes to arrive.)
        changes: !safe && !upload && path != crate::mcp::PATH,
        upload,
        held: Mutex::default(),
    }));
    req.extensions_mut().insert(ticket.clone());
    let mut res = next.run(req).await;
    let room = answers::room_of(&mut res);
    let sent = res.body().size_hint().exact();
    if sent == Some(0) {
        return res;
    }
    let held = std::mem::take(&mut *ticket.held());
    let keep = match gates.keep(held, room, safe, &mut res).await {
        Ok(keep) => keep,
        Err(e) => return e.into_response(),
    };
    let (mut parts, body) = res.into_parts();
    if let Some(sent) = sent {
        // The body does not tell its length after this.
        parts
            .headers
            .entry(header::CONTENT_LENGTH)
            .or_insert(HeaderValue::from(sent));
    }
    let body = in_parts(body.into_data_stream(), keep, gates.stalled);
    Response::from_parts(parts, body)
}

impl Gates {
    /// What `res` keeps until it is sent. 503 if it is long, and there is no
    /// place for it.
    async fn keep(
        &self,
        held: Held,
        mut room: Option<Room>,
        safe: bool,
        res: &mut Response,
    ) -> ApiResult<Keep> {
        let built = res.extensions_mut().remove::<Built>();
        let built = built.map_or_else(|| res.body().size_hint().exact(), |b| b.0);
        let longer_than = |limit: u64| built.is_none_or(|n| n > limit);
        let long = longer_than(SMALL as u64);
        let mut places = Vec::new();
        if let Some(person) = held.person {
            if is_events(res) {
                // These stay for hours, and have little in memory.
                let place = self.events.take(person, 1, Duration::ZERO).await;
                places.push(place.ok_or(ApiError::Overloaded)?);
            } else {
                places.extend(held.unfinished);
            }
            // (An answer of unknown length without a room is read in short parts.)
            if let Some(built) = built.filter(|_| long && room.is_none()) {
                room = if safe {
                    Some(self.rooms.sized(person, built).await?)
                } else {
                    self.changed.at_once(person, built).await
                };
            }
            if let Some(mut change) = held.change.filter(|_| long) {
                if room.is_some() {
                    change.only_own();
                }
                places.push(change);
            }
        } else if longer_than(SHORT) {
            let wait = Duration::from_secs(2);
            let place = self.strangers.take(Uuid::nil(), 1, wait).await;
            places.push(place.ok_or(ApiError::Overloaded)?);
        }
        if let (Some(room), Some(built)) = (&mut room, built) {
            room.shrink(built);
        }
        Ok(Keep { places, room })
    }
}

fn is_events(res: &Response) -> bool {
    res.headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"))
}

/// How much of an answer was handed on and is not sent yet.
#[derive(Default)]
struct Waiting {
    bytes: AtomicUsize,
    sent: Notify,
}

/// A part of an answer. The connection drops it when it is sent.
struct Part {
    bytes: Bytes,
    waiting: Arc<Waiting>,
    _keep: Arc<Keep>,
}

impl AsRef<[u8]> for Part {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        self.waiting
            .bytes
            .fetch_sub(self.bytes.len(), Ordering::AcqRel);
        self.waiting.sent.notify_one();
    }
}

struct Sending {
    body: BodyDataStream,
    /// What the body gave and was not handed on yet.
    rest: Bytes,
    waiting: Arc<Waiting>,
    keep: Arc<Keep>,
    /// When to look whether others need the room.
    look: Instant,
    every: Duration,
}

impl Sending {
    /// Wait until the connection sent most of what it has. An error if others
    /// need the place of an answer that takes long.
    async fn sent(&mut self) -> io::Result<()> {
        while self.waiting.bytes.load(Ordering::Acquire) >= PART {
            let sent = self.waiting.sent.notified();
            if tokio::time::timeout_at(self.look, sent).await.is_err() {
                self.look()?;
            }
        }
        if Instant::now() >= self.look {
            self.look()?;
        }
        Ok(())
    }

    fn look(&mut self) -> io::Result<()> {
        self.look = Instant::now() + self.every;
        if self.keep.is_needed() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    async fn next(&mut self) -> Option<Result<Bytes, axum::Error>> {
        if let Err(e) = self.sent().await {
            return Some(Err(axum::Error::new(e)));
        }
        while self.rest.is_empty() {
            match self.body.next().await? {
                Ok(bytes) => self.rest = bytes,
                Err(e) => return Some(Err(e)),
            }
        }
        let bytes = self.rest.split_to(self.rest.len().min(PART));
        self.waiting.bytes.fetch_add(bytes.len(), Ordering::AcqRel);
        Some(Ok(Bytes::from_owner(Part {
            bytes,
            waiting: self.waiting.clone(),
            _keep: self.keep.clone(),
        })))
    }
}

/// `body` in parts, each after the one before it is sent. `keep` is given back
/// after the last.
fn in_parts(body: BodyDataStream, keep: Keep, every: Duration) -> Body {
    let sending = Sending {
        body,
        rest: Bytes::new(),
        waiting: Arc::default(),
        keep: Arc::new(keep),
        look: Instant::now() + every,
        every,
    };
    let parts = stream::unfold(Some(sending), |sending| async move {
        let mut sending = sending?;
        let part = sending.next().await?;
        let next = part.is_ok().then_some(sending);
        Some((part, next))
    });
    Body::from_stream(parts.fuse())
}

/// The address of a client.
#[derive(Debug, Clone, Copy)]
struct Peer(SocketAddr);

impl Connected<IncomingStream<'_, Listening>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Listening>) -> Self {
        Self(*stream.remote_addr())
    }
}

struct Listening {
    listener: TcpListener,
    stalled: Duration,
}

impl Listener for Listening {
    type Io = Connection;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Connection, SocketAddr) {
        // (Which waits and tries again after an error.)
        let (tcp, addr) = Listener::accept(&mut self.listener).await;
        let connection = Connection {
            tcp,
            stalled: self.stalled,
            until: None,
        };
        (connection, addr)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

/// A connection that ends when its client takes nothing for too long.
struct Connection {
    tcp: TcpStream,
    stalled: Duration,
    /// Until when the client must take something, while it does not.
    until: Option<Pin<Box<Sleep>>>,
}

impl Connection {
    fn check<T>(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if written.is_ready() {
            self.until = None;
            return written;
        }
        let stalled = self.stalled;
        let until = self
            .until
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(stalled)));
        ready!(until.as_mut().poll(cx));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.tcp).poll_write(cx, buf);
        self.check(cx, written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs);
        self.check(cx, written)
    }

    /// (Otherwise the parts would be copied, and count as sent.)
    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

/// Listen with a small [`SEND_BUFFER`], which its connections inherit.
pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    socket.set_reuseaddr(true)?;
    socket.set_send_buffer_size(SEND_BUFFER)?;
    socket.bind(addr)?;
    socket.listen(1024)
}

/// Serve `app` until `shutdown`.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    rooms: Rooms,
    limits: Limits,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let share = |(all, each)| Share::new(all, each);
    let gates = Arc::new(Gates {
        unfinished: share(limits.unfinished),
        changes: share(limits.changes),
        changed: Rooms::new(answers::Limits {
            total: limits.changed.0,
            each: limits.changed.1,
            patience: Duration::ZERO,
        }),
        uploads: share(limits.uploads),
        events: share(limits.events),
        strangers: Share::new(limits.strangers, limits.strangers),
        rooms,
        stalled: limits.stalled,
    });
    let app = app.layer(axum::middleware::from_fn_with_state(gates, answer));
    let listening = Listening {
        listener,
        stalled: limits.stalled,
    };
    axum::serve(listening, app.into_make_service_with_connect_info::<Peer>())
        .with_graceful_shutdown(shutdown)
        .await
}
