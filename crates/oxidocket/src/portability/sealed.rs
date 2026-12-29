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
//! The stream begins with two digests of each account that the space belongs to
//! or is shared with. One is of its record in the archive: an archive in which
//! one was changed (another password or sign-on identity, to get in as them)
//! does not open. The other is of how the person signs on, which the archive may
//! leave out: an account that is on the instance already, from another import,
//! must have the same, or whoever wrote that archive could get in.
//!
//! What this cannot tell is how old a sealed space is: a whole one from an older
//! archive opens in a newer one, with the people it was shared with then.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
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

/// How this person signs on. `u` has it all, whatever an archive leaves out.
/// Keyed, as an address alone could be guessed.
pub fn sign_on_digest(key: &SecretKey, u: &UserRecord) -> String {
    let account = u.account.as_ref();
    let sign_on = json!([
        u.id,
        u.email,
        u.auth_source,
        u.external_id,
        account.and_then(|a| a.password_hash.as_deref()),
    ]);
    let mac = key
        .derive(PURPOSE)
        .mac("sign-on", sign_on.to_string().as_bytes());
    hex::encode(mac)
}

/// Someone who can read a space, as of the export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    /// [`person_digest`] of the record in the archive.
    pub record: String,
    /// [`sign_on_digest`] of the account.
    pub sign_on: String,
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
        people: &BTreeMap<Uuid, Person>,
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
    /// Who could read it, with their [`sign_on_digest`].
    pub sign_ons: HashMap<Uuid, String>,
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
            sign_ons: HashMap::new(),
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
        let damaged = || FormatError::new("a personal project was changed since it was exported");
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
        let unknown = || FormatError::new("a personal project holds data that cannot be in one");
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
            let expected: HashMap<Uuid, Person> =
                serde_json::from_slice(line).map_err(|_| unknown())?;
            return if (expected.iter()).all(|(id, p)| people.get(id) == Some(&p.record)) {
                self.sign_ons = expected
                    .into_iter()
                    .map(|(id, p)| (id, p.sign_on))
                    .collect();
                Ok(())
            } else {
                Err(FormatError::new(
                    "an account that a personal project is shared with, or its owner's, was changed since the export",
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

    fn sealed_people() -> BTreeMap<Uuid, Person> {
        [person(1, "a@x.example"), person(2, "b@x.example")]
            .iter()
            .map(|p| {
                let digests = Person {
                    record: person_digest(p),
                    sign_on: sign_on_digest(&key(1), p),
                };
                (p.id, digests)
            })
            .collect()
    }

    /// The accounts in the archive.
    fn people() -> HashMap<Uuid, String> {
        (sealed_people().into_iter())
            .map(|(id, p)| (id, p.record))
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
        let mut sealer = Sealer::new(k, Uuid::from_u128(space), owner, &sealed_people());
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
        open_with(k, blocks, &people())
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
        let mut sealer = Sealer::new(&k, id, Some(id), &sealed_people());
        sealer.file(Entity::Members);
        let mut lines = Vec::new();
        for n in 0..3 {
            format::line(&member(1, n), &mut lines);
        }
        assert_eq!(sealer.write(&lines), []);
        sealer.file(Entity::AttachmentData);
        let data = json!({ "content_id": id, "seq": 0, "data": "" });
        assert_eq!(sealer.write(format!("{data}\n").as_bytes()), []);
        let written = sealer.remembered;
        let block = sealer.finish();
        let mut opener = Opener::new(&k, &block);
        opener.open(&block, &people(), &mut |_, _| Ok(())).unwrap();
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
        let mut other = people();
        other.insert(Uuid::from_u128(3), "one more is fine".into());
        assert_eq!(open_with(&k, &blocks, &other), Some(20_000));
        let changed = person(2, "mallory@x.example");
        other.insert(changed.id, person_digest(&changed));
        assert_eq!(open_with(&k, &blocks, &other), None);
        other.remove(&changed.id);
        assert_eq!(open_with(&k, &blocks, &other), None);
    }

    /// Two exports of the same space, which differ in the middle: every block
    /// that comes after belongs to the one or to the other.
    #[test]
    fn a_block_belongs_to_those_before_it() {
        let k = key(1);
        let seal = |first: u128| {
            let id = Uuid::from_u128(1);
            let mut sealer = Sealer::new(&k, id, Some(id), &sealed_people());
            sealer.file(Entity::Members);
            let mut blocks = Vec::new();
            for n in std::iter::once(first).chain(1..20_000) {
                let mut line = Vec::new();
                format::line(&member(7, n), &mut line);
                blocks.extend(sealer.write(&line));
            }
            blocks.push(sealer.finish());
            blocks
        };
        let (one, two) = (seal(100_000), seal(200_000));
        assert_eq!(one.len(), two.len());
        assert_eq!(
            (open(&k, &one), open(&k, &two)),
            (Some(20_000), Some(20_000))
        );
        for at in 1..one.len() {
            let mixed = [&one[..at], &two[at..]].concat();
            assert_eq!(open(&k, &mixed), None, "from {at} on");
        }
    }

    /// Not at the end, though every record so far is whole.
    #[test]
    fn the_end_is_part_of_it() {
        let k = key(1);
        let id = Uuid::from_u128(1);
        let mut sealer = Sealer::new(&k, id, Some(id), &sealed_people());
        sealer.file(Entity::Members);
        let mut line = Vec::new();
        format::line(&member(7, 1), &mut line);
        sealer.write(&line);
        let whole = std::mem::take(&mut sealer.buf);
        let mut first = sealer.block(&whole, false);
        assert_eq!(
            open(&k, std::slice::from_ref(&first)),
            None,
            "more must come"
        );
        first.last = true;
        assert_eq!(
            open(&k, std::slice::from_ref(&first)),
            None,
            "marked as the end"
        );
        let end = sealer.finish();
        first.last = false;
        assert_eq!(open(&k, &[first.clone(), end.clone()]), Some(1));
        let mut more = end;
        more.last = false;
        assert_eq!(open(&k, &[first, more]), None, "marked as not the end");
    }

    /// Every way to get in as someone, and to be let in.
    #[test]
    fn digests_say_how_people_sign_on() {
        type Change = fn(&mut UserRecord);
        let whole = || -> UserRecord {
            serde_json::from_value(json!({
                "id": Uuid::from_u128(1), "username": "ada", "display_name": "Ada",
                "email": "a@x.example", "avatar_url": null,
                "auth_source": "local", "external_id": "p:1",
                "account": {
                    "is_admin": false, "is_active": true, "preferences": {},
                    "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
                    "last_login_at": null, "password_hash": "$argon2id$1",
                },
            }))
            .unwrap()
        };
        let digests = |u: &UserRecord| (person_digest(u), sign_on_digest(&key(1), u));
        let before = digests(&whole());
        let changes: [(&str, Change); 5] = [
            ("id", |u| u.id = Uuid::from_u128(2)),
            ("email", |u| u.email = Some("m@x.example".into())),
            ("source", |u| u.auth_source = Some("oidc".into())),
            ("identity", |u| u.external_id = Some("p:2".into())),
            ("password", |u| {
                u.account.as_mut().unwrap().password_hash = Some("$argon2id$2".into());
            }),
        ];
        for (what, change) in changes {
            let mut u = whole();
            change(&mut u);
            let after = digests(&u);
            assert_ne!(before.0, after.0, "{what}");
            assert_ne!(before.1, after.1, "{what}");
        }
        // Not how they sign on, but whether, and under which name.
        let changes: [(&str, Change); 2] = [
            ("active", |u| u.account.as_mut().unwrap().is_active = false),
            ("username", |u| u.username = "eve".into()),
        ];
        for (what, change) in changes {
            let mut u = whole();
            change(&mut u);
            assert_ne!(before.0, digests(&u).0, "{what}");
            assert_eq!(before.1, digests(&u).1, "{what}");
        }
        assert_ne!(before.1, sign_on_digest(&key(2), &whole()));
        assert_eq!(before, VECTOR_PERSON.map(str::to_owned).into());
    }

    /// Archives must open in later versions. If this fails, the format changed:
    /// then it needs a new version, and not new values here.
    #[test]
    fn the_format_stays_as_it_is() {
        let k = key(1);
        let id = Uuid::from_u128(1);
        let mut sealer = Sealer::new(&k, id, Some(id), &sealed_people());
        sealer.file(Entity::Members);
        let mut line = Vec::new();
        format::line(&member(1, 2), &mut line);
        sealer.write(&line);
        let block = sealer.finish();
        assert_eq!(key_id(&k), VECTOR_KEY_ID);
        assert_eq!(hex::encode(Sha256::digest(&block.data)), VECTOR_BLOCK);
        // With a key for this alone, not the one that everything else uses.
        let aad = aad(&block, &[]);
        assert!(k.open(&aad, &block.data).is_err());
        assert!(
            k.derive("personal spaces in archives v1")
                .open(&aad, &block.data)
                .is_ok()
        );
    }

    const VECTOR_PERSON: [&str; 2] = [
        "6c123aca46b081f70905e8aa78e261b83392ba42af3fbdab889740178691e95c",
        "a8334db37859169b8ff35ad4754ce156b7783860430af07e1a5a0fcf1965519d",
    ];
    const VECTOR_KEY_ID: &str = "dd04ec41bd2d3e5b";
    const VECTOR_BLOCK: &str = "e9d0768cada66a4e70a9d6279cafa7ee7d914747686f1ceb11c7406b1799bcd2";

    #[test]
    fn only_what_a_space_has_can_be_in_it() {
        let k = key(1);
        let sealed = |lines: &[u8]| {
            let mut sealer = Sealer::new(&k, Uuid::from_u128(1), None, &sealed_people());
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
