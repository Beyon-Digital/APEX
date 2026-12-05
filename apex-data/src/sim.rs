//! Stored data as the simulator's events. Instruments are matched by key; the simulator's own
//! rules then apply, and nothing is reordered or filled in to satisfy them.

use crate::{Adjustment, BarSize, Content, DataError, Store, StoredBar, Time, Unfinished, Window};
use apex_md::{EventKind, Level, MdEvent, Side as Depth};
use apex_refdata::{InstrumentId, InstrumentKey};
use apex_sim::{Event, FillModel, InstrumentSpec, Quote, Side};

/// Which time of a stored event the simulator is to go by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimTime {
    /// When this machine received it: what could have been known, for captured data. Data that
    /// was imported has none.
    Received,
    /// The venue's time, failing that the time of receipt.
    Exchange,
}

#[derive(Debug, Clone)]
pub struct SimQuery {
    pub window: Window,
    /// For events; a bar is always known when it closes.
    pub time: SimTime,
    /// Needed only if an instrument has bars of more than one size.
    pub size: Option<BarSize>,
    /// Corporate actions to apply as the data is read. Without it the simulator gets the data as
    /// stored.
    pub adjustment: Option<Adjustment>,
}

impl SimQuery {
    pub fn new(time: SimTime) -> Self {
        Self {
            window: Window::all(),
            time,
            size: None,
            adjustment: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SimFeed {
    /// With each instrument numbered as in the specifications given.
    pub events: Vec<Event>,
    /// Events of kinds the instrument's fill model has no use for.
    pub left_out_events: u64,
    /// Best prices that came without a size, so that side of the quote was left empty.
    pub unsized_quotes: u64,
    pub warnings: Vec<String>,
    pub unfinished: Option<Unfinished>,
}

fn invalid<T>(reason: impl Into<String>) -> Result<T, DataError> {
    Err(DataError::Invalid(reason.into()))
}

fn sim_bar(instrument: usize, row: StoredBar) -> Result<Event, DataError> {
    let bar = row.bar;
    let Some(volume) = bar.volume else {
        return invalid(format!(
            "the bar of {} at {} has no volume, and the simulator needs one",
            row.instrument, bar.open_time
        ));
    };
    Ok(Event::bar(
        instrument,
        apex_sim::Bar {
            open_time: bar.open_time,
            close_time: bar.close_time,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume,
        },
    ))
}

fn time_of(event: &MdEvent, basis: SimTime) -> Result<Time, DataError> {
    let ns = match basis {
        SimTime::Received => match event.recv_ts_ns() {
            0 => return invalid("an event has no receive time: use the exchange time"),
            ns => ns,
        },
        SimTime::Exchange => match event.exchange_ts_ns().unwrap_or(event.recv_ts_ns()) {
            0 => return invalid("an event has no time at all"),
            ns => ns,
        },
    };
    Ok(crate::record::from_ns(ns))
}

/// The best prices of one instrument as the tick model sees them.
#[derive(Debug, Clone, Copy, Default)]
struct Top {
    quote: Quote,
    moved: bool,
}

#[derive(Default)]
struct Translator {
    tops: Vec<Top>,
    feed: SimFeed,
}

impl Translator {
    fn book_model(
        &mut self,
        instrument: usize,
        event: &MdEvent,
        basis: SimTime,
    ) -> Result<(), DataError> {
        match event.kind() {
            EventKind::Trade
            | EventKind::BookDelta
            | EventKind::BookReset
            | EventKind::SnapshotBegin
            | EventKind::SnapshotLevel
            | EventKind::SnapshotEnd => {
                let mut one = Event::book(instrument, *event);
                one.time = time_of(event, basis)?;
                self.feed.events.push(one);
            }
            _ => self.feed.left_out_events += 1,
        }
        Ok(())
    }

    fn tick_model(
        &mut self,
        instrument: usize,
        event: &MdEvent,
        basis: SimTime,
    ) -> Result<(), DataError> {
        let top = &mut self.tops[instrument];
        match event.kind() {
            EventKind::BestBid | EventKind::BestAsk => {
                let level = match (event.price(), event.qty()) {
                    (Some(price), Some(qty)) => Some(Level { price, qty }),
                    (Some(_), None) => {
                        self.feed.unsized_quotes += 1;
                        None
                    }
                    (None, _) => None,
                };
                let side = if event.kind() == EventKind::BestBid {
                    &mut top.quote.bid
                } else {
                    &mut top.quote.ask
                };
                top.moved |= *side != level;
                *side = level;
            }
            EventKind::BookReset => {
                top.moved |= top.quote != Quote::default();
                top.quote = Quote::default();
            }
            EventKind::Trade => match (event.price(), event.qty()) {
                (Some(price), Some(qty)) => {
                    let aggressor = match event.side() {
                        Depth::Bid => Some(Side::Buy),
                        Depth::Ask => Some(Side::Sell),
                        Depth::Unknown => None,
                    };
                    let time = time_of(event, basis)?;
                    self.feed
                        .events
                        .push(Event::trade(instrument, time, price, qty, aggressor));
                }
                _ => self.feed.left_out_events += 1,
            },
            _ => self.feed.left_out_events += 1,
        }
        if event.is_end_of_batch() && std::mem::take(&mut top.moved) {
            let time = time_of(event, basis)?;
            self.feed
                .events
                .push(Event::quote(instrument, time, top.quote));
        }
        Ok(())
    }
}

impl Store {
    /// The events of a simulation of `instruments` over `source`.
    pub fn sim_feed(
        &self,
        source: &str,
        instruments: &[InstrumentSpec],
        query: &SimQuery,
    ) -> Result<SimFeed, DataError> {
        let (holds, _) = self.verify(source)?;
        for spec in instruments {
            let next_bar = matches!(spec.fill, FillModel::NextBar(_));
            if next_bar != (holds.1 == Content::Bars) {
                return invalid(format!(
                    "{}: its fill model cannot be fed from {}, which holds {}",
                    spec.key, source, holds.1
                ));
            }
        }
        let place = |key: &InstrumentKey| instruments.iter().position(|spec| spec.key == *key);
        let mut translator = Translator {
            tops: vec![Top::default(); instruments.len()],
            feed: SimFeed::default(),
        };
        let mut seen = vec![false; instruments.len()];
        if holds.1 == Content::Bars {
            let mut sizes: Vec<Option<BarSize>> = vec![None; instruments.len()];
            let mut rows = self.read_bars(source, None, query.size, &query.window)?;
            if let Some(adjustment) = &query.adjustment {
                adjustment.bars(&mut rows)?;
            }
            for row in rows {
                let Some(at) = place(&row.instrument) else {
                    continue;
                };
                if *sizes[at].get_or_insert(row.size) != row.size {
                    return invalid(format!(
                        "{} has bars of more than one size: say which",
                        row.instrument
                    ));
                }
                seen[at] = true;
                translator.feed.events.push(sim_bar(at, row)?);
            }
        } else {
            let mut failed = None;
            let report = self.replay_events(
                source,
                &query.window,
                |key| place(key).map(|at| InstrumentId(at as u32)),
                |key, event| {
                    if failed.is_some() {
                        return;
                    }
                    let at = event.instrument().index();
                    seen[at] = true;
                    let adjusted = match &query.adjustment {
                        Some(adjustment) => adjustment.event(key, event),
                        None => Ok(*event),
                    };
                    let done = adjusted.and_then(|event| match instruments[at].fill {
                        FillModel::QueuePosition => translator.book_model(at, &event, query.time),
                        _ => translator.tick_model(at, &event, query.time),
                    });
                    failed = done.err();
                },
            )?;
            if let Some(error) = failed {
                return Err(error);
            }
            translator.feed.unfinished = report.unfinished;
        }
        let mut feed = translator.feed;
        for (spec, _) in instruments.iter().zip(seen).filter(|(_, seen)| !seen) {
            feed.warnings
                .push(format!("{source} holds nothing for {} here", spec.key));
        }
        Ok(feed)
    }
}
