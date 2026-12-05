//! What a strategy is told and what it can do. Everything it can read here was delivered to it
//! before now: it is never given the data a run is made of.

use crate::venue::{SimVenue, VENUE};
use crate::{num, Bar, Data, Event, InstrumentSpec, Quote, SimError, Time};
use apex_journal::Actor;
use apex_md::{EventKind, L2Book};
use apex_model::{ClientOrderId, Notional, OrderState, Px, Qty};
use apex_oms::{CancelOutcome, NewOrder, Oms, OmsError, OrderKind, Outcome, Refusal, Side};
use std::future::Future;
use std::pin::pin;
use std::task::{Poll, Waker};

/// News about an order, as the order manager records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderUpdate {
    Filled {
        /// `None` for a position the venue closed itself.
        client_order_id: Option<ClientOrderId>,
        instrument: usize,
        side: Side,
        /// In contracts.
        quantity: Qty,
        price: Px,
        fee: Notional,
    },
    Cancelled {
        client_order_id: ClientOrderId,
    },
    CancelRejected {
        client_order_id: ClientOrderId,
    },
    /// Refused by the venue after it was sent.
    Rejected {
        client_order_id: ClientOrderId,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SubmitError {
    #[error("trading has not started: the run is warming up")]
    Warmup,
    #[error("no such instrument")]
    Instrument,
    /// By the order manager's risk gate; nothing was sent.
    #[error("risk check failed: {0}")]
    Refused(Refusal),
    #[error("refused by the venue: {0}")]
    Venue(String),
    #[error("{0}")]
    Failed(String),
}

/// An order of the strategy's that may be working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingOrder {
    pub client_order_id: ClientOrderId,
    pub side: Side,
    /// In contracts.
    pub quantity: Qty,
    pub remaining: Qty,
    pub kind: OrderKind,
    pub state: OrderState,
}

pub trait Strategy {
    /// Market data has arrived. `ctx` already holds it.
    fn on_data(&mut self, ctx: &mut Context<'_>, event: &Event);

    fn on_order(&mut self, _ctx: &mut Context<'_>, _update: &OrderUpdate) {}
}

impl<F: FnMut(&mut Context<'_>, &Event)> Strategy for F {
    fn on_data(&mut self, ctx: &mut Context<'_>, event: &Event) {
        self(ctx, event)
    }
}

/// What has been delivered about one instrument.
#[derive(Default)]
pub(crate) struct View {
    bars: Vec<Bar>,
    last: Option<Px>,
    traded: bool,
    quote: Quote,
    book: L2Book,
}

fn mid(bid: Px, ask: Px) -> Option<Px> {
    Some(Px::from_raw(bid.raw().checked_add(ask.raw())? / 2))
}

impl View {
    pub fn apply(&mut self, data: &Data) {
        match data {
            Data::Bar(bar) => {
                self.last = Some(bar.close);
                self.bars.push(bar.clone());
            }
            Data::Trade { price, .. } => {
                self.traded = true;
                self.last = Some(*price);
            }
            Data::Quote(quote) => {
                self.quote = *quote;
                if let (Some(bid), Some(ask), false) = (quote.bid, quote.ask, self.traded) {
                    self.last = mid(bid.price, ask.price);
                }
            }
            Data::Book(event) => {
                self.book.apply(event);
                if let (EventKind::Trade, Some(price)) = (event.kind(), event.price()) {
                    self.traded = true;
                    self.last = Some(price);
                } else if !self.traded {
                    if let (Some(bid), Some(ask)) = (self.book.best_bid(), self.book.best_ask()) {
                        self.last = mid(bid.price, ask.price);
                    }
                }
            }
            Data::Funding { .. } => {}
        }
    }
}

/// Everything a strategy's actions reach.
pub(crate) struct World {
    pub specs: Vec<InstrumentSpec>,
    pub oms: Oms,
    pub venue: SimVenue,
    pub views: Vec<View>,
    pub now: Time,
    pub trade_from: Option<Time>,
    pub actor: Actor,
    pub orders_made: u64,
    /// Something went wrong that the run cannot continue from.
    pub failure: Option<SimError>,
}

/// Run a future of the order manager. Over a simulated venue and log nothing ever waits.
pub(crate) fn ready<T>(future: impl Future<Output = T>) -> Result<T, SimError> {
    let mut future = pin!(future);
    let mut context = std::task::Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(value) => Ok(value),
        Poll::Pending => Err(SimError::Oms("an order manager call did not finish".into())),
    }
}

pub(crate) fn client_order_id(number: u64) -> Result<ClientOrderId, SimError> {
    ClientOrderId::new(format!("sim{number:017}")).map_err(|e| SimError::Oms(e.to_string()))
}

pub struct Context<'a> {
    pub(crate) world: &'a mut World,
}

