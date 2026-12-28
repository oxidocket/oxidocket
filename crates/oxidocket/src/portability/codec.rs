// SPDX-License-Identifier: MPL-2.0

//! Streaming `.tar.zst` codec. Memory stays bounded whatever the archive
//! size: the writer emits 1 MiB compressed chunks as it goes, and the reader
//! pulls from any [`Read`] (an upload in flight, the chunk table) and hands
//! records to a [`Visitor`] one at a time.
//!
//! Both are synchronous and CPU-bound (zstd, SHA-256, JSON): run them on
//! blocking threads (`tokio::task::spawn_blocking`), never on the async
//! runtime.
//!
//! Writing is deterministic: ustar headers with mode 0644, uid/gid 0 and
//! mtime 0, `manifest.json` first and the entity files in a fixed order. The
//! reader assumes hostile input: member names are whitelisted, only regular
//! files are accepted, members must come in format order, decompression is
//! capped in total size, ratio and window, every member must match the
//! SHA-256 the manifest lists for it (and vice versa), lines are bounded, and
//! nothing may follow the end of the tar stream.

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    rc::Rc,
};

use sha2::{Digest, Sha256};

use super::{
    LIMITS, Limits,
    format::{
        self, Entity, FileEntry, FormatError, MANIFEST, Manifest, Record, clip, line_error,
        upgrade_manifest, upgrade_record,
    },
};

pub use crate::chunks::CHUNK;
/// zstd level: a good ratio at a speed that suits background jobs.
const LEVEL: i32 = 12;
/// Its tables, as logarithms: a few MiB, where the level alone takes about 60.
/// Archives get a few percent longer.
const TABLES: u32 = 20;
/// Decoder window cap: 2^24 = 16 MiB (level 12 uses at most 2^23). Archives
/// compressed with `zstd --long` are refused rather than given 128 MiB.
const WINDOW_LOG_MAX: u32 = 24;
/// Hard cap on members, whatever the manifest says.
const MAX_MEMBERS: usize = 256;
/// The manifest is small; anything larger is not ours.
const MAX_MANIFEST: u64 = 1 << 20;
/// The accounts, settings and projects are kept in memory while an archive is
/// checked: far more than any instance has.
const MAX_HEAD: u64 = 1 << 30;
/// Longest NDJSON line (a record): far above any valid issue or comment.
pub const MAX_LINE: usize = 8 << 20;

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

// ------------------------------------------------------------------ writing

/// Size, line count and hash of one member, computed without storing it.
#[derive(Default)]
pub struct MemberStats {
    hash: Sha256,
    pub bytes: u64,
    pub records: u64,
}

#[allow(clippy::naive_bytecount)] // no extra dependency for this
fn newlines(data: &[u8]) -> u64 {
    data.iter().filter(|b| **b == b'\n').count() as u64
}

impl MemberStats {
    pub fn write(&mut self, data: &[u8]) {
        self.hash.update(data);
        self.bytes += data.len() as u64;
        self.records += newlines(data);
    }

    pub fn finish(self) -> FileEntry {
        FileEntry {
            bytes: self.bytes,
            records: self.records,
            sha256: hex::encode(self.hash.finalize()),
        }
    }
}

struct OpenMember {
    name: String,
    expected: FileEntry,
    stats: MemberStats,
}

/// Writes a `.tar.zst` incrementally. Members are declared with their final
/// size and hash (from a first pass); [`Packer::end`] fails if the bytes
/// written differ, so a changing source can never produce a corrupt archive.
pub struct Packer {
    enc: zstd::stream::write::Encoder<'static, Vec<u8>>,
    hash: Sha256,
    compressed: u64,
    max_compressed: u64,
    member: Option<OpenMember>,
    expansion: Expansion,
    /// See [`Packer::too_compact`].
    too_compact: bool,
}

