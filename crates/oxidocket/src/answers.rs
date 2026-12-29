// SPDX-License-Identifier: MPL-2.0

//! How much memory large answers may take together. A small request can ask for
//! the longest texts, so many at once could end the server.
//!
//! * Lists end early at a number of bytes (`api::pagination`).
//! * Whoever reads long texts takes a [`Room`] first, waiting for it briefly, and
//!   sends the answer with [`Room::answer`]. The room shrinks to the size of the
//!   answer when that is built, and is given back when it was sent, which
//!   [`connections`](crate::connections) sees to.
//! * Nobody is locked out by those who fill the rooms: a list without one is
//!   shorter ([`Rooms::list`]), and a short text needs none ([`Rooms::text`]).
//!   A person can only have a part of all rooms.
//! * A file is sent in pieces of its own ([`Pieces`]), which take turns, and none is
//!   refused.
//!
//! A tool takes one room for all it does, before it starts. What it calls takes
//! none: it would wait for itself.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use axum::{
    Json,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use crate::{
    api::pagination::MAX_TEXTS,
    auth::AuthUser,
    bodies::SMALL,
    error::{ApiError, ApiResult},
    pieces::Pieces,
};

/// Bytes for an answer while it is built: the rows, their texts, and the JSON.
const ROOM: u32 = 3 * 1024 * 1024;
/// The same for a tool, which reads the answers of others, and gives each text
/// twice.
const TOOL_ROOM: u32 = 6 * 1024 * 1024;
/// Bytes to compress an answer (gzip).
const ENCODER: u64 = 300 * 1024;
/// The longest list without a room: [`SMALL`] bytes of texts at the worst escape,
/// so only one whose first text is long on its own can have more.
const MAX_WITHOUT: usize = 6 * SMALL;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Bytes of all rooms of a server.
    pub total: u32,
    /// The same, of one person.
    pub each: u32,
    /// How long to wait for a room. A tool, which has more time, waits five times
    /// as long.
    pub patience: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: 36 * 1024 * 1024,
            each: 12 * 1024 * 1024,
            patience: Duration::from_secs(2),
        }
    }
}

/// What a thread that panicked had is as good as before here: it only counts.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// So much for all, and so much of it for one person. Clones share it.
#[derive(Debug, Clone)]
pub struct Share {
    all: Arc<Semaphore>,
    each: u32,
    people: Arc<Mutex<HashMap<Uuid, Weak<Semaphore>>>>,
}

/// Part of a [`Share`], given back when this is dropped: the person's and that
/// of all, of the same size.
#[derive(Debug)]
pub struct Taken {
    own: OwnedSemaphorePermit,
    all: OwnedSemaphorePermit,
}

impl Taken {
    /// Give back the part of all, but not the person's.
    pub fn only_own(&mut self) {
        drop(self.all.split(self.all.num_permits()));
    }

    /// Whether others could be waiting for this: there is none left.
    pub fn is_needed(&self) -> bool {
        self.all.num_permits() > 0 && self.left() == 0
    }

    /// How much nobody has now.
    fn left(&self) -> usize {
        self.all.semaphore().available_permits()
    }

    /// Give back all but `needed`.
    fn shrink(&mut self, needed: usize) {
        let spare = self.own.num_permits().saturating_sub(needed);
        drop((self.own.split(spare), self.all.split(spare)));
    }
}

