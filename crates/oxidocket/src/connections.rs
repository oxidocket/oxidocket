// SPDX-License-Identifier: MPL-2.0

//! One rule for the answers on all connections, so that clients that do not
//! read cannot fill the memory of a pod, whatever they asked for.
//!
//! A place is taken only while the server holds memory or a connection to the
//! database for it, never while it waits for the client or for someone else. What
//! people who are not signed on can take is never shared with those who are.
//!
//! * **Requests that are not finished** ([`Limits::unfinished`]): a request
//!   counts from when its sender is known and all of it is here until its answer is
//!   *sent*, that is handed to the system for the last byte. Over the limit it gets
//!   503 before anything is done. A few of each person always pass
//!   ([`Limits::always`]), however many others have.
//! * **Changes** ([`Limits::changes`]) take a slot before they begin, so that 503
//!   means that nothing was changed. One that waits for others first gives it back
//!   meanwhile ([`Slot`]). While a long answer is not sent, it
//!   counts as one of the person's changes, but not as one of all, unless there is
//!   too much of these ([`Limits::changed`]). Then it has to [`HURRY`].
//! * **Long answers** keep their [`Room`] until they are sent. One that comes
//!   without a room gets one here, or 503.
//! * **Streams of events** ([`Limits::events`]), **archives** that are sent to
//!   the server ([`Limits::uploads`]), and **files** ([`Limits::files`]) have limits of
//!   their own.
//! * **People who are not signed on**, and whoever loads the files of the UI, get
//!   any number of long answers, as each is only one part. Compressing one
//!   takes more, so only some are compressed at a time ([`Limits::encoders`]).
//! * The server holds one [`PART`] of an answer for a connection at most
//!   ([`in_parts`]), and the system [`SEND_BUFFER`].
//! * A client that takes nothing for [`STALLED`] is disconnected
//!   ([`Connection`]), and one that takes its time when there is no room for
//!   others.
//!
//! What a tool calls has no connection and does not count: its request does.

use std::{
    convert::Infallible,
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
    extract::{ConnectInfo, FromRequestParts, Request, State, connect_info::Connected},
    http::{Extensions, HeaderValue, Method, header, request::Parts},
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
    api::{attachments, portability},
    attachments::store::MAX_PARALLEL,
    bodies::{self, SMALL},
    error::{ApiError, ApiResult},
    search::READ_ONLY_POSTS,
};

/// Bytes of an answer that are handed to a connection at once.
const PART: usize = 64 * 1024;
/// Bytes that the system keeps for a client. (Linux doubles it.)
const SEND_BUFFER: u32 = 64 * 1024;
/// Bytes that are read from a connection at once. The buffer for a connection grows with
/// what a read gives, up to 512 KiB, and stays as long as the connection.
const READ: usize = 16 * 1024;
/// How long a client may take nothing of what is there for it.
const STALLED: Duration = Duration::from_secs(60);
/// How long a change waits for its slot. It holds no connection of the database.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long the answer to a change may keep others from changing something. (Less
/// than they wait: [`PATIENCE`].)
const HURRY: Duration = Duration::from_secs(2);

/// Why an archive is refused.
const UPLOADS: &str = "The server is receiving as many archives as it can now, and only one at a time from each person. Upload the archive again when your other upload is done, or in a few minutes.";

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Requests of one person that are not finished, and of those that are still
    /// arriving, that always have a place.
    pub always: u32,
    /// Those beyond [`always`](Self::always), of all people and of one.
    pub unfinished: (u32, u32),
    /// The same for requests of which a part is here. (The first 64 KiB of each body
    /// take no place in [`bodies`], but memory: about 130 KiB with what reads them.)
    pub arriving: (u32, u32),
    /// Changes of all people and of one at a time.
    pub changes: (u32, u32),
    /// Bytes of long answers to changes, of all people and of one.
    pub changed: (u32, u32),
    /// Archives that are sent to the server, by all people and by one. Each has a
    /// connection to the database while it arrives.
    pub uploads: (u32, u32),
    /// Files that are sent to the server, by all people and by one. (All pods
    /// together let one person send [`MAX_PARALLEL`].)
    pub files: (u32, u32),
    /// Requests for the content of a file: a few pages with many pictures at once.
    /// What is in memory of it has its place in [`Rooms::chunk`].
    pub downloads: (u32, u32),
    /// Streams of events of all people and of one.
    pub events: (u32, u32),
    /// Long answers to people who are not signed on that are compressed at a
    /// time. The others are sent as they are.
    pub encoders: u32,
    pub stalled: Duration,
}