fn ustar_header(name: &str, size: u64) -> io::Result<tar::Header> {
    let mut header = tar::Header::new_ustar();
    header.set_path(name)?;
    header.set_size(size);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    Ok(header)
}

impl Packer {
    /// `max_compressed`: fail once the archive grows past this many bytes.
    pub fn new(max_compressed: u64) -> io::Result<Self> {
        let mut enc = zstd::stream::write::Encoder::new(Vec::with_capacity(2 * CHUNK), LEVEL)?;
        enc.set_parameter(zstd::stream::raw::CParameter::HashLog(TABLES))?;
        enc.set_parameter(zstd::stream::raw::CParameter::ChainLog(TABLES))?;
        Ok(Self {
            enc,
            hash: Sha256::new(),
            compressed: 0,
            max_compressed,
            member: None,
            expansion: Expansion::default(),
            too_compact: false,
        })
    }

    pub fn begin(&mut self, name: &str, expected: FileEntry) -> io::Result<()> {
        self.expansion.bulk = Entity::from_file(name).is_some_and(Entity::is_bulk);
        self.enc
            .write_all(ustar_header(name, expected.bytes)?.as_bytes())?;
        self.member = Some(OpenMember {
            name: name.to_owned(),
            expected,
            stats: MemberStats::default(),
        });
        Ok(())
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let m = self
            .member
            .as_mut()
            .ok_or_else(|| io::Error::other("no open member"))?;
        m.stats.write(data);
        if m.stats.bytes > m.expected.bytes {
            return Err(io::Error::other(format!(
                "{} grew while it was being written",
                m.name
            )));
        }
        self.enc.write_all(data)?;
        self.expansion.add(data.len());
        let compressed = self.compressed + self.enc.get_ref().len() as u64;
        self.too_compact |= self.expansion.ratio_exceeded(&LIMITS, compressed);
        Ok(())
    }

    /// This server would take what was written for a decompression bomb. (The
    /// last bytes may not be compressed yet, so this is on the careful side.)
    pub fn too_compact(&self) -> bool {
        self.too_compact
    }

    pub fn end(&mut self) -> io::Result<()> {
        let m = self
            .member
            .take()
            .ok_or_else(|| io::Error::other("no open member"))?;
        let name = m.name;
        let expected = m.expected;
        let got = m.stats.finish();
        if got != expected {
            return Err(io::Error::other(format!(
                "{name} changed between the two export passes"
            )));
        }
        let pad = (512 - (expected.bytes % 512)) % 512;
        self.enc
            .write_all(&vec![0u8; usize::try_from(pad).unwrap_or(0)])
    }

    /// One complete member from memory.
    pub fn member(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let mut stats = MemberStats::default();
        stats.write(data);
        self.begin(name, stats.finish())?;
        self.write(data)?;
        self.end()
    }

    fn drain(&mut self, all: bool) -> io::Result<Vec<Vec<u8>>> {
        let buf = self.enc.get_mut();
        let take = if all {
            buf.len()
        } else {
            buf.len() / CHUNK * CHUNK
        };
        let out: Vec<Vec<u8>> = buf
            .drain(..take)
            .collect::<Vec<u8>>()
            .chunks(CHUNK)
            .map(<[u8]>::to_vec)
            .collect();
        for c in &out {
            self.hash.update(c);
            self.compressed += c.len() as u64;
        }
        if self.compressed > self.max_compressed {
            return Err(io::Error::other(format!(
                "the archive is larger than the {}-byte export limit (OXIDOCKET_EXPORT_MAX_BYTES)",
                self.max_compressed
            )));
        }
        Ok(out)
    }

    /// Compressed chunks that are complete (exactly [`CHUNK`] bytes each).
    pub fn take_chunks(&mut self) -> io::Result<Vec<Vec<u8>>> {
        self.drain(false)
    }

