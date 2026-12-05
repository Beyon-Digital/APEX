//! APEX data platform: append-only, checksummed capture of market data events, exact replay, and
//! what research needs around it. Stored data is never rewritten and nothing is guessed.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase7-data-design.md`.

#![forbid(unsafe_code)]

mod actions;
mod capture;
mod catalog;
mod csv_import;
mod error;
mod import;
mod names;
mod parquet_files;
mod read;
mod record;
mod replay;
mod retention;
mod segment;
mod sim;
mod store;

pub use actions::{ActionKind, Adjustment, CorporateAction, CorporateActions};
pub use capture::{CaptureOptions, CaptureWriter, Recovery};
pub use catalog::{
    Catalog, CatalogOptions, Gap, GapKind, Grade, InstrumentEntry, Quality, SourceEntry,
};
pub use csv_import::{
    read_csv, AmbiguousTime, BarColumns, BarTiming, CsvSpec, InstrumentFrom, Layout, SideColumn,
    Stamp, TimeFormat, TimeSpec, Zone,
};
pub use error::DataError;
pub use import::{ImportOptions, ImportReport, InstrumentSummary, Parsed, RowIssue};
pub use names::{event_kind_name, side_name};
pub use parquet_files::{read_parquet, ExportQuery, ExportReport};
pub use record::{Bar, BarSize, StoredBar};
pub use replay::{ReplayReport, Unfinished, Window};
pub use retention::{LogEntry, Removal, Retained, RetentionPlan, RetentionRule};
pub use segment::{Content, ImportNote, Origin};
pub use sim::{SimFeed, SimQuery, SimTime};
pub use store::{check_source_name, Store};

/// Stored time is always UTC.
pub type Time = chrono::DateTime<chrono::Utc>;
