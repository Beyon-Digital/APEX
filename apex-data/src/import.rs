//! What every import has in common: the row rules, the report, the checks against what is already
//! held, and writing a segment whole or not at all.

use crate::capture::{begin_segment, new_session, seal_frame};
use crate::record::to_ns;
use crate::segment::{self, kind, Header, Record};
use crate::store::put_file;
use crate::{Bar, Content, DataError, ImportNote, Origin, Store, StoredBar, Time};
use apex_md::MdEvent;
use apex_refdata::{InstrumentId, InstrumentKey};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Most rejected rows listed in a report; all are counted.
const LISTED: usize = 100;

/// Why one row was rejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowIssue {
    /// The line of a CSV file (its header is line 1), or the row of a Parquet file, from 1.
    pub line: u64,
    pub column: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstrumentSummary {
    pub instrument: InstrumentKey,
    /// Bars or events; a quote row makes two events.
    pub records: u64,
    pub first: Option<Time>,
    /// For bars, when the last one closed.
    pub last: Option<Time>,
}

/// What a file holds and what became of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    pub file: String,
    pub sha256: String,
    pub rows: u64,
    pub accepted: u64,
    pub rejected: u64,
    /// The first rejected rows.
    pub issues: Vec<RowIssue>,
    pub warnings: Vec<String>,
    pub unused_columns: Vec<String>,
    /// Of the accepted rows.
    pub instruments: Vec<InstrumentSummary>,
    /// Why nothing was, or would be, imported. Empty if it was.
    pub refusals: Vec<String>,
    /// The segment written, if one was.
    pub segment: Option<u64>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ImportOptions {
    /// Import the good rows of a file that has bad ones.
    pub skip_rejected: bool,
    /// Do everything but write.
    pub dry_run: bool,
}

#[derive(Debug)]
pub(crate) enum Rows {
    /// With the line each came from.
    Bars(Vec<(u64, StoredBar)>),
    /// The instrument inside each event is not used.
    Events(Vec<(InstrumentKey, MdEvent)>),
}

impl Rows {
    fn len(&self) -> usize {
        match self {
            Self::Bars(rows) => rows.len(),
            Self::Events(rows) => rows.len(),
        }
    }

    fn content(&self) -> Content {
        match self {
            Self::Bars(_) => Content::Bars,
            Self::Events(_) => Content::Events,
        }
    }
}

/// A file that has been read and checked, ready to be imported.
#[derive(Debug)]
pub struct Parsed {
    rows: Rows,
    report: ImportReport,
    settings: String,
}

/// What a reader found.
pub(crate) struct Read {
    pub rows: Rows,
    /// Rows of the file that were accepted. One row can make two events.
    pub accepted: u64,
    pub issues: Vec<RowIssue>,
    pub warnings: Vec<String>,
    pub unused_columns: Vec<String>,
    pub refusals: Vec<String>,
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The part of a bar that breaks a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarField {
    Time,
    Open,
    High,
    Low,
    Close,
    Volume,
}

impl BarField {
    /// Its column in APEX's own files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Time => "close_time",
            Self::Open => "open",
            Self::High => "high",
            Self::Low => "low",
            Self::Close => "close",
            Self::Volume => "volume",
        }
    }
}

pub(crate) fn check_bar(bar: &Bar) -> Result<(), (BarField, &'static str)> {
    if bar.close_time <= bar.open_time {
        return Err((BarField::Time, "the bar closes no later than it opens"));
    }
    if to_ns(bar.open_time).is_none() || to_ns(bar.close_time).is_none() {
        return Err((BarField::Time, "the time is before 1970 or after 2262"));
    }
    for (field, price) in [
        (BarField::Open, bar.open),
        (BarField::High, bar.high),
        (BarField::Low, bar.low),
        (BarField::Close, bar.close),
    ] {
        if !price.is_positive() {
            return Err((field, "a price must be positive"));
        }
    }
    if bar.high < bar.open.max(bar.close) {
        return Err((BarField::High, "the high is below the open or the close"));
    }
    if bar.low > bar.open.min(bar.close) {
        return Err((BarField::Low, "the low is above the open or the close"));
    }
    if bar.volume.is_some_and(|volume| volume.is_negative()) {
        return Err((BarField::Volume, "a quantity cannot be negative"));
    }
    Ok(())
}

