// SPDX-License-Identifier: MPL-2.0

//! What request bodies may cost: memory, and time on the async threads.
//!
//! * [`json_text`]: the check of a JSON body before anything is made of it. Many
//!   small values in a body take far more memory than their text, so their
//!   number has a limit, whatever type they are read into. Read the text it
//!   returns straight into the type that is wanted, never into a tree first.
//! * [`limit`]: a layer over all routes that lets a server hold only so many
//!   bytes of large bodies at once, and only a part of them for one person.
//!   Whoever gets no place is told so at once (503). Small bodies, which are
//!   nearly all, take no place, so nobody can stop those (and with them signing
//!   on) by holding all places.
//!   Only who is signed on gets a place, and routes with [`from_anyone`].
//! * [`streamed`]: a layer for routes that pass a body on as it arrives, and so
//!   do not hold it. Put it where `DefaultBodyLimit::disable()` is.
//! * [`work`]: runs the reading of a large body outside the async threads.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::{
    body::{Body, Bytes, HttpBody},
    extract::{Request, State},
    http::{Extensions, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde::de::IgnoredAny;
use tokio::time::Instant;
use uuid::Uuid;

use crate::{auth::grants::McpGrant, error::ApiError};

/// The most values (members of objects and items of lists) of a JSON body.
const MAX_VALUES: usize = 20_000;
/// The most levels, as `serde_json` has it for trees.
const MAX_LEVELS: usize = 127;

/// Bytes of every body that take no place.
pub const SMALL: usize = 64 * 1024;
/// How long the rest of a refused file is read.
const REFUSED: Duration = Duration::from_secs(20);

/// How much of large bodies a server holds.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Bytes beyond [`SMALL`], of all bodies together. A pod has 512 MiB, and a
    /// request takes a few times the size of its body.
    pub total: usize,
    /// The same, of one person. All who are not signed on count as one.
    pub each: usize,
    /// How long a body may take to arrive once it holds a place.
    pub arrival: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: 64 * 1024 * 1024,
            each: 16 * 1024 * 1024,
            arrival: Duration::from_secs(20),
        }
    }
}

/// `bytes` as text, if they are one JSON value of a sensible shape, or what is
/// wrong with them. Takes no memory of its own.
pub fn json_text(bytes: &[u8]) -> Result<&str, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "it is not UTF-8".to_owned())?;
    check_shape(text)?;
    serde_json::from_str::<IgnoredAny>(text).map_err(|e| e.to_string())?;
    Ok(text)
}

fn check_shape(text: &str) -> Result<(), String> {
    let (mut levels, mut values) = (0_usize, 0_usize);
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'"' => {
                while let Some(b) = bytes.next() {
                    match b {
                        b'"' => break,
                        b'\\' => {
                            bytes.next();
                        }
                        _ => {}
                    }
                }
            }
            b'{' | b'[' => {
                levels += 1;
                values += 1;
            }
            b'}' | b']' => levels = levels.saturating_sub(1),
            b',' => values += 1,
            _ => {}
        }
        if levels > MAX_LEVELS {
            return Err("recursion limit exceeded".to_owned());
        }
        if values > MAX_VALUES {
            return Err(format!("it has more than {MAX_VALUES} values"));
        }
    }
    Ok(())
}

/// Run `read`, which reads a body of `size` bytes: a large one on a thread for
/// blocking work.
pub async fn work<R: Send + 'static>(size: usize, read: impl FnOnce() -> R + Send + 'static) -> R {
    if size <= SMALL {
        return read();
    }
    match tokio::task::spawn_blocking(read).await {
        Ok(result) => result,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Held {
    total: usize,
    each: HashMap<Option<Uuid>, usize>,
}

/// The places of one server. Clones share them.
#[derive(Clone, Default)]
pub struct Places {
    limits: Limits,
    held: Arc<Mutex<Held>>,
}

impl Places {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            held: Arc::default(),
        }
    }
}

/// What one request holds, in its extensions. Given back when it is dropped.
#[derive(Clone)]
struct Place(Arc<Taken>);

