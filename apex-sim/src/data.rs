//! What happened in the market, as the caller supplies it.

use crate::Time;
use apex_md::{Level, MdEvent};
use apex_model::{Px, Qty};
use apex_oms::Side;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

/// Prices over a stretch of time. It is known only once it has closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    pub open_time: Time,
    pub close_time: Time,
    pub open: Px,
    pub high: Px,
    pub low: Px,
    pub close: Px,
    /// In contracts.
    pub volume: Qty,
}

/// The best prices and the size shown at each, in contracts. A side may be empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quote {
    pub bid: Option<Level>,
    pub ask: Option<Level>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Bar(Bar),
    Trade {
        price: Px,
        qty: Qty,
        /// The side that crossed the spread, where the source says.
        aggressor: Option<Side>,
    },
    Quote(Quote),
    /// A depth update or print for the level 2 model.
    Book(MdEvent),
    /// A perpetual's funding: a positive rate is paid by longs.
    Funding {
        rate: Px,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Position in the configuration's instruments.
    pub instrument: usize,
    /// When it became known: for a bar, its close.
    pub time: Time,
    pub data: Data,
}

impl Event {
    pub fn bar(instrument: usize, bar: Bar) -> Self {
        Self {
            instrument,
            time: bar.close_time,
            data: Data::Bar(bar),
        }
    }

    pub fn trade(
        instrument: usize,
        time: Time,
        price: Px,
        qty: Qty,
        aggressor: Option<Side>,
    ) -> Self {
        Self {
            instrument,
            time,
            data: Data::Trade {
                price,
                qty,
                aggressor,
            },
        }
    }

    pub fn quote(instrument: usize, time: Time, quote: Quote) -> Self {
        Self {
            instrument,
            time,
            data: Data::Quote(quote),
        }
    }

    /// Timed by the venue's stamp, or failing that the receive stamp. The instrument number
    /// inside the event is not used.
    pub fn book(instrument: usize, event: MdEvent) -> Self {
        let ns = event.exchange_ts_ns().unwrap_or(event.recv_ts_ns());
        let time = DateTime::<Utc>::from_timestamp_nanos(i64::try_from(ns).unwrap_or(i64::MAX));
        Self {
            instrument,
            time,
            data: Data::Book(event),
        }
    }

    pub fn funding(instrument: usize, time: Time, rate: Px) -> Self {
        Self {
            instrument,
            time,
            data: Data::Funding { rate },
        }
    }

    /// When the venue first has anything to do with it.
    pub(crate) fn begins(&self) -> Time {
        match &self.data {
            Data::Bar(bar) => bar.open_time,
            _ => self.time,
        }
    }

    fn encode(&self) -> String {
        let at = |t: Time| format!("{}.{:09}", t.timestamp(), t.timestamp_subsec_nanos());
        let data = match &self.data {
            Data::Bar(b) => format!(
                "bar {} {} {} {} {} {} {}",
                at(b.open_time),
                at(b.close_time),
                b.open,
                b.high,
                b.low,
                b.close,
                b.volume
            ),
            Data::Trade {
                price,
                qty,
                aggressor,
            } => format!("trade {price} {qty} {aggressor:?}"),
            Data::Quote(quote) => format!("quote {:?} {:?}", quote.bid, quote.ask),
            Data::Book(e) => format!(
                "book {:?} {:?} {} {:?} {:?} {:?} {} {}",
                e.kind(),
                e.side(),
                e.seq(),
                e.price(),
                e.qty(),
                e.exchange_ts_ns(),
                e.recv_ts_ns(),
                e.is_end_of_batch()
            ),
            Data::Funding { rate } => format!("funding {rate}"),
        };
        format!("{} {} {data}\n", self.instrument, at(self.time))
    }
}

/// SHA-256 over every event, in the order given.
pub(crate) fn digest<'a>(events: impl Iterator<Item = &'a Event>) -> String {
    let mut hasher = Sha256::new();
    for event in events {
        hasher.update(event.encode().as_bytes());
    }
    hex::encode(hasher.finalize())
}
