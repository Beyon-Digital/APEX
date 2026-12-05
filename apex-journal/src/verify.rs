//! Read-only verification, shared by `open`, `replay` and the `apex-audit` tool.

use crate::record::{self, GENESIS_KIND};
use crate::{Checkpoint, Hash, JournalError, PublicKey, Record, CHECKPOINT_FILE, JOURNAL_FILE};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::Path;

const MAX_PROBLEMS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// A record that does not verify and is not the mark of an interrupted write.
    Corrupt,
    /// Records a checkpoint covers are gone.
    Truncated,
    /// A checkpointed record is there but is not the one that was signed.
    CheckpointMismatch,
    /// A checkpoint that is unreadable, badly signed or from another journal or key.
    CheckpointInvalid,
    CheckpointMissing,
    /// The journal was made with another key than the one expected.
    WrongSigner,
    /// A genuine anchor of some other journal.
    ForeignAnchor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub kind: ProblemKind,
    /// The record concerned.
    pub seq: Option<u64>,
    pub detail: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.kind)?;
        if let Some(seq) = self.seq {
            write!(f, " at record {seq}")?;
        }
        write!(f, ": {}", self.detail)
    }
}

/// The unfinished end of a file, as an interrupted write leaves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TornTail {
    /// Where the damage starts; everything before it verified.
    pub offset: u64,
    pub bytes: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct VerifyOptions {
    /// The device's public key. Without it, anyone able to write the directory could have made
    /// their own journal.
    pub expected_signer: Option<PublicKey>,
    /// Checkpoints kept somewhere else.
    pub anchors: Vec<Checkpoint>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// Records that verified, from the start.
    pub records: u64,
    pub head: Option<Hash>,
    pub journal_id: Option<String>,
    /// The key named by the genesis record.
    pub signer: Option<PublicKey>,
    pub signer_pinned: bool,
    /// Genuine checkpoints in the directory.
    pub checkpoints: u64,
    pub anchors: u64,
    /// The last record a genuine checkpoint or anchor covers. Records after it could be removed
    /// without trace.
    pub covered_seq: u64,
    pub problems: Vec<Problem>,
    pub warnings: Vec<String>,
    pub torn_tail: Option<TornTail>,
    pub torn_checkpoint: Option<TornTail>,
}

impl Report {
    /// No tampering or corruption found. A torn tail does not count against it.
    pub fn is_intact(&self) -> bool {
        self.problems.is_empty()
    }

    fn add(&mut self, kind: ProblemKind, seq: Option<u64>, detail: impl Into<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(Problem {
                kind,
                seq,
                detail: detail.into(),
            });
        }
    }
}

/// A report and how far each file verified, which is what opening needs to repair a torn end.
pub(crate) struct Inspection {
    pub report: Report,
    /// Bytes of `journal.log` holding verified records.
    pub journal_len: u64,
    /// Bytes of `checkpoints.log` holding complete lines.
    pub checkpoint_len: u64,
}

/// Verify the journal in `dir` without changing anything. `Err` means it could not be read.
pub fn verify(dir: &Path, options: &VerifyOptions) -> Result<Report, JournalError> {
    Ok(judged(dir, options)?.report)
}

/// Verify, then hand every record from `from` onwards to `visit`. Nothing is delivered from a
/// journal that fails verification.
pub fn replay(
    dir: &Path,
    options: &VerifyOptions,
    from: u64,
    mut visit: impl FnMut(Record),
) -> Result<Report, JournalError> {
    let inspection = judged(dir, options)?;
    if let Some(problem) = inspection.report.problems.first() {
        return Err(JournalError::Verification(problem.clone()));
    }
    // Only as far as was verified, whatever a writer has added since.
    if inspection.journal_len > 0 {
        let file = File::open(dir.join(JOURNAL_FILE))?;
        read_chain(file.take(inspection.journal_len), |record| {
            if record.seq >= from {
                visit(record);
            }
        })?;
    }
    Ok(inspection.report)
}

/// [`inspect`], for a journal that is expected to hold something.
fn judged(dir: &Path, options: &VerifyOptions) -> Result<Inspection, JournalError> {
    let mut inspection = inspect(dir, options)?;
    let report = &mut inspection.report;
    if report.records == 0 && report.torn_tail.is_none() && report.problems.is_empty() {
        report.add(ProblemKind::Truncated, None, "the journal holds no records");
    }
    Ok(inspection)
}

/// Deliver the records of an already verified stretch of the journal, checking the chain again.
pub(crate) fn read_chain(reader: impl Read, visit: impl FnMut(Record)) -> Result<(), JournalError> {
    match scan(reader, &HashSet::new(), visit)?.anomaly {
        None => Ok(()),
        Some(anomaly) => Err(JournalError::Verification(Problem {
            kind: ProblemKind::Corrupt,
            seq: Some(anomaly.seq),
            detail: anomaly.detail,
        })),
    }
}

