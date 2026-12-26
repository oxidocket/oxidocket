// SPDX-License-Identifier: MPL-2.0

//! How much memory large answers may take together. A small request can ask for
//! the longest texts, so many at once could end the server.
//!
//! * Lists end early at a number of bytes (`api::pagination`).
//! * Whoever reads long texts takes a [`Room`] first, waiting for it briefly, and
//!   sends the answer with [`Room::answer`]. The room shrinks to the size of the
//!   answer when that is built, and is given back when it was sent.
//! * A client that reads slowly keeps its room only for so long
//!   ([`Limits::sending`]): then the answer is cut off.
//! * Nobody is locked out by those who fill the rooms: a list without one is
//!   shorter ([`Rooms::list`]), and a short text needs none ([`Rooms::text`]).
//!   A person can only have a part of all rooms.
//!
//! A tool takes one room for all it does, before it starts. What it calls takes
//! none: it would wait for itself.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use uuid::Uuid;

use crate::{
    api::pagination::MAX_TEXTS,
    auth::AuthUser,
    bodies::SMALL,
    error::{ApiError, ApiResult},
};

/// Bytes for an answer while it is built: the rows, their texts, and the JSON.
const ROOM: u32 = 3 * 1024 * 1024;
/// The same for a tool, which reads the answers of others, and gives each text
/// twice.
const TOOL_ROOM: u32 = 6 * 1024 * 1024;
/// The longest list without a room: [`SMALL`] bytes of texts at the worst escape,
/// so only one whose first text is long on its own can have more.
const MAX_WITHOUT: usize = 6 * SMALL;
/// Bytes that are handed to the connection at once. It keeps a few of these.
const PART: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Bytes of all rooms of a server.
    pub total: u32,
    /// The same, of one person.
    pub each: u32,
    /// How long to wait for a room. A tool, which has more time, waits five times
    /// as long.
    pub patience: Duration,
    /// How long a client may take no part of its answer. A slow one that reads
    /// gets all of it, unless there is no room for others after this time.
    pub sending: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: 48 * 1024 * 1024,
            each: 12 * 1024 * 1024,
            patience: Duration::from_secs(2),
            sending: Duration::from_secs(60),
        }
    }
}

/// The rooms of one server. Clones share them.
#[derive(Clone)]
pub struct Rooms {
    limits: Limits,
    all: Arc<Semaphore>,
    people: Arc<Mutex<HashMap<Uuid, Weak<Semaphore>>>>,
}

impl Default for Rooms {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Memory for one answer, given back when this is dropped.
#[derive(Debug)]
pub struct Room {
    /// The person's part and that of all, of the same size. `None`: nothing
    /// is counted.
    taken: Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)>,
    all: Arc<Semaphore>,
    /// The most bytes of an answer.
    max: usize,
    sending: Duration,
}

impl Rooms {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            all: Arc::new(Semaphore::new(limits.total as usize)),
            people: Arc::default(),
        }
    }

    fn of(&self, person: Uuid) -> Arc<Semaphore> {
        let mut people = lock(&self.people);
        if let Some(own) = people.get(&person).and_then(Weak::upgrade) {
            return own;
        }
        // Forget those who have none any more.
        people.retain(|_, own| own.strong_count() > 0);
        let own = Arc::new(Semaphore::new(self.limits.each as usize));
        people.insert(person, Arc::downgrade(&own));
        own
    }

    fn none(&self) -> Room {
        Room {
            taken: None,
            all: self.all.clone(),
            max: usize::MAX,
            sending: self.limits.sending,
        }
    }

    async fn take(&self, person: Uuid, bytes: u32, patience: Duration) -> ApiResult<Room> {
        // The person's own first: who waits for that keeps nobody else waiting.
        let both = async {
            let own = self.of(person).acquire_many_owned(bytes).await?;
            let all = self.all.clone().acquire_many_owned(bytes).await?;
            Ok::<_, tokio::sync::AcquireError>((own, all))
        };
        match tokio::time::timeout(patience, both).await {
            Ok(Ok(taken)) => Ok(Room {
                taken: Some(taken),
                ..self.none()
            }),
            _ => Err(ApiError::Overloaded),
        }
    }

    /// For a list of long texts, and how many bytes of them it may have: few if
    /// there is no room now. (Then a list that begins with a long text gets 503,
    /// as that text would alone.)
    pub async fn list(&self, user: &AuthUser) -> (Room, i64) {
        if user.is_tool() {
            return (self.none(), MAX_TEXTS);
        }
        if let Ok(room) = self.take(user.id, ROOM, self.limits.patience).await {
            return (room, MAX_TEXTS);
        }
        let room = Room {
            max: MAX_WITHOUT,
            ..self.none()
        };
        (room, i64::try_from(SMALL).unwrap_or(MAX_TEXTS))
    }

    /// For one text of `bytes`. 503 if it is long and there is no room.
    pub async fn text(&self, user: &AuthUser, bytes: i32) -> ApiResult<Room> {
        if user.is_tool() || usize::try_from(bytes).is_ok_and(|n| n <= SMALL) {
            return Ok(self.none());
        }
        self.take(user.id, ROOM, self.limits.patience).await
    }

    /// For all that a tool reads and answers. 503 if there is no room.
    pub async fn tool(&self, person: Uuid) -> ApiResult<Room> {
        self.take(person, TOOL_ROOM, self.limits.patience * 5).await
    }
}

