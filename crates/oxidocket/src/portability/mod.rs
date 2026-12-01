//! Data portability: lossless export and import of projects or the whole
//! instance as versioned `.tar.zst` archives (see `docs/export-format.md`),
//! plus importers for Jira exports.
//!
//! Pipeline:
//! * **Export** (`export`): a background job reads one consistent snapshot
//!   into a [`format::Dataset`], encodes it with [`archive::write`] and stores
//!   the bytes in Postgres ([`store`]) for the requester to download.
//! * **Import**: an upload is stored as an archive (Jira exports are converted
//!   to one first, see [`jira`]), checked with [`archive::read`] and turned
//!   into a dry-run [`plan::Plan`]. Applying runs as a job in one transaction
//!   ([`apply`]).
//! * **Cleanup**: expired archives are deleted by the `portability.cleanup`
//!   job, scheduled whenever an archive is stored.

pub mod apply;
pub mod archive;
pub mod export;
pub mod format;
pub mod jira;
pub mod plan;
pub mod store;

use std::{sync::LazyLock, time::Duration};

use crate::coord::jobs::JobRegistry;

pub const EXPORT_JOB: &str = "portability.export";
pub const IMPORT_JOB: &str = "portability.import";
pub const CLEANUP_JOB: &str = "portability.cleanup";

/// Size limits for uploads and archive decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `OXIDOCKET_IMPORT_MAX_BYTES` (default 100 MiB): largest upload.
    pub max_upload_bytes: u64,
    /// `OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES` (default 1 GiB): the most an
    /// archive may expand to.
    pub max_uncompressed_bytes: u64,
    /// `OXIDOCKET_IMPORT_MAX_RATIO` (default 200): the most an archive may
    /// expand relative to its compressed size...
    pub max_ratio: u64,
    /// ...once it is larger than this (16 MiB), so tiny archives of empty
    /// files are not flagged.
    pub ratio_floor_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_upload_bytes: 100 << 20,
            max_uncompressed_bytes: 1 << 30,
            max_ratio: 200,
            ratio_floor_bytes: 16 << 20,
        }
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v.trim().parse().unwrap_or_else(|_| {
            tracing::warn!(%name, value = %v, default, "invalid value; using the default");
            default
        }),
        _ => default,
    }
}

impl Limits {
    pub fn from_env() -> Self {
        let d = Self::default();
        Self {
            max_upload_bytes: env_u64("OXIDOCKET_IMPORT_MAX_BYTES", d.max_upload_bytes),
            max_uncompressed_bytes: env_u64(
                "OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES",
                d.max_uncompressed_bytes,
            ),
            max_ratio: env_u64("OXIDOCKET_IMPORT_MAX_RATIO", d.max_ratio),
            ratio_floor_bytes: d.ratio_floor_bytes,
        }
    }
}

/// Limits for this process, read once from the environment.
pub static LIMITS: LazyLock<Limits> = LazyLock::new(Limits::from_env);

/// `OXIDOCKET_EXPORT_RETENTION_HOURS` (default 24): how long finished exports
/// and pending uploads are kept before cleanup deletes them.
pub static RETENTION: LazyLock<Duration> = LazyLock::new(|| {
    Duration::from_secs(env_u64("OXIDOCKET_EXPORT_RETENTION_HOURS", 24).max(1) * 3600)
});

/// Register the portability job handlers.
pub fn register_jobs(reg: &mut JobRegistry) {
    reg.register(EXPORT_JOB, export::run_job)
        .register(IMPORT_JOB, apply::run_job)
        .register(CLEANUP_JOB, store::run_cleanup_job);
}
