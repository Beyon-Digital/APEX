//! APEX data platform: append-only, checksummed capture of market data events, exact replay, and
//! what research needs around it. Stored data is never rewritten and nothing is guessed.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase7-data-design.md`.

#![forbid(unsafe_code)]

mod capture;
mod error;
mod record;
mod replay;
mod retention;
mod segment;
mod store;

pub use capture::{CaptureOptions, CaptureWriter, Recovery};
pub use error::DataError;
pub use record::{Bar, BarSize, StoredBar};
pub use replay::{ReplayReport, Unfinished, Window};
pub use retention::LogEntry;
pub use segment::{Content, ImportNote, Origin};
pub use store::Store;

/// Stored time is always UTC.
pub type Time = chrono::DateTime<chrono::Utc>;