/// What is left to send of an answer.
struct Sending {
    rest: Bytes,
    /// When the client last took a part.
    last: Instant,
    _room: Room,
}

impl Room {
    /// Answer with `value`, and keep the room until it is sent.
    pub fn answer(mut self, value: &impl Serialize) -> Response {
        let bytes = match serde_json::to_vec(value) {
            Ok(bytes) => Bytes::from(bytes),
            Err(e) => return ApiError::Internal(e.into()).into_response(),
        };
        if bytes.len() > self.max {
            return ApiError::Overloaded.into_response();
        }
        let json = [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )];
        if bytes.len() <= SMALL || self.taken.is_none() {
            return (json, bytes).into_response();
        }
        if let Some((own, all)) = &mut self.taken {
            let spare = own.num_permits().saturating_sub(bytes.len());
            drop((own.split(spare), all.split(spare)));
        }
        (json, self.send(bytes)).into_response()
    }

    /// `bytes` as a body in parts, so that it is known how far it got.
    fn send(self, bytes: Bytes) -> Body {
        let (sending, all) = (self.sending, self.all.clone());
        let sent = Arc::new(Mutex::new(Some(Sending {
            rest: bytes,
            last: Instant::now(),
            _room: self,
        })));
        // A connection asks for no more while its client does not read, so
        // this cannot wait for it to ask.
        let late = Arc::downgrade(&sent);
        tokio::spawn(async move {
            let mut last = Instant::now();
            loop {
                tokio::time::sleep_until(last + sending).await;
                let Some(sent) = late.upgrade() else { return };
                // Then a few slow ones would keep all others from reading.
                let full = all.available_permits() < TOOL_ROOM as usize;
                let mut sent = lock(&sent);
                match sent.as_ref() {
                    Some(s) if s.last > last && !full => last = s.last,
                    _ => {
                        sent.take();
                        return;
                    }
                }
            }
        });
        // Fused, because compression asks once more after the end.
        let parts = stream::unfold(Some(sent), |sent| async move {
            let sent = sent?;
            let part = match lock(&sent).as_mut() {
                Some(s) if s.rest.is_empty() => return None,
                Some(s) => {
                    let size = s.rest.len().min(PART);
                    s.last = Instant::now();
                    Ok(s.rest.split_to(size))
                }
                None => Err(std::io::Error::from(std::io::ErrorKind::TimedOut)),
            };
            let next = part.is_ok().then_some(sent);
            Some((part, next))
        });
        Body::from_stream(parts.fuse())
    }
}

#[cfg(test)]
mod tests {
    use http_body_util::BodyExt;

    use super::*;

    const LIMITS: Limits = Limits {
        total: 4 * ROOM,
        each: 2 * ROOM,
        patience: Duration::from_millis(50),
        sending: Duration::from_millis(300),
    };

    fn free(rooms: &Rooms) -> usize {
        rooms.all.available_permits()
    }

