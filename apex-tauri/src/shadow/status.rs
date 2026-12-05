//! What `get_journal_status` returns. The shape is documented for the UI in
//! `docs/superpowers/specs/2026-12-05-phase3-wiring-design.md`.

use apex_journal::{Checkpoint, PublicKey, CHECKPOINT_FILE};
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::str::FromStr;

/// How much of the end of `checkpoints.log` is read to find the newest checkpoint. A checkpoint
/// line is a few hundred bytes.
const CHECKPOINT_TAIL: u64 = 8 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalState {
    #[default]
    Opening,
    Open,
    /// Not available. APEX trades as it does without the journal.
    Failed,
    /// Closed at shutdown.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckpointDto {
    pub seq: u64,
    pub head: String,
    pub ts_us: i64,
}

/// The shadow order manager.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ShadowBookDto {
    pub running: bool,
    pub error: Option<String>,
    /// Venue reports that did not fit the record.
    pub anomalies: u64,
    pub last_compared_at: Option<String>,
}

/// A confirmed difference between the shadow's book and the app's positions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JournalBreakDto {
    pub broker_id: String,
    pub instrument: String,
    /// The shadow's signed quantity.
    pub book: String,
    /// The app's signed quantity.
    pub app: String,
    pub orders_working: bool,
    pub since: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JournalStatusDto {
    pub state: JournalState,
    pub open: bool,
    /// The journal passed verification when it was opened.
    pub verified: bool,
    pub error: Option<String>,
    pub directory: String,
    pub journal_id: Option<String>,
    pub public_key: Option<String>,
    /// The newest durable record.
    pub last_seq: Option<u64>,
    pub last_checkpoint: Option<CheckpointDto>,
    /// Torn ends that this open removed and kept in `quarantine/`.
    pub recovered: u64,
    /// Events not recorded: the queue was full, or the journal is unavailable.
    pub dropped_events: u64,
    /// Events the shadow could not apply.
    pub failed_events: u64,
    pub shadow: ShadowBookDto,
    pub breaks: Vec<JournalBreakDto>,
}

/// The newest complete, correctly signed checkpoint of this journal. Reads only the end of the
/// file, which the writer may be appending to.
pub(super) fn last_checkpoint(
    dir: &Path,
    journal_id: &str,
    key: &PublicKey,
) -> Option<CheckpointDto> {
    let mut file = std::fs::File::open(dir.join(CHECKPOINT_FILE)).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(CHECKPOINT_TAIL)))
        .ok()?;
    let mut tail = Vec::new();
    file.take(CHECKPOINT_TAIL).read_to_end(&mut tail).ok()?;
    // What follows the last newline is empty or still being written.
    let complete = &tail[..tail.iter().rposition(|byte| *byte == b'\n')?];
    complete
        .split(|byte| *byte == b'\n')
        .rev()
        .filter_map(|line| Checkpoint::from_str(std::str::from_utf8(line).ok()?).ok())
        .find(|c| c.journal_id == journal_id && c.public_key == *key && c.verify_signature())
        .map(|c| CheckpointDto {
            seq: c.seq,
            head: c.head.to_string(),
            ts_us: c.ts_us,
        })
}
