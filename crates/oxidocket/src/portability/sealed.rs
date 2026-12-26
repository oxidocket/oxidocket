// SPDX-License-Identifier: MPL-2.0

//! Personal spaces inside a full-instance archive.
//!
//! A backup needs them, but whoever makes one may not read them. So each space
//! is one stream of the ordinary records (the space, whom it is shared with, its
//! files and pages), cut into blocks and sealed with a key that only this
//! instance has. The archive shows whose space it is and how much it holds in
//! all: not its name, whom it is shared with, or how many pages it has.
//!
//! The key is derived from the instance key for this purpose alone. Each block
//! is bound to its space, its owner, its number, whether it is the last, and
//! (through its nonce) to every block before it: blocks cannot be moved, left
//! out, repeated or taken from another archive. The nonce follows from all that
//! and the content, so exporting twice gives the same bytes; equal pages in two
//! spaces look different.
//!
//! The stream begins with digests of the accounts that the space belongs to or
//! is shared with. An archive in which one of them was changed (another
//! password or sign-on identity, to get in as them) does not open.

use std::collections::{BTreeMap, HashMap};

use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    codec::{At, MAX_LINE},
    format::{self, Entity, FormatError, Record, SealedSpaceRecord, UserRecord, line_error},
};
use crate::{chunks::CHUNK, crypto::SecretKey};

const PURPOSE: &str = "personal spaces in archives v1";
/// The nonce of a sealed value: after its version byte.
const NONCE: std::ops::Range<usize> = 1..25;
/// Starts the line that says which file the next records belong to. No record
/// starts with it.
const FILE: u8 = b'#';
/// The first "file": the digests, in one line.
const PEOPLE: &str = "people";

/// Names the key without telling anything about it, so an import can say that a
/// space needs another key.
pub fn key_id(key: &SecretKey) -> String {
    hex::encode(&key.derive(PURPOSE).mac("key id", b"")[..8])
}

/// What must not change about an account for the spaces it can read to open.
pub fn person_digest(u: &UserRecord) -> String {
    let account = u.account.as_ref();
    let identity = json!([
        u.id,
        u.username,
        u.email,
        u.auth_source,
        u.external_id,
        account.map(|a| a.is_active),
        account.and_then(|a| a.password_hash.as_deref()),
    ]);
    hex::encode(Sha256::digest(identity.to_string()))
}

/// What a block is bound to.
fn aad(b: &SealedSpaceRecord, before: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(64);
    aad.extend_from_slice(b.space_id.as_bytes());
    // No owner is not the same as any id.
    aad.push(u8::from(b.owner_id.is_some()));
    aad.extend_from_slice(b.owner_id.unwrap_or_default().as_bytes());
    aad.extend_from_slice(&b.seq.to_be_bytes());
    aad.push(u8::from(b.last));
    aad.extend_from_slice(before);
    aad
}

fn nonce(sealed: &[u8]) -> Vec<u8> {
    sealed.get(NONCE).unwrap_or_default().to_vec()
}

/// Seals the records of one space.
pub struct Sealer {
    key: SecretKey,
    space_id: Uuid,
    owner_id: Option<Uuid>,
    seq: i32,
    before: Vec<u8>,
    buf: Vec<u8>,
    counting: bool,
    /// Records of which the check of an import keeps something.
    pub remembered: u64,
}

impl Sealer {
    pub fn new(
        key: &SecretKey,
        space_id: Uuid,
        owner_id: Option<Uuid>,
        people: &BTreeMap<Uuid, String>,
    ) -> Self {
        let mut sealer = Self {
            key: key.derive(PURPOSE),
            space_id,
            owner_id,
            seq: 0,
            before: Vec::new(),
            buf: Vec::new(),
            counting: false,
            remembered: 0,
        };
        sealer.header(PEOPLE);
        format::line(people, &mut sealer.buf);
        sealer
    }

    fn header(&mut self, name: &str) {
        self.buf.push(FILE);
        self.buf.extend_from_slice(name.as_bytes());
        self.buf.push(b'\n');
    }

    /// The next records are of this kind.
    pub fn file(&mut self, entity: Entity) {
        self.header(entity.file());
        self.counting = entity.is_remembered();
    }

