//! What a run refuses to start with, and the record of what it started with.

use super::{SimConfig, SimError};
use crate::data::digest;
use crate::{BarInterval, Data, Event, FillModel, InstrumentSpec, MarginCharge, Slippage, Time};
use apex_model::Px;
use apex_refdata::InstrumentKind;
use chrono::TimeDelta;
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn config_error<T>(reason: impl Into<String>) -> Result<T, SimError> {
    Err(SimError::Config(reason.into()))
}

fn instrument(config: &SimConfig, spec: &InstrumentSpec) -> Result<(), String> {
    if spec.currency != config.currency {
        return Err(format!(
            "it is in {}, the account in {}",
            spec.currency, config.currency
        ));
    }
    if !spec.multiplier.is_positive()
        || spec.tick_size.is_some_and(|tick| !tick.is_positive())
        || spec.lot_size.is_some_and(|lot| !lot.is_positive())
    {
        return Err("multiplier, tick and lot must be positive".into());
    }
    for charge in [spec.margin.long, spec.margin.short] {
        let sound = match charge {
            MarginCharge::Notional {
                initial,
                maintenance,
            } => !maintenance.is_negative() && maintenance <= initial,
            MarginCharge::PerContract {
                initial,
                maintenance,
            } => !maintenance.is_negative() && maintenance <= initial,
        };
        if !sound {
            return Err("maintenance margin is between nothing and the initial margin".into());
        }
    }
    match spec.fill.slippage() {
        Slippage::Ticks(_) if spec.tick_size.is_none() => {
            return Err("slippage in ticks needs a tick size".into())
        }
        Slippage::Rate(rate) if rate.is_negative() => {
            return Err("slippage cannot be in the order's favour".into())
        }
        _ => {}
    }
    if let FillModel::NextBar(model) = spec.fill {
        let one = Px::from_int(1);
        if model
            .max_volume_share
            .is_some_and(|share| !share.is_positive() || share > one)
        {
            return Err("a share of volume is more than nothing and at most all".into());
        }
    }
    let mut versions = config
        .fees
        .schedules()
        .filter(|s| s.id == spec.fees)
        .peekable();
    if versions.peek().is_none() {
        return Err(format!("no fee schedule '{}'", spec.fees));
    }
    if let Some(other) = versions.find(|s| s.currency != config.currency) {
        return Err(format!("fees '{}' are in {}", spec.fees, other.currency));
    }
    Ok(())
}

fn setup(config: &SimConfig) -> Result<(), SimError> {
    if config.instruments.is_empty() {
        return config_error("there are no instruments");
    }
    let mut names = BTreeSet::new();
    for spec in &config.instruments {
        let name = spec.name();
        if let Err(reason) = instrument(config, spec) {
            return config_error(format!("{name}: {reason}"));
        }
        if !names.insert(name) {
            return config_error(format!("{} appears twice", spec.name()));
        }
    }
    if !config.initial_cash.is_positive() {
        return config_error("the initial cash must be positive");
    }
    if config.strategy_name.is_empty() || config.strategy_name.len() > 256 {
        return config_error("the strategy needs a name of at most 256 bytes");
    }
    if !config.latency.is_valid() {
        return config_error("latencies are between nothing and a day");
    }
    config
        .calendar
        .check(config.interval)
        .map_err(|e| SimError::Config(e.to_string()))
}

/// The longest bar a return interval can be made from.
fn longest_bar(interval: BarInterval) -> TimeDelta {
    match interval {
        BarInterval::Intraday(length) => length,
        BarInterval::Days(n) => TimeDelta::days(n.into()),
        BarInterval::Weeks(n) => TimeDelta::weeks(n.into()),
        BarInterval::Months(n) => TimeDelta::days(31 * i64::from(n)),
    }
}