impl Limits {
    /// For a server with so many connections to the database: changes and
    /// uploads leave some to others, such as health checks.
    pub fn for_database(connections: u32) -> Self {
        let all = (connections - connections / 4).max(1);
        Self {
            changes: (all, all.div_ceil(4)),
            uploads: ((connections / 5).clamp(1, 2), 1),
            ..Self::default()
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            always: 8,
            unfinished: (256, 56),
            arriving: (64, 56),
            changes: (15, 4),
            changed: (24 << 20, 10 << 20),
            uploads: (2, 1),
            files: (20, MAX_PARALLEL),
            downloads: (1024, 128),
            events: (4096, 32),
            encoders: 16,
            stalled: STALLED,
        }
    }
}

/// A few places for each person, and beyond them a share.
struct Places {
    always: Share,
    more: Share,
}

impl Places {
    fn new(always: u32, (all, each): (u32, u32)) -> Self {
        Self {
            always: Share::new(u32::MAX, always),
            more: Share::new(all, each),
        }
    }

    async fn take(&self, person: Uuid) -> ApiResult<Taken> {
        let place = match self.always.take(person, 1, Duration::ZERO).await {
            None => self.more.take(person, 1, Duration::ZERO).await,
            place => place,
        };
        place.ok_or(ApiError::Overloaded)
    }
}

struct Gates {
    unfinished: Places,
    arriving: Places,
    changes: Share,
    changed: Rooms,
    uploads: Share,
    files: Share,
    downloads: Share,
    events: Share,
    encoders: Share,
    rooms: Rooms,
    stalled: Duration,
}

/// What takes its time to arrive, and is passed on meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upload {
    /// To import. It has a connection to the database all the time.
    Archive,
    /// For a project.
    File,
}

impl Upload {
    pub fn of(method: &Method, path: &str) -> Option<Self> {
        if portability::is_upload(method, path) {
            Some(Self::Archive)
        } else if attachments::is_upload(method, path) {
            Some(Self::File)
        } else {
            None
        }
    }
}

/// A request with a connection, in its extensions.
#[derive(Clone)]
struct Ticket(Arc<Inner>);

struct Inner {
    gates: Arc<Gates>,
    /// Takes a slot for a change when its sender is known.
    changes: bool,
    upload: Option<Upload>,
    download: bool,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    person: Option<Uuid>,
    unfinished: Option<Taken>,
    change: Option<Taken>,
    encoder: Option<Taken>,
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

    /// Let a long answer be compressed, if there is a place for that. (Those of
    /// people who are signed on have it in their room.)
    async fn compress(&self, res: &mut Response) {
        if self.held().person.is_some() {
            return;
        }
        let encoders = &self.0.gates.encoders;
        let place = encoders.take(Uuid::nil(), 1, Duration::ZERO).await;
        if place.is_none() {
            // The compression leaves alone what has this.
            res.headers_mut()
                .entry(header::CONTENT_ENCODING)
                .or_insert(HeaderValue::from_static("identity"));
        }
        self.held().encoder = place;
    }
}

/// The slot of a change, for a handler that has to wait for others before it
/// begins.
pub struct Slot(Option<Ticket>);

impl<S: Sync> FromRequestParts<S> for Slot {
    type Rejection = Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> impl Future<Output = Result<Self, Infallible>> {
        std::future::ready(Ok(Self(parts.extensions.get().cloned())))
    }
}

impl Slot {
    /// Wait for `turn` without the slot, and take it again. Call it before
    /// anything is changed.
    pub async fn after<T>(self, turn: impl Future<Output = ApiResult<T>>) -> ApiResult<T> {
        let Some(ticket) = self.0 else {
            return turn.await;
        };
        ticket.held().change = None;
        let turn = turn.await?;
        let person = ticket.held().person;
        if let Some(person) = person {
            ticket.change(person).await?;
        }
        Ok(turn)
    }
}