impl Context<'_> {
    pub fn now(&self) -> Time {
        self.world.now
    }

    /// False while a run is warming up.
    pub fn can_trade(&self) -> bool {
        self.world
            .trade_from
            .is_none_or(|from| self.world.now >= from)
    }

    pub fn instruments(&self) -> &[InstrumentSpec] {
        &self.world.specs
    }

    /// The bars delivered so far, oldest first.
    pub fn bars(&self, instrument: usize) -> &[Bar] {
        self.world
            .views
            .get(instrument)
            .map_or(&[], |view| &view.bars)
    }

    /// The last bar close or trade delivered, or failing any trade the middle of the market.
    pub fn last_price(&self, instrument: usize) -> Option<Px> {
        self.world.views.get(instrument)?.last
    }

    pub fn quote(&self, instrument: usize) -> Quote {
        self.world
            .views
            .get(instrument)
            .map(|view| view.quote)
            .unwrap_or_default()
    }

    /// The depth book as delivered.
    pub fn book(&self, instrument: usize) -> Option<&L2Book> {
        self.world.views.get(instrument).map(|view| &view.book)
    }

    /// The position in contracts, as far as reports have reached the order manager.
    pub fn position(&self, instrument: usize) -> Qty {
        let Some(spec) = self.world.specs.get(instrument) else {
            return Qty::ZERO;
        };
        let units = self.world.oms.position(VENUE, &spec.name()).quantity;
        num::contracts(units, spec.multiplier).unwrap_or_default()
    }

    /// The order manager's cash book.
    pub fn cash(&self) -> Notional {
        self.world.oms.cash(VENUE)
    }

    /// Cash and every position at the last price delivered. `None` if out of range.
    pub fn equity(&self) -> Option<Notional> {
        let mut equity = self.cash();
        for (i, spec) in self.world.specs.iter().enumerate() {
            let held = self.world.oms.position(VENUE, &spec.name());
            if held.quantity.is_zero() {
                continue;
            }
            let value = match self.last_price(i) {
                Some(price) => num::notional(price, held.quantity)?,
                // Filled before its first price got here: at cost.
                None => held.cost,
            };
            equity = equity.checked_add(value)?;
        }
        Some(equity)
    }

    pub fn order_state(&self, id: &ClientOrderId) -> Option<OrderState> {
        self.world.oms.order(id).map(|record| record.life.state())
    }

    /// The orders of one instrument that may be working, oldest first.
    pub fn working(&self, instrument: usize) -> Vec<WorkingOrder> {
        let Some(spec) = self.world.specs.get(instrument) else {
            return Vec::new();
        };
        let name = spec.name();
        let contracts = |units| num::contracts(units, spec.multiplier).unwrap_or_default();
        self.world
            .oms
            .pending_lookups()
            .into_iter()
            .filter_map(|pending| self.world.oms.order(&pending.client_order_id))
            .filter(|record| record.order.instrument == name)
            .map(|record| WorkingOrder {
                client_order_id: record.life.client_order_id().clone(),
                side: record.order.side,
                quantity: contracts(record.life.quantity()),
                remaining: contracts(record.life.remaining()),
                kind: record.order.kind,
                state: record.life.state(),
            })
            .collect()
    }

    /// Send an order of `quantity` contracts through the order manager.
    pub fn submit(
        &mut self,
        instrument: usize,
        side: Side,
        quantity: Qty,
        kind: OrderKind,
    ) -> Result<ClientOrderId, SubmitError> {
        if !self.can_trade() {
            return Err(SubmitError::Warmup);
        }
        let mark = self.last_price(instrument);
        let world = &mut *self.world;
        let spec = world.specs.get(instrument).ok_or(SubmitError::Instrument)?;
        let units = num::units(quantity, spec.multiplier)
            .ok_or_else(|| SubmitError::Failed("the quantity is out of range".into()))?;
        let failed = |e: SimError| SubmitError::Failed(e.to_string());
        world.orders_made += 1;
        let id = client_order_id(world.orders_made).map_err(failed)?;
        let order = NewOrder {
            client_order_id: id.clone(),
            instrument: spec.name(),
            side,
            quantity: units,
            kind,
            params: Default::default(),
        };
        let sent = ready(
            world
                .oms
                .submit(&world.venue, order, mark, world.actor.clone()),
        )
        .map_err(failed)?;
        match sent {
            Ok(submitted) => match submitted.outcome {
                Outcome::Accepted(_) => Ok(id),
                Outcome::Refused(reason) => Err(SubmitError::Venue(reason)),
                Outcome::Unknown(reason) => Err(SubmitError::Failed(reason)),
            },
            Err(OmsError::Refused(refusal)) => {
                let reason = refusal.to_string();
                world.venue.exchange().refused(instrument, id, reason);
                Err(SubmitError::Refused(refusal))
            }
            Err(error) => {
                world.failure = Some(SimError::Oms(error.to_string()));
                Err(SubmitError::Failed(error.to_string()))
            }
        }
    }

    /// Ask for an order to be cancelled. It can still fill until the request arrives.
    pub fn cancel(&mut self, id: &ClientOrderId) -> Result<(), SubmitError> {
        let world = &mut *self.world;
        let asked = ready(world.oms.cancel(&world.venue, id, world.actor.clone()))
            .map_err(|e| SubmitError::Failed(e.to_string()))?;
        match asked {
            Ok(cancellation) => match cancellation.outcome {
                CancelOutcome::Requested => Ok(()),
                CancelOutcome::Refused(reason) => Err(SubmitError::Venue(reason)),
                CancelOutcome::Unknown(reason) => Err(SubmitError::Failed(reason)),
            },
            Err(error) => Err(SubmitError::Failed(error.to_string())),
        }
    }
}
