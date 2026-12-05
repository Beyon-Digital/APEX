//! The simulated venue. It implements the order manager's [`Venue`] and keeps its own ledger of
//! positions, cash and margin, as a broker would; the order manager only learns what is reported.

mod bars;
mod ledger;
mod queue;
mod tick;

use crate::fees::OrderFills;
use crate::num;
use crate::{FeeBook, FillModel, InstrumentSpec, Liquidity, SimError, Time};
use apex_md::{L2Book, Level};
use apex_model::{ClientOrderId, Notional, OrderEvent, Px, Qty, TradeId, VenueOrderId};
use apex_oms::{FillReport, NewOrder, OrderKind, Side, Venue, VenueError, VenueOrder, VenueState};
use async_trait::async_trait;
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// One of the two venue names the order manager sends orders to.
pub(crate) const VENUE: &str = "paper";

/// Something sent to the venue that takes time to get there.
#[derive(Debug, Clone)]
pub(crate) enum Request {
    Place(usize),
    Cancel(ClientOrderId),
}

/// Something the venue says that takes time to get back.
#[derive(Debug, Clone)]
pub(crate) enum Report {
    Fill {
        instrument: usize,
        contracts: Qty,
        fill: Box<FillReport>,
    },
    Order {
        client_order_id: ClientOrderId,
        change: OrderEvent,
    },
    Funding {
        instrument: usize,
        amount: Notional,
    },
}

/// One trade done at the venue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    pub time: Time,
    pub instrument: usize,
    /// `None` for a position the venue closed itself.
    pub client_order_id: Option<ClientOrderId>,
    pub side: Side,
    /// In contracts.
    pub quantity: Qty,
    pub price: Px,
    pub fee: Notional,
    pub liquidity: Liquidity,
}

/// An order that was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub time: Time,
    pub instrument: usize,
    pub client_order_id: ClientOrderId,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    InFlight,
    Working,
    Filled,
    Cancelled,
    Rejected(String),
}

#[derive(Debug)]
pub(crate) struct Order {
    pub sent: NewOrder,
    pub instrument: usize,
    /// In contracts.
    pub quantity: Qty,
    pub remaining: Qty,
    pub status: Status,
    /// A bar that opened before this has nothing to do with the order.
    pub eligible_from: Time,
    /// No market data has been held against it yet.
    pub fresh: bool,
    /// A stop whose trigger has been reached.
    pub triggered: bool,
    /// Level 2: a limit that has taken what it could and waits in the queue at its price.
    pub resting: bool,
    /// Level 2: contracts still ahead of it there.
    pub ahead: Option<Qty>,
    /// Bars: a cancel arrived while a bar the order takes part in was forming.
    pub cancel_waits: bool,
    /// What charges are worked out on.
    pub done: OrderFills,
    pub fills: Vec<FillReport>,
}

impl Order {
    pub fn side(&self) -> Side {
        self.sent.side
    }

    /// The limit the order trades at once it is allowed to trade, if it has one.
    pub fn limit(&self) -> Option<Px> {
        match self.sent.kind {
            OrderKind::Limit { price } | OrderKind::StopLimit { price, .. } => Some(price),
            OrderKind::Market | OrderKind::Stop { .. } => None,
        }
    }

    /// The trigger still to be reached.
    pub fn trigger(&self) -> Option<Px> {
        match self.sent.kind {
            OrderKind::Stop { trigger } | OrderKind::StopLimit { trigger, .. }
                if !self.triggered =>
            {
                Some(trigger)
            }
            _ => None,
        }
    }

    pub fn venue_order_id(&self, index: usize) -> Option<VenueOrderId> {
        VenueOrderId::new(format!("S{}", index + 1)).ok()
    }
}

/// What the venue knows about one instrument's market.
#[derive(Debug, Default)]
pub(crate) struct Market {
    /// The price positions are valued at.
    pub mark: Option<Px>,
    /// Contracts this bar can still give, where volume is limited.
    pub budget: Option<Qty>,
    /// When the bar that is forming opened, between its open and its close.
    pub forming: Option<Time>,
    /// Whether any trade, and any quote, has been seen.
    pub traded: bool,
    pub quoted: bool,
    pub book: L2Book,
    /// Contracts our orders have had from a level (bid side or not, price) since the venue last
    /// stated it.
    pub taken: BTreeMap<(bool, Px), Qty>,
}