/// Count this request as this person's, when all of it is here. Call it when the
/// caller is known, before the handler reads the body. (The master key is nobody: the
/// nil id.)
pub async fn admit(request: &Extensions, person: Uuid) -> ApiResult<()> {
    bodies::belongs_to(request, person);
    let Some(ticket) = request.get::<Ticket>() else {
        return Ok(());
    };
    if ticket.held().person.is_some() {
        return Ok(());
    }
    let Inner { gates, upload, .. } = &*ticket.0;
    let place = match upload {
        None if ticket.0.download => {
            let place = gates.downloads.take(person, 1, Duration::ZERO).await;
            place.ok_or(ApiError::Overloaded)?
        }
        Some(Upload::Archive) => {
            let place = gates.uploads.take(person, 1, Duration::ZERO).await;
            place.ok_or(ApiError::OverloadedWith(UPLOADS))?
        }
        // (429, as if other pods had the others: clients wait and try again.)
        Some(Upload::File) => {
            let place = gates.files.take(person, 1, Duration::ZERO).await;
            place.ok_or(ApiError::RateLimited)?
        }
        None => {
            let arriving = gates.arriving.take(person).await?;
            bodies::arrive(request).await?;
            drop(arriving);
            gates.unfinished.take(person).await?
        }
    };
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
#[derive(Default)]
struct Keep {
    places: Vec<Taken>,
    room: Option<Room>,
    /// (Nobody waits for this.)
    _encoder: Option<Taken>,
    /// It keeps others from changing something.
    hurry: bool,
    /// Where the chunks of a file have their place.
    file: Option<Rooms>,
    /// It was short before it was compressed.
    short: bool,
}

impl Keep {
    /// Whether others could be waiting for something of this.
    fn is_needed(&self) -> bool {
        self.room.as_ref().is_some_and(Room::is_needed) || self.places.iter().any(Taken::is_needed)
    }

    /// The same, of a file whose last chunk is not sent yet.
    fn chunk_is_needed(&self) -> bool {
        self.file.as_ref().is_some_and(Rooms::files_wait)
    }
}

/// A file is sent, in chunks from [`Rooms::chunk`]; in the extensions of an answer.
#[derive(Clone)]
struct SendsFile(Rooms);

/// Let [`answer`] know that this is a file.
pub fn sends_file(res: &mut Response, rooms: Rooms) {
    res.extensions_mut().insert(SendsFile(rooms));
}

/// How long an answer is before it is compressed, in its extensions.
#[derive(Clone, Copy)]
struct Built(Option<u64>);

/// Layer inside compression: [`answer`] cannot see this any more.
pub async fn measure(req: Request, next: Next) -> Response {
    let ticket = req.extensions().get::<Ticket>().cloned();
    let mut res = next.run(req).await;
    let built = res.body().size_hint().exact();
    res.extensions_mut().insert(Built(built));
    // (A file tells its length only here.)
    let length = built.or_else(|| {
        let length = res.headers().get(header::CONTENT_LENGTH)?;
        length.to_str().ok()?.parse().ok()
    });
    if let Some(ticket) = ticket
        && length.is_none_or(|n| n > SMALL as u64)
    {
        ticket.compress(&mut res).await;
    }
    res
}

/// The outermost layer: see the module.
async fn answer(State(gates): State<Arc<Gates>>, mut req: Request, next: Next) -> Response {
    if let Some(ConnectInfo(Peer(addr))) = req.extensions().get().copied() {
        req.extensions_mut().insert(ConnectInfo(addr));
    }
    let path = req.uri().path();
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        || (req.method() == Method::POST && READ_ONLY_POSTS.contains(&path));
    let upload = Upload::of(req.method(), path);
    let ticket = Ticket(Arc::new(Inner {
        gates: gates.clone(),
        // (These can take minutes to arrive.)
        changes: !safe && upload.is_none() && path != crate::mcp::PATH,
        upload,
        download: attachments::is_download(path),
        held: Mutex::default(),
    }));
    req.extensions_mut().insert(ticket.clone());
    let mut res = next.run(req).await;
    let room = answers::room_of(&mut res);
    if res.body().size_hint().exact() == Some(0) {
        return res;
    }
    let held = std::mem::take(&mut *ticket.held());
    let keep = match gates.keep(held, room, safe, &mut res).await {
        Ok(keep) => keep,
        Err(e) => return e.into_response(),
    };
    let (mut parts, mut body) = res.into_parts();
    if keep.short && body.size_hint().exact().is_none() {
        // The compression has a buffer until its end is read.
        match axum::body::to_bytes(body, usize::MAX).await {
            Ok(all) => body = all.into(),
            Err(e) => return ApiError::Internal(e.into()).into_response(),
        }
    }
    if let Some(sent) = body.size_hint().exact() {
        // The body does not tell its length after this.
        parts
            .headers
            .entry(header::CONTENT_LENGTH)
            .or_insert(HeaderValue::from(sent));
    }
    let every = if keep.hurry {
        gates.stalled.min(HURRY)
    } else {
        gates.stalled
    };
    let body = in_parts(body.into_data_stream(), keep, every);
    Response::from_parts(parts, body)
}

impl Gates {
    fn new(rooms: Rooms, limits: Limits) -> Self {
        let share = |(all, each)| Share::new(all, each);
        Self {
            unfinished: Places::new(limits.always, limits.unfinished),
            arriving: Places::new(limits.always, limits.arriving),
            changes: share(limits.changes),
            changed: Rooms::new(answers::Limits {
                total: limits.changed.0,
                each: limits.changed.1,
                patience: Duration::ZERO,
            }),
            uploads: share(limits.uploads),
            files: share(limits.files),
            downloads: share(limits.downloads),
            events: share(limits.events),
            encoders: share((limits.encoders, limits.encoders)),
            rooms,
            stalled: limits.stalled,
        }
    }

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
        let file = res.extensions_mut().remove::<SendsFile>();
        let long = built.is_none_or(|n| n > SMALL as u64);
        let (mut places, mut hurry) = (Vec::new(), false);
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
                } else {
                    hurry = true;
                }
                places.push(change);
            }
        }
        if let (Some(room), Some(built)) = (&mut room, built) {
            room.shrink(built);
        }
        Ok(Keep {
            places,
            room,
            _encoder: held.encoder,
            hurry,
            file: file.map(|f| f.0),
            short: !long,
        })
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
    /// When the body gave that.
    since: Instant,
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
        // (A large file may take long, if it gets on.)
        let slow = self.since.elapsed() >= self.every;
        if self.keep.is_needed() || slow && self.keep.chunk_is_needed() {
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
            self.since = Instant::now();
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
        since: Instant::now(),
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
        let most = buf.remaining().min(READ);
        let mut part = ReadBuf::new(buf.initialize_unfilled_to(most));
        ready!(Pin::new(&mut self.tcp).poll_read(cx, &mut part))?;
        let read = part.filled().len();
        buf.advance(read);
        Poll::Ready(Ok(()))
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
    let gates = Arc::new(Gates::new(rooms, limits));
    let app = app.layer(axum::middleware::from_fn_with_state(gates, answer));
    let listening = Listening {
        listener,
        stalled: limits.stalled,
    };
    axum::serve(listening, app.into_make_service_with_connect_info::<Peer>())
        .with_graceful_shutdown(shutdown)
        .await
}