    /// Add encoded records. Returns the blocks that are full.
    pub fn write(&mut self, lines: &[u8]) -> Vec<SealedSpaceRecord> {
        if self.counting {
            self.remembered += lines.split_inclusive(|c| *c == b'\n').count() as u64;
        }
        self.buf.extend_from_slice(lines);
        let mut blocks = Vec::new();
        // One stays behind, as the last block is marked.
        while self.buf.len() > CHUNK {
            let rest = self.buf.split_off(CHUNK);
            let full = std::mem::replace(&mut self.buf, rest);
            blocks.push(self.block(&full, false));
        }
        blocks
    }

    /// The last block.
    pub fn finish(mut self) -> SealedSpaceRecord {
        let rest = std::mem::take(&mut self.buf);
        self.block(&rest, true)
    }

    fn block(&mut self, plain: &[u8], last: bool) -> SealedSpaceRecord {
        let mut block = SealedSpaceRecord {
            space_id: self.space_id,
            owner_id: self.owner_id,
            seq: self.seq,
            last,
            data: Vec::new(),
        };
        block.data = (self.key).seal_repeatably(&aad(&block, &self.before), plain);
        self.before = nonce(&block.data);
        self.seq += 1;
        block
    }
}

/// Reads the records of one space again.
pub struct Opener {
    key: SecretKey,
    space_id: Uuid,
    owner_id: Option<Uuid>,
    next: i32,
    before: Vec<u8>,
    done: bool,
    pending: Vec<u8>,
    in_people: bool,
    entity: Option<Entity>,
    line: u64,
    /// Records of which a check keeps something.
    pub remembered: u64,
}

impl Opener {
    pub fn new(key: &SecretKey, first: &SealedSpaceRecord) -> Self {
        Self {
            key: key.derive(PURPOSE),
            space_id: first.space_id,
            owner_id: first.owner_id,
            next: 0,
            before: Vec::new(),
            done: false,
            pending: Vec::new(),
            in_people: false,
            entity: None,
            line: 0,
            remembered: 0,
        }
    }

    pub fn is_for(&self, b: &SealedSpaceRecord) -> bool {
        (self.space_id, self.owner_id) == (b.space_id, b.owner_id)
    }

    /// The last block was read, and nothing is missing.
    pub fn is_complete(&self) -> bool {
        self.done && self.pending.is_empty() && self.entity.is_some()
    }