/// Halfway between the best prices, when there are both.
pub(crate) fn middle(bid: Option<Level>, ask: Option<Level>) -> Option<Px> {
    let sum = bid?.price.raw().checked_add(ask?.price.raw())?;
    Some(Px::from_raw(sum / 2))
}

pub(crate) struct Exchange {
    pub specs: Vec<InstrumentSpec>,
    names: BTreeMap<String, usize>,
    pub markets: Vec<Market>,
    fees: FeeBook,
    pub now: Time,
    /// The trading day of anything that happens now.
    pub day: NaiveDate,
    pub orders: Vec<Order>,
    by_client: BTreeMap<ClientOrderId, usize>,
    /// Orders at the venue and not finished, in the order they arrived.
    pub open: BTreeSet<usize>,
    pub positions: Vec<Qty>,
    pub cash: Notional,
    pub fees_paid: Notional,
    pub funding_paid: Notional,
    pub fills: Vec<Fill>,
    pub rejections: Vec<Rejection>,
    pub liquidations: usize,
    trades: u64,
    /// The schedule versions that have charged anything.
    charged: BTreeSet<(String, u32)>,
    pub requests: Vec<Request>,
    pub reports: Vec<Report>,
}

impl Exchange {
    pub fn new(specs: Vec<InstrumentSpec>, fees: FeeBook, cash: Notional, now: Time) -> Self {
        let names = specs
            .iter()
            .enumerate()
            .map(|(i, spec)| (spec.name(), i))
            .collect();
        let count = specs.len();
        Self {
            specs,
            names,
            markets: std::iter::repeat_with(Market::default)
                .take(count)
                .collect(),
            fees,
            now,
            day: now.date_naive(),
            orders: Vec::new(),
            by_client: BTreeMap::new(),
            open: BTreeSet::new(),
            positions: vec![Qty::ZERO; count],
            cash,
            fees_paid: Notional::ZERO,
            funding_paid: Notional::ZERO,
            fills: Vec::new(),
            rejections: Vec::new(),
            liquidations: 0,
            trades: 0,
            charged: BTreeSet::new(),
            requests: Vec::new(),
            reports: Vec::new(),
        }
    }

    /// Charges used that nobody has verified.
    pub fn warnings(&self) -> Vec<String> {
        self.fees
            .schedules()
            .filter(|s| !s.verified && self.charged.contains(&(s.id.clone(), s.version)))
            .map(|s| {
                format!(
                    "fees '{}' version {} are unverified. Source: {}",
                    s.id, s.version, s.source
                )
            })
            .collect()
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }

    /// The price a market or stop order of `side` gets when the market is at `reference`.
    pub fn slipped(&self, instrument: usize, side: Side, reference: Px) -> Result<Px, SimError> {
        let spec = &self.specs[instrument];
        spec.fill
            .slippage()
            .apply(side, reference, spec.tick_size)
            .filter(|price| price.is_positive())
            .ok_or(SimError::Arithmetic)
    }

    /// The open orders of one instrument, in the order they arrived.
    pub fn open_in(&self, instrument: usize) -> Vec<usize> {
        self.open
            .iter()
            .copied()
            .filter(|i| self.orders[*i].instrument == instrument)
            .collect()
    }

    /// An order, checked as an exchange's gateway would before taking it.
    fn accept(&self, order: &NewOrder) -> Result<(usize, Qty), String> {
        let instrument = self
            .index_of(&order.instrument)
            .ok_or_else(|| format!("no instrument '{}'", order.instrument))?;
        let spec = &self.specs[instrument];
        let contracts = num::contracts(order.quantity, spec.multiplier)
            .filter(|c| c.is_positive())
            .ok_or("the quantity is not a positive number of contracts")?;
        if spec
            .lot_size
            .is_some_and(|lot| !contracts.is_multiple_of(lot))
        {
            return Err(format!("{contracts} is not a multiple of the lot size"));
        }
        let prices = match order.kind {
            OrderKind::Market => [None, None],
            OrderKind::Limit { price } => [Some(price), None],
            OrderKind::Stop { trigger } => [Some(trigger), None],
            OrderKind::StopLimit { trigger, price } => [Some(trigger), Some(price)],
        };
        for price in prices.into_iter().flatten() {
            if !price.is_positive() {
                return Err("a price must be positive".into());
            }
            if spec
                .tick_size
                .is_some_and(|tick| !price.is_multiple_of(tick))
            {
                return Err(format!("{price} is not on the tick"));
            }
        }
        if spec.key.expiry().is_some_and(|expiry| self.day > expiry) {
            return Err("the contract has expired".into());
        }
        Ok((instrument, contracts))
    }

