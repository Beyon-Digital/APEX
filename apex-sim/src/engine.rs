//! The event loop: one thread, one queue ordered by time and then by phase.

use crate::latency::{Channel, Rng};
use crate::metrics::{of_run, EquityPoint, Metrics};
use crate::strategy::{client_order_id, ready, View, World};
use crate::venue::{Exchange, Fill, Rejection, Report, Request, SimVenue, VENUE};
use crate::{
    BarInterval, Context, Data, Event, FeeBook, FeeError, InstrumentSpec, LatencyModel,
    OrderUpdate, SimLog, Strategy, Time, TradingCalendar,
};
use apex_journal::{Actor, ActorKind, Hash, NewEvent, Record};
use apex_model::{ClientOrderId, Notional, OrderState};
use apex_oms::{Anomaly, Break, Clock, FillOutcome, Oms, OmsConfig, RiskLimits};
use chrono::NaiveDate;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

mod check;

/// The order of things at one instant.
mod phase {
    /// Market data reaches the venue.
    pub const MARKET: u8 = 0;
    /// Venue reports reach the order manager.
    pub const REPORT: u8 = 1;
    /// Market data reaches the strategy.
    pub const DELIVER: u8 = 2;
    /// Orders and cancels reach the venue.
    pub const REQUEST: u8 = 3;
    /// Bars open.
    pub const OPEN: u8 = 4;
    /// Reports of what the opens did.
    pub const REPORT_AFTER_OPEN: u8 = 5;
}

/// More orders, cancels and reports than this at one instant is a strategy answering itself for
/// ever.
const INSTANT_LIMIT: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SimError {
    #[error("the run cannot be set up: {0}")]
    Config(String),
    #[error("event {index}: {reason}")]
    Data { index: usize, reason: String },
    #[error("the order manager: {0}")]
    Oms(String),
    #[error(
        "orders never settled at {0}: does the strategy answer every refusal with another order?"
    )]
    Runaway(Time),
    #[error("a figure is out of range")]
    Arithmetic,
    #[error("walk-forward fold {fold}: the objective scored no trial")]
    Unscored { fold: usize },
    #[error(transparent)]
    Fees(#[from] FeeError),
}

/// Everything a run depends on, apart from its data and its strategy.
#[derive(Debug, Clone)]
pub struct SimConfig {
    pub instruments: Vec<InstrumentSpec>,
    /// The one currency of the account.
    pub currency: String,
    pub initial_cash: Notional,
    pub calendar: TradingCalendar,
    /// The spacing of the return series the metrics are made from.
    pub interval: BarInterval,
    /// The order manager's limits.
    pub limits: RiskLimits,
    pub fees: FeeBook,
    pub latency: LatencyModel,
    /// Seeds the jitter.
    pub seed: u64,
    /// Until then data is delivered but nothing can be traded and nothing is measured.
    pub trade_from: Option<Time>,
    /// Who the journal says sent the orders.
    pub strategy_name: String,
}

impl SimConfig {
    /// No limits, no latency, an empty fee book and trading from the start.
    pub fn new(
        instruments: Vec<InstrumentSpec>,
        currency: &str,
        initial_cash: Notional,
        calendar: TradingCalendar,
        interval: BarInterval,
    ) -> Self {
        Self {
            instruments,
            currency: currency.into(),
            initial_cash,
            calendar,
            interval,
            limits: RiskLimits::unlimited(),
            fees: FeeBook::new(),
            latency: LatencyModel::ZERO,
            seed: 0,
            trade_from: None,
            strategy_name: "strategy".into(),
        }
    }
}