#[cfg(test)]
mod tests {
    use axum::{middleware, routing::get};
    use tower::ServiceExt;

    use super::*;

    /// However many long answers people who are not signed on leave unread, the
    /// next one comes too. Only the compression has a limit.
    #[tokio::test]
    async fn unread_answers_to_strangers_keep_nobody_out() {
        const FILE: &[u8] = &[b'x'; 100_000];
        let gates = Arc::new(Gates::new(Rooms::default(), Limits::default()));
        let app = Router::new()
            .route("/", get(async || FILE))
            .layer(middleware::from_fn(measure))
            .layer(middleware::from_fn_with_state(gates, answer));
        let mut unread = Vec::new();
        for n in 0..1_500 {
            let res = app
                .clone()
                .oneshot(Request::new(Body::empty()))
                .await
                .unwrap();
            assert_eq!(res.status(), 200, "{n}");
            let plain = res.headers().contains_key(header::CONTENT_ENCODING);
            assert_eq!(plain, n >= Limits::default().encoders, "{n}");
            unread.push(res);
        }
        // (Each part goes before the next comes, as in a connection.)
        let (mut last, mut read) = (unread.pop().unwrap().into_body().into_data_stream(), 0);
        while let Some(part) = last.next().await {
            read += part.unwrap().len();
        }
        assert_eq!(read, FILE.len());
    }

