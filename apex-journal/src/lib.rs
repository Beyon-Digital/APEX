//! The APEX audit journal: one totally ordered, append-only, hash-chained event log with signed
//! checkpoints, written by a single thread that shares one fsync among the events waiting for it.
//!
//! Format, durability and recovery rules and the threat model:
//! `docs/superpowers/specs/2026-12-05-phase3-journal-oms-design.md`.

mod actor;
mod checkpoint;
mod error;
mod key;
mod record;
mod verify;
mod writer;

use std::path::Path;

pub use actor::{Actor, ActorKind, CodeRef, ModelRef};
pub use checkpoint::Checkpoint;
pub use error::JournalError;
pub use key::{DeviceKey, PublicKey};
pub use record::{Hash, NewEvent, Record, MAX_BODY_BYTES};
pub use verify::{replay, verify, Problem, ProblemKind, Report, TornTail, VerifyOptions};
pub use writer::{Commit, Journal, Options, Pending, Recovery, Stats};

/// The records, one per line.
pub const JOURNAL_FILE: &str = "journal.log";
/// The signed checkpoints, one per line.
pub const CHECKPOINT_FILE: &str = "checkpoints.log";
/// Held exclusively by the one writer.
pub const LOCK_FILE: &str = "lock";
/// Copies of the torn ends that opening removed.
pub const QUARANTINE_DIR: &str = "quarantine";

/// Make a file's creation or rename in `dir` durable.
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Wall-clock microseconds since the Unix epoch.
pub(crate) fn now_us() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_micros()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_micros()).map_or(i64::MIN, |us| -us),
    }
}