impl Share {
    pub fn new(total: u32, each: u32) -> Self {
        Self {
            all: Arc::new(Semaphore::new(total as usize)),
            each,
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
        let own = Arc::new(Semaphore::new(self.each as usize));
        people.insert(person, Arc::downgrade(&own));
        own
    }

    /// `None` if there is not so much free in time.
    pub async fn take(&self, person: Uuid, amount: u32, patience: Duration) -> Option<Taken> {
        let turn = self.turn(person, amount);
        tokio::time::timeout(patience, turn).await.ok()?
    }

    /// The same, however long it takes. (`None` never comes: nothing is closed.)
    pub async fn turn(&self, person: Uuid, amount: u32) -> Option<Taken> {
        // The person's own first: who waits for that keeps nobody else waiting.
        let own = self.of(person).acquire_many_owned(amount).await.ok()?;
        let all = self.all.clone().acquire_many_owned(amount).await.ok()?;
        Some(Taken { own, all })
    }
}

/// The rooms of one server. Clones share them.
#[derive(Clone)]
pub struct Rooms {
    limits: Limits,
    share: Share,
    /// Lists without a room, which are short but not always very short.
    lists: Share,
    /// Of files that are sent.
    pub pieces: Pieces,
}

impl Default for Rooms {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

/// Memory for one answer, given back when this is dropped.
#[derive(Debug)]
pub struct Room {
    /// `None`: nothing is counted.
    taken: Option<Taken>,
    /// The most bytes of an answer.
    max: usize,
}

const NONE: Room = Room {
    taken: None,
    max: usize::MAX,
};

impl Rooms {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            share: Share::new(limits.total, limits.each),
            lists: Share::new(32, 4),
            pieces: Pieces::default(),
        }
    }

    async fn take(&self, person: Uuid, bytes: u32, patience: Duration) -> ApiResult<Room> {
        let taken = self.share.take(person, bytes, patience).await;
        Ok(Room {
            taken: Some(taken.ok_or(ApiError::Overloaded)?),
            ..NONE
        })
    }

    /// For a list of long texts, and how many bytes of them it may have: few if
    /// there is no room now. (Then a list that begins with a long text gets 503,
    /// as that text would alone.)
    pub async fn list(&self, user: &AuthUser) -> (Room, i64) {
        if user.is_tool() {
            return (NONE, MAX_TEXTS);
        }
        self.list_for(user.id).await
    }

    /// [`list`](Self::list) for a person or a visitor by their id.
    pub async fn list_for(&self, person: Uuid) -> (Room, i64) {
        if let Ok(room) = self.take(person, ROOM, self.limits.patience).await {
            return (room, MAX_TEXTS);
        }
        let taken = self.lists.take(person, 1, self.limits.patience).await;
        let max = if taken.is_some() { MAX_WITHOUT } else { SMALL };
        let room = Room { taken, max };
        (room, i64::try_from(SMALL).unwrap_or(MAX_TEXTS))
    }

    /// For one text of `bytes`. 503 if it is long and there is no room.
    pub async fn text(&self, user: &AuthUser, bytes: i32) -> ApiResult<Room> {
        if user.is_tool() {
            return Ok(NONE);
        }
        self.text_for(user.id, bytes).await
    }

    /// [`text`](Self::text) for a person or a visitor by their id.
    pub async fn text_for(&self, person: Uuid, bytes: i32) -> ApiResult<Room> {
        if usize::try_from(bytes).is_ok_and(|n| n <= SMALL) {
            return Ok(NONE);
        }
        self.take(person, ROOM, self.limits.patience).await
    }

    /// For all that a tool reads and answers. 503 if there is no room.
    pub async fn tool(&self, person: Uuid) -> ApiResult<Room> {
        self.take(person, TOOL_ROOM, self.limits.patience * 5).await
    }

    /// For an answer that is sent while it is read, in large parts.
    pub async fn stream(&self, person: Uuid) -> ApiResult<Room> {
        self.take(person, ROOM, self.limits.patience).await
    }

    /// What an answer of `bytes` keeps: at most all that a person can have.
    fn needs(&self, bytes: u64) -> u32 {
        let bytes = u32::try_from(bytes + ENCODER).unwrap_or(u32::MAX);
        bytes.min(self.limits.each)
    }

    /// For an answer of `bytes` that is built already.
    pub async fn sized(&self, person: Uuid, bytes: u64) -> ApiResult<Room> {
        let patience = self.limits.patience;
        self.take(person, self.needs(bytes), patience).await
    }

