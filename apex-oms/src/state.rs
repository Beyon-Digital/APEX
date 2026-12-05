//! Everything the manager knows, as a fold over its events. Applying one is two steps:
//! [`State::prepare`] checks it and works out the change without touching anything, and
//! [`State::install`] cannot fail. In between, the live manager writes the record.

use crate::book::{Account, Booking, Entry, Position};
use crate::event::{Event, Trade};
use crate::{Anomaly, Exposure, FillOutcome, Halt, KillLevel, OrderRecord, Side};
use apex_model::{ClientOrderId, Notional, OrderEvent, OrderLifecycle, Qty, TradeId, VenueOrderId};
use chrono::NaiveDate;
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
    control: Option<Control>,
    /// What this does as a fill report.
    pub fill: Option<FillOutcome>,
    /// Nothing at all would change, so there is nothing to record.
    pub redundant: bool,
}

/// A change to the halts, or an explicit correction of the book.
#[derive(Debug)]
enum Control {
    Kill(KillLevel, String),
    Resume,
    Trip(String, LossTrip),
    Lift {
        venue: String,
        day: NaiveDate,
        baseline: Notional,
    },
    Position {
        venue: String,
        instrument: String,
        position: Position,
    },
    Cash {
        venue: String,
        balance: Notional,
    },
}

