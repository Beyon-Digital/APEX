//! Comparing the book with a broker's snapshot. Nothing here changes anything.

use crate::state::State;
use apex_model::{ClientOrderId, Notional, OrderState, Qty, VenueOrderId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPosition {
    pub instrument: String,
    /// Signed. Several rows for one instrument are added up.
    pub quantity: Qty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotOrder {
    pub venue_order_id: VenueOrderId,
    pub client_order_id: Option<ClientOrderId>,
}

/// What a broker says an account holds right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerSnapshot {
    /// Every open position: an instrument that is absent is held at zero.
    pub positions: Vec<SnapshotPosition>,
    /// `None` if cash is not to be compared.
    pub cash: Option<Notional>,
    /// Every working order, or `None` if the broker was not asked.
    pub open_orders: Option<Vec<SnapshotOrder>>,
}

/// A difference between the book and the broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Break {
    Position {
        instrument: String,
        book: Qty,
        broker: Qty,
        /// With orders working, the snapshot may simply be ahead of or behind the fills.
        orders_working: bool,
    },
    Cash {
        book: Notional,
        broker: Notional,
    },
    /// Working at the broker, and APEX has no working order for it.
    UnknownOrder {
        venue_order_id: VenueOrderId,
        client_order_id: Option<ClientOrderId>,
    },
    /// An order whose outcome is not known is working at the broker: resolve it.
    UnresolvedOrderWorking {
        client_order_id: ClientOrderId,
        venue_order_id: VenueOrderId,
    },
    /// Acknowledged and working on record, and not among the broker's working orders.
    MissingOrder {
        client_order_id: ClientOrderId,
    },
}

/// The differences between the state and a snapshot of `venue`. `None` if a figure is out of
/// range.
pub(crate) fn compare(
    state: &State,
    venue: &str,
    snapshot: &BrokerSnapshot,
    cash_tolerance: Notional,
) -> Option<Vec<Break>> {
    let account = state.accounts.get(venue);
    // Per instrument: what the book holds and what the broker says.
    let mut positions: BTreeMap<&str, (Qty, Qty)> = BTreeMap::new();
    for (instrument, position) in account.into_iter().flat_map(|a| &a.positions) {
        positions.entry(instrument).or_default().0 = position.quantity;
    }
    for row in &snapshot.positions {
        let broker = &mut positions.entry(&row.instrument).or_default().1;
        *broker = broker.checked_add(row.quantity)?;
    }
    let mut breaks: Vec<Break> = positions
        .into_iter()
        .filter(|(_, (book, broker))| book != broker)
        .map(|(instrument, (book, broker))| Break::Position {
            instrument: instrument.to_string(),
            book,
            broker,
            orders_working: state
                .working_orders()
                .any(|r| r.venue == venue && r.order.instrument == instrument),
        })
        .collect();
    if let Some(broker) = snapshot.cash {
        let book = account.map(|a| a.cash).unwrap_or_default();
        if book.checked_sub(broker)?.checked_abs()? > cash_tolerance {
            breaks.push(Break::Cash { book, broker });
        }
    }
    let Some(open) = &snapshot.open_orders else {
        return Some(breaks);
    };
    let mut seen = BTreeSet::new();
    for listed in open {
        let ours = state
            .named_order(
                venue,
                listed.client_order_id.as_ref(),
                Some(&listed.venue_order_id),
            )
            .filter(|record| record.venue == venue && record.life.may_be_working());
        let Some(record) = ours else {
            breaks.push(Break::UnknownOrder {
                venue_order_id: listed.venue_order_id.clone(),
                client_order_id: listed.client_order_id.clone(),
            });
            continue;
        };
        let id = record.life.client_order_id();
        seen.insert(id);
        if record.life.state() == OrderState::Unknown {
            breaks.push(Break::UnresolvedOrderWorking {
                client_order_id: id.clone(),
                venue_order_id: listed.venue_order_id.clone(),
            });
        }
    }
    for record in state.working_orders().filter(|r| r.venue == venue) {
        let id = record.life.client_order_id();
        let acknowledged = !matches!(
            record.life.state(),
            OrderState::Submitting | OrderState::Unknown
        );
        if acknowledged && !seen.contains(id) {
            breaks.push(Break::MissingOrder {
                client_order_id: id.clone(),
            });
        }
    }
    Some(breaks)
}
