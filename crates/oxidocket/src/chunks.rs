// SPDX-License-Identifier: MPL-2.0

//! Files in Postgres as rows of sealed 1 MiB chunks, for archives
//! (`portability::store`) and attachments (`attachments::store`). They are
//! written and read chunk by chunk, so nothing holds a whole file in memory,
//! and no database connection is held while a client sends or receives.
//!
//! Files hold personal data, so each chunk is sealed before it is stored. The
//! associated data names the table, column, file and position: chunks cannot
//! be swapped, reordered or moved to another file or table.

use std::ops::Range;

use axum::body::Bytes;
use futures_util::{Stream, stream::try_unfold};
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use crate::{
    crypto::{SecretError, SecretKey},
    pieces::{Pace, Pieces, Sent},
};

/// The size of every chunk but the last.
pub const CHUNK: usize = 1 << 20;

/// A table of chunks: `(<owner column> uuid, seq int, data bytea)`.
#[derive(Debug, Clone, Copy)]
pub struct ChunkTable {
    pub table: &'static str,
    /// The column with the id of the file.
    pub owner: &'static str,
}

impl ChunkTable {
    fn aad(&self, id: Uuid, seq: i32) -> Vec<u8> {
        let mut aad = format!("{}.data:", self.table).into_bytes();
        aad.extend_from_slice(id.as_bytes());
        aad.extend_from_slice(&seq.to_be_bytes());
        aad
    }

    /// The bytes of a stored chunk.
    pub fn open(
        &self,
        key: &SecretKey,
        id: Uuid,
        seq: i32,
        sealed: &[u8],
    ) -> Result<Vec<u8>, SecretError> {
        key.open(&self.aad(id, seq), sealed)
    }

    /// Store chunk `seq` of the file `id`.
    pub async fn put(
        &self,
        db: impl PgExecutor<'_>,
        key: &SecretKey,
        id: Uuid,
        seq: i32,
        data: &[u8],
    ) -> sqlx::Result<()> {
        let sealed = key.seal(&self.aad(id, seq), data);
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {} ({}, seq, data) VALUES ($1, $2, $3)",
            self.table, self.owner
        )))
        .bind(id)
        .bind(seq)
        .bind(sealed)
        .execute(db)
        .await?;
        Ok(())
    }

    /// Chunk `seq` of the file `id`; `None` after the last one.
    pub async fn get(
        &self,
        db: impl PgExecutor<'_>,
        key: &SecretKey,
        id: Uuid,
        seq: i32,
    ) -> sqlx::Result<Option<Vec<u8>>> {
        let sealed: Option<Vec<u8>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT data FROM {} WHERE {} = $1 AND seq = $2",
            self.table, self.owner
        )))
        .bind(id)
        .bind(seq)
        .fetch_optional(db)
        .await?;
        sealed
            .map(|s| self.open(key, id, seq, &s))
            .transpose()
            .map_err(|e| sqlx::Error::Decode(Box::new(e)))
    }

    /// The bytes `range` of chunk `seq` of the file `id`, as far as there are some.
    async fn part(
        &self,
        db: &PgPool,
        key: &SecretKey,
        id: Uuid,
        range: &Range<u64>,
    ) -> sqlx::Result<Bytes> {
        let size = CHUNK as u64;
        let Ok(seq) = i32::try_from(range.start / size) else {
            return Ok(Bytes::new());
        };
        let Some(data) = self.get(db, key, id, seq).await? else {
            return Ok(Bytes::new());
        };
        let within = |at: u64| {
            usize::try_from(at.saturating_sub(u64::from(seq.unsigned_abs()) * size))
                .map_or(data.len(), |at| at.min(data.len()))
        };
        let part = within(range.start)..within(range.end);
        Ok(Bytes::from(data).slice(part))
    }

    /// The same as [`stream`](Self::stream) for what many people read at once: in
    /// pieces that take turns.
    pub fn stream_in_turns(
        self,
        db: PgPool,
        key: SecretKey,
        id: Uuid,
        range: Range<u64>,
        turns: Turns,
    ) -> impl Stream<Item = sqlx::Result<Bytes>> {
        try_unfold((range, Pace::default()), move |(rest, mut pace)| {
            let (db, key, turns) = (db.clone(), key.clone(), turns.clone());
            async move {
                if rest.is_empty() {
                    return Ok(None);
                }
                let Turns {
                    pieces,
                    person,
                    sent,
                } = &turns;
                let start = rest.start;
                let whole = CHUNK as u64;
                let end = rest.end.min((start / whole + 1) * whole);
                let most = usize::try_from(end - start).unwrap_or(CHUNK);
                let read = async |size: usize| {
                    let part = start..start + size as u64;
                    self.part(&db, &key, id, &part).await
                };
                let bytes = pieces.next(*person, sent, &mut pace, most, read).await?;
                // (None is missing but by a mistake; the length says so to the client.)
                let next = start + bytes.len() as u64..rest.end;
                Ok((!bytes.is_empty()).then_some((bytes, (next, pace))))
            }
        })
    }

    /// Stream the bytes `range` of the file `id` (to its end, if that comes
    /// first), holding one chunk at a time.
    pub fn stream(
        self,
        db: PgPool,
        key: SecretKey,
        id: Uuid,
        range: Range<u64>,
    ) -> impl Stream<Item = sqlx::Result<Bytes>> {
        try_unfold(range, move |rest| {
            let (db, key) = (db.clone(), key.clone());
            async move {
                if rest.is_empty() {
                    return Ok(None);
                }
                let whole = CHUNK as u64;
                let end = rest.end.min((rest.start / whole + 1) * whole);
                let bytes = self.part(&db, &key, id, &(rest.start..end)).await?;
                let next = rest.start + bytes.len() as u64;
                // A short chunk is the last one.
                let rest = next..if next < end { next } else { rest.end };
                Ok((!bytes.is_empty()).then_some((bytes, rest)))
            }
        })
    }
}