struct Taken {
    places: Places,
    state: Mutex<Taking>,
}

#[derive(Default)]
struct Taking {
    /// Whose request it is, as soon as that is known.
    owner: Option<Uuid>,
    /// It may come from someone who is not signed on.
    from_anyone: bool,
    /// Nothing is held: the route passes the body on.
    streamed: bool,
    read: usize,
    held: usize,
    /// When all of the body must be here.
    deadline: Option<Instant>,
    /// Why the body was not read to its end.
    failed: Option<Failure>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Failure {
    NoPlace,
    TooSlow,
    /// Nobody is signed on, or not known to be yet.
    Stranger,
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::NoPlace => ApiError::Overloaded.into_response(),
            Self::TooSlow => (
                StatusCode::REQUEST_TIMEOUT,
                "the request took too long to arrive",
            )
                .into_response(),
            Self::Stranger => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "only someone who is signed on can send a request this large",
            )
                .into_response(),
        }
    }
}

impl Place {
    fn new(places: Places) -> Self {
        Self(Arc::new(Taken {
            places,
            state: Mutex::default(),
        }))
    }

    /// Count `more` bytes that arrived. Never waits: requests that each hold a
    /// part and wait for the rest would block one another.
    fn take(&self, more: usize) -> Result<(), Failure> {
        let mut state = lock(&self.0.state);
        if state.streamed {
            return Ok(());
        }
        state.read = state.read.saturating_add(more);
        let cost = state.read.saturating_sub(SMALL) - state.held;
        if cost == 0 {
            return Ok(());
        }
        if state.owner.is_none() && !state.from_anyone {
            state.failed = Some(Failure::Stranger);
            return Err(Failure::Stranger);
        }
        let limits = self.0.places.limits;
        let mut held = lock(&self.0.places.held);
        let own = held.each.get(&state.owner).copied().unwrap_or_default();
        if held.total.saturating_add(cost) > limits.total || own.saturating_add(cost) > limits.each
        {
            drop(held);
            state.failed = Some(Failure::NoPlace);
            return Err(Failure::NoPlace);
        }
        held.total += cost;
        held.each.insert(state.owner, own + cost);
        drop(held);
        state.held += cost;
        state
            .deadline
            .get_or_insert_with(|| Instant::now() + limits.arrival);
        Ok(())
    }

    /// The next part of a body, counted.
    async fn next(
        &self,
        body: &mut axum::body::BodyDataStream,
    ) -> Option<Result<Bytes, axum::Error>> {
        let deadline = lock(&self.0.state).deadline;
        let chunk = match deadline {
            None => body.next().await,
            Some(deadline) => {
                let Ok(chunk) = tokio::time::timeout_at(deadline, body.next()).await else {
                    lock(&self.0.state).failed = Some(Failure::TooSlow);
                    let slow = std::io::Error::from(std::io::ErrorKind::TimedOut);
                    return Some(Err(axum::Error::new(slow)));
                };
                chunk
            }
        };
        match chunk? {
            Ok(chunk) => Some(match self.take(chunk.len()) {
                Ok(()) => Ok(chunk),
                Err(_) => Err(axum::Error::new(ApiError::Overloaded)),
            }),
            Err(e) => Some(Err(e)),
        }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        if state.held == 0 {
            return;
        }
        let mut held = lock(&self.places.held);
        held.total -= state.held;
        if let Some(own) = held.each.get_mut(&state.owner) {
            *own -= state.held;
            if *own == 0 {
                held.each.remove(&state.owner);
            }
        }
    }
}

/// Count the body of this request as this person's. Call it when the caller is
/// known, before the body is read. (The master key is nobody: the nil id.)
pub fn belongs_to(request: &Extensions, person: Uuid) {
    if let Some(place) = request.get::<Place>() {
        let mut state = lock(&place.0.state);
        // What is held already stays with whom it was counted for.
        if state.held == 0 {
            state.owner = Some(person);
        }
    }
}

