// SPDX-License-Identifier: MPL-2.0

//! Zip files, as far as office documents need them: read the members that are
//! asked for, within limits, and write a new file.
//!
//! This runs in the server itself, and a small file can unpack to very much. So
//! no member is ever held in memory, neither unpacked nor as it is written.
//! [`Budget`] counts what goes through, both ways, and what has to be kept.
//! With the file (25 MiB) and the new one (28 MiB) a document takes about
//! 100 MiB at the very most, and a server makes two at once.

use std::{
    cell::Cell,
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write as _},
    time::{Duration, Instant},
};

use flate2::{Compression, Crc, read::DeflateDecoder, write::DeflateEncoder};

/// Why a document is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Damaged, protected, or not what it seems.
    Broken,
    /// More members, bytes or nesting than any ordinary document has.
    TooMuch,
    TooLong,
}

/// The most members of a document.
const MAX_MEMBERS: usize = 10_000;
/// The longest name of a member.
const MAX_NAME: usize = 1024;
/// What is read of a document and what is written of it, unpacked, together.
const MAX_BYTES: u64 = 256 << 20;
/// What may be kept in memory of a document while it is made again.
const MAX_KEPT: u64 = 8 << 20;
/// What a single tag or piece of text may take. It is held in memory.
pub const MAX_TOKEN: usize = 4 << 20;
/// How much is written at once.
const PIECE: usize = 32 << 10;
/// How long the work may take.
const MAX_TIME: Duration = Duration::from_secs(20);

/// What is left of the limits for one document.
pub struct Budget {
    bytes: Cell<u64>,
    kept: Cell<u64>,
    until: Instant,
    refused: Cell<Option<Refused>>,
}

impl Budget {
    pub fn new() -> Self {
        Self::with(MAX_BYTES, MAX_TIME)
    }

    fn with(bytes: u64, time: Duration) -> Self {
        Self {
            bytes: Cell::new(bytes),
            kept: Cell::new(MAX_KEPT),
            until: Instant::now() + time,
            refused: Cell::new(None),
        }
    }

    /// `why`, unless a limit was the reason.
    pub fn or(&self, why: Refused) -> Refused {
        self.refused.get().unwrap_or(why)
    }

    fn refuse(&self, why: Refused) -> io::Error {
        self.refused.set(Some(why));
        io::Error::other("over a limit")
    }

    fn take(&self, n: usize) -> io::Result<()> {
        let left = self.bytes.get().checked_sub(n as u64);
        self.bytes
            .set(left.ok_or_else(|| self.refuse(Refused::TooMuch))?);
        if Instant::now() > self.until {
            return Err(self.refuse(Refused::TooLong));
        }
        Ok(())
    }

    /// Count something of `n` bytes that is kept until the document is done.
    pub fn keep(&self, n: usize) -> Result<(), Refused> {
        // With what the collection needs for each.
        let left = self.kept.get().checked_sub(n as u64 + 200);
        self.kept.set(left.ok_or(Refused::TooMuch)?);
        Ok(())
    }
}

/// A member while it is unpacked. Counts against the budget, and against
/// [`MAX_TOKEN`] since the last [`next_token`](Self::next_token).
pub struct Unpacked<'a> {
    inner: BufReader<Box<dyn Read + 'a>>,
    budget: &'a Budget,
    token: usize,
}

impl Unpacked<'_> {
    pub fn next_token(&mut self) {
        self.token = 0;
    }

    /// Give all of it to `to`, piece by piece, or its first `most` bytes.
    fn pieces(
        mut self,
        mut most: usize,
        mut to: impl FnMut(&[u8]) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        let budget = self.budget;
        while most > 0 {
            self.next_token();
            let piece = self.fill_buf().map_err(|_| budget.or(Refused::Broken))?;
            if piece.is_empty() {
                break;
            }
            let n = piece.len().min(most);
            to(&piece[..n])?;
            self.consume(n);
            most -= n;
        }
        Ok(())
    }

    /// The first `most` bytes.
    pub fn start(self, most: usize) -> Result<Vec<u8>, Refused> {
        let mut out = Vec::new();
        self.pieces(most, |piece| {
            out.extend_from_slice(piece);
            Ok(())
        })?;
        Ok(out)
    }

    /// Copy it as it is.
    pub fn copy(self, out: &mut Content) -> Result<(), Refused> {
        self.pieces(usize::MAX, |piece| out.write(piece))
    }
}

