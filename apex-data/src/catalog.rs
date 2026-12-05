//! What is held. The catalog is worked out from the segments each time, so it cannot drift from
//! them. No trading calendar is applied: a night shows as a time without data.

use crate::record::from_ns;
use crate::segment::{End, RawEvent, Record, Scanned};
use crate::{Bar, BarSize, Content, DataError, Origin, Store, Time};
use apex_md::{BookUpdate, EventKind, L2Book, ResyncReason};
use apex_refdata::{InstrumentId, InstrumentKey};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// Most gaps listed for one instrument; all are counted.
const LISTED: usize = 100;

#[derive(Debug, Clone, Copy)]
pub struct CatalogOptions {
    /// An instrument's events further apart than this are a silence.
    pub silence: Duration,
    /// A bar that opens longer than this after the one before closed leaves a gap.
    pub bar_gap: Duration,
}

impl Default for CatalogOptions {
    fn default() -> Self {
        Self {
            silence: Duration::from_secs(60),
            bar_gap: Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapKind {
    /// No event for longer than the threshold.
    Silence,
    /// No bar for a stretch of time.
    NoBars,
    /// A book update is missing.
    Sequence,
    /// One run of the capture writer ended and another began.
    CaptureRestart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Gap {
    pub kind: GapKind,
    pub from: Time,
    pub to: Time,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Quality {
    pub sequence_gaps: u64,
    pub capture_restarts: u64,
    pub exchange_time_backwards: u64,
    pub receive_time_backwards: u64,
    pub without_exchange_time: u64,
    /// Batches that left the book with its best bid at or above its best ask.
    pub crossed_books: u64,
    /// Book updates that arrived while there was no whole book to apply them to.
    pub deltas_without_a_book: u64,
    pub without_volume: u64,
    pub zero_volume: u64,
    pub repeated_bars: u64,
    pub overlapping_bars: u64,
}

impl Quality {
    /// Whether anything here puts the data in doubt. Crossed books happen at real venues, and
    /// absent times and volumes may be all a source has.
    fn doubtful(&self) -> bool {
        self.sequence_gaps
            + self.capture_restarts
            + self.exchange_time_backwards
            + self.receive_time_backwards
            + self.deltas_without_a_book
            + self.repeated_bars
            + self.overlapping_bars
            > 0
    }
}

/// One instrument of a source, and for bars one size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstrumentEntry {
    pub instrument: InstrumentKey,
    pub size: Option<BarSize>,
    pub first: Option<Time>,
    /// For bars, when the last one closed.
    pub last: Option<Time>,
    /// Events or bars.
    pub records: u64,
    pub trades: u64,
    pub book_events: u64,
    /// The first gaps found.
    pub gaps: Vec<Gap>,
    pub gap_count: u64,
    pub quality: Quality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    Ok,
    Warnings,
    /// Some of it cannot be read.
    Damaged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceEntry {
    pub name: String,
    pub origin: Option<Origin>,
    pub content: Option<Content>,
    pub segments: u64,
    pub bytes: u64,
    pub removed_by_retention: u64,
    pub grade: Grade,
    /// What is wrong with segments, as opposed to the data in them.
    pub problems: Vec<String>,
    pub instruments: Vec<InstrumentEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Catalog {
    pub sources: Vec<SourceEntry>,
}

impl InstrumentEntry {
    fn new(instrument: InstrumentKey, size: Option<BarSize>) -> Self {
        Self {
            instrument,
            size,
            first: None,
            last: None,
            records: 0,
            trades: 0,
            book_events: 0,
            gaps: Vec::new(),
            gap_count: 0,
            quality: Quality::default(),
        }
    }

    fn gap(&mut self, kind: GapKind, from: u64, to: u64) {
        self.gap_count += 1;
        self.quality.sequence_gaps += u64::from(kind == GapKind::Sequence);
        self.quality.capture_restarts += u64::from(kind == GapKind::CaptureRestart);
        if self.gaps.len() < LISTED {
            self.gaps.push(Gap {
                kind,
                from: from_ns(from),
                to: from_ns(to),
            });
        }
    }

    fn covers(&mut self, first: Time, last: Time) {
        self.first = Some(self.first.map_or(first, |known| known.min(first)));
        self.last = Some(self.last.map_or(last, |known| known.max(last)));
    }
}

/// The running state of one instrument's events.
struct Events {
    entry: InstrumentEntry,
    book: L2Book,
    session: Option<String>,
    time_ns: u64,
    exchange_ns: u64,
    recv_ns: u64,
    /// Imported segments, to be taken in time order whenever they were imported.
    imported: Vec<Vec<RawEvent>>,
}

impl Events {
    fn new(key: InstrumentKey) -> Self {
        Self {
            entry: InstrumentEntry::new(key, None),
            book: L2Book::new(),
            session: None,
            time_ns: 0,
            exchange_ns: 0,
            recv_ns: 0,
            imported: Vec::new(),
        }
    }

    fn see(&mut self, event: &RawEvent, session: Option<&str>, silence: u64) {
        let time = match event.time_ns() {
            0 => self.time_ns,
            time => time,
        };
        let restarted = session.is_some_and(|session| {
            self.session
                .as_deref()
                .is_some_and(|before| before != session)
        });
        if restarted {
            self.entry.gap(GapKind::CaptureRestart, self.time_ns, time);
            // What a new run sees of a book starts afresh.
            self.book = L2Book::new();
        } else if self.time_ns != 0 && time.saturating_sub(self.time_ns) > silence {
            self.entry.gap(GapKind::Silence, self.time_ns, time);
        }
        if let Some(session) = session {
            if self.session.as_deref() != Some(session) {
                self.session = Some(session.into());
            }
        }
        self.entry.records += 1;
        if time != 0 {
            self.entry.covers(from_ns(time), from_ns(time));
        }
        let quality = &mut self.entry.quality;
        let step = |last: &mut u64, now: u64, backwards: &mut u64| {
            if now != 0 {
                *backwards += u64::from(now < *last);
                *last = now;
            }
        };
        step(
            &mut self.exchange_ns,
            event.exchange_ts_ns,
            &mut quality.exchange_time_backwards,
        );
        step(
            &mut self.recv_ns,
            event.recv_ts_ns,
            &mut quality.receive_time_backwards,
        );
        quality.without_exchange_time += u64::from(event.exchange_ts_ns == 0);
        self.entry.trades += u64::from(event.kind == EventKind::Trade);
        self.apply_to_book(event, time);
        self.time_ns = time;
    }

    fn apply_to_book(&mut self, event: &RawEvent, time: u64) {
        let update = self.book.apply(&event.build(InstrumentId(0)));
        if update == BookUpdate::NotBook {
            return;
        }
        self.entry.book_events += 1;
        match update {
            BookUpdate::NeedsSnapshot(ResyncReason::Gap { .. }) => {
                self.entry.gap(GapKind::Sequence, self.time_ns, time);
            }
            BookUpdate::NeedsSnapshot(ResyncReason::Reset) => {}
            BookUpdate::NeedsSnapshot(_) | BookUpdate::Held
                if event.kind == EventKind::BookDelta =>
            {
                self.entry.quality.deltas_without_a_book += 1;
            }
            _ => {}
        }
        self.entry.quality.crossed_books += u64::from(event.end_of_batch && self.book.is_crossed());
    }
}

#[derive(Default)]
struct Source {
    events: BTreeMap<String, Events>,
    bars: BTreeMap<(String, BarSize), (InstrumentKey, Vec<Bar>)>,
}

impl Source {
    fn take(&mut self, scanned: Scanned, silence: u64) {
        let imported = scanned.header.origin == Origin::Import;
        let session = (!imported).then_some(scanned.header.session.as_str());
        let mut chunks: BTreeMap<usize, Vec<RawEvent>> = BTreeMap::new();
        let names: Vec<String> = scanned
            .instruments
            .iter()
            .map(ToString::to_string)
            .collect();
        for record in scanned.records {
            match record {
                Record::Event { instrument, event } => {
                    if imported {
                        chunks.entry(instrument).or_default().push(event);
                    } else {
                        self.instrument(&names[instrument], &scanned.instruments[instrument])
                            .see(&event, session, silence);
                    }
                }
                Record::Bar {
                    instrument,
                    size,
                    bar,
                } => {
                    self.bars
                        .entry((names[instrument].clone(), size))
                        .or_insert_with(|| (scanned.instruments[instrument].clone(), Vec::new()))
                        .1
                        .push(bar);
                }
            }
        }
        for (instrument, chunk) in chunks {
            self.instrument(&names[instrument], &scanned.instruments[instrument])
                .imported
                .push(chunk);
        }
    }

    fn instrument(&mut self, name: &str, key: &InstrumentKey) -> &mut Events {
        if !self.events.contains_key(name) {
            self.events.insert(name.into(), Events::new(key.clone()));
        }
        self.events.get_mut(name).expect("just inserted")
    }

    fn finish(self, options: &CatalogOptions) -> Vec<InstrumentEntry> {
        let silence = nanos(options.silence);
        let mut entries = Vec::new();
        for mut state in self.events.into_values() {
            let mut chunks = std::mem::take(&mut state.imported);
            chunks.sort_by_key(|chunk| chunk.iter().map(RawEvent::time_ns).find(|t| *t != 0));
            for event in chunks.iter().flatten() {
                state.see(event, None, silence);
            }
            entries.push(state.entry);
        }
        for ((_, size), (key, bars)) in self.bars {
            entries.push(bar_entry(key, size, bars, nanos(options.bar_gap)));
        }
        entries
    }
}

fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn bar_entry(key: InstrumentKey, size: BarSize, mut bars: Vec<Bar>, gap: u64) -> InstrumentEntry {
    let mut entry = InstrumentEntry::new(key, Some(size));
    bars.sort_by_key(|bar| bar.open_time);
    let ns = |time: Time| crate::record::to_ns(time).unwrap_or(0);
    let mut before: Option<&Bar> = None;
    for bar in &bars {
        entry.records += 1;
        entry.covers(bar.open_time, bar.close_time);
        entry.quality.without_volume += u64::from(bar.volume.is_none());
        entry.quality.zero_volume += u64::from(bar.volume.is_some_and(|volume| volume.is_zero()));
        if let Some(before) = before {
            if bar.open_time == before.open_time {
                entry.quality.repeated_bars += 1;
            } else if bar.open_time < before.close_time {
                entry.quality.overlapping_bars += 1;
            } else if ns(bar.open_time) - ns(before.close_time) > gap {
                entry.gap(GapKind::NoBars, ns(before.close_time), ns(bar.open_time));
            }
        }
        before = Some(bar);
    }
    entry
}

impl Store {
    fn catalog_source(
        &self,
        name: &str,
        options: &CatalogOptions,
    ) -> Result<Option<SourceEntry>, DataError> {
        let numbers = self.segment_numbers(name)?;
        let retired = self.retired(name)?;
        if numbers.is_empty() && retired.is_empty() {
            return Ok(None);
        }
        let mut entry = SourceEntry {
            name: name.into(),
            origin: None,
            content: None,
            segments: numbers.len() as u64,
            bytes: 0,
            removed_by_retention: retired.len() as u64,
            grade: Grade::Ok,
            problems: Vec::new(),
            instruments: Vec::new(),
        };
        let mut source = Source::default();
        let mut damaged = BTreeSet::new();
        let silence = nanos(options.silence);
        self.inspect(name, |number, outcome| match outcome {
            Ok((scanned, bytes)) => {
                entry.origin.get_or_insert(scanned.header.origin);
                entry.content.get_or_insert(scanned.header.content);
                entry.bytes += bytes;
                match scanned.end {
                    End::Unfinished { torn } => entry.problems.push(format!(
                        "segment {number} is not sealed: it is being written, or its writer \
                         stopped ({torn} bytes at its end are not a whole record)"
                    )),
                    End::Sealed {
                        recovered_bytes, ..
                    } if recovered_bytes > 0 => entry.problems.push(format!(
                        "segment {number} had {recovered_bytes} bytes cut from its end when it \
                         was recovered; they are in quarantine"
                    )),
                    End::Sealed { .. } => {}
                }
                source.take(scanned, silence);
            }
            Err(damage) => {
                damaged.insert(number);
                entry.problems.push(format!(
                    "segment {number} is damaged at offset {}: {}",
                    damage.offset, damage.reason
                ));
            }
        })?;
        let present: BTreeSet<u64> = numbers.iter().copied().collect();
        for number in 1..=numbers.last().copied().unwrap_or(0) {
            if !present.contains(&number) && !retired.contains(&number) {
                entry.problems.push(format!("segment {number} is missing"));
            }
        }
        entry.instruments = source.finish(options);
        entry
            .instruments
            .sort_by_cached_key(|one| (one.instrument.to_string(), one.size));
        let doubtful = entry.instruments.iter().any(|one| one.quality.doubtful());
        entry.grade = if !damaged.is_empty() {
            Grade::Damaged
        } else if doubtful || !entry.problems.is_empty() {
            Grade::Warnings
        } else {
            Grade::Ok
        };
        Ok(Some(entry))
    }

    /// What the store holds, source by source. Damage is reported, not an error.
    pub fn catalog(&self, options: &CatalogOptions) -> Result<Catalog, DataError> {
        let mut catalog = Catalog::default();
        for name in self.sources()? {
            catalog.sources.extend(self.catalog_source(&name, options)?);
        }
        Ok(catalog)
    }
}
