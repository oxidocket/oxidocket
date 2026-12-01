//! Reading and writing `.tar.zst` archives.
//!
//! Writing is deterministic: ustar headers with mode 0644, uid/gid 0 and
//! mtime 0, `manifest.json` first and the entity files in a fixed order, then
//! zstd at a fixed level. Reading never touches the filesystem and assumes
//! the input is hostile: member names are whitelisted, only regular files are
//! accepted, decompression is capped in total size and ratio, and every member
//! must match the SHA-256 the manifest lists for it (and vice versa).

use std::{
    collections::BTreeMap,
    io::{self, Read},
};

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use super::{
    Limits,
    format::{
        self, Dataset, FORMAT, FORMAT_VERSION, FileEntry, FormatError, Includes, MANIFEST,
        Manifest, Scope,
    },
};

/// zstd level: a good ratio at a speed that suits background jobs.
const LEVEL: i32 = 12;
/// Decoder window cap (2^27 = 128 MiB), zstd's own default ceiling.
const WINDOW_LOG_MAX: u32 = 27;
/// Hard cap on members, whatever the manifest says.
const MAX_MEMBERS: usize = 256;

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A decoded, verified and upgraded archive.
#[derive(Debug, Clone)]
pub struct Archive {
    pub manifest: Manifest,
    pub dataset: Dataset,
    /// Non-fatal findings, e.g. member files of entity types this server does
    /// not know (written by a newer version); they are ignored.
    pub warnings: Vec<String>,
}

/// Encode a dataset (sorted first) as a `.tar.zst` archive.
pub fn write(
    dataset: &mut Dataset,
    scope: Scope,
    includes: Includes,
    created_at: DateTime<Utc>,
) -> io::Result<(Vec<u8>, Manifest)> {
    dataset.sort();
    let files = dataset.to_files();
    let counts = dataset.counts();
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        format_version: FORMAT_VERSION,
        oxidocket_version: env!("CARGO_PKG_VERSION").to_owned(),
        scope,
        created_at,
        includes,
        files: files
            .iter()
            .map(|(name, bytes)| {
                let records = line_count(bytes);
                (
                    (*name).to_owned(),
                    FileEntry {
                        bytes: bytes.len() as u64,
                        records,
                        sha256: sha256_hex(bytes),
                    },
                )
            })
            .collect(),
        counts,
    };
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    manifest_bytes.push(b'\n');

    let mut tar = tar::Builder::new(Vec::new());
    for (name, bytes) in
        std::iter::once((MANIFEST, &manifest_bytes)).chain(files.iter().map(|(n, b)| (*n, b)))
    {
        let mut header = tar::Header::new_ustar();
        header.set_path(name)?;
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        tar.append(&header, bytes.as_slice())?;
    }
    let tar = tar.into_inner()?;
    let compressed = zstd::stream::encode_all(tar.as_slice(), LEVEL)?;
    Ok((compressed, manifest))
}

#[allow(clippy::naive_bytecount)] // small files; no extra dependency
fn line_count(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|b| **b == b'\n').count() as u64
}