    #[tokio::test]
    async fn a_person_has_a_part_and_gets_it_back() {
        let rooms = Rooms::new(LIMITS);
        let (ada, bob, cy) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let first = rooms.take(ada, ROOM, LIMITS.patience).await.unwrap();
        let _second = rooms.take(ada, ROOM, LIMITS.patience).await.unwrap();
        assert!(rooms.take(ada, ROOM, LIMITS.patience).await.is_err());
        let _others = (
            rooms.take(bob, ROOM, LIMITS.patience).await.unwrap(),
            rooms.take(bob, ROOM, LIMITS.patience).await.unwrap(),
        );
        assert!(rooms.take(cy, ROOM, LIMITS.patience).await.is_err());
        // Who waits gets what becomes free.
        let waiting = tokio::spawn({
            let rooms = rooms.clone();
            async move { rooms.take(cy, ROOM, LIMITS.patience).await }
        });
        tokio::task::yield_now().await;
        drop(first);
        assert!(waiting.await.unwrap().is_ok());
        assert_eq!(free(&rooms), ROOM as usize);
    }

    #[tokio::test]
    async fn an_answer_keeps_only_its_size_until_it_is_sent() {
        let rooms = Rooms::new(LIMITS);
        let person = Uuid::now_v7();
        let all = free(&rooms);
        // A small one keeps nothing.
        let small = rooms
            .take(person, ROOM, LIMITS.patience)
            .await
            .unwrap()
            .answer(&"x");
        assert_eq!(free(&rooms), all);
        assert_eq!(small.headers()[header::CONTENT_TYPE], "application/json");
        let text = "x".repeat(1_000_000);
        let long = rooms
            .take(person, ROOM, LIMITS.patience)
            .await
            .unwrap()
            .answer(&text);
        assert_eq!(free(&rooms), all - 1_000_002);
        assert_eq!(
            rooms.of(person).available_permits(),
            LIMITS.each as usize - 1_000_002
        );
        let sent = long.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(sent, format!("\"{text}\""));
        assert_eq!(free(&rooms), all);
        // Nor does one whose client went away.
        drop(
            rooms
                .take(person, ROOM, LIMITS.patience)
                .await
                .unwrap()
                .answer(&text),
        );
        assert_eq!(free(&rooms), all);
    }

    #[tokio::test]
    async fn a_slow_reader_gets_all() {
        let rooms = Rooms::new(LIMITS);
        let all = free(&rooms);
        let text = "x".repeat(6 * PART);
        let room = rooms.take(Uuid::now_v7(), ROOM, LIMITS.patience).await;
        let mut body = room.unwrap().answer(&text).into_body();
        let began = Instant::now();
        assert_eq!(read_slowly(&mut body).await, Some(text.len() + 2));
        assert!(began.elapsed() > LIMITS.sending * 2);
        assert_eq!(free(&rooms), all);
        // It ends once and for all: compression asks again.
        assert!(body.frame().await.is_none());
    }

    #[tokio::test]
    async fn slow_readers_do_not_keep_all_room() {
        let rooms = Rooms::new(LIMITS);
        let text = "x".repeat(20 * PART);
        let room = rooms.take(Uuid::now_v7(), ROOM, LIMITS.patience).await;
        let mut slow = room.unwrap().answer(&text).into_body();
        let mut others = Vec::new();
        while let Ok(room) = rooms.take(Uuid::now_v7(), ROOM, LIMITS.patience).await {
            others.push(room);
        }
        let began = Instant::now();
        assert_eq!(read_slowly(&mut slow).await, None);
        assert!(began.elapsed() > LIMITS.sending / 2);
    }

    /// The bytes that came, or `None` if it was cut off.
    async fn read_slowly(body: &mut Body) -> Option<usize> {
        let mut length = 0;
        while let Some(part) = body.frame().await {
            length += part.ok()?.into_data().ok()?.len();
            tokio::time::sleep(LIMITS.sending / 3).await;
        }
        Some(length)
    }

    #[tokio::test]
    async fn who_stops_reading_loses_the_rest() {
        let rooms = Rooms::new(LIMITS);
        let all = free(&rooms);
        let text = "x".repeat(1_000_000);
        let answer = rooms
            .take(Uuid::now_v7(), ROOM, LIMITS.patience)
            .await
            .unwrap()
            .answer(&text);
        let mut body = answer.into_body();
        assert_eq!(
            body.frame()
                .await
                .unwrap()
                .unwrap()
                .into_data()
                .unwrap()
                .len(),
            PART
        );
        // Also if nobody asks for more.
        tokio::time::sleep(LIMITS.sending * 2).await;
        assert_eq!(free(&rooms), all);
        assert!(body.frame().await.unwrap().is_err());
        assert!(body.frame().await.is_none());
    }
}