/// What a run came to.
#[derive(Debug, Clone)]
pub struct SimResult {
    /// Every trade at the venue, in order.
    pub fills: Vec<Fill>,
    pub equity: Vec<EquityPoint>,
    pub initial_cash: Notional,
    pub final_equity: Notional,
    pub cash: Notional,
    /// Contracts held at the end, by instrument. They are marked, not closed.
    pub positions: Vec<apex_model::Qty>,
    /// The order manager's realized P&L, net of fees. Funding is not part of it.
    pub realized_pnl: Notional,
    pub fees: Notional,
    /// Funding received less funding paid.
    pub funding: Notional,
    pub max_drawdown: Notional,
    pub metrics: Metrics,
    /// The return of each period of the run's interval.
    pub returns: Vec<f64>,
    /// Orders not accepted, by the risk gate or the venue.
    pub refusals: Vec<Rejection>,
    /// Times the venue closed positions for want of margin.
    pub liquidations: usize,
    /// Final state of every order the order manager took.
    pub orders: BTreeMap<ClientOrderId, OrderState>,
    /// Differences between the order manager's book and the venue's ledger. None, unless the
    /// simulator is wrong.
    pub breaks: Vec<Break>,
    pub anomalies: Vec<Anomaly>,
    /// What a reader of the figures should be told.
    pub warnings: Vec<String>,
    /// Covers every record of the run: equal for equal inputs, seed and strategy.
    pub journal_hash: Hash,
    pub journal: Vec<Record>,
}

impl SimResult {
    pub fn order_state(&self, id: &ClientOrderId) -> Option<OrderState> {
        self.orders.get(id).copied()
    }
}

enum Item {
    Market(usize),
    Report(Report),
    Deliver(usize),
    Request(Request),
    Open(usize),
}

#[derive(Default)]
struct Queue {
    items: BTreeMap<(Time, u8, u64), Item>,
    pushed: u64,
}

impl Queue {
    fn push(&mut self, time: Time, phase: u8, item: Item) {
        self.pushed += 1;
        self.items.insert((time, phase, self.pushed), item);
    }

    fn pop(&mut self) -> Option<((Time, u8), Item)> {
        self.items
            .pop_first()
            .map(|((time, phase, _), item)| ((time, phase), item))
    }

    fn next_is(&self, time: Time, phase: u8) -> bool {
        self.items
            .first_key_value()
            .is_some_and(|((t, p, _), _)| (*t, *p) == (time, phase))
    }
}

struct Engine<'a> {
    config: &'a SimConfig,
    data: Vec<&'a Event>,
    world: World,
    log: Arc<SimLog>,
    today: Arc<Mutex<NaiveDate>>,
    queue: Queue,
    rng: Rng,
    data_channel: Channel,
    order_channel: Channel,
    report_channel: Channel,
    /// The last instant at which a bar opened.
    opened: Option<Time>,
    equity: Vec<EquityPoint>,
    peak: Notional,
    max_drawdown: Notional,
    fill_days: BTreeSet<NaiveDate>,
}

fn oms_error(error: impl std::fmt::Display) -> SimError {
    SimError::Oms(error.to_string())
}

fn system() -> Actor {
    Actor::new(ActorKind::System, "apex-sim")
}

/// Run `strategy` over `data`.
pub fn simulate<S: Strategy + ?Sized>(
    config: &SimConfig,
    data: &[Event],
    strategy: &mut S,
) -> Result<SimResult, SimError> {
    let data = check::run(config, data)?;
    let mut engine = Engine::start(config, data)?;
    engine.run(strategy)?;
    engine.finish()
}

