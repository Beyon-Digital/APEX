//! Comparing the shadow's book with the app's positions. A difference is reported, never mended.

use super::book::{fixed, instrument};
use super::status::JournalBreakDto;
use super::AppBook;
use apex_model::{Notional, Qty};
use apex_oms::{Break, BrokerSnapshot, Oms, SnapshotPosition, ORDER_VENUES};
use std::collections::BTreeMap;

/// The app adds up `f64`s. Differences below 10^-8 units are not differences.
const DUST: Qty = Qty::from_raw(10_000);

/// A broker and an instrument.
type Key = (String, String);

/// What one comparison of one broker found.
struct Compared {
    snapshot: BrokerSnapshot,
    differences: Vec<JournalBreakDto>,
}

fn compare_broker(oms: &Oms, broker: &str, app: &AppBook, now: &str) -> Result<Compared, String> {
    let out_of_range = || format!("a position at {broker} is out of range");
    let mut held: BTreeMap<String, Qty> = BTreeMap::new();
    for position in app.positions.iter().filter(|p| p.broker_id == broker) {
        let quantity: Qty = fixed(position.quantity).ok_or_else(out_of_range)?;
        let total = held
            .entry(instrument(broker, &position.symbol, None))
            .or_default();
        *total = total.checked_add(quantity).ok_or_else(out_of_range)?;
    }
    for (name, position) in oms.positions(broker) {
        let app = held.entry(name).or_default();
        let apart = position
            .quantity
            .checked_sub(*app)
            .and_then(Qty::checked_abs)
            .ok_or_else(out_of_range)?;
        if apart < DUST {
            *app = position.quantity;
        }
    }
    held.retain(|name, quantity| {
        // Dust the book does not hold at all.
        let dust = quantity.checked_abs().is_some_and(|size| size < DUST);
        !dust || !oms.position(broker, name).quantity.is_zero()
    });
    let snapshot = BrokerSnapshot {
        positions: held
            .into_iter()
            .map(|(instrument, quantity)| SnapshotPosition {
                instrument,
                quantity,
            })
            .collect(),
        cash: None,
        open_orders: None,
    };
    let differences = oms
        .compare(broker, &snapshot, Notional::ZERO)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|found| match found {
            Break::Position {
                instrument,
                book,
                broker: app,
                orders_working,
            } => Some(JournalBreakDto {
                broker_id: broker.to_string(),
                instrument,
                book: book.to_string(),
                app: app.to_string(),
                orders_working,
                since: now.to_string(),
            }),
            _ => None,
        })
        .collect();
    Ok(Compared {
        snapshot,
        differences,
    })
}

/// What changed in one comparison, for one broker.
pub(super) struct Changes {
    pub broker: String,
    /// Newly confirmed, or confirmed again with other figures.
    pub appeared: Vec<JournalBreakDto>,
    pub cleared: Vec<JournalBreakDto>,
    /// The app's positions compared, for the record.
    pub snapshot: BrokerSnapshot,
}

fn same_figures(a: &JournalBreakDto, b: &JournalBreakDto) -> bool {
    a.book == b.book && a.app == b.app
}

/// Differences seen once, and those confirmed by being seen twice running, which rides out a
/// fill that has reached one side only.
#[derive(Default)]
pub(super) struct Breaks {
    seen: BTreeMap<Key, JournalBreakDto>,
    confirmed: BTreeMap<Key, JournalBreakDto>,
}

impl Breaks {
    pub fn confirmed(&self) -> Vec<JournalBreakDto> {
        self.confirmed.values().cloned().collect()
    }

    /// Compare every broker the app can answer for. The others keep what was last found.
    /// Errors name a broker that could not be compared.
    pub fn compare(&mut self, oms: &Oms, app: &AppBook) -> (Vec<Changes>, Vec<String>) {
        let now = chrono::Utc::now().to_rfc3339();
        let (mut changes, mut errors) = (Vec::new(), Vec::new());
        for broker in ORDER_VENUES {
            if !app.brokers.iter().any(|asked| asked == broker) {
                self.seen.retain(|(venue, _), _| venue != broker);
                continue;
            }
            match compare_broker(oms, broker, app, &now) {
                Ok(compared) => changes.push(self.take(broker, compared)),
                Err(error) => errors.push(error),
            }
        }
        (changes, errors)
    }

    fn take(&mut self, broker: &str, compared: Compared) -> Changes {
        let mut found: BTreeMap<Key, JournalBreakDto> = compared
            .differences
            .into_iter()
            .map(|b| ((b.broker_id.clone(), b.instrument.clone()), b))
            .collect();
        let gone: Vec<Key> = self
            .confirmed
            .keys()
            .filter(|key| key.0 == broker && !found.contains_key(*key))
            .cloned()
            .collect();
        let cleared = gone
            .iter()
            .filter_map(|key| self.confirmed.remove(key))
            .collect();
        let mut appeared = Vec::new();
        for (key, now) in &found {
            let known = self.confirmed.get(key);
            if known.is_some_and(|known| same_figures(known, now)) {
                continue;
            }
            let Some(before) = self
                .seen
                .get(key)
                .filter(|before| same_figures(before, now))
            else {
                continue;
            };
            let mut confirmed = now.clone();
            confirmed.since = known.map_or(&before.since, |known| &known.since).clone();
            self.confirmed.insert(key.clone(), confirmed.clone());
            appeared.push(confirmed);
        }
        self.seen.retain(|(venue, _), _| venue != broker);
        self.seen.append(&mut found);
        Changes {
            broker: broker.to_string(),
            appeared,
            cleared,
            snapshot: compared.snapshot,
        }
    }
}