/// Route layer, `axum::middleware::from_fn(bodies::streamed)`: the bodies of
/// these routes are passed on as they arrive, so they take no place. If one is
/// refused, the rest is read all the same (for a while, and not from people who
/// are not signed on): browsers show an answer only to those who could send
/// everything.
pub async fn streamed(req: Request, next: Next) -> Response {
    let place = req.extensions().get::<Place>().cloned();
    if let Some(place) = &place {
        lock(&place.0.state).streamed = true;
    }
    let (parts, body) = req.into_parts();
    let body = Arc::new(tokio::sync::Mutex::new(body.into_data_stream().fuse()));
    let passed = stream::unfold(body.clone(), |body| async move {
        let chunk = body.lock().await.next().await?;
        Some((chunk, body))
    })
    .fuse();
    let req = Request::from_parts(parts, Body::from_stream(passed));
    let res = next.run(req).await;
    let known = place.is_some_and(|place| lock(&place.0.state).owner.is_some());
    if known && !res.status().is_success() {
        let rest = async { while let Some(Ok(_)) = body.lock().await.next().await {} };
        // (Whether or not all of it came.)
        let _ = tokio::time::timeout(REFUSED, rest).await;
    }
    res
}

/// Route layer, for a route that takes large bodies from people who are not
/// signed on: they share the part of one person. Everywhere else, a body over
/// [`SMALL`] is refused until it [`belongs_to`] someone.
pub async fn from_anyone(req: Request, next: Next) -> Response {
    if let Some(place) = req.extensions().get::<Place>() {
        lock(&place.0.state).from_anyone = true;
    }
    next.run(req).await
}