    /// End the tar stream and the zstd frame. Returns the remaining chunks,
    /// the archive's SHA-256 and its size.
    pub fn finish(mut self) -> io::Result<(Vec<Vec<u8>>, String, u64)> {
        self.enc.write_all(&[0u8; 1024])?;
        self.enc.do_finish()?;
        let chunks = self.drain(true)?;
        Ok((chunks, hex::encode(self.hash.finalize()), self.compressed))
    }
}

// ------------------------------------------------------------------ reading

/// Where a record came from, for messages.
#[derive(Debug, Clone, Copy)]
pub struct At {
    pub entity: Entity,
    pub line: u64,
}

impl At {
    pub fn file(self) -> &'static str {
        self.entity.file()
    }
}

/// Receives an archive's contents as it is read.
pub trait Visitor {
    /// The manifest, before anything else. Fail to stop early (wrong scope).
    fn manifest(&mut self, manifest: &Manifest) -> Result<(), FormatError>;
    /// One record, in file order.
    fn record(&mut self, at: At, record: Record) -> Result<(), FormatError>;
    /// An entity file was read completely (and matched its hash).
    fn end_file(&mut self, _entity: Entity) -> Result<(), FormatError> {
        Ok(())
    }
    /// A record whose text holds a NUL character (it is still passed on).
    fn nul(&mut self, _at: At) {}
    /// A member this version does not know (verified, then skipped).
    fn unknown_member(&mut self, _name: &str) {}
}

/// Counts the compressed bytes the decoder has pulled.
struct Counting<R> {
    inner: R,
    read: Rc<Cell<u64>>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}

/// What an archive expands to.
#[derive(Debug, Default, Clone, Copy)]
struct Expansion {
    /// All of it, and what the ratio cap is for.
    total: u64,
    plain: u64,
    /// In a member that the ratio cap is not for.
    bulk: bool,
}

impl Expansion {
    fn add(&mut self, n: usize) {
        self.total += n as u64;
        self.plain += if self.bulk { 0 } else { n as u64 };
    }

    fn ratio_exceeded(&self, limits: &Limits, compressed: u64) -> bool {
        let most = compressed.saturating_mul(limits.max_ratio);
        self.plain > most.max(limits.ratio_floor_bytes)
    }
}

/// Fails once the decompressed output passes the total cap, or the ratio cap
/// relative to the compressed bytes read so far, so a bomb is stopped after
/// a bounded amount of work.
struct Capped<R> {
    inner: R,
    out: Rc<Cell<Expansion>>,
    compressed: Rc<Cell<u64>>,
    limits: Limits,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let mut out = self.out.get();
        out.add(n);
        self.out.set(out);
        if out.total > self.limits.max_uncompressed_bytes
            || out.ratio_exceeded(&self.limits, self.compressed.get())
        {
            return Err(io::Error::other(CapExceeded));
        }
        Ok(n)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("decompressed size limit exceeded")]
struct CapExceeded;

fn io_error(e: &io::Error) -> FormatError {
    if matches!(e.get_ref(), Some(inner) if inner.is::<CapExceeded>()) {
        FormatError::new(
            "the archive expands beyond the allowed size or compression ratio \
             (OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES / OXIDOCKET_IMPORT_MAX_RATIO); \
             it may be a decompression bomb",
        )
    } else if matches!(e.get_ref(), Some(inner) if inner.is::<FormatError>()) {
        FormatError::new(e.to_string())
    } else {
        FormatError::new(format!(
            "the archive is not a valid .tar.zst file: {}",
            clip(&e.to_string())
        ))
    }
}

