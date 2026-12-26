// SPDX-License-Identifier: MPL-2.0

//! The files that are sent take turns, so that whoever does not read what they asked for,
//! or reads it slowly, holds up nobody else.
//!
//! A chunk of a file has 1 MiB and is sealed as a whole, so it is read as a whole. That
//! takes a moment, whoever asks, and only [`READS`] are read at a time. What stays in
//! memory until the client has it is a *piece* of it, from a store that all share:
//!
//! * The first piece is small. The next is twice as large if the client took the last one
//!   [`QUICKLY`], and small again if not. So a client that is slow, or takes nothing, has
//!   little, and a fast one reads whole chunks.
//! * Nobody has more than is left for the others: one person at most half of all, two a
//!   third each, and so on. So there is something left for the next one.
//! * If there is not enough for all, pieces are small, and whoever has the least is next.
//! * Only if somebody still waits who has less than an even part, a connection is cut off
//!   whose client took longer than [`LATE`] for a piece, of a person who has more than that.
//!   (It can go on where it stopped, with `Range`.)

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use axum::body::Bytes;
use tokio::{sync::oneshot, time::Instant};
use uuid::Uuid;

use crate::{
    answers::{Share, lock},
    chunks::CHUNK,
};

/// Bytes of all pieces.
const TOTAL: usize = 12 << 20;
/// Chunks that are read at a time, for all people and for one. Each is there twice:
/// sealed and open.
const READS: (u32, u32) = (4, 2);
/// The first piece of a file, and each while there is little left.
const FIRST: usize = 256 << 10;
const SMALL: usize = 64 << 10;
/// Less than this is little.
const LITTLE: usize = TOTAL / 2;
/// How soon a client asks for more that takes pieces as fast as they are read.
const QUICKLY: Duration = Duration::from_millis(500);
/// How long a client may take for a piece that others wait for. (64 KiB in 5 seconds are
/// 13 KB in a second.)
const LATE: Duration = Duration::from_secs(5);

/// Where the pieces of a server are. Clones share it.
#[derive(Clone)]
pub struct Pieces {
    store: Arc<Mutex<Store>>,
    reads: Share,
}

struct Store {
    left: usize,
    /// What each person has. Nobody is in it with nothing.
    people: HashMap<Uuid, usize>,
    /// In the order in which they came.
    waiting: Vec<Waiting>,
}

struct Waiting {
    person: Uuid,
    most: usize,
    turn: oneshot::Sender<Taken>,
}

/// So many bytes of the store, given back when this is dropped.
struct Taken {
    store: Arc<Mutex<Store>>,
    person: Uuid,
    size: usize,
    since: Instant,
}

/// Part of a file, with its place.
struct Piece {
    bytes: Bytes,
    _taken: Arc<Taken>,
}

impl AsRef<[u8]> for Piece {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Store {
    fn has(&self, person: Uuid) -> usize {
        self.people.get(&person).copied().unwrap_or_default()
    }

    /// Who is next: whoever has the least, and of these who came first.
    fn next(&self) -> Option<(usize, &Waiting)> {
        let waiting = self.waiting.iter().enumerate();
        // (Those who went away are not waiting any more.)
        let waiting = waiting.filter(|(_, w)| !w.turn.is_closed());
        waiting.min_by_key(|(_, w)| self.has(w.person))
    }

    /// How much `person` gets now of `most`. `None`: they have to wait.
    fn part(&self, person: Uuid, most: usize) -> Option<usize> {
        let has = self.has(person);
        let size = if self.left < LITTLE {
            most.min(SMALL)
        } else {
            most
        };
        [size, most.min(SMALL)]
            .into_iter()
            .find(|size| *size <= self.left && (has == 0 || has + size <= self.left - size))
    }