/// Middleware over all routes: count what is read of a body until the request
/// is answered. 503 if there is no place left, 408 if it arrives too slowly, 413 if
/// it is large and nobody is signed on.
pub async fn limit(State(places): State<Places>, req: Request, next: Next) -> Response {
    let small = req
        .body()
        .size_hint()
        .upper()
        .is_some_and(|most| most <= SMALL as u64);
    // What a tool calls belongs to a request that has its place.
    if small || req.extensions().get::<McpGrant>().is_some() {
        return next.run(req).await;
    }
    let place = Place::new(places);
    let (mut parts, body) = req.into_parts();
    parts.extensions.insert(place.clone());
    let counted = stream::unfold(
        (body.into_data_stream(), place.clone()),
        |(mut body, place)| async move {
            let chunk = place.next(&mut body).await?;
            Some((chunk, (body, place)))
        },
    )
    .fuse();
    let res = next
        .run(Request::from_parts(parts, Body::from_stream(counted)))
        .await;
    let failed = lock(&place.0.state).failed;
    match failed {
        Some(failure) => {
            tracing::warn!(?failure, "refused a request with a large body");
            failure.into_response()
        }
        None => res,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(total: usize, each: usize) -> Places {
        Places::new(Limits {
            total,
            each,
            ..Limits::default()
        })
    }

    fn place(places: &Places, owner: u128) -> Place {
        let place = Place::new(places.clone());
        let mut request = Extensions::new();
        request.insert(place.clone());
        belongs_to(&request, Uuid::from_u128(owner));
        place
    }

    #[test]
    fn small_bodies_are_free_and_large_ones_share() {
        let places = places(1_000, 600);
        let ada = place(&places, 1);
        assert_eq!(ada.take(SMALL - 10), Ok(()));
        assert_eq!(ada.take(10), Ok(()));
        assert_eq!(lock(&places.held).total, 0, "free");
        assert_eq!(ada.take(300), Ok(()));
        assert_eq!(ada.take(300), Ok(()));
        // What was read stays with whom it was counted for, and is given back there.
        let mut request = Extensions::new();
        request.insert(ada.clone());
        belongs_to(&request, Uuid::from_u128(9));
        drop(request);
        // One person has only a part, in one request or in several.
        assert_eq!(place(&places, 1).take(SMALL + 1), Err(Failure::NoPlace));
        assert_eq!(place(&places, 1).take(SMALL), Ok(()), "small ones pass");
        let grace = place(&places, 2);
        assert_eq!(grace.take(SMALL + 400), Ok(()));
        assert_eq!(
            place(&places, 3).take(SMALL + 1),
            Err(Failure::NoPlace),
            "all are taken"
        );
        assert_eq!(place(&places, 3).take(SMALL), Ok(()));
        drop(ada);
        assert_eq!(lock(&places.held).total, 400, "given back");
        assert_eq!(place(&places, 1).take(SMALL + 600), Ok(()));
        drop(grace);
        let held = lock(&places.held);
        assert_eq!((held.total, held.each.len()), (0, 0));
        drop(held);
        assert_eq!(place(&places, 1).take(usize::MAX), Err(Failure::NoPlace));
        let stranger = Place::new(places.clone());
        assert_eq!(stranger.take(SMALL), Ok(()));
        assert_eq!(stranger.take(1), Err(Failure::Stranger));
        assert_eq!(lock(&places.held).total, 0);
    }

    /// A body that sends these bytes and then nothing more, without an end.
    fn stalled(bytes: usize) -> Body {
        let sent = stream::iter([Ok::<_, std::io::Error>(Bytes::from(vec![b' '; bytes]))]);
        Body::from_stream(sent.chain(stream::pending()))
    }

    #[tokio::test]
    async fn a_route_can_pass_bodies_on_and_a_slow_sender_is_stopped() {
        use axum::{Router, middleware::from_fn, routing::post};
        use tower::ServiceExt;

        let read = |body: Bytes| async move { body.len().to_string() };
        let app = Router::new()
            .route("/streamed", post(read))
            .route_layer(from_fn(streamed))
            .merge(
                Router::new()
                    .route("/held", post(read))
                    .route_layer(from_fn(from_anyone)),
            )
            .route("/signed-on", post(read))
            .layer(axum::middleware::from_fn_with_state(
                Places::new(Limits {
                    total: 1_000,
                    each: 1_000,
                    arrival: Duration::from_millis(50),
                }),
                limit,
            ));
        let send = |path: &str, body: Body| {
            let req = Request::post(path).body(body).unwrap();
            let app = app.clone();
            async move { app.oneshot(req).await.unwrap() }
        };
        let of = |bytes: usize| Body::from(vec![b' '; bytes]);
        assert_eq!(send("/held", of(SMALL + 1_000)).await.status(), 200);
        let refused = send("/held", of(SMALL + 1_001)).await;
        assert_eq!(refused.status(), 503);
        assert!(refused.headers().contains_key("retry-after"));
        assert_eq!(send("/streamed", of(SMALL * 4)).await.status(), 200);
        assert_eq!(send("/signed-on", of(SMALL)).await.status(), 200);
        assert_eq!(send("/signed-on", of(SMALL + 1)).await.status(), 413);
        assert_eq!(send("/held", stalled(SMALL + 1)).await.status(), 408);
        // Neither what takes no place nor what is passed on has this time limit.
        for (path, bytes) in [("/held", SMALL), ("/streamed", SMALL * 4)] {
            let waiting =
                tokio::time::timeout(Duration::from_millis(200), send(path, stalled(bytes)));
            assert!(waiting.await.is_err(), "{path}");
        }
    }

    #[test]
    fn a_body_has_a_sensible_shape() {
        let list = |n: usize| format!("[{}1]", "1,".repeat(n - 1));
        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(json_text(list(MAX_VALUES).as_bytes()).is_ok());
        assert!(json_text(list(MAX_VALUES + 1).as_bytes()).is_err());
        assert!(json_text(deep(MAX_LEVELS).as_bytes()).is_ok());
        assert!(json_text(deep(MAX_LEVELS + 1).as_bytes()).is_err());
        // What looks like structure inside a text is none.
        let text = format!(r#"{{"a": "\"{}\\"}}"#, "[{,".repeat(MAX_VALUES));
        assert_eq!(json_text(text.as_bytes()), Ok(text.as_str()));
        for bad in [&b"{"[..], b"{} x", b"", b"[1,]", b"\"\xFF\"", b"\"\\"] {
            assert!(json_text(bad).is_err(), "{bad:?}");
        }
    }
}