fn if_present<T>(result: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Everything verification finds. A directory with neither file is an error.
pub(crate) fn inspect(dir: &Path, options: &VerifyOptions) -> Result<Inspection, JournalError> {
    // Checkpoints first: they are written after the records they cover, so a writer running
    // alongside cannot make the journal look short.
    let checkpoint_bytes = if_present(std::fs::read(dir.join(CHECKPOINT_FILE)))?;
    let journal = if_present(File::open(dir.join(JOURNAL_FILE)))?;
    if checkpoint_bytes.is_none() && journal.is_none() {
        return Err(std::io::Error::new(
            ErrorKind::NotFound,
            format!("there is no journal in {}", dir.display()),
        )
        .into());
    }
    let lines = parse_checkpoints(checkpoint_bytes.as_deref().unwrap_or_default());
    let wanted: HashSet<u64> = lines
        .parsed
        .iter()
        .chain(&options.anchors)
        .map(|c| c.seq)
        .collect();
    let scan = match journal {
        Some(file) => scan(file, &wanted, |_| {})?,
        None => Scan::default(),
    };

    let mut report = Report {
        records: scan.records,
        head: (scan.records > 0).then_some(scan.head),
        journal_id: scan.genesis.as_ref().map(|g| g.0.clone()),
        signer: scan.genesis.as_ref().map(|g| g.1),
        signer_pinned: options.expected_signer.is_some(),
        torn_checkpoint: lines.torn,
        ..Report::default()
    };
    if scan.clock_steps > 0 {
        report.warnings.push(format!(
            "{} record(s) carry a time earlier than the record before: the clock was set back",
            scan.clock_steps
        ));
    }
    if let (Some(expected), Some(signer)) = (options.expected_signer, report.signer) {
        if expected != signer {
            report.add(
                ProblemKind::WrongSigner,
                Some(1),
                format!("the journal was made with key {signer}, not {expected}"),
            );
        }
    }
    let mut corrupt = false;
    match scan.anomaly {
        Some(anomaly) if anomaly.torn => {
            report.torn_tail = Some(TornTail {
                offset: scan.len,
                bytes: anomaly.bytes,
                detail: anomaly.detail,
            })
        }
        Some(anomaly) => {
            corrupt = true;
            report.add(ProblemKind::Corrupt, Some(anomaly.seq), anomaly.detail);
        }
        None => {}
    }
    for (line, detail) in lines.invalid {
        report.add(
            ProblemKind::CheckpointInvalid,
            None,
            format!("checkpoint line {line}: {detail}"),
        );
    }

    let local = lines.parsed.iter().map(|c| (c, false));
    let anchors = options.anchors.iter().map(|c| (c, true));
    for (checkpoint, anchor) in local.chain(anchors) {
        let what = if anchor { "anchor" } else { "checkpoint" };
        let seq = Some(checkpoint.seq);
        if !checkpoint.verify_signature() || checkpoint.seq == 0 {
            report.add(
                ProblemKind::CheckpointInvalid,
                seq,
                format!("the {what} is not validly signed"),
            );
            continue;
        }
        if let Some((journal_id, signer)) = &scan.genesis {
            let other_journal = checkpoint.journal_id != *journal_id;
            if other_journal || checkpoint.public_key != *signer {
                let kind = match (anchor, other_journal) {
                    (false, _) => ProblemKind::CheckpointInvalid,
                    (true, true) => ProblemKind::ForeignAnchor,
                    (true, false) => ProblemKind::WrongSigner,
                };
                report.add(
                    kind,
                    seq,
                    format!("the {what} belongs to another journal or key"),
                );
                continue;
            }
        }
        if anchor {
            report.anchors += 1;
        } else {
            report.checkpoints += 1;
        }
        match scan.found.get(&checkpoint.seq) {
            Some(hash) if *hash == checkpoint.head => {
                report.covered_seq = report.covered_seq.max(checkpoint.seq)
            }
            Some(_) => report.add(
                ProblemKind::CheckpointMismatch,
                seq,
                format!("the record is not the one the {what} signed"),
            ),
            // Past corruption nothing can be read, so nothing can be said to be missing.
            None if corrupt => {}
            None => report.add(
                ProblemKind::Truncated,
                seq,
                format!(
                    "the {what} covers record {} but the journal holds {}",
                    checkpoint.seq, scan.records
                ),
            ),
        }
    }
    // Only a journal that stopped between its first record and its first checkpoint has none.
    if report.checkpoints == 0 && report.records > 1 {
        report.add(
            ProblemKind::CheckpointMissing,
            None,
            "the journal has no genuine checkpoint",
        );
    }
    Ok(Inspection {
        journal_len: scan.len,
        checkpoint_len: lines.len,
        report,
    })
}

#[derive(Default)]
struct CheckpointLines {
    parsed: Vec<Checkpoint>,
    /// Line number and reason.
    invalid: Vec<(usize, String)>,
    torn: Option<TornTail>,
    /// Bytes before the torn line, or the whole file.
    len: u64,
}

/// Each checkpoint is one write followed by an fsync, so only the last line can be torn.
fn parse_checkpoints(bytes: &[u8]) -> CheckpointLines {
    let mut out = CheckpointLines::default();
    let mut lines = bytes
        .split_inclusive(|b| *b == b'\n')
        .enumerate()
        .peekable();
    while let Some((index, line)) = lines.next() {
        let parsed = line
            .strip_suffix(b"\n")
            .ok_or_else(|| "the line is unfinished".to_string())
            .and_then(|text| std::str::from_utf8(text).map_err(|e| e.to_string()))
            .and_then(str::parse::<Checkpoint>);
        match parsed {
            Ok(checkpoint) => out.parsed.push(checkpoint),
            Err(detail) if lines.peek().is_none() && looks_unwritten(line) => {
                out.torn = Some(TornTail {
                    offset: out.len,
                    bytes: line.len() as u64,
                    detail,
                });
                break;
            }
            Err(detail) => out.invalid.push((index + 1, detail)),
        }
        out.len += line.len() as u64;
    }
    out
}

/// What an interrupted write can leave: an unterminated line, or zeros where a page never
/// reached the disk. Compact JSON holds no zero bytes of its own.
fn looks_unwritten(line: &[u8]) -> bool {
    !line.ends_with(b"\n") || line.contains(&0)
}

struct Anomaly {
    /// The record that was expected there.
    seq: u64,
    /// Bytes from the damage to the end of the file.
    bytes: u64,
    detail: String,
    /// Whether an interrupted write explains it.
    torn: bool,
}

#[derive(Default)]
struct Scan {
    records: u64,
    head: Hash,
    batch: u64,
    ts_us: i64,
    clock_steps: u64,
    /// Bytes holding verified records.
    len: u64,
    /// Journal id and signing key.
    genesis: Option<(String, PublicKey)>,
    /// Hashes of the records asked for.
    found: HashMap<u64, Hash>,
    anomaly: Option<Anomaly>,
}

impl Scan {
    /// Check that `record` is the next link.
    fn follows(&mut self, record: &Record) -> Result<(), String> {
        let expected = self.records + 1;
        if record.seq != expected {
            return Err(format!("record {} is where {expected} belongs", record.seq));
        }
        if record.prev != self.head {
            return Err("the record does not link to the one before it".into());
        }
        if record.batch != record.seq && (expected == 1 || record.batch != self.batch) {
            return Err("the record names an impossible commit batch".into());
        }
        if expected == 1 {
            let text = |name: &str| record.payload[name].as_str();
            let genesis = (record.kind == GENESIS_KIND)
                .then(|| {
                    Some((
                        text("journal_id")?.to_string(),
                        text("public_key")?.parse().ok()?,
                    ))
                })
                .flatten()
                .ok_or("the first record is not a genesis record")?;
            self.genesis = Some(genesis);
        }
        Ok(())
    }
}

/// Walk the records from the start, stopping at the first that does not verify.
fn scan(
    reader: impl Read,
    wanted: &HashSet<u64>,
    mut visit: impl FnMut(Record),
) -> std::io::Result<Scan> {
    let mut reader = BufReader::new(reader);
    let mut scan = Scan::default();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? > 0 {
        let decoded = line
            .strip_suffix(b"\n")
            .ok_or_else(|| "the last line is unfinished".to_string())
            .and_then(record::decode)
            .and_then(|record| scan.follows(&record).map(|()| record));
        match decoded {
            Ok(record) => {
                if record.ts_us < scan.ts_us {
                    scan.clock_steps += 1;
                }
                scan.records = record.seq;
                scan.head = record.hash;
                scan.batch = record.batch;
                scan.ts_us = record.ts_us;
                scan.len += line.len() as u64;
                if wanted.contains(&record.seq) {
                    scan.found.insert(record.seq, record.hash);
                }
                visit(record);
            }
            Err(detail) => {
                let seq = scan.records + 1;
                let unwritten = looks_unwritten(&line);
                let mut bytes = line.len() as u64;
                // A batch is only written once the one before it is on disk, so an intact record
                // of a later batch proves that the damaged one had been synced.
                let mut synced_before = false;
                loop {
                    line.clear();
                    let read = reader.read_until(b'\n', &mut line)?;
                    if read == 0 {
                        break;
                    }
                    bytes += read as u64;
                    synced_before |= line
                        .strip_suffix(b"\n")
                        .and_then(|body| record::decode(body).ok())
                        .is_some_and(|later| later.batch > seq);
                }
                scan.anomaly = Some(Anomaly {
                    seq,
                    bytes,
                    detail,
                    torn: unwritten && !synced_before,
                });
                break;
            }
        }
        line.clear();
    }
    Ok(scan)
}