/// Allowed member names: a lowercase file name, no directories.
pub fn valid_member_name(name: &[u8]) -> bool {
    let Ok(name) = std::str::from_utf8(name) else {
        return false;
    };
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(ext, "ndjson" | "json")
        && (1..=64).contains(&stem.len())
        && stem.starts_with(|c: char| c.is_ascii_lowercase())
        && stem
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Read one member's lines, hashing as it goes.
fn read_lines(
    entry: &mut impl Read,
    name: &str,
    mut each: impl FnMut(u64, &[u8]) -> Result<(), FormatError>,
) -> Result<MemberStats, FormatError> {
    let mut stats = MemberStats::default();
    let mut pending: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    let mut line_no = 0;
    loop {
        let n = entry.read(&mut buf).map_err(|e| io_error(&e))?;
        if n == 0 {
            break;
        }
        stats.write(&buf[..n]);
        let mut start = 0;
        for (i, b) in buf[..n].iter().enumerate() {
            if *b == b'\n' {
                pending.extend_from_slice(&buf[start..=i]);
                line_no += 1;
                each(line_no, &pending)?;
                pending.clear();
                start = i + 1;
            }
        }
        pending.extend_from_slice(&buf[start..n]);
        if pending.len() > MAX_LINE {
            return Err(FormatError::new(format!(
                "{name} line {} is longer than {MAX_LINE} bytes",
                line_no + 1
            )));
        }
    }
    if !pending.is_empty() {
        return Err(FormatError::new(format!(
            "{name} line {} does not end with a newline (the file is truncated)",
            line_no + 1
        )));
    }
    Ok(stats)
}

/// Decode, verify and upgrade an archive from `src`, feeding `visitor`.
/// Returns the (upgraded) manifest.
#[allow(clippy::too_many_lines)] // one pass over a hostile stream, checked in order
pub fn read<R: Read>(
    src: R,
    limits: &Limits,
    visitor: &mut impl Visitor,
) -> Result<Manifest, FormatError> {
    let compressed = Rc::new(Cell::new(0));
    let mut decoder = zstd::stream::read::Decoder::new(Counting {
        inner: src,
        read: compressed.clone(),
    })
    .map_err(|e| io_error(&e))?;
    decoder
        .window_log_max(WINDOW_LOG_MAX)
        .map_err(|e| io_error(&e))?;
    let out = Rc::new(Cell::new(Expansion::default()));
    let mut archive = tar::Archive::new(Capped {
        inner: decoder,
        out: out.clone(),
        compressed,
        limits: *limits,
    });

    let mut manifest: Option<(Manifest, u32)> = None;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut last_entity: Option<Entity> = None;
    let mut records = 0u64;
    for entry in archive.entries().map_err(|e| io_error(&e))? {
        let mut entry = entry.map_err(|e| io_error(&e))?;
        let raw_name = entry.path_bytes().into_owned();
        let name = clip(&String::from_utf8_lossy(&raw_name));
        if !valid_member_name(&raw_name) {
            return Err(FormatError::new(format!(
                "member {name:?} has an invalid name: only plain lowercase file names \
                 (no directories or path traversal) are allowed"
            )));
        }
        if entry.header().entry_type() != tar::EntryType::Regular {
            return Err(FormatError::new(format!(
                "member {name:?} is not a regular file (links, devices and directories are refused)"
            )));
        }
        if !seen.insert(name.clone()) {
            return Err(FormatError::new(format!(
                "member {name:?} appears more than once"
            )));
        }
        if seen.len() > MAX_MEMBERS {
            return Err(FormatError::new("the archive has too many members"));
        }
        let size = entry.header().size().map_err(|e| io_error(&e))?;
        if size > limits.max_uncompressed_bytes {
            return Err(io_error(&io::Error::other(CapExceeded)));
        }

        let Some((m, written)) = &manifest else {
            if name != MANIFEST {
                return Err(FormatError::new(
                    "manifest.json must be the first member of the archive",
                ));
            }
            if size > MAX_MANIFEST {
                return Err(FormatError::new("manifest.json is too large"));
            }
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|e| io_error(&e))?;
            let mut value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
                FormatError::new(format!(
                    "manifest.json is not valid JSON: {}",
                    clip(&e.to_string())
                ))
            })?;
            let written = upgrade_manifest(&mut value, format::UPGRADES)?;
            let m: Manifest = serde_json::from_value(value).map_err(|e| {
                FormatError::new(format!(
                    "manifest.json is malformed: {}",
                    clip(&e.to_string())
                ))
            })?;
            visitor.manifest(&m)?;
            manifest = Some((m, written));
            continue;
        };
        let listed = m.files.get(&name).cloned().ok_or_else(|| {
            FormatError::new(format!("member {name:?} is not listed in the manifest"))
        })?;
        let written = *written;
        let entity = Entity::from_file(&name);
        let stats = if let Some(entity) = entity {
            if last_entity.is_some_and(|last| last >= entity) {
                return Err(FormatError::new(format!(
                    "member {name:?} is out of order: entity files must follow the format's order"
                )));
            }
            last_entity = Some(entity);
            if entity <= Entity::Projects && size > MAX_HEAD {
                return Err(FormatError::new(format!(
                    "member {name:?} is larger than {} MiB",
                    MAX_HEAD >> 20
                )));
            }
            let mut expansion = out.get();
            expansion.bulk = entity.is_bulk();
            out.set(expansion);
            read_lines(&mut entry, &name, |line, bytes| {
                records += u64::from(entity.is_remembered());
                if records > limits.max_records {
                    return Err(FormatError::new(format!(
                        "the archive has more than {} records (OXIDOCKET_IMPORT_MAX_RECORDS)",
                        limits.max_records
                    )));
                }
                let record = if written == format::FORMAT_VERSION {
                    entity.parse(bytes)
                } else {
                    let mut value: serde_json::Value =
                        serde_json::from_slice(bytes).map_err(|e| line_error(&name, line, &e))?;
                    upgrade_record(&name, &mut value, written, format::UPGRADES)?;
                    entity.from_value(value)
                }
                .map_err(|e| line_error(&name, line, &e))?;
                // Base64 has no escapes to look for.
                if entity != Entity::AttachmentData && format::has_nul(bytes) {
                    visitor.nul(At { entity, line });
                }
                visitor.record(At { entity, line }, record)
            })?
        } else {
            // Not ours to parse: verify it, then let the visitor warn.
            let mut stats = MemberStats::default();
            let mut buf = vec![0u8; 64 << 10];
            loop {
                let n = entry.read(&mut buf).map_err(|e| io_error(&e))?;
                if n == 0 {
                    break;
                }
                stats.write(&buf[..n]);
            }
            visitor.unknown_member(&name);
            stats
        };
        let got = stats.finish();
        if got.sha256 != listed.sha256 || got.bytes != listed.bytes {
            return Err(FormatError::new(format!(
                "member {name:?} does not match its SHA-256 in the manifest: the archive is \
                 corrupted or was modified"
            )));
        }
        if let Some(entity) = entity {
            visitor.end_file(entity)?;
        }
    }
    let (manifest, _) =
        manifest.ok_or_else(|| FormatError::new("the archive has no manifest.json"))?;
    if let Some(missing) = manifest.files.keys().find(|n| !seen.contains(*n)) {
        return Err(FormatError::new(format!(
            "member {:?} is listed in the manifest but missing",
            clip(missing)
        )));
    }
    // Only zero padding may follow the end of the tar stream (and the zstd
    // decoder rejects trailing garbage after the frame).
    let mut rest = archive.into_inner();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = rest.read(&mut buf).map_err(|e| io_error(&e))?;
        if n == 0 {
            break;
        }
        if buf[..n].iter().any(|b| *b != 0) {
            return Err(FormatError::new(
                "the archive has data after the end of the tar stream",
            ));
        }
    }
    Ok(manifest)
}

