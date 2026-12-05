//! Corporate actions, applied backwards to data as it is read. Stored data is never changed.

use crate::import::sha256;
use crate::{DataError, StoredBar, Time};
use apex_md::{EventKind, MdEvent};
use apex_model::{Notional, Px, Qty, Rounding};
use apex_refdata::InstrumentKey;
use chrono::{DateTime, Utc};
use std::path::Path;

const COLUMNS: [&str; 7] = [
    "instrument",
    "ex_from",
    "kind",
    "new",
    "old",
    "amount",
    "reference_close",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// `new` shares for `old`; a 1:1 bonus issue is 2 for 1.
    Split { new: Qty, old: Qty },
    /// Cash per share, and the close before the ex date it is measured against.
    Dividend { amount: Px, reference_close: Px },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateAction {
    pub instrument: InstrumentKey,
    /// Data before this instant is adjusted.
    pub ex_from: Time,
    pub kind: ActionKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorporateActions {
    /// Oldest first.
    actions: Vec<CorporateAction>,
    sha256: String,
}

/// `value * numerator / denominator` with one rounding, half to even.
fn scale(value: i128, numerator: i128, denominator: i128) -> Result<i128, DataError> {
    Notional::from_raw(value)
        .checked_pro_rata(
            Qty::from_raw(numerator),
            Qty::from_raw(denominator),
            Rounding::HalfEven,
        )
        .map(Notional::raw)
        .ok_or_else(|| DataError::Invalid("an adjusted value is out of range".into()))
}

fn parse_row(fields: [&str; 7]) -> Result<CorporateAction, String> {
    let [instrument, ex_from, kind, new, old, amount, reference] = fields;
    let instrument: InstrumentKey = instrument
        .parse()
        .map_err(|e| format!("'{instrument}' is not an instrument key: {e}"))?;
    let ex_from = DateTime::parse_from_rfc3339(ex_from)
        .map_err(|e| format!("ex_from '{ex_from}' is not an instant with its offset: {e}"))?
        .with_timezone(&Utc);
    let empty = |values: &[(&str, &str)]| match values.iter().find(|(_, text)| !text.is_empty()) {
        Some((name, _)) => Err(format!("{name} must be empty for a {kind}")),
        None => Ok(()),
    };
    fn positive<T: std::str::FromStr<Err = apex_model::ParseFixedError> + Copy>(
        name: &str,
        text: &str,
        test: fn(T) -> bool,
    ) -> Result<T, String> {
        let value: T = text.parse().map_err(|e| format!("{name} '{text}': {e}"))?;
        test(value)
            .then_some(value)
            .ok_or_else(|| format!("{name} must be positive"))
    }
    let kind = match kind {
        "split" => {
            empty(&[("amount", amount), ("reference_close", reference)])?;
            ActionKind::Split {
                new: positive("new", new, Qty::is_positive)?,
                old: positive("old", old, Qty::is_positive)?,
            }
        }
        "dividend" => {
            empty(&[("new", new), ("old", old)])?;
            let amount = positive("amount", amount, Px::is_positive)?;
            let reference_close = positive("reference_close", reference, Px::is_positive)?;
            if amount >= reference_close {
                return Err("a dividend is less than the reference close".into());
            }
            ActionKind::Dividend {
                amount,
                reference_close,
            }
        }
        other => return Err(format!("'{other}' is not a kind: split or dividend")),
    };
    Ok(CorporateAction {
        instrument,
        ex_from,
        kind,
    })
}

impl CorporateActions {
    /// Read a CSV file with the columns `instrument, ex_from, kind, new, old, amount,
    /// reference_close`. Any fault refuses the whole file.
    pub fn read(path: &Path) -> Result<CorporateActions, DataError> {
        let bytes = std::fs::read(path)?;
        let text = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&bytes);
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(text);
        let refuse = |reason: String| DataError::Invalid(format!("{}: {reason}", path.display()));
        let header = reader.headers().map_err(|e| refuse(e.to_string()))?.clone();
        let places: Vec<usize> = COLUMNS
            .iter()
            .filter_map(|name| header.iter().position(|h| h == *name))
            .collect();
        if header.len() != COLUMNS.len() || places.len() != COLUMNS.len() {
            return Err(refuse(format!(
                "the columns must be exactly {}",
                COLUMNS.join(",")
            )));
        }
        let mut actions: Vec<CorporateAction> = Vec::new();
        for record in reader.records() {
            let record = record.map_err(|e| refuse(e.to_string()))?;
            let line = record.position().map_or(0, csv::Position::line);
            let fields = std::array::from_fn(|i| record.get(places[i]).unwrap_or_default());
            let action = parse_row(fields).map_err(|e| refuse(format!("line {line}: {e}")))?;
            let same = |other: &CorporateAction| {
                other.instrument == action.instrument
                    && other.ex_from == action.ex_from
                    && std::mem::discriminant(&other.kind) == std::mem::discriminant(&action.kind)
            };
            if actions.iter().any(same) {
                return Err(refuse(format!("line {line}: this action is given twice")));
            }
            actions.push(action);
        }
        actions.sort_by_key(|action| action.ex_from);
        Ok(CorporateActions {
            actions,
            sha256: sha256(&bytes),
        })
    }

    pub fn actions(&self) -> &[CorporateAction] {
        &self.actions
    }
}

/// Actions as they are to be applied.
#[derive(Debug, Clone)]
pub struct Adjustment {
    actions: CorporateActions,
    known_at: Option<Time>,
}

/// The factors one action puts on prices and quantities.
struct Factor {
    price: (i128, i128),
    qty: Option<(i128, i128)>,
}

impl Adjustment {
    /// `known_at` leaves out actions after that instant, so that a study need not know them.
    pub fn new(actions: CorporateActions, known_at: Option<Time>) -> Self {
        Self { actions, known_at }
    }

    /// A line saying what was applied, for files that carry adjusted data.
    pub fn describe(&self) -> String {
        match self.known_at {
            Some(at) => format!(
                "corporate actions {} as known at {}",
                self.actions.sha256,
                at.to_rfc3339()
            ),
            None => format!("corporate actions {}", self.actions.sha256),
        }
    }

    /// What applies to data of `key` at `time`, oldest first.
    fn factors<'a>(
        &'a self,
        key: &'a InstrumentKey,
        time: Time,
    ) -> impl Iterator<Item = Factor> + 'a {
        self.actions
            .actions
            .iter()
            .filter(move |action| {
                action.instrument == *key
                    && time < action.ex_from
                    && self.known_at.is_none_or(|known| action.ex_from <= known)
            })
            .map(|action| match action.kind {
                ActionKind::Split { new, old } => Factor {
                    price: (old.raw(), new.raw()),
                    qty: Some((new.raw(), old.raw())),
                },
                ActionKind::Dividend {
                    amount,
                    reference_close,
                } => Factor {
                    price: (reference_close.raw() - amount.raw(), reference_close.raw()),
                    qty: None,
                },
            })
    }

    /// Adjust bars in place, each by the actions after it opened.
    pub fn bars(&self, bars: &mut [StoredBar]) -> Result<(), DataError> {
        for row in bars {
            let bar = &mut row.bar;
            for factor in self.factors(&row.instrument, bar.open_time) {
                let (numerator, denominator) = factor.price;
                for price in [&mut bar.open, &mut bar.high, &mut bar.low, &mut bar.close] {
                    *price = Px::from_raw(scale(price.raw(), numerator, denominator)?);
                }
                if let (Some((numerator, denominator)), Some(volume)) = (factor.qty, bar.volume) {
                    bar.volume = Some(Qty::from_raw(scale(volume.raw(), numerator, denominator)?));
                }
            }
        }
        Ok(())
    }

    /// An event of `key` with its prices and quantities adjusted.
    pub fn event(&self, key: &InstrumentKey, event: &MdEvent) -> Result<MdEvent, DataError> {
        let (price, qty) = match event.kind() {
            EventKind::Trade
            | EventKind::BestBid
            | EventKind::BestAsk
            | EventKind::LastPrice
            | EventKind::DayVolume
            | EventKind::DayOpen
            | EventKind::BookDelta
            | EventKind::SnapshotLevel => (event.price(), event.qty()),
            // A percentage, a count of levels and markers.
            EventKind::ChangePct
            | EventKind::BookReset
            | EventKind::SnapshotBegin
            | EventKind::SnapshotEnd => return Ok(*event),
        };
        if !self.actions.actions.iter().any(|a| a.instrument == *key) {
            return Ok(*event);
        }
        let ns = event.exchange_ts_ns().unwrap_or(event.recv_ts_ns());
        if ns == 0 {
            return Err(DataError::Invalid(format!(
                "an event of {key} has no time, so there is no telling whether to adjust it"
            )));
        }
        let (mut price, mut qty) = (price, qty);
        for factor in self.factors(key, crate::record::from_ns(ns)) {
            if let Some(value) = price {
                price = Some(Px::from_raw(scale(
                    value.raw(),
                    factor.price.0,
                    factor.price.1,
                )?));
            }
            if let (Some((numerator, denominator)), Some(value)) = (factor.qty, qty) {
                qty = Some(Qty::from_raw(scale(value.raw(), numerator, denominator)?));
            }
        }
        let mut adjusted = *event;
        if let Some(price) = price {
            adjusted = adjusted.with_price(price);
        }
        if let Some(qty) = qty {
            adjusted = adjusted.with_qty(qty);
        }
        Ok(adjusted)
    }
}