    /// Whether what `person` has should go to someone who waits.
    fn wants_from(&self, person: Uuid) -> bool {
        let Some((_, next)) = self.next() else {
            return false;
        };
        let new = usize::from(!self.people.contains_key(&next.person));
        let even = TOTAL / (self.people.len() + new);
        // (With very many people an even part is less than a piece.)
        self.has(next.person) + next.most.min(SMALL) <= even.max(SMALL) && self.has(person) > even
    }
}

/// Give those who wait what there is.
fn serve(store: &Arc<Mutex<Store>>) {
    // (Dropped after the lock: they give back themselves.)
    let mut gone = Vec::new();
    let mut held = lock(store);
    held.waiting.retain(|w| !w.turn.is_closed());
    while let Some((at, next)) = held.next() {
        let person = next.person;
        let Some(size) = held.part(person, next.most) else {
            break;
        };
        let next = held.waiting.remove(at);
        held.left -= size;
        *held.people.entry(person).or_default() += size;
        let taken = Taken {
            store: store.clone(),
            person,
            size,
            since: Instant::now(),
        };
        gone.extend(next.turn.send(taken).err());
    }
    drop(held);
    drop(gone);
}

impl Drop for Taken {
    fn drop(&mut self) {
        {
            let mut store = lock(&self.store);
            store.left += self.size;
            let left = store.has(self.person) - self.size;
            if left == 0 {
                store.people.remove(&self.person);
            } else {
                store.people.insert(self.person, left);
            }
        }
        serve(&self.store);
    }
}

/// The pieces of one answer that its client does not have yet. The connection asks it
/// whether they are [`late`](Self::late).
#[derive(Clone, Default)]
pub struct Sent(Arc<Mutex<Vec<Weak<Taken>>>>);

impl Sent {
    fn add(&self, taken: &Arc<Taken>) {
        let mut pieces = lock(&self.0);
        pieces.retain(|p| p.strong_count() > 0);
        pieces.push(Arc::downgrade(taken));
    }

    /// Whether the client takes too long for a piece that someone else should have.
    pub fn late(&self) -> bool {
        // (Oldest first. Dropped after the lock.)
        let oldest = lock(&self.0).iter().find_map(Weak::upgrade);
        let Some(taken) = oldest.filter(|t| t.since.elapsed() >= LATE) else {
            return false;
        };
        let wanted = lock(&taken.store).wants_from(taken.person);
        drop(taken);
        wanted
    }
}

impl Default for Pieces {
    fn default() -> Self {
        Self {
            store: Arc::new(Mutex::new(Store {
                left: TOTAL,
                people: HashMap::new(),
                waiting: Vec::new(),
            })),
            reads: Share::new(READS.0, READS.1),
        }
    }
}

/// How large the next piece of a file may be, by how the client took the last one.
pub struct Pace {
    size: usize,
    since: Option<Instant>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            size: FIRST,
            since: None,
        }
    }
}

impl Pace {
    fn next(&mut self) -> usize {
        if let Some(since) = self.since {
            self.size = if since.elapsed() <= QUICKLY {
                (self.size * 2).min(CHUNK)
            } else {
                SMALL
            };
        }
        self.size
    }
}