    /// The buffer for a connection grows with what one read gives.
    #[tokio::test]
    async fn a_read_gives_little_at_once() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = listen(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).await.unwrap();
        let mut connection = Connection {
            tcp: listener.accept().await.unwrap().0,
            stalled: STALLED,
            until: None,
        };
        let sending = tokio::spawn(async move { client.write_all(&vec![b'x'; 300_000]).await });
        let (mut all, mut buffer) = (0, vec![0; 500_000]);
        loop {
            let read = connection.read(&mut buffer).await.unwrap();
            assert!(read <= READ, "{read}");
            assert!(buffer[..read].iter().all(|b| *b == b'x'));
            if read == 0 {
                break;
            }
            all += read;
        }
        assert_eq!(all, 300_000);
        sending.await.unwrap().unwrap();
    }

    /// An answer of `size` that keeps a place of `share`.
    async fn sending(share: &Share, size: usize, every: Duration) -> BodyDataStream {
        let place = share.take(Uuid::nil(), 1, Duration::ZERO).await.unwrap();
        let keep = Keep {
            places: vec![place],
            ..Keep::default()
        };
        let body = Body::from(vec![b'x'; size]).into_data_stream();
        in_parts(body, keep, every).into_data_stream()
    }

    #[tokio::test]
    async fn one_part_at_a_time_and_the_place_until_the_last_is_sent() {
        let share = Share::new(1, 1);
        let free = async || {
            let place = share.take(Uuid::nil(), 1, Duration::ZERO).await;
            place.is_some()
        };
        let mut parts = sending(&share, 2 * PART + 10, STALLED).await;
        let first = parts.next().await.unwrap().unwrap();
        assert_eq!(first.len(), PART);
        let early = tokio::time::timeout(Duration::from_millis(50), parts.next()).await;
        assert!(early.is_err(), "the first is not sent yet");
        drop(first);
        assert_eq!(parts.next().await.unwrap().unwrap().len(), PART);
        let last = parts.next().await.unwrap().unwrap();
        assert_eq!(last.len(), 10);
        assert!(parts.next().await.is_none());
        drop(parts);
        assert!(!free().await);
        drop(last);
        assert!(free().await);
    }

    /// Who takes too long is cut off if others need the place, and only then.
    #[tokio::test]
    async fn a_slow_reader_gives_way_to_others() {
        let soon = Duration::from_millis(20);
        for (places, cut) in [(1, true), (2, false)] {
            let share = Share::new(places, 1);
            let mut parts = sending(&share, 2 * PART, soon).await;
            let _first = parts.next().await.unwrap().unwrap();
            let next = tokio::time::timeout(soon * 10, parts.next()).await;
            assert_eq!(matches!(next, Ok(Some(Err(_)))), cut, "{places}");
        }
    }

    /// The same for a chunk of a file: only if files wait, and not while the file
    /// gets on, however long all of it takes.
    #[tokio::test(start_paused = true)]
    async fn a_file_that_gets_on_is_not_cut_off() {
        let every = Duration::from_secs(60);
        let size = u32::try_from(crate::chunks::CHUNK).unwrap();
        for full in [false, true] {
            let rooms = Rooms::default();
            let mut kept = Vec::new();
            for person in 0..if full { 4 } else { 1 } {
                let read = async || Ok::<_, ()>(Bytes::from_static(&[0; 9]));
                let person = Uuid::from_u128(person);
                while let Ok(chunk) =
                    tokio::time::timeout(every, rooms.chunk(person, size, read())).await
                {
                    kept.push(chunk);
                }
            }
            assert_eq!(rooms.files_wait(), full);
            let keep = Keep {
                file: Some(rooms),
                ..Keep::default()
            };
            let chunks = stream::repeat_with(|| Ok::<_, io::Error>(Bytes::from(vec![0; PART])));
            let body = Body::from_stream(chunks).into_data_stream();
            let mut parts = in_parts(body, keep, every).into_data_stream();
            for n in 0..10 {
                let part = parts.next().await.unwrap();
                assert!(part.is_ok(), "{n}");
                tokio::time::sleep(every / 2).await;
            }
            let _part = parts.next().await.unwrap().unwrap();
            let next = tokio::time::timeout(every * 3, parts.next()).await;
            assert_eq!(matches!(next, Ok(Some(Err(_)))), full);
        }
    }

    /// A short answer that was compressed is whole before it is sent, so nothing is
    /// left of the compression while nobody reads it.
    #[tokio::test]
    async fn a_short_answer_keeps_no_encoder() {
        let gates = Arc::new(Gates::new(Rooms::default(), Limits::default()));
        let app = Router::new()
            .route("/short", get(async || "x".repeat(SMALL)))
            .route("/long", get(async || "x".repeat(SMALL + 1)))
            .layer(middleware::from_fn(measure))
            .layer(tower_http::compression::CompressionLayer::new())
            .layer(middleware::from_fn_with_state(gates, answer));
        for (path, whole) in [("/short", true), ("/long", false)] {
            let req = Request::get(path).header(header::ACCEPT_ENCODING, "gzip");
            let req = req.body(Body::empty()).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.headers()[header::CONTENT_ENCODING], "gzip");
            assert_eq!(res.headers().contains_key(header::CONTENT_LENGTH), whole);
        }
    }
}