/// Take out the bars that repeat or overlap another of the same file. Of exact copies one stays;
/// of two that disagree about one time neither does, for there is no telling which is right.
fn drop_clashes(rows: &mut Vec<(u64, StoredBar)>) -> Vec<RowIssue> {
    let mut series: BTreeMap<(String, crate::BarSize), Vec<usize>> = BTreeMap::new();
    for (at, (_, row)) in rows.iter().enumerate() {
        series
            .entry((row.instrument.to_string(), row.size))
            .or_default()
            .push(at);
    }
    let mut refused: BTreeMap<usize, String> = BTreeMap::new();
    for mut indices in series.into_values() {
        // Stable: rows for one time stay in the order of the file.
        indices.sort_by_key(|&at| rows[at].1.bar.open_time);
        let mut last: Option<usize> = None;
        for same in indices.chunk_by(|&a, &b| rows[a].1.bar.open_time == rows[b].1.bar.open_time) {
            let (first, copies) = (same[0], &same[1..]);
            if copies.iter().any(|&at| rows[at].1.bar != rows[first].1.bar) {
                for &at in same {
                    refused.insert(at, "rows disagree about the bar at this time".into());
                }
                continue;
            }
            for &at in copies {
                refused.insert(at, format!("repeats the bar at line {}", rows[first].0));
            }
            match last {
                Some(before) if rows[first].1.bar.open_time < rows[before].1.bar.close_time => {
                    let reason = format!("overlaps the bar at line {}", rows[before].0);
                    refused.insert(first, reason);
                }
                _ => last = Some(first),
            }
        }
    }
    let issues = refused
        .iter()
        .map(|(&at, reason)| RowIssue {
            line: rows[at].0,
            column: None,
            reason: reason.clone(),
        })
        .collect();
    let mut at = 0;
    rows.retain(|_| {
        at += 1;
        !refused.contains_key(&(at - 1))
    });
    issues
}

/// The time an imported event is filed under: 0 if it has none.
fn event_time(event: &MdEvent) -> u64 {
    event.exchange_ts_ns().unwrap_or(event.recv_ts_ns())
}

fn summaries(rows: &Rows) -> Vec<InstrumentSummary> {
    let mut found: BTreeMap<String, InstrumentSummary> = BTreeMap::new();
    let mut add = |key: &InstrumentKey, first: Option<Time>, last: Option<Time>| {
        let summary = found
            .entry(key.to_string())
            .or_insert_with(|| InstrumentSummary {
                instrument: key.clone(),
                records: 0,
                first: None,
                last: None,
            });
        summary.records += 1;
        summary.first = summary.first.into_iter().chain(first).min();
        summary.last = summary.last.into_iter().chain(last).max();
    };
    match rows {
        Rows::Bars(rows) => {
            for (_, row) in rows {
                add(
                    &row.instrument,
                    Some(row.bar.open_time),
                    Some(row.bar.close_time),
                );
            }
        }
        Rows::Events(rows) => {
            for (key, event) in rows {
                let time = Some(event_time(event))
                    .filter(|ns| *ns != 0)
                    .map(crate::record::from_ns);
                add(key, time, time);
            }
        }
    }
    found.into_values().collect()
}

impl Parsed {
    pub(crate) fn new(path: &Path, bytes: &[u8], settings: String, mut read: Read) -> Parsed {
        if let Rows::Bars(rows) = &mut read.rows {
            let clashes = drop_clashes(rows);
            read.accepted -= clashes.len() as u64;
            read.issues.extend(clashes);
        }
        read.issues.sort_by_key(|issue| issue.line);
        let rejected = read.issues.len() as u64;
        read.issues.truncate(LISTED);
        let report = ImportReport {
            file: file_name(path),
            sha256: sha256(bytes),
            rows: read.accepted + rejected,
            accepted: read.accepted,
            rejected,
            issues: read.issues,
            warnings: read.warnings,
            unused_columns: read.unused_columns,
            instruments: summaries(&read.rows),
            refusals: read.refusals,
            segment: None,
            dry_run: false,
        };
        Parsed {
            rows: read.rows,
            report,
            settings,
        }
    }