/// A daily loss halt.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LossTrip {
    pub day: NaiveDate,
    pub loss: Notional,
    pub limit: Notional,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub orders: BTreeMap<ClientOrderId, OrderRecord>,
    /// The orders that may be working: their unfilled quantity is the reserved room.
    pub working: BTreeSet<ClientOrderId>,
    by_venue_id: BTreeMap<(String, VenueOrderId), ClientOrderId>,
    pub accounts: BTreeMap<String, Account>,
    pub anomalies: Vec<Anomaly>,
    /// The kill switch, and why.
    pub kill: Option<(KillLevel, String)>,
    /// The latest loss halt of each account. Over once the trading day has moved past it.
    loss_trips: BTreeMap<String, LossTrip>,
    /// Realized P&L from which the limit counts, where a person lifted a halt that day.
    baselines: BTreeMap<(String, NaiveDate), Notional>,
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

    /// The order a report names, by our id or else by the venue's.
    pub fn named_order(
        &self,
        venue: &str,
        client_order_id: Option<&ClientOrderId>,
        venue_order_id: Option<&VenueOrderId>,
    ) -> Option<&OrderRecord> {
        match client_order_id {
            Some(id) => self.orders.get(id),
            None => {
                let key = (venue.to_string(), venue_order_id?.clone());
                self.orders.get(self.by_venue_id.get(&key)?)
            }
        }
    }

    fn order_of(&self, trade: &Trade) -> Option<&OrderRecord> {
        self.named_order(
            &trade.venue,
            trade.client_order_id.as_ref(),
            trade.venue_order_id.as_ref(),
        )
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

    pub fn realized_on(&self, venue: &str, day: NaiveDate) -> Notional {
        self.accounts
            .get(venue)
            .map(|account| account.realized_on(day))
            .unwrap_or_default()
    }

    /// The recorded loss halt in force on `today`. A calendar that steps back does not end it.
    pub fn recorded_trip(&self, venue: &str, today: NaiveDate) -> Option<LossTrip> {
        self.loss_trips
            .get(venue)
            .copied()
            .filter(|trip| trip.day >= today)
    }

    /// The halt the figures call for, whether or not it has been recorded.
    pub fn breach(&self, venue: &str, today: NaiveDate, limit: Notional) -> Option<LossTrip> {
        let from = self
            .baselines
            .get(&(venue.to_string(), today))
            .copied()
            .unwrap_or_default();
        // Saturating towards "too much", which halts.
        let loss = from
            .checked_sub(self.realized_on(venue, today))
            .unwrap_or(Notional::from_raw(i128::MAX));
        (loss.is_positive() && loss >= limit).then_some(LossTrip {
            day: today,
            loss,
            limit,
        })
    }

    /// Why an account may not send new orders.
    pub fn halt(&self, venue: &str, today: NaiveDate, limit: Option<Notional>) -> Option<Halt> {
        if let Some((level, reason)) = &self.kill {
            return Some(Halt::Kill {
                level: *level,
                reason: reason.clone(),
            });
        }
        self.recorded_trip(venue, today)
            .or_else(|| self.breach(venue, today, limit?))
            .map(|trip| Halt::DailyLoss {
                day: trip.day,
                loss: trip.loss,
                limit: trip.limit,
            })
    }

    /// The side and size of what is left to close in an instrument, beyond what working orders
    /// are already closing.
    pub fn uncovered(&self, venue: &str, instrument: &str) -> Option<(Side, Qty)> {
        let exposure = self.exposure(venue, instrument);
        let (side, closing) = if exposure.position.is_positive() {
            (Side::Sell, exposure.working_sell)
        } else if exposure.position.is_negative() {
            (Side::Buy, exposure.working_buy)
        } else {
            return None;
        };
        let free = exposure.position.checked_abs()?.checked_sub(closing)?;
        free.is_positive().then_some((side, free))
    }

    /// Whether every working order on `side` together could still only reduce the position.
    pub fn still_reducing(&self, venue: &str, instrument: &str, side: Side) -> bool {
        let exposure = self.exposure(venue, instrument);
        let (reducible, working) = match side {
            Side::Sell => (Some(exposure.position), exposure.working_sell),
            Side::Buy => (exposure.position.checked_neg(), exposure.working_buy),
        };
        reducible.is_some_and(|reducible| working <= reducible)
    }

    pub fn prepare(&self, event: &Event) -> Result<Change, ApplyError> {
        let mut change = Change::default();
        match event {
            Event::Opened | Event::RiskRejected { .. } | Event::Reconciled { .. } => {}
            Event::Kill { level, reason } => {
                change.control = Some(Control::Kill(*level, reason.clone()));
            }
            Event::Resumed => change.control = Some(Control::Resume),
            Event::LossHalt {
                venue,
                day,
                loss,
                limit,
            } => {
                let trip = LossTrip {
                    day: *day,
                    loss: *loss,
                    limit: *limit,
                };
                change.control = Some(Control::Trip(venue.clone(), trip));
            }
            Event::LossHaltCleared {
                venue,
                day,
                baseline,
            } => {
                change.control = Some(Control::Lift {
                    venue: venue.clone(),
                    day: *day,
                    baseline: *baseline,
                });
            }
            Event::PositionAdjusted {
                venue,
                instrument,
                change: by,
                price,
                ..
            } => {
                let held = self
                    .accounts
                    .get(venue)
                    .map(|account| account.position(instrument))
                    .unwrap_or_default();
                // A correction of the record, so what it would have gained is not P&L.
                let (position, _) = held.traded(*by, *price).ok_or(ApplyError::OutOfRange)?;
                change.control = Some(Control::Position {
                    venue: venue.clone(),
                    instrument: instrument.clone(),
                    position,
                });
            }
            Event::CashAdjusted { venue, amount, .. } => {
                let balance = self
                    .accounts
                    .get(venue)
                    .map(|account| account.cash)
                    .unwrap_or_default()
                    .checked_add(*amount)
                    .ok_or(ApplyError::OutOfRange)?;
                change.control = Some(Control::Cash {
                    venue: venue.clone(),
                    balance,
                });
            }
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
        match change.control {
            None => {}
            Some(Control::Kill(level, reason)) => self.kill = Some((level, reason)),
            Some(Control::Resume) => self.kill = None,
            Some(Control::Trip(venue, trip)) => {
                self.loss_trips.insert(venue, trip);
            }
            Some(Control::Lift {
                venue,
                day,
                baseline,
            }) => {
                self.loss_trips.remove(&venue);
                self.baselines.insert((venue, day), baseline);
            }
            Some(Control::Position {
                venue,
                instrument,
                position,
            }) => {
                self.accounts
                    .entry(venue)
                    .or_default()
                    .positions
                    .insert(instrument, position);
            }
            Some(Control::Cash { venue, balance }) => {
                self.accounts.entry(venue).or_default().cash = balance;
            }
        }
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