impl<'a> Engine<'a> {
    fn start(config: &'a SimConfig, data: Vec<&'a Event>) -> Result<Self, SimError> {
        let start = data
            .iter()
            .map(|event| event.begins())
            .min()
            .unwrap_or_default();
        let today = Arc::new(Mutex::new(config.calendar.date_of(start)));
        let log = Arc::new(SimLog::new());
        log.set_time(start);
        let header = check::header(config, &data)?;
        log_append(&log, "sim.run", header)?;
        let clock: Clock = {
            let today = today.clone();
            Arc::new(move || *today.lock().unwrap_or_else(PoisonError::into_inner))
        };
        let limits = config.limits.clone();
        let oms = ready(Oms::open(log.clone(), OmsConfig { limits }, clock))?.map_err(oms_error)?;
        ready(oms.adjust_cash(VENUE, config.initial_cash, "initial capital", system()))?
            .map_err(oms_error)?;
        let exchange = Exchange::new(
            config.instruments.clone(),
            config.fees.clone(),
            config.initial_cash,
            start,
        );
        let world = World {
            specs: config.instruments.clone(),
            oms,
            venue: SimVenue::new(exchange),
            views: config.instruments.iter().map(|_| View::default()).collect(),
            now: start,
            trade_from: config.trade_from,
            actor: Actor::new(ActorKind::Strategy, config.strategy_name.clone()),
            orders_made: 0,
            failure: None,
        };
        let mut queue = Queue::default();
        for (i, event) in data.iter().enumerate() {
            queue.push(event.time, phase::MARKET, Item::Market(i));
            if let Data::Bar(bar) = &event.data {
                queue.push(bar.open_time, phase::OPEN, Item::Open(i));
            }
        }
        Ok(Self {
            config,
            data,
            world,
            log,
            today,
            queue,
            rng: Rng::new(config.seed),
            data_channel: Channel::new(),
            order_channel: Channel::new(),
            report_channel: Channel::new(),
            opened: None,
            equity: Vec::new(),
            peak: config.initial_cash,
            max_drawdown: Notional::ZERO,
            fill_days: BTreeSet::new(),
        })
    }

    fn set_time(&mut self, now: Time) {
        let day = self.config.calendar.date_of(now);
        self.world.now = now;
        self.log.set_time(now);
        *self.today.lock().unwrap_or_else(PoisonError::into_inner) = day;
        let mut exchange = self.world.venue.exchange();
        exchange.now = now;
        exchange.day = day;
    }

    fn run<S: Strategy + ?Sized>(&mut self, strategy: &mut S) -> Result<(), SimError> {
        let mut instant = (None, 0usize);
        while let Some(((time, at), item)) = self.queue.pop() {
            if instant.0 != Some(time) {
                instant = (Some(time), 0);
                self.set_time(time);
            }
            // Market data is finite; only what answers a strategy can go round.
            if matches!(item, Item::Report(_) | Item::Request(_)) {
                instant.1 += 1;
                if instant.1 > INSTANT_LIMIT {
                    return Err(SimError::Runaway(time));
                }
            }
            match item {
                Item::Market(i) => {
                    self.market(i)?;
                    // Everything the venue learns at one instant, then margin and equity.
                    if !self.queue.next_is(time, phase::MARKET) {
                        self.observe(time)?;
                    }
                }
                Item::Open(i) => {
                    self.opened = Some(time);
                    let event = self.data[i];
                    if let Data::Bar(bar) = &event.data {
                        self.world
                            .venue
                            .exchange()
                            .bar_open(event.instrument, bar)?;
                    }
                }
                Item::Report(report) => {
                    if let Some(update) = self.apply(report)? {
                        let mut context = Context {
                            world: &mut self.world,
                        };
                        strategy.on_order(&mut context, &update);
                    }
                }
                Item::Deliver(first) => self.deliver(strategy, time, at, first)?,
                Item::Request(request) => self.world.venue.exchange().receive(request)?,
            }
            self.dispatch();
            if let Some(failure) = self.world.failure.take() {
                return Err(failure);
            }
        }
        Ok(())
    }