    /// What reading the file alone showed.
    pub fn report(&self) -> &ImportReport {
        &self.report
    }

    /// What an import with `options` would say before looking at any store: the report, with the
    /// reasons the file itself gives for refusing.
    pub fn preview(&self, options: &ImportOptions) -> ImportReport {
        let mut report = self.report.clone();
        report.dry_run = options.dry_run;
        let rejected = report.rejected;
        if rejected > 0 && !options.skip_rejected {
            report.refusals.push(format!(
                "{rejected} rows were rejected; correct them, or choose to skip them"
            ));
        }
        if self.rows.len() == 0 {
            report.refusals.push("there is nothing to import".into());
        }
        report
    }
}

/// The stretch of time of each instrument's events.
fn spans<'a>(
    events: impl Iterator<Item = (&'a InstrumentKey, u64)>,
) -> HashMap<&'a InstrumentKey, (u64, u64)> {
    let mut spans: HashMap<&InstrumentKey, (u64, u64)> = HashMap::new();
    for (key, time) in events.filter(|(_, time)| *time != 0) {
        let span = spans.entry(key).or_insert((time, time));
        span.0 = span.0.min(time);
        span.1 = span.1.max(time);
    }
    spans
}

impl Store {
    /// What stands in the way of adding `parsed` to what `source` already holds.
    fn clashes(&self, source: &str, parsed: &Parsed) -> Result<Vec<String>, DataError> {
        if self.segment_numbers(source)?.is_empty() {
            return Ok(Vec::new());
        }
        let (holds, segments) = self.verify(source)?;
        let wanted = (Origin::Import, parsed.rows.content());
        if holds != wanted {
            return Err(DataError::SourceMismatch {
                source_name: source.into(),
                holds: format!("{} {}", holds.0, holds.1),
                wanted: format!("{} {}", wanted.0, wanted.1),
            });
        }
        let mut refusals = Vec::new();
        let mut held_bars = 0u64;
        let mut first_held = None;
        for segment in &segments {
            let scanned = self.read_verified(source, segment)?;
            let note = scanned.header.import.as_ref();
            if note.is_some_and(|note| note.sha256 == parsed.report.sha256) {
                refusals.push(format!(
                    "this file is already in the source, as segment {}",
                    segment.number
                ));
                return Ok(refusals);
            }
            match &parsed.rows {
                Rows::Bars(rows) => {
                    let mut held: HashMap<_, Vec<&Bar>> = HashMap::new();
                    for record in &scanned.records {
                        if let Record::Bar {
                            instrument,
                            size,
                            bar,
                        } = record
                        {
                            held.entry((&scanned.instruments[*instrument], *size))
                                .or_default()
                                .push(bar);
                        }
                    }
                    for bars in held.values_mut() {
                        bars.sort_by_key(|bar| bar.open_time);
                    }
                    for (line, row) in rows {
                        let Some(bars) = held.get(&(&row.instrument, row.size)) else {
                            continue;
                        };
                        // Held bars do not overlap, so only the last to open before this one
                        // closes can reach into it.
                        let before = bars.partition_point(|b| b.open_time < row.bar.close_time);
                        let clash = before.checked_sub(1).map(|at| bars[at]).is_some_and(|b| {
                            b.close_time > row.bar.open_time || b.open_time == row.bar.open_time
                        });
                        if clash {
                            held_bars += 1;
                            first_held.get_or_insert((*line, row.instrument.clone()));
                        }
                    }
                }
                Rows::Events(rows) => {
                    let held = spans(scanned.records.iter().filter_map(|record| match record {
                        Record::Event { instrument, event } => {
                            Some((&scanned.instruments[*instrument], event.time_ns()))
                        }
                        Record::Bar { .. } => None,
                    }));
                    let new = spans(rows.iter().map(|(key, event)| (key, event_time(event))));
                    let mut clashing: Vec<String> = new
                        .iter()
                        .filter(|(key, new)| {
                            held.get(*key)
                                .is_some_and(|held| new.0 <= held.1 && held.0 <= new.1)
                        })
                        .map(|(key, _)| key.to_string())
                        .collect();
                    clashing.sort();
                    for key in clashing {
                        refusals.push(format!(
                            "the times of {key} overlap what segment {} holds",
                            segment.number
                        ));
                    }
                }
            }
        }
        if let Some((line, key)) = first_held {
            refusals.push(format!(
                "{held_bars} bars are already held for their time, the first {key} at line {line}"
            ));
        }
        Ok(refusals)
    }