    fn take(&mut self, order: &NewOrder) -> Result<VenueOrderId, String> {
        let (instrument, contracts) = match self.accept(order) {
            Ok(accepted) => accepted,
            Err(reason) => {
                let instrument = self.index_of(&order.instrument).unwrap_or(0);
                self.refused(instrument, order.client_order_id.clone(), reason.clone());
                return Err(reason);
            }
        };
        let index = self.orders.len();
        self.orders.push(Order {
            sent: order.clone(),
            instrument,
            quantity: contracts,
            remaining: contracts,
            status: Status::InFlight,
            eligible_from: self.now,
            fresh: true,
            triggered: false,
            resting: false,
            ahead: None,
            cancel_waits: false,
            done: OrderFills::default(),
            fills: Vec::new(),
        });
        self.by_client.insert(order.client_order_id.clone(), index);
        self.requests.push(Request::Place(index));
        self.orders[index]
            .venue_order_id(index)
            .ok_or_else(|| "no venue order id".into())
    }

    pub fn refused(&mut self, instrument: usize, client_order_id: ClientOrderId, reason: String) {
        self.rejections.push(Rejection {
            time: self.now,
            instrument,
            client_order_id,
            reason,
        });
    }

    /// An order or a cancel reaches the venue.
    pub fn receive(&mut self, request: Request) -> Result<(), SimError> {
        match request {
            Request::Place(index) => self.arrive(index),
            Request::Cancel(id) => {
                let found = self.by_client.get(&id).copied().filter(|i| {
                    matches!(self.orders[*i].status, Status::InFlight | Status::Working)
                });
                match found {
                    // What a forming bar did to the order may already have happened: the cancel
                    // is answered when the bar is judged.
                    Some(index) if self.in_forming_bar(index) => {
                        self.orders[index].cancel_waits = true;
                    }
                    Some(index) => self.cancel(index),
                    None => self.too_late(id),
                }
                Ok(())
            }
        }
    }

    /// Whether the range of a bar now forming can still fill this order.
    fn in_forming_bar(&self, index: usize) -> bool {
        let order = &self.orders[index];
        order.status == Status::Working
            && (order.limit().is_some() || order.trigger().is_some())
            && self.markets[order.instrument]
                .forming
                .is_some_and(|opened| opened < self.now && order.eligible_from <= opened)
    }

    pub fn too_late(&mut self, client_order_id: ClientOrderId) {
        self.reports.push(Report::Order {
            client_order_id,
            change: OrderEvent::CancelRejected {
                reason: "the order is not working".into(),
            },
        });
    }

    fn arrive(&mut self, index: usize) -> Result<(), SimError> {
        if self.orders[index].status != Status::InFlight {
            return Ok(());
        }
        if let Err(reason) = self.admit(index)? {
            let order = &mut self.orders[index];
            order.status = Status::Rejected(reason.clone());
            let (instrument, id) = (order.instrument, order.sent.client_order_id.clone());
            self.refused(instrument, id.clone(), reason.clone());
            self.reports.push(Report::Order {
                client_order_id: id,
                change: OrderEvent::Rejected { reason },
            });
            return Ok(());
        }
        let now = self.now;
        let order = &mut self.orders[index];
        order.status = Status::Working;
        order.eligible_from = now;
        let instrument = order.instrument;
        self.open.insert(index);
        // A book is there to be taken the moment an order arrives; other data has to happen.
        if self.specs[instrument].fill == FillModel::QueuePosition {
            self.work(index)?;
        }
        Ok(())
    }

    /// Fill an order with up to `left` contracts, in whole lots, and take them off `left`.
    pub fn fill_from(
        &mut self,
        index: usize,
        left: &mut Qty,
        price: Px,
        liquidity: Liquidity,
    ) -> Result<(), SimError> {
        let order = &self.orders[index];
        let mut size = order.remaining.min(*left);
        if let Some(lot) = self.specs[order.instrument].lot_size {
            size = whole(size, lot);
        }
        if !size.is_positive() {
            return Ok(());
        }
        *left = left.checked_sub(size).ok_or(SimError::Arithmetic)?;
        self.fill(index, size, price, liquidity)
    }