impl Pieces {
    /// The next piece for `person`, of `most` bytes that are left in its chunk: `read`
    /// gives as many of them as it is asked for. It waits for its turn.
    pub async fn next<E>(
        &self,
        person: Uuid,
        sent: &Sent,
        pace: &mut Pace,
        most: usize,
        read: impl AsyncFnOnce(usize) -> Result<Bytes, E>,
    ) -> Result<Bytes, E> {
        let (turn, taken) = oneshot::channel();
        lock(&self.store).waiting.push(Waiting {
            person,
            most: most.min(pace.next()),
            turn,
        });
        serve(&self.store);
        let taken = taken.await;
        let reading = self.reads.turn(person, 1).await;
        // (Neither is closed, so both are there.)
        let mut bytes = read(taken.as_ref().map_or(SMALL, |t| t.size)).await?;
        if let Ok(mut taken) = taken {
            if bytes.len() < CHUNK {
                // Without the rest of its chunk.
                bytes = Bytes::copy_from_slice(&bytes);
            }
            taken.since = Instant::now();
            let taken = Arc::new(taken);
            sent.add(&taken);
            bytes = Bytes::from_owner(Piece {
                bytes,
                _taken: taken,
            });
        }
        drop(reading);
        pace.since = Some(Instant::now());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use tokio::task::JoinSet;

    use super::*;

    fn person(n: u128) -> Uuid {
        Uuid::from_u128(n + 1)
    }

    async fn piece(pieces: &Pieces, of: Uuid, sent: &Sent, pace: &mut Pace, most: usize) -> Bytes {
        let read = async |size: usize| {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok::<_, Infallible>(Bytes::from(vec![0; size]))
        };
        let Ok(bytes) = pieces.next(of, sent, pace, most, read).await;
        assert!(!bytes.is_empty() && bytes.len() <= most);
        bytes
    }

    /// The same, if it comes soon.
    async fn now(pieces: &Pieces, of: Uuid) -> Option<Bytes> {
        let (sent, mut pace) = (Sent::default(), Pace::default());
        let piece = piece(pieces, of, &sent, &mut pace, CHUNK);
        tokio::time::timeout(Duration::from_secs(1), piece)
            .await
            .ok()
    }

    /// Who gets a file, at `rate` bytes in a second. How long it took, or `None` if the
    /// connection was cut off.
    async fn download(pieces: &Pieces, of: Uuid, size: usize, rate: usize) -> Option<Duration> {
        let (sent, mut pace, start) = (Sent::default(), Pace::default(), Instant::now());
        let mut at = 0;
        while at < size {
            let most = (CHUNK - at % CHUNK).min(size - at);
            let bytes = piece(pieces, of, &sent, &mut pace, most).await;
            let gone = Duration::from_millis((bytes.len() * 1000 / rate) as u64);
            let (since, look) = (Instant::now(), Duration::from_secs(1));
            while since.elapsed() < gone {
                // As the connection does.
                if sent.late() || since.elapsed() >= Duration::from_secs(60) {
                    return None;
                }
                tokio::time::sleep(look.min(gone.saturating_sub(since.elapsed()))).await;
            }
            at += bytes.len();
        }
        Some(start.elapsed())
    }

    /// With `people` who open `each` connections and read at `rate`, again and again: how
    /// long a small picture and a `file` take someone else, who reads quickly.
    async fn beside(people: u128, each: usize, rate: usize, file: usize) -> (Duration, Duration) {
        let pieces = Pieces::default();
        let mut others = JoinSet::new();
        for n in 0..people * each as u128 {
            let (pieces, of) = (pieces.clone(), person(n % people));
            others.spawn(async move {
                loop {
                    download(&pieces, of, 3 << 20, rate).await;
                }
            });
        }
        let (mut picture, mut large) = (Duration::ZERO, Duration::ZERO);
        let me = person(1_000);
        // From the first moment, and when all of them have what they can get.
        for wait in [0, 7, 60, 61] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            for (size, took) in [(20_000, &mut picture), (file, &mut large)] {
                let time = download(&pieces, me, size, 100 << 20).await;
                *took = time.expect("never cut off").max(*took);
            }
        }
        (picture, large)
    }

    #[tokio::test(start_paused = true)]
    async fn those_who_do_not_read_hold_up_nobody_else() {
        // (So many that nothing is left for the next but what is taken from others.)
        for (people, each, size, most) in [
            (4, 7, 5_000_000, 5),
            (4, 60, 5_000_000, 5),
            (20, 7, 5_000_000, 5),
            (20, 60, 5_000_000, 5),
            (300, 1, 20_000, 40),
            (300, 4, 20_000, 40),
        ] {
            // Nothing, very slowly, and slowly.
            for rate in [1, 2_000, 20_000] {
                let took = beside(people, each, rate, size).await;
                let most = Duration::from_secs(most);
                let what = format!("{people} x {each} at {rate}: {took:?}");
                assert!(took.0 < most && took.1 < most, "{what}");
            }
        }
    }

