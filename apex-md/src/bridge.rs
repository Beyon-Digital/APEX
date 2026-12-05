//! To and from today's `Tick`, so that its consumers keep working until they move to events.
//!
//! `Tick` holds `f64` and has no way to say a bid or ask is unknown; the events do. The way back
//! therefore loses something: an unknown bid or ask repeats the last price, as the Binance and
//! Kite adapters do today, and fractional volume is cut off.

use crate::event::{EventKind, MdEvent};
use apex_core::domain::models::{Symbol, Tick};
use apex_model::{Px, Qty, SCALE};
use apex_refdata::InstrumentId;
use chrono::DateTime;
use std::collections::HashMap;
use std::fmt::{self, Write};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BridgeError {
    #[error("the tick has no positive bid, ask or last price")]
    NoPrice,
    #[error("the tick's time cannot be held as nanoseconds after 1970")]
    Time,
}

/// Longer than any number [`px_from_f64`] formats.
const TEXT: usize = 48;
const FRACTION: usize = 12;

struct StackText {
    bytes: [u8; TEXT],
    len: usize,
}

impl Write for StackText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len + text.len();
        let room = self.bytes.get_mut(self.len..end).ok_or(fmt::Error)?;
        room.copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// The fixed-point value of the shortest decimal that names `value`, so that a price parsed from
/// `2500.05` is exactly 2500.05 again. Digits past the twelfth place are rounded, a half away
/// from zero. `None` for a value that is not finite or is 10^20 or more.
pub fn px_from_f64(value: f64) -> Option<Px> {
    if !value.is_finite() || value.abs() >= 1e20 {
        return None;
    }
    if value.abs() < 5e-13 {
        return Some(Px::ZERO);
    }
    let mut text = StackText {
        bytes: [0; TEXT],
        len: 0,
    };
    write!(text, "{value}").ok()?;
    let text = std::str::from_utf8(&text.bytes[..text.len]).ok()?;
    let cut = match text.find('.') {
        Some(point) => text.len().min(point + 1 + FRACTION),
        None => text.len(),
    };
    let price: Px = text[..cut].parse().ok()?;
    match text.as_bytes().get(cut) {
        Some(next) if *next >= b'5' => {
            let unit = if value < 0.0 { -1 } else { 1 };
            price.checked_add(Px::from_raw(unit))
        }
        _ => Some(price),
    }
}

/// The nearest `f64`.
pub fn px_to_f64(price: Px) -> f64 {
    price
        .to_string()
        .parse()
        .expect("a fixed-point number prints as a decimal")
}

/// A price `Tick` really has: its adapters write zero or nonsense where they have none.
fn stated(value: f64) -> Option<Px> {
    (value > 0.0)
        .then(|| px_from_f64(value))
        .flatten()
        .filter(|price| price.is_positive())
}

#[derive(Debug, Default)]
pub struct TickEncoder {
    seq: u64,
}

impl TickEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// One batch of six events: bid, ask, last, day volume, day open and change. What the tick
    /// does not have is sent without a price, which clears any earlier value.
    pub fn encode(
        &mut self,
        tick: &Tick,
        instrument: InstrumentId,
        recv_ts_ns: u64,
    ) -> Result<[MdEvent; 6], BridgeError> {
        let exchange_ts = tick
            .time
            .timestamp_nanos_opt()
            .and_then(|ns| u64::try_from(ns).ok())
            .filter(|ns| *ns > 0)
            .ok_or(BridgeError::Time)?;
        let (bid, ask, last) = (stated(tick.bid), stated(tick.ask), stated(tick.last));
        if bid.is_none() && ask.is_none() && last.is_none() {
            return Err(BridgeError::NoPrice);
        }
        let mut event = |kind, price: Option<Px>| {
            self.seq += 1;
            let event = MdEvent::new(kind, instrument, self.seq)
                .with_exchange_ts(exchange_ts)
                .with_recv_ts(recv_ts_ns);
            price.map_or(event, |price| event.with_price(price))
        };
        // `u64::MAX` units of 10^-12 is far inside `i128`.
        let volume = Qty::from_raw(i128::from(tick.volume) * SCALE);
        Ok([
            event(EventKind::BestBid, bid).more_follows(),
            event(EventKind::BestAsk, ask).more_follows(),
            event(EventKind::LastPrice, last).more_follows(),
            event(EventKind::DayVolume, None)
                .with_qty(volume)
                .more_follows(),
            event(EventKind::DayOpen, tick.open.and_then(stated)).more_follows(),
            event(EventKind::ChangePct, tick.change_pct.and_then(px_from_f64)),
        ])
    }
}

#[derive(Debug)]
struct Slot {
    symbol: Symbol,
    source: String,
    bid: Option<f64>,
    ask: Option<f64>,
    last: Option<f64>,
    volume: u64,
    open: Option<f64>,
    change_pct: Option<f64>,
    edited: bool,
}

/// Rebuilds `Tick`s from quote and trade events. Depth books are not turned into ticks.
#[derive(Debug, Default)]
pub struct TickAssembler {
    slots: HashMap<InstrumentId, Slot>,
}

impl TickAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Say what ticks for an instrument are called and which feed they come from. Registering
    /// again starts it afresh, as after a change of feed.
    pub fn register(&mut self, id: InstrumentId, symbol: Symbol, source: impl Into<String>) {
        self.slots.insert(
            id,
            Slot {
                symbol,
                source: source.into(),
                bid: None,
                ask: None,
                last: None,
                volume: 0,
                open: None,
                change_pct: None,
                edited: false,
            },
        );
    }

    /// A tick when `event` ends a batch that changed a registered instrument with a last price.
    pub fn apply(&mut self, event: &MdEvent) -> Option<Tick> {
        let slot = self.slots.get_mut(&event.instrument())?;
        let price = event.price().map(px_to_f64);
        let mut edited = true;
        match event.kind() {
            EventKind::BestBid => slot.bid = price,
            EventKind::BestAsk => slot.ask = price,
            EventKind::LastPrice => slot.last = price,
            EventKind::Trade => slot.last = price.or(slot.last),
            EventKind::DayVolume => {
                slot.volume = event.qty().map_or(0, |qty| {
                    u64::try_from((qty.raw() / SCALE).max(0)).unwrap_or(u64::MAX)
                })
            }
            EventKind::DayOpen => slot.open = price,
            EventKind::ChangePct => slot.change_pct = price,
            EventKind::BookDelta
            | EventKind::BookReset
            | EventKind::SnapshotBegin
            | EventKind::SnapshotLevel
            | EventKind::SnapshotEnd => edited = false,
        }
        slot.edited |= edited;
        if !event.is_end_of_batch() || !std::mem::take(&mut slot.edited) {
            return None;
        }
        let last = slot.last?;
        let time = event.exchange_ts_ns().unwrap_or(event.recv_ts_ns());
        Some(Tick {
            time: DateTime::from_timestamp_nanos(i64::try_from(time).ok()?),
            symbol: slot.symbol.clone(),
            bid: slot.bid.unwrap_or(last),
            ask: slot.ask.unwrap_or(last),
            last,
            volume: slot.volume,
            source: slot.source.clone(),
            open: slot.open,
            change_pct: slot.change_pct,
        })
    }
}