/// A visitor that keeps everything (tests, small archives).
#[derive(Default)]
pub struct Collect {
    pub dataset: format::Dataset,
    pub unknown: Vec<String>,
}

impl Visitor for Collect {
    fn manifest(&mut self, _: &Manifest) -> Result<(), FormatError> {
        Ok(())
    }
    fn record(&mut self, _: At, record: Record) -> Result<(), FormatError> {
        self.dataset.push(record);
        Ok(())
    }
    fn unknown_member(&mut self, name: &str) {
        self.unknown.push(name.to_owned());
    }
}

/// Encode an in-memory dataset (sorted first) as a complete archive.
pub fn write_dataset(
    dataset: &mut format::Dataset,
    scope: format::Scope,
    includes: format::Includes,
    created_at: chrono::DateTime<chrono::Utc>,
) -> io::Result<(Vec<u8>, Manifest)> {
    dataset.sort();
    let files = dataset.to_files();
    let mut entries = BTreeMap::new();
    for (name, bytes) in &files {
        let mut s = MemberStats::default();
        s.write(bytes);
        entries.insert((*name).to_owned(), s.finish());
    }
    let manifest = manifest(scope, includes, created_at, dataset.counts(), entries);
    let mut packer = Packer::new(u64::MAX)?;
    packer.member(MANIFEST, &manifest_bytes(&manifest)?)?;
    for (name, bytes) in &files {
        packer.member(name, bytes)?;
    }
    let (chunks, _, _) = packer.finish()?;
    Ok((chunks.concat(), manifest))
}