impl Read for Unpacked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Unpacked<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.token > MAX_TOKEN {
            return Err(self.budget.refuse(Refused::TooMuch));
        }
        if self.inner.buffer().is_empty() {
            let n = self.inner.fill_buf()?.len();
            self.budget.take(n)?;
        }
        Ok(self.inner.buffer())
    }

    fn consume(&mut self, n: usize) {
        self.token += n;
        self.inner.consume(n);
    }
}

struct Member {
    deflated: bool,
    packed: usize,
    /// Where its local header is.
    at: usize,
}

/// A zip file. Members are found without regard to case, as Office does.
pub struct Archive<'a> {
    zip: &'a [u8],
    members: HashMap<String, Member>,
}

impl<'a> Archive<'a> {
    /// Like `LibreOffice` this takes the last list of members there is, and
    /// allows a few bytes after it, which some programs leave. The list must
    /// come right before its end record, and have as many members as that says.
    /// Encrypted members, 64-bit sizes and a name that is there twice are
    /// refused.
    pub fn new(zip: &'a [u8]) -> Result<Self, Refused> {
        let (count, list) = list(zip).ok_or(Refused::Broken)?;
        if count > MAX_MEMBERS {
            return Err(Refused::TooMuch);
        }
        let members = members(count, list).ok_or(Refused::Broken)?;
        Ok(Self { zip, members })
    }

    pub fn has(&self, name: &str) -> bool {
        self.members.contains_key(&name.to_lowercase())
    }

    /// `None`: there is no such member, or it is damaged.
    pub fn open<'b>(&self, name: &str, budget: &'b Budget) -> Option<Unpacked<'b>>
    where
        'a: 'b,
    {
        let member = self.members.get(&name.to_lowercase())?;
        let header = self.zip.get(member.at..)?;
        if !header.starts_with(b"PK\x03\x04") {
            return None;
        }
        let start = 30 + usize::from(u16_at(header, 26)?) + usize::from(u16_at(header, 28)?);
        let packed = header.get(start..start.checked_add(member.packed)?)?;
        let inner: Box<dyn Read + 'b> = if member.deflated {
            Box::new(DeflateDecoder::new(packed))
        } else {
            Box::new(packed)
        };
        Some(Unpacked {
            inner: BufReader::with_capacity(PIECE, inner),
            budget,
            token: 0,
        })
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?)).ok()
}

/// The number of members and the list of them.
fn list(zip: &[u8]) -> Option<(usize, &[u8])> {
    const END: &[u8] = b"PK\x05\x06";
    let tail = zip.len().saturating_sub(22 + usize::from(u16::MAX));
    let end = tail + zip[tail..].windows(4).rposition(|w| w == END)?;
    let count = u16_at(zip, end + 10)?;
    let (size, start) = (u32_at(zip, end + 12)?, u32_at(zip, end + 16)?);
    if start.checked_add(size)? != end {
        return None;
    }
    Some((usize::from(count), zip.get(start..end)?))
}

fn members(count: usize, mut list: &[u8]) -> Option<HashMap<String, Member>> {
    let mut members = HashMap::new();
    for _ in 0..count {
        let encrypted = u16_at(list, 8)? & 1 == 1;
        let method = u16_at(list, 10)?;
        if !list.starts_with(b"PK\x01\x02") || encrypted || !matches!(method, 0 | 8) {
            return None;
        }
        let name = usize::from(u16_at(list, 28)?);
        if name > MAX_NAME {
            return None;
        }
        let rest = usize::from(u16_at(list, 30)?) + usize::from(u16_at(list, 32)?);
        let twice = members.insert(
            String::from_utf8_lossy(list.get(46..46 + name)?)
                .replace('\\', "/")
                .to_lowercase(),
            Member {
                deflated: method == 8,
                packed: u32_at(list, 20)?,
                at: u32_at(list, 42)?,
            },
        );
        if twice.is_some() {
            return None;
        }
        list = list.get(46 + name + rest..)?;
    }
    list.is_empty().then_some(members)
}

/// What is written into a member of the new file. It is packed at once.
pub struct Content<'a> {
    packed: DeflateEncoder<Vec<u8>>,
    waiting: Vec<u8>,
    crc: Crc,
    budget: &'a Budget,
    /// The most bytes that `packed` may have.
    most: usize,
}