/// Whose file is sent, and where each piece of it waits for its turn.
#[derive(Clone)]
pub struct Turns {
    pub pieces: Pieces,
    pub person: Uuid,
    pub sent: Sent,
}

/// Cuts a stream of bytes into chunks, holding at most one.
#[derive(Default)]
pub struct Chunker {
    buf: Vec<u8>,
    seq: i32,
}

impl Chunker {
    /// Move bytes from `data` into the current chunk. Returns whether the
    /// chunk is complete: then store it, call [`next`](Self::next) and go on.
    pub fn fill(&mut self, data: &mut Bytes) -> bool {
        let n = data.len().min(CHUNK - self.buf.len());
        // (A vector that grows on its own takes up to two chunks.)
        if self.buf.len() + n > self.buf.capacity() {
            let more = (self.buf.capacity() * 2).clamp(n + self.buf.len(), CHUNK);
            self.buf.reserve_exact(more - self.buf.len());
        }
        self.buf.extend_from_slice(&data.split_to(n));
        self.buf.len() == CHUNK
    }

    /// The position and content of the current chunk.
    pub fn chunk(&self) -> (i32, &[u8]) {
        (self.seq, &self.buf)
    }

    /// Start the chunk after this one.
    pub fn next(&mut self) {
        self.buf.clear();
        self.seq += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARCHIVES: ChunkTable = ChunkTable {
        table: "portability_chunks",
        owner: "archive_id",
    };

    #[test]
    fn a_chunk_takes_no_more_than_its_size() {
        let mut chunker = Chunker::default();
        let mut pieces = 0;
        while !chunker.fill(&mut Bytes::from_static(&[7; 10_000])) {
            pieces += 1;
            assert!(chunker.buf.capacity() <= CHUNK, "{pieces}");
        }
        assert_eq!(pieces, CHUNK / 10_000);
        assert_eq!(chunker.chunk().1, vec![7; CHUNK]);
    }

    #[test]
    fn the_associated_data_names_table_column_file_and_position() {
        let id = Uuid::from_bytes([7; 16]);
        let mut expected = b"portability_chunks.data:".to_vec();
        expected.extend_from_slice(&[7; 16]);
        expected.extend_from_slice(&[0, 0, 1, 2]);
        assert_eq!(ARCHIVES.aad(id, 258), expected);

        let key = SecretKey::from_bytes([1; 32]);
        let sealed = key.seal(&expected, b"x");
        assert_eq!(ARCHIVES.open(&key, id, 258, &sealed).unwrap(), b"x");
        assert!(ARCHIVES.open(&key, id, 257, &sealed).is_err());
        assert!(ARCHIVES.open(&key, Uuid::nil(), 258, &sealed).is_err());
        let other = ChunkTable {
            table: "attachment_chunks",
            owner: "content_id",
        };
        assert!(other.open(&key, id, 258, &sealed).is_err());
    }

    #[test]
    fn a_stream_is_cut_into_whole_chunks_whatever_its_pieces() {
        let bytes: Vec<u8> = b"oxidocket"
            .iter()
            .copied()
            .cycle()
            .take(2 * CHUNK + 5)
            .collect();
        for piece in [1000, 700_001, CHUNK, bytes.len()] {
            let mut chunker = Chunker::default();
            let mut chunks = Vec::new();
            for part in bytes.chunks(piece) {
                let mut data = Bytes::copy_from_slice(part);
                while chunker.fill(&mut data) {
                    chunks.push((chunker.chunk().0, chunker.chunk().1.to_vec()));
                    chunker.next();
                }
                assert!(data.is_empty());
            }
            chunks.push((chunker.chunk().0, chunker.chunk().1.to_vec()));
            let sizes: Vec<(i32, usize)> = chunks.iter().map(|(s, c)| (*s, c.len())).collect();
            assert_eq!(sizes, [(0, CHUNK), (1, CHUNK), (2, 5)], "{piece}");
            assert!(
                chunks
                    .into_iter()
                    .flat_map(|(_, c)| c)
                    .eq(bytes.iter().copied())
            );
        }
    }
}
