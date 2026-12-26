// SPDX-License-Identifier: MPL-2.0

//! Zip files, as far as office documents need them: read the members that are
//! asked for, within limits, and write a new file.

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
/// What one document may unpack to, all that is read of it together.
const MAX_UNPACKED: u64 = 256 << 20;
/// What a single tag or piece of text may take. It is held in memory.
const MAX_TOKEN: usize = 8 << 20;
/// How long the work may take.
const MAX_TIME: Duration = Duration::from_secs(20);

/// What is left of the limits for one document.
pub struct Budget {
    bytes: Cell<u64>,
    until: Instant,
    refused: Cell<Option<Refused>>,
}

impl Budget {
    pub fn new() -> Self {
        Self::with(MAX_UNPACKED, MAX_TIME)
    }

    fn with(bytes: u64, time: Duration) -> Self {
        Self {
            bytes: Cell::new(bytes),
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

    /// All of it, or its first `most` bytes.
    pub fn bytes(mut self, most: usize) -> Result<Vec<u8>, Refused> {
        let budget = self.budget;
        let mut out = Vec::new();
        while out.len() < most {
            self.next_token();
            let piece = self.fill_buf().map_err(|_| budget.or(Refused::Broken))?;
            if piece.is_empty() {
                break;
            }
            let n = piece.len().min(most - out.len());
            out.extend_from_slice(&piece[..n]);
            self.consume(n);
        }
        Ok(out)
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
        let members = members(zip).ok_or(Refused::Broken)?;
        if members.len() > MAX_MEMBERS {
            return Err(Refused::TooMuch);
        }
        let count = members.len();
        let members: HashMap<_, _> = members.into_iter().collect();
        if members.len() != count {
            return Err(Refused::Broken);
        }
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
            inner: BufReader::with_capacity(32 << 10, inner),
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

fn members(zip: &[u8]) -> Option<Vec<(String, Member)>> {
    const END: &[u8] = b"PK\x05\x06";
    let tail = zip.len().saturating_sub(22 + usize::from(u16::MAX));
    let end = tail + zip[tail..].windows(4).rposition(|w| w == END)?;
    let count = u16_at(zip, end + 10)?;
    let (size, start) = (u32_at(zip, end + 12)?, u32_at(zip, end + 16)?);
    if start.checked_add(size)? != end {
        return None;
    }
    let mut list = zip.get(start..end)?;
    let mut members = Vec::new();
    while !list.is_empty() {
        let encrypted = u16_at(list, 8)? & 1 == 1;
        let method = u16_at(list, 10)?;
        if !list.starts_with(b"PK\x01\x02") || encrypted || !matches!(method, 0 | 8) {
            return None;
        }
        let name = usize::from(u16_at(list, 28)?);
        let rest = usize::from(u16_at(list, 30)?) + usize::from(u16_at(list, 32)?);
        members.push((
            String::from_utf8_lossy(list.get(46..46 + name)?)
                .replace('\\', "/")
                .to_lowercase(),
            Member {
                deflated: method == 8,
                packed: u32_at(list, 20)?,
                at: u32_at(list, 42)?,
            },
        ));
        list = list.get(46 + name + rest..)?;
    }
    (members.len() == usize::from(count)).then_some(members)
}

/// A new zip file, with names that we chose.
pub struct Writer {
    out: Vec<u8>,
    list: Vec<u8>,
    count: u16,
    most: usize,
}

impl Writer {
    /// The file gets no larger than `most` bytes.
    pub fn new(most: usize) -> Self {
        Self {
            out: Vec::new(),
            list: Vec::new(),
            count: 0,
            most,
        }
    }

    pub fn add(&mut self, name: &str, content: &[u8]) -> Result<(), Refused> {
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::fast());
        let packed = deflate
            .write_all(content)
            .and_then(|()| deflate.finish())
            .map_err(|_| Refused::Broken)?;
        if packed.len() < content.len() {
            self.member(name, content, &packed, 8)
        } else {
            self.member(name, content, content, 0)
        }
    }

    /// As it is: the first member of an `OpenDocument` file must be.
    pub fn add_stored(&mut self, name: &str, content: &[u8]) -> Result<(), Refused> {
        self.member(name, content, content, 0)
    }

    fn member(
        &mut self,
        name: &str,
        content: &[u8],
        data: &[u8],
        method: u16,
    ) -> Result<(), Refused> {
        let size = |n: usize| u32::try_from(n).map_err(|_| Refused::TooMuch);
        if self.out.len() + self.list.len() + data.len() + 2 * name.len() + 98 > self.most {
            return Err(Refused::TooMuch);
        }
        let mut crc = Crc::new();
        crc.update(content);
        // What the header of the member and its entry in the list share:
        // version, flags, method, time, date (1980-01-01), sum, sizes, name.
        let mut common = Vec::with_capacity(26);
        for n in [20, 0, method, 0, 0x21] {
            common.extend(n.to_le_bytes());
        }
        for n in [crc.sum(), size(data.len())?, size(content.len())?] {
            common.extend(n.to_le_bytes());
        }
        let length = u16::try_from(name.len()).map_err(|_| Refused::TooMuch)?;
        common.extend(length.to_le_bytes());
        common.extend([0, 0]);

        self.list.extend(b"PK\x01\x02\x14\x00");
        self.list.extend(&common);
        self.list.extend([0; 10]);
        self.list.extend(size(self.out.len())?.to_le_bytes());
        self.list.extend(name.as_bytes());
        self.out.extend(b"PK\x03\x04");
        self.out.extend(&common);
        self.out.extend(name.as_bytes());
        self.out.extend(data);
        self.count = self.count.checked_add(1).ok_or(Refused::TooMuch)?;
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
        let mut out = Writer::new(10_000);
        out.add_stored("mimetype", b"x").unwrap();
        out.add("Word/Document.xml", long.as_bytes()).unwrap();
        let zip = out.finish().unwrap();
        let archive = Archive::new(&zip).unwrap();
        let read =
            |name: &str, budget: &Budget| archive.open(name, budget).map(|m| m.bytes(1 << 20));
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
        let late = Budget::with(MAX_UNPACKED, Duration::ZERO);
        assert_eq!(
            read("word/document.xml", &late),
            Some(Err(Refused::TooLong))
        );

        let random: Vec<u8> = (0..10_000u32)
            .flat_map(|n| (n.wrapping_mul(2_654_435_761)).to_be_bytes())
            .collect();
        assert_eq!(Writer::new(10_000).add("a", &random), Err(Refused::TooMuch));
    }

    #[test]
    fn a_name_that_is_there_twice_is_refused() {
        let mut out = Writer::new(1000);
        out.add("a.xml", b"1").unwrap();
        out.add("A.XML", b"2").unwrap();
        assert_eq!(
            Archive::new(&out.finish().unwrap()).err(),
            Some(Refused::Broken)
        );
    }
}
