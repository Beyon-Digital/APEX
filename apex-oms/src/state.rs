//! Everything the manager knows, as a fold over its events. Applying one is two steps:
//! [`State::prepare`] checks it and works out the change without touching anything, and
//! [`State::install`] cannot fail. In between, the live manager writes the record.

use crate::book::{Account, Booking, Entry};
use crate::event::{Event, Trade};
use crate::{Anomaly, Exposure, FillOutcome, OrderRecord, Side};
use apex_model::{ClientOrderId, OrderEvent, OrderLifecycle, TradeId, VenueOrderId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, thiserror::Error)]
pub(crate) enum ApplyError {
    #[error("no order {0}")]
    UnknownOrder(ClientOrderId),
    #[error("order {0} already exists")]
    DuplicateOrder(ClientOrderId),
    #[error(transparent)]
    Transition(#[from] apex_model::TransitionError),
    #[error("a figure is out of range")]
    OutOfRange,
    #[error("a fill is recorded as a trade, not as an order event")]
    FillAsOrderEvent,
}

/// What installing an event will do.
#[derive(Debug, Default)]
pub(crate) struct Change {
    order: Option<OrderRecord>,
    booking: Option<(Trade, Booking, bool)>,
    /// Trades already in the book that now belong to `order`, or never will.
    settled: Vec<(String, TradeId, ClientOrderId)>,
    anomalies: Vec<Anomaly>,
    /// What this does as a fill report.
    pub fill: Option<FillOutcome>,
    /// Nothing at all would change, so there is nothing to record.
    pub redundant: bool,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub orders: BTreeMap<ClientOrderId, OrderRecord>,
    /// The orders that may be working: their unfilled quantity is the reserved room.
    pub working: BTreeSet<ClientOrderId>,
    by_venue_id: BTreeMap<(String, VenueOrderId), ClientOrderId>,
    pub accounts: BTreeMap<String, Account>,
    pub anomalies: Vec<Anomaly>,
}

/// Whether two reports of one trade id describe the same trade. Order references count only
/// where both have one; fees and days are allowed to differ, and the first stands.
fn same_trade(a: &Trade, b: &Trade) -> bool {
    fn agree<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
        a.is_none() || b.is_none() || a == b
    }
    a.instrument == b.instrument
        && a.side == b.side
        && a.quantity == b.quantity
        && a.price == b.price
        && agree(&a.client_order_id, &b.client_order_id)
        && agree(&a.venue_order_id, &b.venue_order_id)
}

/// The order after taking `trade`, or why it cannot.
fn filled(record: &OrderRecord, trade: &Trade) -> Result<OrderRecord, String> {
    if record.venue != trade.venue {
        return Err(format!("the order belongs to '{}'", record.venue));
    }
    if record.order.instrument != trade.instrument || record.order.side != trade.side {
        return Err(format!(
            "the order is a {:?} of {}, the trade a {:?} of {}",
            record.order.side, record.order.instrument, trade.side, trade.instrument
        ));
    }
    let mut record = record.clone();
    record
        .life
        .apply(&OrderEvent::Fill {
            trade_id: trade.trade_id.clone(),
            quantity: trade.quantity,
            price: trade.price,
        })
        .map_err(|e| e.to_string())?;
    Ok(record)
}

impl State {
    pub fn order(&self, id: &ClientOrderId) -> Result<&OrderRecord, ApplyError> {
        self.orders
            .get(id)
            .ok_or_else(|| ApplyError::UnknownOrder(id.clone()))
    }

    /// The order a trade names, by our id or else by the venue's.
    fn order_of(&self, trade: &Trade) -> Option<&OrderRecord> {
        match &trade.client_order_id {
            Some(id) => self.orders.get(id),
            None => {
                let venue_order_id = trade.venue_order_id.clone()?;
                let id = self
                    .by_venue_id
                    .get(&(trade.venue.clone(), venue_order_id))?;
                self.orders.get(id)
            }
        }
    }

