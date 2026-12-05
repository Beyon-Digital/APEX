//! Shared by the integration tests.
#![allow(dead_code)]

use apex_journal::{Actor, ActorKind, DeviceKey, Journal, NewEvent, Options, Record};
use serde_json::json;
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
            "apex-journal-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn key() -> DeviceKey {
    DeviceKey::generate().unwrap()
}

/// Checkpoints only at creation and close, so a test controls what they cover.
pub fn quiet() -> Options {
    Options {
        checkpoint_every: 0,
        checkpoint_idle: None,
        ..Options::default()
    }
}

pub fn open(dir: &Path, key: &DeviceKey) -> Journal {
    Journal::open(dir, key, quiet()).unwrap()
}

pub fn event(n: u64) -> NewEvent {
    NewEvent::new(
        Actor::new(ActorKind::User, "tester"),
        "order.note",
        json!({ "n": n }),
    )
}

/// Append `count` events, waiting for each, so each is its own commit batch.
pub fn append(journal: &Journal, count: u64) {
    for n in 0..count {
        journal.append(event(n)).unwrap().wait().unwrap();
    }
}

pub fn records(journal: &Journal) -> Vec<Record> {
    let mut out = Vec::new();
    journal.replay(1, |record| out.push(record)).unwrap();
    out
}

/// What the disk would hold if the process stopped now: the two logs copied while the journal
/// is still open, so no closing checkpoint has been written.
pub fn crash_image(dir: &Path) -> TempDir {
    let copy = TempDir::new();
    for name in [apex_journal::JOURNAL_FILE, apex_journal::CHECKPOINT_FILE] {
        std::fs::copy(dir.join(name), copy.path().join(name)).unwrap();
    }
    copy
}

pub fn journal_path(dir: &Path) -> PathBuf {
    dir.join(apex_journal::JOURNAL_FILE)
}

pub fn checkpoint_path(dir: &Path) -> PathBuf {
    dir.join(apex_journal::CHECKPOINT_FILE)
}

/// The lines of a file, each with its newline.
pub fn lines(path: &Path) -> Vec<Vec<u8>> {
    std::fs::read(path)
        .unwrap()
        .split_inclusive(|b| *b == b'\n')
        .map(<[u8]>::to_vec)
        .collect()
}

pub fn write_lines(path: &Path, lines: &[Vec<u8>]) {
    std::fs::write(path, lines.concat()).unwrap();
}