    pub fn cancel(&mut self, index: usize) {
        let order = &mut self.orders[index];
        order.status = Status::Cancelled;
        let client_order_id = order.sent.client_order_id.clone();
        self.open.remove(&index);
        self.reports.push(Report::Order {
            client_order_id,
            change: OrderEvent::Cancelled,
        });
    }

    /// Trade `contracts` of an order at `price`.
    pub fn fill(
        &mut self,
        index: usize,
        contracts: Qty,
        price: Px,
        liquidity: Liquidity,
    ) -> Result<(), SimError> {
        let venue_order_id = self.orders[index].venue_order_id(index);
        let order = &mut self.orders[index];
        let (instrument, side) = (order.instrument, order.sent.side);
        let client_order_id = order.sent.client_order_id.clone();
        let mut done = std::mem::take(&mut order.done);
        let report = self.book(instrument, side, contracts, price, liquidity, &mut done)?;
        let report = FillReport {
            client_order_id: Some(client_order_id.clone()),
            venue_order_id,
            ..report
        };
        let order = &mut self.orders[index];
        order.done = done;
        order.remaining = order
            .remaining
            .checked_sub(contracts)
            .ok_or(SimError::Arithmetic)?;
        order.fills.push(report.clone());
        if order.remaining.is_zero() {
            order.status = Status::Filled;
            self.open.remove(&index);
        }
        self.publish(
            instrument,
            Some(client_order_id),
            contracts,
            report,
            liquidity,
        );
        Ok(())
    }

    /// Put a trade in the venue's ledger and write the report of it.
    fn book(
        &mut self,
        instrument: usize,
        side: Side,
        contracts: Qty,
        price: Px,
        liquidity: Liquidity,
        done: &mut OrderFills,
    ) -> Result<FillReport, SimError> {
        let spec = &self.specs[instrument];
        let units = num::units(contracts, spec.multiplier).ok_or(SimError::Arithmetic)?;
        let schedule = self
            .fees
            .in_force(&spec.fees, self.day)
            .ok_or_else(|| SimError::Config(format!("no '{}' fees on {}", spec.fees, self.day)))?;
        if !schedule.charges.is_empty() {
            self.charged.insert((schedule.id.clone(), schedule.version));
        }
        let before = schedule.total(side, done)?;
        done.add(liquidity, price, units, contracts)?;
        let after = schedule.total(side, done)?;
        let worked = || {
            let fee = after.checked_sub(before)?;
            let value = num::notional(price, units)?;
            let (cash, held) = match side {
                Side::Buy => (
                    self.cash.checked_sub(value)?,
                    self.positions[instrument].checked_add(contracts)?,
                ),
                Side::Sell => (
                    self.cash.checked_add(value)?,
                    self.positions[instrument].checked_sub(contracts)?,
                ),
            };
            Some((
                fee,
                cash.checked_sub(fee)?,
                held,
                self.fees_paid.checked_add(fee)?,
            ))
        };
        let (fee, cash, held, fees_paid) = worked().ok_or(SimError::Arithmetic)?;
        self.cash = cash;
        self.positions[instrument] = held;
        self.fees_paid = fees_paid;
        self.trades += 1;
        Ok(FillReport {
            client_order_id: None,
            venue_order_id: None,
            instrument: spec.name(),
            side,
            trade_id: TradeId::new(format!("T{}", self.trades))
                .map_err(|e| SimError::Oms(e.to_string()))?,
            quantity: units,
            price,
            fee,
            day: Some(self.day),
        })
    }

    fn publish(
        &mut self,
        instrument: usize,
        client_order_id: Option<ClientOrderId>,
        contracts: Qty,
        report: FillReport,
        liquidity: Liquidity,
    ) {
        self.fills.push(Fill {
            time: self.now,
            instrument,
            client_order_id,
            side: report.side,
            quantity: contracts,
            price: report.price,
            fee: report.fee,
            liquidity,
        });
        self.reports.push(Report::Fill {
            instrument,
            contracts,
            fill: Box::new(report),
        });
    }