    pub fn working_orders(&self) -> impl Iterator<Item = &OrderRecord> {
        self.working.iter().filter_map(|id| self.orders.get(id))
    }

    pub fn exposure(&self, venue: &str, instrument: &str) -> Exposure {
        let mut exposure = Exposure {
            position: self
                .accounts
                .get(venue)
                .map(|account| account.position(instrument).quantity)
                .unwrap_or_default(),
            ..Exposure::default()
        };
        for record in self.working_orders() {
            if record.venue != venue || record.order.instrument != instrument {
                continue;
            }
            let side = match record.order.side {
                Side::Buy => &mut exposure.working_buy,
                Side::Sell => &mut exposure.working_sell,
            };
            // Saturating towards "too much", which refuses.
            *side = side
                .checked_add(record.life.remaining())
                .unwrap_or(apex_model::Qty::from_raw(i128::MAX));
        }
        exposure
    }

    /// Instruments of an account that are held or have working orders.
    pub fn open_instruments(&self, venue: &str) -> BTreeSet<&str> {
        let held = self.accounts.get(venue).into_iter().flat_map(|account| {
            account
                .positions
                .iter()
                .filter(|(_, position)| !position.quantity.is_zero())
                .map(|(instrument, _)| instrument.as_str())
        });
        let working = self
            .working_orders()
            .filter(|record| record.venue == venue)
            .map(|record| record.order.instrument.as_str());
        held.chain(working).collect()
    }

    pub fn prepare(&self, event: &Event) -> Result<Change, ApplyError> {
        let mut change = Change::default();
        match event {
            Event::Opened | Event::RiskRejected { .. } => {}
            Event::Submitted {
                venue,
                order,
                flatten,
                ..
            } => {
                let id = &order.client_order_id;
                if self.orders.contains_key(id) {
                    return Err(ApplyError::DuplicateOrder(id.clone()));
                }
                let mut life = OrderLifecycle::new(id.clone(), order.quantity)?;
                life.apply(&OrderEvent::Submit)?;
                change.order = Some(OrderRecord {
                    venue: venue.clone(),
                    order: order.clone(),
                    life,
                    flatten: *flatten,
                });
            }
            Event::Order {
                client_order_id,
                change: happened,
            } => {
                if matches!(happened, OrderEvent::Fill { .. }) {
                    return Err(ApplyError::FillAsOrderEvent);
                }
                let mut record = self.order(client_order_id)?.clone();
                record.life.apply(happened)?;
                if let OrderEvent::Ack { venue_order_id } = happened {
                    self.claim_trades(&mut record, venue_order_id, &mut change);
                }
                change.order = Some(record);
            }
            Event::Fill { trade } => self.prepare_fill(trade, &mut change)?,
            Event::Anomaly {
                venue,
                client_order_id,
                detail,
            } => change.note(
                self,
                Anomaly {
                    venue: venue.clone(),
                    client_order_id: client_order_id.clone(),
                    detail: detail.clone(),
                },
            ),
        }
        Ok(change)
    }

    /// An acknowledgement names the venue's order id: trades that arrived under it before join
    /// the order now.
    fn claim_trades(
        &self,
        record: &mut OrderRecord,
        venue_order_id: &VenueOrderId,
        change: &mut Change,
    ) {
        let Some(account) = self.accounts.get(&record.venue) else {
            return;
        };
        let id = record.life.client_order_id().clone();
        let waiting = account
            .unsettled
            .iter()
            .filter_map(|trade| account.trades.get(trade))
            .filter(|entry| {
                entry.trade.venue_order_id.as_ref() == Some(venue_order_id)
                    && entry
                        .trade
                        .client_order_id
                        .as_ref()
                        .is_none_or(|c| *c == id)
            });
        for Entry { trade, .. } in waiting {
            match filled(record, trade) {
                Ok(next) => *record = next,
                Err(reason) => change.anomalies.push(Anomaly {
                    venue: record.venue.clone(),
                    client_order_id: Some(id.clone()),
                    detail: format!("trade {}: {reason}", trade.trade_id),
                }),
            }
            change
                .settled
                .push((record.venue.clone(), trade.trade_id.clone(), id.clone()));
        }
    }

