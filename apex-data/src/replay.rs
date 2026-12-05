//! Giving back what is held, in order.

use crate::segment::{End, RawEvent, Record, Scanned};
use crate::store::Verified;
use crate::{record::to_ns, Content, DataError, Origin, Store, Time};
use apex_md::MdEvent;
use apex_refdata::{InstrumentId, InstrumentKey};
use serde::Serialize;

/// From `from` up to, but not at, `to`. Either may be open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Window {
    pub from: Option<Time>,
    pub to: Option<Time>,
}

impl Window {
    pub fn all() -> Self {
        Self::default()
    }

    pub(crate) fn holds(&self, time_ns: u64) -> bool {
        let at = |time: Option<Time>| time.map(|time| to_ns(time).unwrap_or(0));
        at(self.from).is_none_or(|from| time_ns >= from)
            && at(self.to).is_none_or(|to| time_ns < to)
    }
}

/// The last segment has no seal: it is being written, or its writer stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Unfinished {
    pub segment: u64,
    /// Bytes at its end that are not yet, or never became, a whole frame.
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ReplayReport {
    /// Handed over.
    pub records: u64,
    /// In the window, but of instruments that were not asked for.
    pub left_out: u64,
    pub unfinished: Option<Unfinished>,
}

pub(crate) fn unfinished(segments: &[Verified]) -> Option<Unfinished> {
    segments.iter().find_map(|segment| match segment.end {
        End::Unfinished { torn } => Some(Unfinished {
            segment: segment.number,
            bytes: torn as u64,
        }),
        End::Sealed { .. } => None,
    })
}

/// An event with its effective time and the position of its key.
#[derive(Clone, Copy)]
struct Timed {
    time_ns: u64,
    instrument: usize,
    event: RawEvent,
}

/// The events of one segment. One without a time of its own goes with the one before it.
fn timed(scanned: &Scanned, clock: &mut u64) -> Vec<Timed> {
    scanned
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Event { instrument, event } => {
                if event.time_ns() != 0 {
                    *clock = event.time_ns();
                }
                Some(Timed {
                    time_ns: *clock,
                    instrument: *instrument,
                    event: *event,
                })
            }
            Record::Bar { .. } => None,
        })
        .collect()
}

struct Delivery<'a, I, V> {
    window: &'a Window,
    ids: I,
    visit: V,
    report: ReplayReport,
}

impl<I, V> Delivery<'_, I, V>
where
    I: FnMut(&InstrumentKey) -> Option<InstrumentId>,
    V: FnMut(&InstrumentKey, &MdEvent),
{
    fn give(&mut self, keys: &[InstrumentKey], known: &[Option<InstrumentId>], one: &Timed) {
        if !self.window.holds(one.time_ns) {
            return;
        }
        match known[one.instrument] {
            Some(id) => {
                self.report.records += 1;
                (self.visit)(&keys[one.instrument], &one.event.build(id));
            }
            None => self.report.left_out += 1,
        }
    }

    fn resolve(&mut self, keys: &[InstrumentKey]) -> Vec<Option<InstrumentId>> {
        keys.iter().map(&mut self.ids).collect()
    }
}

/// One imported segment being merged with the others.
struct Cursor {
    keys: Vec<InstrumentKey>,
    known: Vec<Option<InstrumentId>>,
    events: Vec<Timed>,
    at: usize,
}

impl Store {
    pub(crate) fn expect(
        &self,
        source: &str,
        holds: (Origin, Content),
        wanted: Content,
    ) -> Result<(), DataError> {
        if holds.1 == wanted {
            return Ok(());
        }
        Err(DataError::SourceMismatch {
            source_name: source.into(),
            holds: holds.1.to_string(),
            wanted: wanted.to_string(),
        })
    }

    /// Hand every event of `source` in `window` to `visit`.
    ///
    /// A captured source comes back in the order it was written; an imported one is merged across
    /// its segments by event time, a whole batch at a time. `ids` names each instrument for the
    /// caller, or leaves it out; apart from that id the events are equal to those stored. Every
    /// segment is checked before the first event is handed over.
    pub fn replay_events(
        &self,
        source: &str,
        window: &Window,
        ids: impl FnMut(&InstrumentKey) -> Option<InstrumentId>,
        visit: impl FnMut(&InstrumentKey, &MdEvent),
    ) -> Result<ReplayReport, DataError> {
        let (holds, segments) = self.verify(source)?;
        self.expect(source, holds, Content::Events)?;
        let mut delivery = Delivery {
            window,
            ids,
            visit,
            report: ReplayReport {
                unfinished: unfinished(&segments),
                ..ReplayReport::default()
            },
        };
        match holds.0 {
            Origin::Capture => {
                let mut clock = 0;
                for segment in &segments {
                    let scanned = self.read_verified(source, segment)?;
                    let known = delivery.resolve(&scanned.instruments);
                    for one in timed(&scanned, &mut clock) {
                        delivery.give(&scanned.instruments, &known, &one);
                    }
                }
            }
            Origin::Import => {
                let mut cursors = Vec::new();
                for segment in &segments {
                    let scanned = self.read_verified(source, segment)?;
                    let events = timed(&scanned, &mut 0);
                    cursors.push(Cursor {
                        known: delivery.resolve(&scanned.instruments),
                        keys: scanned.instruments,
                        events,
                        at: 0,
                    });
                }
                // The earliest batch at the head of any segment; of equals, the earlier segment.
                while let Some(cursor) = cursors
                    .iter_mut()
                    .filter(|cursor| cursor.at < cursor.events.len())
                    .min_by_key(|cursor| cursor.events[cursor.at].time_ns)
                {
                    while let Some(one) = cursor.events.get(cursor.at).copied() {
                        cursor.at += 1;
                        delivery.give(&cursor.keys, &cursor.known, &one);
                        if one.event.end_of_batch {
                            break;
                        }
                    }
                }
            }
        }
        Ok(delivery.report)
    }
}