    /// Market data reaches the venue, and sets off towards the strategy.
    fn market(&mut self, i: usize) -> Result<(), SimError> {
        let event = self.data[i];
        let now = self.world.now;
        {
            let mut exchange = self.world.venue.exchange();
            match &event.data {
                Data::Bar(bar) => {
                    // What a bar did belongs to the day it ended.
                    exchange.day = self.config.calendar.date_ending(now);
                    let done = exchange.bar_close(event.instrument, bar);
                    exchange.day = self.config.calendar.date_of(now);
                    done?;
                }
                Data::Trade { price, qty, .. } => exchange.print(event.instrument, *price, *qty)?,
                Data::Quote(quote) => exchange.quote(event.instrument, quote)?,
                Data::Book(update) => exchange.depth(event.instrument, update)?,
                Data::Funding { rate } => exchange.funding(event.instrument, *rate)?,
            }
        }
        let latency = self.config.latency;
        let arrives = self
            .data_channel
            .arrival(now, latency.data, latency.jitter, &mut self.rng);
        self.queue.push(arrives, phase::DELIVER, Item::Deliver(i));
        Ok(())
    }

    fn observe(&mut self, time: Time) -> Result<(), SimError> {
        let (called, equity) = {
            let mut exchange = self.world.venue.exchange();
            (exchange.check_margin()?, exchange.equity()?)
        };
        if called {
            let payload = json!({ "equity_after": equity });
            log_append(&self.log, "sim.liquidation", payload)?;
        }
        if self.config.trade_from.is_some_and(|from| time <= from) {
            return Ok(());
        }
        self.peak = self.peak.max(equity);
        let drawdown = self.peak.checked_sub(equity).ok_or(SimError::Arithmetic)?;
        self.max_drawdown = self.max_drawdown.max(drawdown);
        self.equity.push(EquityPoint {
            time,
            equity,
            drawdown,
        });
        Ok(())
    }

    /// Everything that reaches the strategy at one instant is in its view before it is asked.
    fn deliver<S: Strategy + ?Sized>(
        &mut self,
        strategy: &mut S,
        time: Time,
        at: u8,
        first: usize,
    ) -> Result<(), SimError> {
        let mut arrived = vec![first];
        while self.queue.next_is(time, at) {
            if let Some((_, Item::Deliver(i))) = self.queue.pop() {
                arrived.push(i);
            }
        }
        for i in &arrived {
            let event = self.data[*i];
            self.world.views[event.instrument].apply(&event.data);
        }
        for i in arrived {
            let mut context = Context {
                world: &mut self.world,
            };
            strategy.on_data(&mut context, self.data[i]);
            self.dispatch();
        }
        Ok(())
    }

    /// Send on its way whatever has been said to or by the venue.
    fn dispatch(&mut self) {
        let (requests, reports) = {
            let mut exchange = self.world.venue.exchange();
            (
                std::mem::take(&mut exchange.requests),
                std::mem::take(&mut exchange.reports),
            )
        };
        let (now, latency) = (self.world.now, self.config.latency);
        for request in requests {
            let arrives =
                self.order_channel
                    .arrival(now, latency.order, latency.jitter, &mut self.rng);
            self.queue
                .push(arrives, phase::REQUEST, Item::Request(request));
        }
        for report in reports {
            let arrives =
                self.report_channel
                    .arrival(now, latency.report, latency.jitter, &mut self.rng);
            let at = if self.opened == Some(arrives) {
                phase::REPORT_AFTER_OPEN
            } else {
                phase::REPORT
            };
            self.queue.push(arrives, at, Item::Report(report));
        }
    }