/// What is wrong with one event on its own.
fn event(config: &SimConfig, spec: &InstrumentSpec, event: &Event) -> Result<(), &'static str> {
    match (&event.data, spec.fill) {
        (Data::Bar(bar), FillModel::NextBar(_)) => {
            if bar.close_time != event.time || bar.open_time >= bar.close_time {
                return Err("a bar closes after it opens and is known when it closes");
            }
            let top = bar.open.max(bar.close);
            let bottom = bar.open.min(bar.close);
            if !bar.low.is_positive()
                || bar.low > bottom
                || bar.high < top
                || bar.volume.is_negative()
            {
                return Err("a bar's prices are positive, between its low and high");
            }
            if bar.close_time - bar.open_time > longest_bar(config.interval) {
                return Err("the return interval is shorter than the bar");
            }
        }
        (Data::Trade { price, qty, .. }, FillModel::Tick(_)) => {
            if !price.is_positive() || !qty.is_positive() {
                return Err("a trade has a positive price and size");
            }
        }
        (Data::Quote(quote), FillModel::Tick(_)) => {
            let bad = [quote.bid, quote.ask]
                .iter()
                .flatten()
                .any(|level| !level.price.is_positive() || level.qty.is_negative());
            if bad {
                return Err("a quote has positive prices and no negative size");
            }
        }
        (Data::Book(update), FillModel::QueuePosition) => {
            let priced = update.price().is_none_or(|price| price.is_positive());
            let sized = update.qty().is_none_or(|qty| !qty.is_negative());
            if !priced || !sized {
                return Err("a book event has positive prices and no negative size");
            }
        }
        (Data::Funding { .. }, _) => {
            if spec.key.kind() != InstrumentKind::Perpetual {
                return Err("only a perpetual pays funding");
            }
        }
        _ => return Err("this data does not suit the instrument's fill model"),
    }
    Ok(())
}

/// Check everything and put the events in the order they will be run.
pub(super) fn run<'a>(config: &SimConfig, data: &'a [Event]) -> Result<Vec<&'a Event>, SimError> {
    setup(config)?;
    let count = config.instruments.len();
    // Funding keeps its own order: it can fall inside a bar.
    let mut last_market: Vec<Option<Time>> = vec![None; count];
    let mut last_funding: Vec<Option<Time>> = vec![None; count];
    for (index, one) in data.iter().enumerate() {
        let refuse = |reason: &str| {
            Err(SimError::Data {
                index,
                reason: reason.into(),
            })
        };
        let Some(spec) = config.instruments.get(one.instrument) else {
            return refuse("no such instrument");
        };
        if let Err(reason) = event(config, spec, one) {
            return refuse(reason);
        }
        let begins = one.begins();
        let first = last_market[one.instrument].is_none() && last_funding[one.instrument].is_none();
        let last = match one.data {
            Data::Funding { .. } => &mut last_funding[one.instrument],
            _ => &mut last_market[one.instrument],
        };
        if last.is_some_and(|last| begins < last) {
            return refuse("an instrument's events are in time order and its bars do not overlap");
        }
        *last = Some(one.time);
        let day = config.calendar.date_of(begins);
        if spec.key.expiry().is_some_and(|expiry| day > expiry) {
            return refuse("the contract had expired");
        }
        if first && config.fees.in_force(&spec.fees, day).is_none() {
            return config_error(format!(
                "no version of '{}' fees was in force on {day}",
                spec.fees
            ));
        }
    }
    let mut ordered: Vec<&Event> = data.iter().collect();
    // Stable: events of one instrument at one time keep the order they were given in.
    ordered.sort_by_key(|event| (event.time, event.instrument));
    Ok(ordered)
}

/// The first record of a run: everything but the strategy's code.
pub(super) fn header(config: &SimConfig, data: &[&Event]) -> Result<Value, SimError> {
    let used: BTreeSet<&str> = config.instruments.iter().map(|i| i.fees.as_str()).collect();
    let fees: Vec<_> = config
        .fees
        .schedules()
        .filter(|s| used.contains(s.id.as_str()))
        .collect();
    let value =
        |r: Result<Value, serde_json::Error>| r.map_err(|e| SimError::Config(e.to_string()));
    Ok(json!({
        "simulator": env!("CARGO_PKG_VERSION"),
        "strategy": config.strategy_name,
        "seed": config.seed,
        "currency": config.currency,
        "initial_cash": config.initial_cash,
        "instruments": value(serde_json::to_value(&config.instruments))?,
        "calendar": value(serde_json::to_value(&config.calendar))?,
        "interval": value(serde_json::to_value(config.interval))?,
        "limits": value(serde_json::to_value(&config.limits))?,
        "latency": value(serde_json::to_value(config.latency))?,
        "trade_from": value(serde_json::to_value(config.trade_from))?,
        "fees": value(serde_json::to_value(fees))?,
        "events": data.len(),
        "data_sha256": digest(data.iter().copied()),
    }))
}