    fn refusals(
        &self,
        source: &str,
        parsed: &Parsed,
        options: &ImportOptions,
    ) -> Result<Vec<String>, DataError> {
        let mut refusals = parsed.preview(options).refusals;
        refusals.extend(self.clashes(source, parsed)?);
        Ok(refusals)
    }

    /// Add a file's rows to `source` as one segment, or say why not. Nothing is partly imported.
    pub fn import(
        &self,
        source: &str,
        parsed: Parsed,
        options: &ImportOptions,
    ) -> Result<ImportReport, DataError> {
        self.source_dir(source)?;
        let mut report = parsed.report.clone();
        report.dry_run = options.dry_run;
        report.refusals = self.refusals(source, &parsed, options)?;
        if !report.refusals.is_empty() || options.dry_run {
            return Ok(report);
        }
        let _lock = self.lock_source(source)?;
        // Someone may have written between the check and the lock.
        report.refusals = self.refusals(source, &parsed, options)?;
        if !report.refusals.is_empty() {
            return Ok(report);
        }
        let number = self.next_number(source)?;
        let note = ImportNote {
            file: report.file.clone(),
            sha256: report.sha256.clone(),
            settings: parsed.settings.clone(),
        };
        let header = Header::new(
            source,
            number,
            Origin::Import,
            parsed.rows.content(),
            &new_session(),
            Some(note),
        );
        let bytes = whole_segment(&header, &parsed.rows)?;
        put_file(&self.segment_path(source, number)?, &bytes)?;
        report.segment = Some(number);
        Ok(report)
    }
}

/// A segment being put together in memory.
struct Builder {
    bytes: Vec<u8>,
    frames: u64,
    locals: HashMap<InstrumentKey, u32>,
}

impl Builder {
    fn push(&mut self, kind: u8, payload: &[u8]) {
        segment::push_frame(&mut self.bytes, kind, self.frames, payload);
        self.frames += 1;
    }

    /// The segment's number for `key`, naming it first if it is new.
    fn local(&mut self, key: &InstrumentKey) -> u32 {
        if let Some(&local) = self.locals.get(key) {
            return local;
        }
        let local = self.locals.len() as u32;
        self.locals.insert(key.clone(), local);
        self.push(kind::INSTRUMENT, &segment::encode_instrument(local, key));
        local
    }
}

/// A sealed segment holding `rows`.
fn whole_segment(header: &Header, rows: &Rows) -> Result<Vec<u8>, DataError> {
    let mut builder = Builder {
        bytes: begin_segment(header)?,
        frames: 1,
        locals: HashMap::new(),
    };
    match rows {
        Rows::Bars(rows) => {
            for (line, row) in rows {
                let local = builder.local(&row.instrument);
                let payload = segment::encode_bar(local, row.size, &row.bar).ok_or_else(|| {
                    DataError::Invalid(format!("line {line}: the bar's time cannot be stored"))
                })?;
                builder.push(kind::BAR, &payload);
            }
        }
        Rows::Events(rows) => {
            for (key, event) in rows {
                let local = builder.local(key);
                builder.push(kind::EVENT, &segment::encode_event(local, event));
            }
        }
    }
    let Builder {
        mut bytes, frames, ..
    } = builder;
    let seal = seal_frame(Sha256::new_with_prefix(&bytes), frames, 0);
    bytes.extend_from_slice(&seal);
    Ok(bytes)
}

/// The id an imported event carries until it is replayed under the caller's.
pub(crate) const UNNAMED: InstrumentId = InstrumentId(0);