    /// An honest slow line, with as many connections as a browser opens.
    #[tokio::test(start_paused = true)]
    async fn a_slow_line_is_not_cut_off() {
        for others in [0, 4, 20] {
            let pieces = Pieces::default();
            let mut busy = JoinSet::new();
            for n in 0..others * 28 {
                let (pieces, of) = (pieces.clone(), person(n % others));
                busy.spawn(async move {
                    loop {
                        download(&pieces, of, 3 << 20, 1).await;
                    }
                });
            }
            tokio::time::sleep(Duration::from_secs(20)).await;
            for connections in [1, 6] {
                let mut mine = JoinSet::new();
                for _ in 0..connections {
                    let pieces = pieces.clone();
                    mine.spawn(async move {
                        download(&pieces, person(1_000), 1_000_000, 50_000 / connections).await
                    });
                }
                while let Some(took) = mine.join_next().await {
                    assert!(took.unwrap().is_some(), "{others} others, {connections}");
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn something_is_left_for_the_next_person() {
        let pieces = Pieces::default();
        let left = || lock(&pieces.store).left;
        let mut kept = Vec::new();
        for n in 0..6 {
            while let Some(piece) = now(&pieces, person(n)).await {
                kept.push(piece);
            }
            let has = lock(&pieces.store).has(person(n));
            assert!(has > 0 && has <= left(), "{n}: {has} of {}", left());
        }
        kept.clear();
        assert_eq!(left(), TOTAL);
        assert!(lock(&pieces.store).people.is_empty());
        // Those who went away wait for nothing.
        serve(&pieces.store);
        assert!(lock(&pieces.store).waiting.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_piece_is_as_large_as_its_client_is_quick() {
        let (pieces, sent, mut pace) = (Pieces::default(), Sent::default(), Pace::default());
        let mut sizes = Vec::new();
        for wait in [0, 100, 100, 100, 3_000, 0] {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let piece = piece(&pieces, person(1), &sent, &mut pace, CHUNK).await;
            sizes.push(piece.len() >> 10);
        }
        assert_eq!(sizes, [256, 512, 1024, 1024, 64, 128]);
    }

    /// Only those who are too slow, have more than others, and only while someone waits.
    #[tokio::test(start_paused = true)]
    async fn who_is_late_gives_way_only_if_others_wait() {
        let pieces = Pieces::default();
        let (sent, mut kept) = (Sent::default(), Vec::new());
        // All that one can have, on one connection.
        loop {
            let mut pace = Pace::default();
            let piece = piece(&pieces, person(1), &sent, &mut pace, CHUNK);
            match tokio::time::timeout(LOOK, piece).await {
                Ok(piece) => kept.push(piece),
                Err(_) => break,
            }
        }
        tokio::time::sleep(LATE * 100).await;
        assert!(!sent.late(), "nobody waits");
        let mut others = Vec::new();
        for n in 2..12 {
            while let Some(piece) = now(&pieces, person(n)).await {
                others.push(piece);
            }
        }
        let next = tokio::spawn({
            let pieces = pieces.clone();
            async move { now(&pieces, person(99)).await }
        });
        tokio::task::yield_now().await;
        assert!(sent.late());
        // Who has less than the others may take their time.
        let (little, mut pace) = (Sent::default(), Pace::default());
        assert!(!little.late());
        kept.clear();
        assert!(next.await.unwrap().is_some());
        let _piece = piece(&pieces, person(50), &little, &mut pace, 1_000).await;
        tokio::time::sleep(LATE * 2).await;
        assert!(!little.late() && !sent.late());
    }

    #[tokio::test(start_paused = true)]
    async fn a_piece_has_its_time_though_others_wait() {
        let (pieces, sent, mut pace) = (Pieces::default(), Sent::default(), Pace::default());
        let _mine = piece(&pieces, person(0), &sent, &mut pace, CHUNK).await;
        let since = Instant::now();
        let mut others = Vec::new();
        while lock(&pieces.store).left > 0 {
            others.push(now(&pieces, person(1 + others.len() as u128)).await);
        }
        let waits = pieces.clone();
        let next = tokio::spawn(async move { now(&waits, person(999)).await });
        tokio::task::yield_now().await;
        assert!(since.elapsed() < LATE && !sent.late());
        next.abort();
        tokio::time::sleep(LATE).await;
        assert!(!sent.late(), "nobody waits any more");
        let next = tokio::spawn(async move { now(&pieces, person(999)).await });
        tokio::task::yield_now().await;
        assert!(sent.late());
        next.abort();
    }

    const LOOK: Duration = Duration::from_secs(1);
}