    /// Open the next block and pass its records on. `people`: the digests of the
    /// accounts in the archive.
    pub fn open(
        &mut self,
        b: &SealedSpaceRecord,
        people: &HashMap<Uuid, String>,
        each: &mut impl FnMut(At, Record) -> Result<(), FormatError>,
    ) -> Result<(), FormatError> {
        let damaged = || FormatError::new("a personal space was changed since it was exported");
        if self.done || !self.is_for(b) || b.seq != self.next {
            return Err(damaged());
        }
        let plain = (self.key.open(&aad(b, &self.before), &b.data)).map_err(|_| damaged())?;
        self.before = nonce(&b.data);
        self.next += 1;
        self.done = b.last;
        for part in plain.split_inclusive(|c| *c == b'\n') {
            self.pending.extend_from_slice(part);
            if self.pending.len() > MAX_LINE {
                return Err(damaged());
            }
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.pending);
                self.line(&line, people, each)?;
            }
        }
        Ok(())
    }

    fn line(
        &mut self,
        line: &[u8],
        people: &HashMap<Uuid, String>,
        each: &mut impl FnMut(At, Record) -> Result<(), FormatError>,
    ) -> Result<(), FormatError> {
        let unknown = || FormatError::new("a personal space holds data that cannot be in one");
        if let Some(name) = line.strip_prefix(&[FILE]) {
            let name = std::str::from_utf8(name.trim_ascii_end()).map_err(|_| unknown())?;
            if name == PEOPLE && self.entity.is_none() {
                self.in_people = true;
                return Ok(());
            }
            let entity = Entity::from_file(name)
                .filter(|e| e.in_a_space() && self.entity.is_none_or(|before| before < *e))
                .ok_or_else(unknown)?;
            self.in_people = false;
            self.entity = Some(entity);
            self.line = 0;
            return Ok(());
        }
        if self.in_people {
            let expected: HashMap<Uuid, String> =
                serde_json::from_slice(line).map_err(|_| unknown())?;
            return if expected.iter().all(|(id, d)| people.get(id) == Some(d)) {
                Ok(())
            } else {
                Err(FormatError::new(
                    "an account that a personal space is shared with, or its owner's, was changed since the export",
                ))
            };
        }
        let entity = self.entity.ok_or_else(unknown)?;
        self.line += 1;
        self.remembered += u64::from(entity.is_remembered());
        if entity != Entity::AttachmentData && format::has_nul(line) {
            return Err(unknown());
        }
        let at = At {
            entity,
            line: self.line,
        };
        let record = (entity.parse(line)).map_err(|e| line_error(entity.file(), self.line, &e))?;
        each(at, record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portability::format::MemberRecord;

    fn key(b: u8) -> SecretKey {
        SecretKey::from_bytes([b; 32])
    }

    fn person(id: u128, email: &str) -> UserRecord {
        serde_json::from_value(json!({
            "id": Uuid::from_u128(id), "username": "ada", "display_name": "Ada",
            "email": email, "avatar_url": null,
        }))
        .unwrap()
    }

    fn people() -> BTreeMap<Uuid, String> {
        [person(1, "a@x.example"), person(2, "b@x.example")]
            .iter()
            .map(|p| (p.id, person_digest(p)))
            .collect()
    }

    fn member(space: u128, n: u128) -> MemberRecord {
        serde_json::from_value(json!({
            "project_id": Uuid::from_u128(space), "user_id": Uuid::from_u128(n),
            "role": "viewer", "added_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    /// A few blocks of members.
    fn seal(k: &SecretKey, space: u128, owner: Option<u128>, more: u128) -> Vec<SealedSpaceRecord> {
        let owner = owner.map(Uuid::from_u128);
        let mut sealer = Sealer::new(k, Uuid::from_u128(space), owner, &people());
        sealer.file(Entity::Members);
        let mut blocks = Vec::new();
        for n in 0..20_000 + more {
            let mut line = Vec::new();
            format::line(&member(7, n), &mut line);
            blocks.extend(sealer.write(&line));
        }
        blocks.push(sealer.finish());
        blocks
    }

    fn open(k: &SecretKey, blocks: &[SealedSpaceRecord]) -> Option<usize> {
        open_with(k, blocks, &people().into_iter().collect())
    }

    fn open_with(
        k: &SecretKey,
        blocks: &[SealedSpaceRecord],
        people: &HashMap<Uuid, String>,
    ) -> Option<usize> {
        let mut opener = Opener::new(k, &blocks[0]);
        let mut n = 0;
        for b in blocks {
            opener
                .open(b, people, &mut |_, r| {
                    assert!(matches!(r, Record::Members(_)));
                    n += 1;
                    Ok(())
                })
                .ok()?;
        }
        opener.is_complete().then_some(n)
    }

    #[test]
    fn what_is_sealed_opens_and_repeats() {
        let blocks = seal(&key(1), 1, Some(1), 0);
        assert!(blocks.len() > 2, "{}", blocks.len());
        assert_eq!(open(&key(1), &blocks), Some(20_000));
        assert_eq!(blocks, seal(&key(1), 1, Some(1), 0));
        assert_eq!(open(&key(2), &blocks), None);
        assert_ne!(key_id(&key(1)), key_id(&key(2)));
    }

    #[test]
    fn both_sides_count_the_same_records() {
        let (k, id) = (key(1), Uuid::from_u128(1));
        let mut sealer = Sealer::new(&k, id, Some(id), &people());
        sealer.file(Entity::Members);
        let mut lines = Vec::new();
        for n in 0..3 {
            format::line(&member(1, n), &mut lines);
        }
        assert!(sealer.write(&lines).is_empty());
        sealer.file(Entity::AttachmentData);
        let data = json!({ "content_id": id, "seq": 0, "data": "" });
        assert!(sealer.write(format!("{data}\n").as_bytes()).is_empty());
        let written = sealer.remembered;
        let block = sealer.finish();
        let mut opener = Opener::new(&k, &block);
        let people = people().into_iter().collect();
        opener.open(&block, &people, &mut |_, _| Ok(())).unwrap();
        assert_eq!((written, opener.remembered), (3, 3), "not the bytes");
    }

    #[test]
    fn equal_content_looks_different_elsewhere() {
        let blocks = seal(&key(1), 1, Some(1), 0);
        for other in [
            seal(&key(1), 2, Some(1), 0),
            seal(&key(1), 1, Some(2), 0),
            seal(&key(1), 1, None, 0),
        ] {
            for (a, b) in blocks.iter().zip(&other) {
                assert_ne!(nonce(&a.data), nonce(&b.data));
                assert_ne!(a.data[25..], b.data[25..]);
            }
        }
    }

    #[test]
    fn blocks_stay_where_they_were() {
        let k = key(1);
        let blocks = seal(&k, 1, Some(1), 0);
        let changed = |f: &dyn Fn(&mut Vec<SealedSpaceRecord>)| {
            let mut b = blocks.clone();
            f(&mut b);
            open(&k, &b)
        };
        let renumber = |b: &mut Vec<SealedSpaceRecord>| {
            for (n, b) in b.iter_mut().enumerate() {
                b.seq = i32::try_from(n).unwrap();
            }
        };
        assert_eq!(changed(&|b| b.swap(0, 1)), None, "swapped");
        assert_eq!(
            changed(&|b| {
                b.swap(0, 1);
                renumber(b);
            }),
            None,
            "swapped, and numbered again"
        );
        assert_eq!(changed(&|b| drop(b.pop())), None, "the end is missing");
        assert_eq!(
            changed(&|b| {
                b.pop();
                b.last_mut().unwrap().last = true;
            }),
            None,
            "the end is missing, and marked"
        );
        assert_eq!(
            changed(&|b| {
                b.remove(1);
                renumber(b);
            }),
            None,
            "one is missing"
        );
        assert_eq!(
            changed(&|b| b.push(b.last().unwrap().clone())),
            None,
            "one more"
        );
        assert_eq!(
            changed(&|b| b
                .iter_mut()
                .for_each(|b| b.owner_id = Some(Uuid::from_u128(2)))),
            None,
            "another owner"
        );
        assert_eq!(
            changed(&|b| b.iter_mut().for_each(|b| b.owner_id = None)),
            None,
            "no owner"
        );
        assert_eq!(
            changed(&|b| b.iter_mut().for_each(|b| b.space_id = Uuid::from_u128(2))),
            None,
            "another space"
        );
        // The last block of another export of the same space, which has more.
        let newer = seal(&k, 1, Some(1), 1);
        assert_eq!(newer.len(), blocks.len());
        assert_eq!(
            changed(&|b| *b.last_mut().unwrap() = newer.last().unwrap().clone()),
            Some(20_001),
            "everything before the last block is the same"
        );
        let mut older = seal(&k, 1, None, 0);
        for b in &mut older {
            b.owner_id = Some(Uuid::from_u128(1));
        }
        assert_eq!(
            changed(&|b| b[1] = older[1].clone()),
            None,
            "a block from another archive"
        );
    }

    #[test]
    fn the_accounts_are_those_of_the_export() {
        let k = key(1);
        let blocks = seal(&k, 1, Some(1), 0);
        let mut other: HashMap<Uuid, String> = people().into_iter().collect();
        other.insert(Uuid::from_u128(3), "one more is fine".into());
        assert_eq!(open_with(&k, &blocks, &other), Some(20_000));
        let changed = person(2, "mallory@x.example");
        other.insert(changed.id, person_digest(&changed));
        assert_eq!(open_with(&k, &blocks, &other), None);
        other.remove(&changed.id);
        assert_eq!(open_with(&k, &blocks, &other), None);
    }

    #[test]
    fn only_what_a_space_has_can_be_in_it() {
        let k = key(1);
        let sealed = |lines: &[u8]| {
            let mut sealer = Sealer::new(&k, Uuid::from_u128(1), None, &people());
            sealer.write(lines);
            vec![sealer.finish()]
        };
        for lines in [
            &b"#projects.ndjson\n"[..],
            b"#users.ndjson\n",
            b"#pages.ndjson\n#members.ndjson\n",
            b"#pages.ndjson\n#people\n{}\n",
            b"#pages.ndjson\n{}\n",
            b"#pages.ndjson\n{\"cut\":",
            b"{}\n",
            b"",
        ] {
            assert_eq!(open(&k, &sealed(lines)), None, "{lines:?}");
        }
        assert_eq!(open(&k, &sealed(b"#pages.ndjson\n")), Some(0));
    }
}