    /// A report reaches the order manager. Returns what to tell the strategy.
    fn apply(&mut self, report: Report) -> Result<Option<OrderUpdate>, SimError> {
        let oms = &self.world.oms;
        match report {
            Report::Fill {
                instrument,
                contracts,
                fill,
            } => {
                self.fill_days.extend(fill.day);
                let update = OrderUpdate::Filled {
                    client_order_id: fill.client_order_id.clone(),
                    instrument,
                    side: fill.side,
                    quantity: contracts,
                    price: fill.price,
                    fee: fill.fee,
                };
                let outcome = ready(oms.record_fill(VENUE, *fill, system()))?.map_err(oms_error)?;
                if outcome != FillOutcome::Counted {
                    return Err(SimError::Oms(format!(
                        "a fill was not counted: {outcome:?}"
                    )));
                }
                Ok(Some(update))
            }
            Report::Order {
                client_order_id,
                change,
            } => {
                use apex_model::OrderEvent;
                let update = match &change {
                    OrderEvent::Cancelled => Some(OrderUpdate::Cancelled {
                        client_order_id: client_order_id.clone(),
                    }),
                    OrderEvent::CancelRejected { .. } => Some(OrderUpdate::CancelRejected {
                        client_order_id: client_order_id.clone(),
                    }),
                    OrderEvent::Rejected { reason } => Some(OrderUpdate::Rejected {
                        client_order_id: client_order_id.clone(),
                        reason: reason.clone(),
                    }),
                    _ => None,
                };
                ready(oms.report(VENUE, &client_order_id, change, system()))?.map_err(oms_error)?;
                Ok(update)
            }
            Report::Funding { instrument, amount } => {
                let reason = format!("funding on {}", self.world.specs[instrument].name());
                ready(oms.adjust_cash(VENUE, amount, &reason, system()))?.map_err(oms_error)?;
                Ok(None)
            }
        }
    }

    fn finish(self) -> Result<SimResult, SimError> {
        let oms = &self.world.oms;
        let exchange = self.world.venue.exchange();
        let final_equity = exchange.equity()?;
        let realized_pnl = self
            .fill_days
            .iter()
            .try_fold(Notional::ZERO, |sum, day| {
                sum.checked_add(oms.realized_pnl(VENUE, *day))
            })
            .ok_or(SimError::Arithmetic)?;
        let snapshot = exchange.snapshot()?;
        let breaks = oms
            .compare(VENUE, &snapshot, Notional::ZERO)
            .map_err(oms_error)?;
        let mut orders = BTreeMap::new();
        for number in 1..=self.world.orders_made {
            let id = client_order_id(number)?;
            if let Some(record) = oms.order(&id) {
                orders.insert(id, record.life.state());
            }
        }
        let (returns, metrics) = of_run(
            self.config.initial_cash,
            &self.equity,
            &self.config.calendar,
            self.config.interval,
        );
        let held: Vec<_> = exchange.positions.iter().map(|q| q.to_string()).collect();
        let summary = json!({
            "final_equity": final_equity,
            "cash": exchange.cash,
            "positions": held,
            "fills": exchange.fills.len(),
            "fees": exchange.fees_paid,
            "funding": exchange.funding_paid,
        });
        log_append(&self.log, "sim.end", summary)?;
        let mut warnings = exchange.warnings();
        let calendar = &self.config.calendar;
        let unexpected: BTreeSet<NaiveDate> = self
            .equity
            .iter()
            .map(|point| calendar.date_ending(point.time))
            .filter(|day| !calendar.is_trading_day(*day))
            .collect();
        if let Some(first) = unexpected.first() {
            warnings.push(format!(
                "data falls on {} day(s) the calendar does not trade, the first {first}; \
                 annualisation takes the calendar at its word",
                unexpected.len()
            ));
        }
        Ok(SimResult {
            fills: exchange.fills.clone(),
            equity: self.equity,
            initial_cash: self.config.initial_cash,
            final_equity,
            cash: exchange.cash,
            positions: exchange.positions.clone(),
            realized_pnl,
            fees: exchange.fees_paid,
            funding: exchange.funding_paid,
            max_drawdown: self.max_drawdown,
            metrics,
            returns,
            refusals: exchange.rejections.clone(),
            liquidations: exchange.liquidations,
            orders,
            breaks,
            anomalies: oms.anomalies(),
            warnings,
            journal_hash: self.log.head(),
            journal: self.log.records(),
        })
    }
}

/// A record of the run's own. Nothing waits for it.
fn log_append(log: &SimLog, kind: &str, payload: serde_json::Value) -> Result<(), SimError> {
    apex_oms::EventLog::append(log, NewEvent::new(system(), kind, payload))
        .map(drop)
        .map_err(oms_error)
}