pub fn manifest(
    scope: format::Scope,
    includes: format::Includes,
    created_at: chrono::DateTime<chrono::Utc>,
    counts: BTreeMap<String, u64>,
    files: BTreeMap<String, FileEntry>,
) -> Manifest {
    Manifest {
        format: format::FORMAT.to_owned(),
        format_version: format::FORMAT_VERSION,
        oxidocket_version: env!("CARGO_PKG_VERSION").to_owned(),
        scope,
        created_at,
        includes,
        spaces_key: None,
        counts,
        files,
    }
}

pub fn manifest_bytes(m: &Manifest) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(m)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_names_are_whitelisted() {
        for ok in [
            "users.ndjson",
            "manifest.json",
            "sprints2.ndjson",
            "a_b.json",
        ] {
            assert!(valid_member_name(ok.as_bytes()), "{ok}");
        }
        for bad in [
            "../users.ndjson",
            "/etc/passwd",
            "dir/users.ndjson",
            "Users.ndjson",
            "users.ndjson.exe",
            "users",
            ".ndjson",
            "users.txt",
            "..\\users.ndjson",
            "_x.json",
        ] {
            assert!(!valid_member_name(bad.as_bytes()), "{bad}");
        }
    }

    #[test]
    fn packer_output_matches_the_tar_crate_and_detects_changes() {
        let mut p = Packer::new(u64::MAX).unwrap();
        p.member("a.ndjson", b"{}\n").unwrap();
        let (chunks, sha, size) = p.finish().unwrap();
        let bytes = chunks.concat();
        assert_eq!(sha, sha256_hex(&bytes));
        assert_eq!(size, bytes.len() as u64);
        let tar = zstd::stream::decode_all(bytes.as_slice()).unwrap();
        let mut expected = tar::Builder::new(Vec::new());
        expected
            .append(&ustar_header("a.ndjson", 3).unwrap(), &b"{}\n"[..])
            .unwrap();
        assert_eq!(tar, expected.into_inner().unwrap());

        let mut p = Packer::new(u64::MAX).unwrap();
        let mut s = MemberStats::default();
        s.write(b"x\n");
        p.begin("b.ndjson", s.finish()).unwrap();
        p.write(b"y\n").unwrap();
        assert!(p.end().is_err(), "a different second pass is refused");
    }

    /// Members of 8 GiB and more, which ustar has no room for.
    #[test]
    fn huge_members_have_their_size() {
        for size in [(8 << 30) - 1, 8 << 30, 1 << 40] {
            assert_eq!(
                ustar_header("a.ndjson", size).unwrap().size().unwrap(),
                size
            );
        }
    }

    struct Ignore;
    impl Visitor for Ignore {
        fn manifest(&mut self, _: &Manifest) -> Result<(), FormatError> {
            Ok(())
        }
        fn record(&mut self, _: At, _: Record) -> Result<(), FormatError> {
            Ok(())
        }
    }

    /// An archive with `n` watchers and `n` versions that compress very well.
    fn compact(n: usize) -> (bool, Vec<u8>) {
        let watcher = format::WatcherRecord {
            issue_id: uuid::Uuid::nil(),
            user_id: uuid::Uuid::nil(),
            added_at: chrono::DateTime::UNIX_EPOCH,
        };
        let version = format::PageVersionRecord {
            id: uuid::Uuid::nil(),
            page_id: uuid::Uuid::nil(),
            version: 1,
            title: String::new(),
            body: "x".repeat(100),
            author_id: None,
            created_at: chrono::DateTime::UNIX_EPOCH,
        };
        let (mut watchers, mut versions) = (Vec::new(), Vec::new());
        format::line(&watcher, &mut watchers);
        format::line(&version, &mut versions);
        let files = [
            ("watchers.ndjson", watchers.repeat(n)),
            ("page_versions.ndjson", versions.repeat(200_000)),
        ];
        let entry = |bytes: &[u8]| {
            let mut s = MemberStats::default();
            s.write(bytes);
            s.finish()
        };
        let entries = files.iter().map(|(f, b)| ((*f).to_owned(), entry(b)));
        let scope = format::Scope {
            kind: format::ScopeKind::Project,
            project_keys: Vec::new(),
        };
        let includes = format::Includes {
            emails: false,
            password_hashes: false,
        };
        let at = chrono::DateTime::UNIX_EPOCH;
        let manifest = manifest(scope, includes, at, BTreeMap::new(), entries.collect());
        let mut p = Packer::new(u64::MAX).unwrap();
        p.member(MANIFEST, &manifest_bytes(&manifest).unwrap())
            .unwrap();
        for (name, bytes) in &files {
            p.member(name, bytes).unwrap();
        }
        (p.too_compact(), p.finish().unwrap().0.concat())
    }

    /// What the reader refuses, the writer has said before.
    #[test]
    fn a_server_knows_whether_it_takes_its_own_archive() {
        let limits = Limits::default();
        let refused = |bytes: &[u8], limits: &Limits| {
            let read = read(bytes, limits, &mut Ignore);
            read.err().map(|e| e.to_string()).unwrap_or_default()
        };
        // The versions expand a thousand times, which is as it should be.
        let (warned, bytes) = compact(1_000);
        assert_eq!((warned, refused(&bytes, &limits)), (false, String::new()));
        let few = Limits {
            max_records: 200_999,
            ..limits
        };
        assert!(refused(&bytes, &few).contains("OXIDOCKET_IMPORT_MAX_RECORDS"));
        let small = Limits {
            max_uncompressed_bytes: 20 << 20,
            ..limits
        };
        assert!(refused(&bytes, &small).contains("MAX_UNCOMPRESSED_BYTES"));
        let (warned, bytes) = compact(400_000);
        assert!(warned && refused(&bytes, &limits).contains("MAX_RATIO"));
    }

    #[test]
    fn exports_over_the_cap_fail() {
        let mut p = Packer::new(100).unwrap();
        let mut x: u32 = 2_463_534_242;
        let noise: Vec<u8> = (0..(3 * CHUNK))
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x.to_le_bytes()[0]
            })
            .collect();
        let mut s = MemberStats::default();
        s.write(&noise);
        p.begin("n.ndjson", s.finish()).unwrap();
        p.write(&noise).unwrap();
        p.end().unwrap();
        let err = p.finish().unwrap_err();
        assert!(err.to_string().contains("export limit"), "{err}");
    }
}