    /// The same, if there is room now for all of it.
    pub async fn at_once(&self, person: Uuid, bytes: u64) -> Option<Room> {
        if bytes + ENCODER > self.limits.each.into() {
            return None;
        }
        let room = self.take(person, self.needs(bytes), Duration::ZERO).await;
        room.ok()
    }
}

/// A room on its way to the connection, in the extensions of an answer.
#[derive(Clone)]
struct Kept(Arc<Mutex<Option<Room>>>);

/// The room that an answer was given.
pub fn room_of(answer: &mut Response) -> Option<Room> {
    let kept = answer.extensions_mut().remove::<Kept>()?;
    lock(&kept.0).take()
}

impl Room {
    /// Answer with `value`, and keep the room until it is sent.
    pub fn answer(self, value: &impl Serialize) -> Response {
        let answer = Json(value).into_response();
        if axum::body::HttpBody::size_hint(answer.body())
            .exact()
            .is_some_and(|n| n > self.max as u64)
        {
            return ApiError::Overloaded.into_response();
        }
        self.keep(answer)
    }

    /// Keep the room until `answer` is sent.
    pub fn keep(self, mut answer: Response) -> Response {
        if self.taken.is_some() {
            let kept = Kept(Arc::new(Mutex::new(Some(self))));
            answer.extensions_mut().insert(kept);
        }
        answer
    }

    /// Give back what an answer of `bytes` does not need. A short one needs none.
    pub fn shrink(&mut self, bytes: u64) {
        if bytes <= SMALL as u64 {
            self.taken = None;
        }
        if let Some(taken) = &mut self.taken {
            taken.shrink(usize::try_from(bytes + ENCODER).unwrap_or(usize::MAX));
        }
    }

    /// Whether others could find no room because of this one.
    pub fn is_needed(&self) -> bool {
        self.taken
            .as_ref()
            .is_some_and(|t| t.left() < TOOL_ROOM as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        total: 4 * ROOM,
        each: 2 * ROOM,
        patience: Duration::from_millis(50),
    };

    fn free(rooms: &Rooms) -> usize {
        rooms.share.all.available_permits()
    }

    #[tokio::test]
    async fn a_person_has_a_part_and_gets_it_back() {
        let rooms = Rooms::new(LIMITS);
        let (ada, bob, cy) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let first = rooms.stream(ada).await.unwrap();
        let _second = rooms.stream(ada).await.unwrap();
        assert!(rooms.stream(ada).await.is_err());
        let _others = (
            rooms.stream(bob).await.unwrap(),
            rooms.stream(bob).await.unwrap(),
        );
        assert!(rooms.stream(cy).await.is_err());
        // Who waits gets what becomes free.
        let waiting = tokio::spawn({
            let rooms = rooms.clone();
            async move { rooms.stream(cy).await }
        });
        tokio::task::yield_now().await;
        drop(first);
        assert!(waiting.await.unwrap().is_ok());
        assert_eq!(free(&rooms), ROOM as usize);
    }

    #[tokio::test]
    async fn an_answer_keeps_only_what_it_needs() {
        let rooms = Rooms::new(LIMITS);
        let person = Uuid::now_v7();
        let all = free(&rooms);
        let mut room = rooms.stream(person).await.unwrap();
        room.shrink(1_000_000);
        let needed = 1_000_000 + usize::try_from(ENCODER).unwrap();
        assert_eq!(free(&rooms), all - needed);
        let own = rooms.share.of(person).available_permits();
        assert_eq!(own, LIMITS.each as usize - needed);
        assert!(!room.is_needed());
        let mut answer = room.answer(&"x");
        assert_eq!(free(&rooms), all - needed);
        let mut room = room_of(&mut answer).unwrap();
        assert!(room_of(&mut answer).is_none());
        room.shrink(3);
        assert_eq!(free(&rooms), all);
        // More than there is for one person is all that there is.
        let _large = rooms.sized(person, 1 << 40).await.unwrap();
        assert_eq!(free(&rooms), all - LIMITS.each as usize);
    }
}
