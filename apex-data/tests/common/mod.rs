//! Shared by the integration tests. All data is made up here and lives in temporary folders.
#![allow(dead_code)]

use apex_data::{CaptureOptions, CaptureWriter, ReplayReport, Store, Window};
use apex_md::{MdEvent, Side};
use apex_model::{Px, Qty};
use apex_refdata::{InstrumentId, InstrumentKey, Venue};
use chrono::{DateTime, TimeZone, Utc};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A directory removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "apex-data-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn store() -> (TempDir, Store) {
    let dir = TempDir::new();
    let store = Store::create(&dir.join("store")).unwrap();
    (dir, store)
}

pub fn px(text: &str) -> Px {
    text.parse().unwrap()
}

pub fn qty(text: &str) -> Qty {
    text.parse().unwrap()
}

pub fn equity(symbol: &str) -> InstrumentKey {
    InstrumentKey::equity(Venue::new("XNSE").unwrap(), symbol).unwrap()
}

pub const A: InstrumentId = InstrumentId(3);
pub const B: InstrumentId = InstrumentId(7);

/// Monday 7 December 2026, 10:00 UTC, plus `seconds`.
pub fn t(seconds: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap() + chrono::TimeDelta::seconds(seconds)
}

pub fn ns(seconds: i64) -> u64 {
    u64::try_from(t(seconds).timestamp_nanos_opt().unwrap()).unwrap()
}

/// A trade for `id` that happened at `t(second)` and arrived a millisecond later.
pub fn trade(id: InstrumentId, second: i64, price: &str, quantity: &str) -> MdEvent {
    MdEvent::trade(id, second as u64, Side::Bid, px(price), qty(quantity))
        .with_exchange_ts(ns(second))
        .with_recv_ts(ns(second) + 1_000_000)
}

pub fn writer(store: &Store, source: &str, options: CaptureOptions) -> CaptureWriter {
    let mut writer = CaptureWriter::open(store, source, options).unwrap();
    writer.register(A, equity("INFY")).unwrap();
    writer.register(B, equity("TCS")).unwrap();
    writer
}

pub fn capture(store: &Store, source: &str, events: &[MdEvent]) {
    let mut writer = writer(store, source, CaptureOptions::default());
    for event in events {
        writer.append(event).unwrap();
    }
    writer.close().unwrap();
}

/// The ids the tests capture with, given back to replay.
pub fn ids(key: &InstrumentKey) -> Option<InstrumentId> {
    match key.to_string().as_str() {
        "EQ:XNSE:INFY" => Some(A),
        "EQ:XNSE:TCS" => Some(B),
        _ => None,
    }
}

pub fn replay(store: &Store, source: &str) -> (Vec<MdEvent>, ReplayReport) {
    let mut events = Vec::new();
    let report = store
        .replay_events(source, &Window::all(), ids, |_, event| events.push(*event))
        .unwrap();
    (events, report)
}

pub fn segment(store: &Store, source: &str, number: u64) -> PathBuf {
    store
        .path()
        .join("streams")
        .join(source)
        .join(format!("{number:08}.seg"))
}

/// Offset and length of every frame of a segment, read by the documented layout: marker (2),
/// kind (1), index (8), length (4), payload, CRC (4), after an 8-byte magic.
pub fn frames(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut at = 8;
    let mut frames = Vec::new();
    while at + 19 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[at + 11..at + 15].try_into().unwrap()) as usize;
        let whole = 15 + length + 4;
        frames.push((at, whole));
        at += whole;
    }
    frames
}