    fn found(&self, index: usize) -> Option<VenueOrder> {
        let order = &self.orders[index];
        let spec = &self.specs[order.instrument];
        let filled = order.quantity.checked_sub(order.remaining)?;
        Some(VenueOrder {
            venue_order_id: order.venue_order_id(index)?,
            quantity: order.sent.quantity,
            filled: num::units(filled, spec.multiplier)?,
            fills: order.fills.clone(),
            state: match &order.status {
                Status::InFlight | Status::Working => VenueState::Working,
                Status::Filled => VenueState::Filled,
                Status::Cancelled => VenueState::Cancelled,
                Status::Rejected(reason) => VenueState::Rejected(reason.clone()),
            },
        })
    }
}

/// Whether `price` is at or past a trigger, for an order of this side.
fn reached(side: Side, trigger: Px, price: Px) -> bool {
    match side {
        Side::Buy => price >= trigger,
        Side::Sell => price <= trigger,
    }
}

/// Whether a limit would take `price`.
fn acceptable(side: Side, limit: Px, price: Px) -> bool {
    reached(side.opposite(), limit, price)
}

/// `size` rounded down to a whole number of lots.
fn whole(size: Qty, lot: Qty) -> Qty {
    let lots = size.raw().checked_div(lot.raw()).unwrap_or_default();
    Qty::from_raw(lots * lot.raw())
}

pub(crate) struct SimVenue(Mutex<Exchange>);

impl SimVenue {
    pub fn new(exchange: Exchange) -> Self {
        Self(Mutex::new(exchange))
    }

    pub fn exchange(&self) -> MutexGuard<'_, Exchange> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// The lint fires on the `#[must_use]` that the macro adds to every method.
#[allow(clippy::double_must_use)]
#[async_trait]
impl Venue for SimVenue {
    fn id(&self) -> &str {
        VENUE
    }

    async fn place(&self, order: &NewOrder) -> Result<VenueOrderId, VenueError> {
        self.exchange().take(order).map_err(VenueError::Refused)
    }

    async fn cancel(
        &self,
        client_order_id: &ClientOrderId,
        _venue_order_id: Option<&VenueOrderId>,
    ) -> Result<(), VenueError> {
        let mut exchange = self.exchange();
        if !exchange.by_client.contains_key(client_order_id) {
            return Err(VenueError::Refused("no such order".into()));
        }
        exchange
            .requests
            .push(Request::Cancel(client_order_id.clone()));
        Ok(())
    }

    async fn lookup(&self, client_order_id: &ClientOrderId) -> Result<Option<VenueOrder>, String> {
        let exchange = self.exchange();
        Ok(exchange
            .by_client
            .get(client_order_id)
            .and_then(|index| exchange.found(*index)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategy::ready;
    use crate::{FeeSchedule, InstrumentSpec};
    use apex_refdata::{InstrumentKey, Venue as Market};

    #[test]
    fn a_lookup_tells_what_the_venue_has_of_an_order() {
        let key = InstrumentKey::future(
            Market::new("XNSE").unwrap(),
            "NIFTY",
            NaiveDate::from_ymd_opt(2030, 1, 31).unwrap(),
        )
        .unwrap();
        let ten = Qty::from_int(10);
        let mut spec = InstrumentSpec::equity(key, "INR", "free");
        spec.multiplier = ten;
        let mut fees = FeeBook::new();
        fees.add(FeeSchedule::free("free", "INR", NaiveDate::MIN))
            .unwrap();
        let name = spec.name();
        let cash = Notional::from_int(100_000);
        let venue = SimVenue::new(Exchange::new(vec![spec], fees, cash, Time::UNIX_EPOCH));
        let price = Px::from_int(100);
        // Ten units: one contract.
        let order = NewOrder::new(name, Side::Buy, ten, OrderKind::Limit { price });
        let id = order.client_order_id.clone();
        assert_eq!(ready(venue.lookup(&id)).unwrap(), Ok(None));

        let venue_order_id = ready(venue.place(&order)).unwrap().unwrap();
        let state = |venue: &SimVenue| ready(venue.lookup(&id)).unwrap().unwrap().unwrap();
        assert_eq!(state(&venue).state, VenueState::Working);
        {
            let mut exchange = venue.exchange();
            exchange.markets[0].mark = Some(price);
            exchange.receive(Request::Place(0)).unwrap();
            exchange
                .fill(0, Qty::from_int(1), price, Liquidity::Maker)
                .unwrap();
        }
        let found = state(&venue);
        assert_eq!(found.venue_order_id, venue_order_id);
        assert_eq!((found.quantity, found.filled), (ten, ten));
        assert_eq!(found.fills.len(), 1);
        assert_eq!(found.state, VenueState::Filled);
    }
}
