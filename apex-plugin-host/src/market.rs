//! Turning what a plugin returns into the engine's types, or refusing it.

use crate::bindings::exports::apex::plugin::market_data as contract;
use apex_md::{EventKind, MdEvent, Side};
use apex_model::{Px, Qty, DECIMALS};
use apex_refdata::InstrumentId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// Start of the bar, in milliseconds since the Unix epoch.
    pub time_ms: i64,
    pub open: Px,
    pub high: Px,
    pub low: Px,
    pub close: Px,
    pub volume: Option<Qty>,
}

/// In units of 10^-12. Any `i64` mantissa with a scale in range fits.
fn raw(value: contract::Decimal) -> Result<i128, String> {
    let places = DECIMALS
        .checked_sub(u32::from(value.scale))
        .ok_or("a number has more than 12 decimal places")?;
    Ok(i128::from(value.mantissa) * 10i128.pow(places))
}

fn price(value: contract::Decimal) -> Result<Px, String> {
    raw(value).map(Px::from_raw)
}

fn quantity(value: contract::Decimal) -> Result<Qty, String> {
    match raw(value)? {
        negative if negative < 0 => Err("a quantity is negative".into()),
        value => Ok(Qty::from_raw(value)),
    }
}

fn kind(kind: contract::EventKind) -> EventKind {
    use contract::EventKind as From;
    match kind {
        From::Trade => EventKind::Trade,
        From::BestBid => EventKind::BestBid,
        From::BestAsk => EventKind::BestAsk,
        From::LastPrice => EventKind::LastPrice,
        From::DayVolume => EventKind::DayVolume,
        From::DayOpen => EventKind::DayOpen,
        From::ChangePct => EventKind::ChangePct,
        From::BookDelta => EventKind::BookDelta,
        From::BookReset => EventKind::BookReset,
        From::SnapshotBegin => EventKind::SnapshotBegin,
        From::SnapshotLevel => EventKind::SnapshotLevel,
        From::SnapshotEnd => EventKind::SnapshotEnd,
    }
}

fn within<T>(items: &[T], most: u32) -> Result<(), String> {
    if items.len() > most as usize {
        return Err(format!("{} items, where {most} are allowed", items.len()));
    }
    Ok(())
}

/// All of the events, or none. Only subscribed instruments, and the receive time is the host's.
pub(crate) fn events(
    list: Vec<contract::Event>,
    subscribed: &BTreeMap<u32, String>,
    most: u32,
    received_ns: u64,
) -> Result<Vec<MdEvent>, String> {
    within(&list, most)?;
    list.into_iter()
        .map(|event| {
            if !subscribed.contains_key(&event.instrument) {
                return Err(format!(
                    "an event for instrument {}, which is not subscribed",
                    event.instrument
                ));
            }
            let side = match event.side {
                contract::Side::Unknown => Side::Unknown,
                contract::Side::Bid => Side::Bid,
                contract::Side::Ask => Side::Ask,
            };
            let mut out = MdEvent::new(
                kind(event.kind),
                InstrumentId(event.instrument),
                event.sequence,
            )
            .with_side(side)
            .with_recv_ts(received_ns);
            if let Some(value) = event.price {
                out = out.with_price(price(value)?);
            }
            if let Some(value) = event.quantity {
                out = out.with_qty(quantity(value)?);
            }
            if let Some(ns) = event.exchange_ts_ns {
                out = out.with_exchange_ts(ns);
            }
            if event.more_follows {
                out = out.more_follows();
            }
            Ok(out)
        })
        .collect()
}

/// All of the bars, or none: each consistent, in rising order of time.
pub(crate) fn bars(list: Vec<contract::Bar>, most: u32) -> Result<Vec<Bar>, String> {
    within(&list, most)?;
    let bars = list
        .into_iter()
        .map(|bar| {
            let out = Bar {
                time_ms: bar.time_ms,
                open: price(bar.open)?,
                high: price(bar.high)?,
                low: price(bar.low)?,
                close: price(bar.close)?,
                volume: bar.volume.map(quantity).transpose()?,
            };
            let range = out.low..=out.high;
            if !range.contains(&out.open) || !range.contains(&out.close) {
                return Err("a bar opens or closes outside its range".to_owned());
            }
            Ok(out)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if bars
        .windows(2)
        .any(|pair| pair[0].time_ms >= pair[1].time_ms)
    {
        return Err("the bars are not in order of time".into());
    }
    Ok(bars)
}