    fn prepare_fill(&self, trade: &Trade, change: &mut Change) -> Result<(), ApplyError> {
        let account = self.accounts.get(&trade.venue);
        if let Some(entry) = account.and_then(|a| a.trades.get(&trade.trade_id)) {
            if !same_trade(&entry.trade, trade) {
                let detail = format!(
                    "trade {} was reported again with other figures: {} {:?} {} at {}",
                    trade.trade_id, trade.quantity, trade.side, trade.instrument, trade.price
                );
                change.fill = Some(FillOutcome::Conflict(detail.clone()));
                change.note(
                    self,
                    Anomaly {
                        venue: trade.venue.clone(),
                        client_order_id: trade.client_order_id.clone(),
                        detail,
                    },
                );
                return Ok(());
            }
            match self.order_of(trade).filter(|_| !entry.settled) {
                None => {
                    change.fill = Some(FillOutcome::Duplicate);
                    change.redundant = true;
                }
                Some(record) => {
                    let id = record.life.client_order_id().clone();
                    self.attach(record, &entry.trade, change, FillOutcome::Linked);
                    change
                        .settled
                        .push((trade.venue.clone(), trade.trade_id.clone(), id));
                }
            }
            return Ok(());
        }
        let empty = Account::default();
        let booking = account
            .unwrap_or(&empty)
            .plan(trade)
            .ok_or(ApplyError::OutOfRange)?;
        let order = self.order_of(trade);
        change.fill = Some(FillOutcome::Counted);
        if let Some(record) = order {
            self.attach(record, trade, change, FillOutcome::Counted);
        }
        change.booking = Some((trade.clone(), booking, order.is_some()));
        Ok(())
    }

    /// Give `record` a trade that is, or is about to be, in the book.
    fn attach(&self, record: &OrderRecord, trade: &Trade, change: &mut Change, done: FillOutcome) {
        match filled(record, trade) {
            Ok(next) => {
                change.order = Some(next);
                change.fill = Some(done);
            }
            // The trade happened, so it stays in the book; the order is left as it was.
            Err(reason) => {
                let detail = format!("trade {}: {reason}", trade.trade_id);
                change.fill = Some(FillOutcome::Unmatched(detail.clone()));
                change.anomalies.push(Anomaly {
                    venue: trade.venue.clone(),
                    client_order_id: Some(record.life.client_order_id().clone()),
                    detail,
                });
            }
        }
    }

    pub fn install(&mut self, change: Change) {
        if let Some(record) = change.order {
            let id = record.life.client_order_id().clone();
            if record.life.may_be_working() {
                self.working.insert(id.clone());
            } else {
                self.working.remove(&id);
            }
            if let Some(venue_order_id) = record.life.venue_order_id() {
                self.by_venue_id
                    .insert((record.venue.clone(), venue_order_id.clone()), id.clone());
            }
            self.orders.insert(id, record);
        }
        if let Some((trade, booking, settled)) = change.booking {
            self.accounts
                .entry(trade.venue.clone())
                .or_default()
                .enter(trade, booking, settled);
        }
        for (venue, trade, order) in change.settled {
            if let Some(account) = self.accounts.get_mut(&venue) {
                account.settle(&trade, &order);
            }
        }
        self.anomalies.extend(change.anomalies);
    }
}

impl Change {
    /// Add an anomaly, unless it is already on record: a venue repeats what it says.
    fn note(&mut self, state: &State, anomaly: Anomaly) {
        if state.anomalies.contains(&anomaly) {
            self.redundant = true;
        } else {
            self.anomalies.push(anomaly);
        }
    }
}