/// Allowed member names: a lowercase file name, no directories.
fn valid_member_name(name: &[u8]) -> bool {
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

/// Counts decompressed bytes and fails once `max` is exceeded, so a bomb is
/// stopped after at most `max` bytes of work.
struct Capped<R> {
    inner: R,
    read: u64,
    max: u64,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        if self.read > self.max {
            return Err(io::Error::other(CapExceeded));
        }
        Ok(n)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("decompressed size limit exceeded")]
struct CapExceeded;

/// The most decompressed bytes a `compressed`-byte archive may expand to.
fn expansion_cap(limits: &Limits, compressed: u64) -> u64 {
    let by_ratio = compressed
        .saturating_mul(limits.max_ratio)
        .max(limits.ratio_floor_bytes);
    by_ratio.min(limits.max_uncompressed_bytes)
}

fn io_error(e: &io::Error, cap: u64) -> FormatError {
    if matches!(e.get_ref(), Some(inner) if inner.is::<CapExceeded>()) {
        FormatError::new(format!(
            "the archive expands beyond the allowed {cap} bytes (size or compression-ratio limit); \
             it may be a decompression bomb"
        ))
    } else {
        FormatError::new(format!("the archive is not a valid .tar.zst file: {e}"))
    }
}

/// Decompress and unpack the members of an archive into memory.
fn unpack(bytes: &[u8], limits: &Limits) -> Result<BTreeMap<String, Vec<u8>>, FormatError> {
    let cap = expansion_cap(limits, bytes.len() as u64);
    let mut decoder =
        zstd::stream::read::Decoder::with_buffer(bytes).map_err(|e| io_error(&e, cap))?;
    decoder
        .window_log_max(WINDOW_LOG_MAX)
        .map_err(|e| io_error(&e, cap))?;
    let mut archive = tar::Archive::new(Capped {
        inner: decoder,
        read: 0,
        max: cap,
    });
    let mut members = BTreeMap::new();
    for entry in archive.entries().map_err(|e| io_error(&e, cap))? {
        let mut entry = entry.map_err(|e| io_error(&e, cap))?;
        let raw_name = entry.path_bytes().into_owned();
        let shown = String::from_utf8_lossy(&raw_name).into_owned();
        if !valid_member_name(&raw_name) {
            return Err(FormatError::new(format!(
                "member {shown:?} has an invalid name: only plain lowercase file names \
                 (no directories or path traversal) are allowed"
            )));
        }
        if entry.header().entry_type() != tar::EntryType::Regular {
            return Err(FormatError::new(format!(
                "member {shown:?} is not a regular file (links, devices and directories are refused)"
            )));
        }
        if members.len() >= MAX_MEMBERS {
            return Err(FormatError::new("the archive has too many members"));
        }
        let size = entry.header().size().map_err(|e| io_error(&e, cap))?;
        if size > cap {
            return Err(io_error(&io::Error::other(CapExceeded), cap));
        }
        let mut data = Vec::with_capacity(usize::try_from(size.min(1 << 20)).unwrap_or(0));
        entry
            .read_to_end(&mut data)
            .map_err(|e| io_error(&e, cap))?;
        if members.insert(shown.clone(), data).is_some() {
            return Err(FormatError::new(format!(
                "member {shown:?} appears more than once"
            )));
        }
    }
    Ok(members)
}

/// Decode, verify and upgrade an archive.
pub fn read(bytes: &[u8], limits: &Limits) -> Result<Archive, FormatError> {
    let mut files = unpack(bytes, limits)?;
    let manifest_bytes = files
        .remove(MANIFEST)
        .ok_or_else(|| FormatError::new("the archive has no manifest.json"))?;
    let mut manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| FormatError::new(format!("manifest.json is not valid JSON: {e}")))?;

    // Integrity first: the manifest lists exactly the other members, each
    // with its SHA-256.
    let listed: BTreeMap<String, FileEntry> = serde_json::from_value(manifest["files"].clone())
        .map_err(|e| FormatError::new(format!("manifest.files is malformed: {e}")))?;
    for (name, data) in &files {
        let entry = listed.get(name).ok_or_else(|| {
            FormatError::new(format!("member {name:?} is not listed in the manifest"))
        })?;
        if entry.sha256 != sha256_hex(data) || entry.bytes != data.len() as u64 {
            return Err(FormatError::new(format!(
                "member {name:?} does not match its SHA-256 in the manifest: the archive is \
                 corrupted or was modified"
            )));
        }
    }
    if let Some(missing) = listed.keys().find(|n| !files.contains_key(*n)) {
        return Err(FormatError::new(format!(
            "member {missing:?} is listed in the manifest but missing"
        )));
    }

    format::upgrade(&mut manifest, &mut files, format::UPGRADES)?;
    let manifest: Manifest = serde_json::from_value(manifest)
        .map_err(|e| FormatError::new(format!("manifest.json is malformed: {e}")))?;
    let (dataset, unknown) = Dataset::from_files(&files)?;
    let warnings = unknown
        .into_iter()
        .map(|f| format!("{f} holds data this version of OxiDocket does not know; it was ignored"))
        .collect();
    Ok(Archive {
        manifest,
        dataset,
        warnings,
    })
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
    fn expansion_cap_combines_ratio_floor_and_total() {
        let limits = Limits {
            max_upload_bytes: 100,
            max_uncompressed_bytes: 10_000,
            max_ratio: 10,
            ratio_floor_bytes: 50,
        };
        assert_eq!(expansion_cap(&limits, 1), 50);
        assert_eq!(expansion_cap(&limits, 100), 1000);
        assert_eq!(expansion_cap(&limits, 5000), 10_000);
    }
}