impl Content<'_> {
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        for piece in bytes.chunks(PIECE) {
            if self.waiting.len() + piece.len() > PIECE {
                self.flush()?;
            }
            self.waiting.extend_from_slice(piece);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Refused> {
        self.budget
            .take(self.waiting.len())
            .map_err(|_| self.budget.or(Refused::TooMuch))?;
        self.crc.update(&self.waiting);
        self.packed
            .write_all(&self.waiting)
            .map_err(|_| Refused::Broken)?;
        self.waiting.clear();
        if self.packed.get_ref().len() > self.most {
            return Err(Refused::TooMuch);
        }
        Ok(())
    }
}

/// A new zip file, with names that we chose.
pub struct Writer<'a> {
    out: Vec<u8>,
    list: Vec<u8>,
    count: u16,
    most: usize,
    budget: &'a Budget,
}

impl<'a> Writer<'a> {
    /// The file gets no larger than `most` bytes.
    pub fn new(most: usize, budget: &'a Budget) -> Self {
        Self {
            out: Vec::new(),
            list: Vec::new(),
            count: 0,
            most,
            budget,
        }
    }

    /// Add a member with what `write` writes. If that fails, there is no such
    /// member.
    pub fn member<T>(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut Content) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let at = self.out.len();
        self.header(name, 8)?;
        let start = self.out.len();
        let mut content = Content {
            packed: DeflateEncoder::new(std::mem::take(&mut self.out), Compression::fast()),
            waiting: Vec::with_capacity(PIECE),
            crc: Crc::new(),
            budget: self.budget,
            most: self.most,
        };
        let done = write(&mut content).and_then(|done| content.flush().map(|()| done));
        self.out = content.packed.finish().map_err(|_| Refused::Broken)?;
        match done {
            Ok(done) => {
                let packed = self.out.len() - start;
                self.entry(name, at, &content.crc, packed)?;
                Ok(done)
            }
            Err(refused) => {
                self.out.truncate(at);
                Err(refused)
            }
        }
    }

    pub fn add(&mut self, name: &str, content: &str) -> Result<(), Refused> {
        self.member(name, |out| out.write(content.as_bytes()))
    }

    /// As it is: the first member of an `OpenDocument` file must be.
    pub fn add_stored(&mut self, name: &str, content: &str) -> Result<(), Refused> {
        let at = self.out.len();
        self.header(name, 0)?;
        self.out.extend(content.as_bytes());
        let mut crc = Crc::new();
        crc.update(content.as_bytes());
        self.entry(name, at, &crc, content.len())
    }

    /// The header of a member, still without sum and sizes: version, flags,
    /// method, time, date (1980-01-01), sum, sizes, length of the name and of
    /// nothing else, name.
    fn header(&mut self, name: &str, method: u16) -> Result<(), Refused> {
        let length = u16::try_from(name.len()).map_err(|_| Refused::TooMuch)?;
        self.out.extend(b"PK\x03\x04");
        for n in [20, 0, method, 0, 0x21, 0, 0, 0, 0, 0, 0, length, 0] {
            self.out.extend(n.to_le_bytes());
        }
        self.out.extend(name.as_bytes());
        Ok(())
    }

    /// Complete the member whose header is `at`, and put it in the list.
    fn entry(&mut self, name: &str, at: usize, crc: &Crc, packed: usize) -> Result<(), Refused> {
        let size = |n: usize| u32::try_from(n).map_err(|_| Refused::TooMuch);
        for (i, n) in [crc.sum(), size(packed)?, crc.amount()]
            .into_iter()
            .enumerate()
        {
            let place = at + 14 + 4 * i;
            self.out[place..place + 4].copy_from_slice(&n.to_le_bytes());
        }
        self.list.extend(b"PK\x01\x02\x14\x00");
        self.list.extend(&self.out[at + 4..at + 30]);
        self.list.extend([0; 10]);
        self.list.extend(size(at)?.to_le_bytes());
        self.list.extend(name.as_bytes());
        self.count = self.count.checked_add(1).ok_or(Refused::TooMuch)?;
        if self.out.len() + self.list.len() + 22 > self.most {
            return Err(Refused::TooMuch);
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>, Refused> {
        let size = |n: usize| u32::try_from(n).map_err(|_| Refused::TooMuch);
        let start = size(self.out.len())?;
        self.out.extend(&self.list);
        self.out.extend(b"PK\x05\x06\0\0\0\0");
        self.out.extend(self.count.to_le_bytes());
        self.out.extend(self.count.to_le_bytes());
        self.out.extend(size(self.list.len())?.to_le_bytes());
        self.out.extend(start.to_le_bytes());
        self.out.extend([0, 0]);
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_can_be_read_within_the_limits() {
        let long = "a".repeat(100_000);
        let budget = Budget::new();
        let mut out = Writer::new(10_000, &budget);
        out.add_stored("mimetype", "x").unwrap();
        // What fails leaves nothing behind.
        let failed: Result<(), _> = out.member("failed", |content| {
            content.write(long.as_bytes())?;
            Err(Refused::Broken)
        });
        assert_eq!(failed, Err(Refused::Broken));
        out.add("Word/Document.xml", &long).unwrap();
        let zip = out.finish().unwrap();
        let archive = Archive::new(&zip).unwrap();
        assert_eq!(archive.members.len(), 2);
        let read =
            |name: &str, budget: &Budget| archive.open(name, budget).map(|m| m.start(1 << 20));
        assert_eq!(read("mimetype", &Budget::new()), Some(Ok(b"x".to_vec())));
        assert_eq!(
            read("word/document.XML", &Budget::new()),
            Some(Ok(long.clone().into_bytes()))
        );
        assert_eq!(read("other", &Budget::new()), None);
        let small = Budget::with(90_000, MAX_TIME);
        assert_eq!(
            read("word/document.xml", &small),
            Some(Err(Refused::TooMuch))
        );
        let late = Budget::with(MAX_BYTES, Duration::ZERO);
        assert_eq!(
            read("word/document.xml", &late),
            Some(Err(Refused::TooLong))
        );

        let random: String = (0..80_000u32)
            .map(|n| char::from(b'a' + n.wrapping_mul(2_654_435_761).to_be_bytes()[0] % 26))
            .collect();
        assert_eq!(
            Writer::new(10_000, &budget).add("a", &random),
            Err(Refused::TooMuch)
        );
        // It stops at the limit, not at the end of the member.
        let mut pieces = 0;
        let endless = Writer::new(10_000, &budget).member("a", |out| {
            while pieces < 100 {
                pieces += 1;
                out.write(random.as_bytes())?;
            }
            Ok(())
        });
        assert_eq!((endless, pieces < 5), (Err(Refused::TooMuch), true));
    }

    /// What is written counts as much as what is read.
    #[test]
    fn a_document_has_one_budget_for_both_ways() {
        let text = "a".repeat(50_000);
        for (bytes, ok) in [(100_000, true), (99_999, false)] {
            let budget = Budget::with(50_000, MAX_TIME);
            let mut from = Writer::new(1 << 20, &budget);
            from.add("a", &text).unwrap();
            let zip = from.finish().unwrap();
            let budget = Budget::with(bytes, MAX_TIME);
            let input = Archive::new(&zip).unwrap().open("a", &budget).unwrap();
            let copied = Writer::new(1 << 20, &budget).member("b", |out| input.copy(out));
            assert_eq!(copied, if ok { Ok(()) } else { Err(Refused::TooMuch) });
        }
    }

    #[test]
    fn a_name_that_is_there_twice_is_refused() {
        let budget = Budget::new();
        let mut out = Writer::new(1000, &budget);
        out.add("a.xml", "1").unwrap();
        out.add("A.XML", "2").unwrap();
        assert_eq!(
            Archive::new(&out.finish().unwrap()).err(),
            Some(Refused::Broken)
        );
    }

    #[test]
    fn there_are_not_too_many_members_or_long_names() {
        let with = |count: usize, name: &str| {
            let budget = Budget::new();
            let mut out = Writer::new(10 << 20, &budget);
            for n in 0..count {
                out.add_stored(&format!("{n}{name}"), "").unwrap();
            }
            Archive::new(&out.finish().unwrap()).err()
        };
        assert_eq!(with(MAX_MEMBERS, ""), None);
        assert_eq!(with(MAX_MEMBERS + 1, ""), Some(Refused::TooMuch));
        assert_eq!(with(1, &"a".repeat(MAX_NAME - 1)), None);
        assert_eq!(with(1, &"a".repeat(MAX_NAME)), Some(Refused::Broken));
    }
}
