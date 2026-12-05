//! The order manager: one lock around the state, the journal in front of every venue call.
//!
//! The lock is held to decide, record and apply, and never across an `await`, so the order of the
//! records in the journal is the order of the changes. A change is visible before its record is
//! durable; that is safe because nothing is sent before its own record is durable, and the journal
//! never makes a record durable ahead of an earlier one.

use crate::event::{Event, Trade, PREFIX};
use crate::state::{ApplyError, Change, State};
use crate::{kill, reconcile, risk};
use crate::{
    Anomaly, Break, BrokerSnapshot, CommitFuture, EventLog, Exposure, FillReport, FlattenCommand,
    Halt, KillCommand, KillLevel, KillPlan, NewOrder, OmsError, OrderKind, OrderRecord, Position,
    Receipt, RiskLimits, Venue, VenueError, VenueState, ORDER_VENUES,
};
use apex_journal::{Actor, ActorKind, JournalError, NewEvent, Record};
use apex_model::{
    ClientOrderId, Notional, OrderEvent, OrderState, Px, Qty, TransitionError, VenueOrderId,
};
use chrono::NaiveDate;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The current trading day, as the host defines it.
pub type Clock = Arc<dyn Fn() -> NaiveDate + Send + Sync>;

#[derive(Debug, Clone)]
pub struct OmsConfig {
    pub limits: RiskLimits,
}

/// What the venue said to an order that was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Accepted(VenueOrderId),
    Refused(String),
    /// It may be working. Look it up; do not send it again.
    Unknown(String),
}

/// An order that was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submitted {
    pub client_order_id: ClientOrderId,
    pub outcome: Outcome,
    /// Set when the outcome could not be put on record.
    pub journal_error: Option<String>,
}

/// What a venue report did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Recorded,
    /// Already known; nothing changed.
    Duplicate,
}

/// What a fill report did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillOutcome {
    /// Counted in the book and, when it belongs to an order, in the order.
    Counted,
    /// Counted in the book earlier; now attached to its order as well.
    Linked,
    /// Counted before; nothing changed.
    Duplicate,
    /// Counted in the book, but the order it names cannot take it.
    Unmatched(String),
    /// The trade id was already used with other figures. Not counted.
    Conflict(String),
}

/// What the venue said to a cancel request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelOutcome {
    /// Taken. The order is cancelled when the venue reports it.
    Requested,
    Refused(String),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cancellation {
    pub outcome: CancelOutcome,
    /// Set when the request or its answer could not be put on record.
    pub journal_error: Option<String>,
}

/// An order that may be working, to be looked up at its venue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLookup {
    pub venue: String,
    pub client_order_id: ClientOrderId,
    pub venue_order_id: Option<VenueOrderId>,
    pub state: OrderState,
}

/// What looking an order up achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The venue did not find it. That proves nothing, and nothing changed.
    NotFound,
    Updated(OrderState),
    /// The venue has more filled than the trades it listed. The order stays as it is, keeping
    /// its room, until they are seen.
    MissingTrades(Qty),
}

struct Core {
    state: State,
    /// Why nothing more can be recorded.
    unavailable: Option<String>,
    /// A kill that is in force and found no room in the journal. It goes in before anything
    /// else, so that nothing later can be on record without it.
    owed: Option<NewEvent>,
}

/// What applying one order event led to.
enum Step {
    Duplicate,
    Recorded(CommitFuture),
    /// It does not fit the order. The commit is of the anomaly, if it was new.
    Contradiction(TransitionError, Option<CommitFuture>),
}

/// The order manager. There must be only one per journal.
pub struct Oms {
    log: Arc<dyn EventLog>,
    config: OmsConfig,
    clock: Clock,
    core: Mutex<Core>,
}

fn own_actor() -> Actor {
    Actor::new(ActorKind::System, "apex-oms")
}

fn usable_name(what: &str, name: &str) -> Result<(), OmsError> {
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(OmsError::Invalid(format!(
            "{what} is 1 to 128 bytes without control characters"
        )));
    }
    Ok(())
}

fn explained(reason: &str) -> Result<(), OmsError> {
    if reason.trim().is_empty() {
        return Err(OmsError::Invalid("an adjustment needs a reason".into()));
    }
    Ok(())
}

impl From<ApplyError> for OmsError {
    fn from(error: ApplyError) -> Self {
        match error {
            ApplyError::UnknownOrder(id) => OmsError::UnknownOrder(id),
            ApplyError::DuplicateOrder(id) => OmsError::DuplicateOrder(id),
            ApplyError::Transition(error) => OmsError::Transition(error),
            other => OmsError::Invalid(other.to_string()),
        }
    }
}

/// Whether an order already says what this event would tell it.
fn already_known(record: &OrderRecord, event: &OrderEvent) -> bool {
    let state = record.life.state();
    match event {
        OrderEvent::Ack { venue_order_id } => record.life.venue_order_id() == Some(venue_order_id),
        OrderEvent::Cancelled => state == OrderState::Cancelled,
        OrderEvent::Rejected { .. } => state == OrderState::Rejected,
        OrderEvent::Expired => state == OrderState::Expired,
        // There is no cancel waiting for this answer.
        OrderEvent::CancelRejected { .. } => state != OrderState::PendingCancel,
        OrderEvent::Amended { quantity } => record.life.quantity() == *quantity,
        _ => false,
    }
}

fn replayed(log: &dyn EventLog) -> Result<State, OmsError> {
    let mut state = State::default();
    let mut failure = None;
    let mut apply = |record: Record| {
        if failure.is_some() || !record.kind.starts_with(PREFIX) {
            return;
        }
        let applied = serde_json::from_value::<Event>(record.payload)
            .map_err(|e| e.to_string())
            .and_then(|event| {
                if event.kind() != record.kind {
                    return Err(format!("the payload is not a '{}'", record.kind));
                }
                state.prepare(&event).map_err(|e| e.to_string())
            });
        match applied {
            Ok(change) => state.install(change),
            Err(detail) => {
                failure = Some(OmsError::History {
                    seq: record.seq,
                    detail,
                })
            }
        }
    };
    log.replay(&mut apply)?;
    match failure {
        Some(failure) => Err(failure),
        None => Ok(state),
    }
}

fn encode(actor: Actor, event: &Event) -> Result<NewEvent, OmsError> {
    let payload = serde_json::to_value(event).map_err(|e| OmsError::Invalid(e.to_string()))?;
    Ok(NewEvent::new(actor, event.kind(), payload))
}

impl Oms {
    /// Rebuild the state from the journal. Blocks while the journal is read.
    pub async fn open(
        log: Arc<dyn EventLog>,
        config: OmsConfig,
        clock: Clock,
    ) -> Result<Oms, OmsError> {
        // Once this is durable, so is everything appended before it, and replay sees it all.
        log.append(encode(own_actor(), &Event::Opened)?)?.await?;
        let state = replayed(log.as_ref())?;
        let oms = Oms {
            log,
            config,
            clock,
            core: Mutex::new(Core {
                state,
                unavailable: None,
                owed: None,
            }),
        };
        oms.recover().await?;
        Ok(oms)
    }

    /// What a restart has to put on record: whatever was being sent is now of unknown outcome,
    /// and a loss that calls for a halt gets one.
    async fn recover(&self) -> Result<(), OmsError> {
        let last = {
            let mut core = self.lock();
            let mut last = None;
            let interrupted: Vec<_> = core
                .state
                .working_orders()
                .filter(|record| record.life.state() == OrderState::Submitting)
                .map(|record| record.life.client_order_id().clone())
                .collect();
            for client_order_id in interrupted {
                let event = Event::Order {
                    client_order_id,
                    change: OrderEvent::OutcomeUnknown {
                        reason: "APEX stopped while the order was being submitted".into(),
                    },
                };
                last = Some(self.record(&mut core, own_actor(), &event)?);
            }
            let accounts: Vec<_> = core.state.accounts.keys().cloned().collect();
            for venue in accounts {
                if let Some(tripped) = self.trip_if_breached(&mut core, &venue) {
                    last = Some(tripped?);
                }
            }
            last
        };
        match last {
            Some(commit) => self.durable(commit).await,
            None => Ok(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn available(core: &Core) -> Result<(), OmsError> {
        match &core.unavailable {
            Some(reason) => Err(OmsError::Unavailable(reason.clone())),
            None => Ok(()),
        }
    }

    fn append(
        &self,
        core: &mut Core,
        actor: Actor,
        event: &Event,
    ) -> Result<CommitFuture, OmsError> {
        Self::available(core)?;
        if let Some(owed) = core.owed.clone() {
            // Not awaited: the commit of anything after it covers it.
            drop(self.enqueue(core, owed)?);
            core.owed = None;
        }
        self.enqueue(core, encode(actor, event)?)
    }

    fn enqueue(&self, core: &mut Core, event: NewEvent) -> Result<CommitFuture, OmsError> {
        self.log.append(event).map_err(|error| {
            if matches!(error, JournalError::Poisoned(_) | JournalError::Closed) {
                core.unavailable = Some(error.to_string());
            }
            error.into()
        })
    }

    /// Write the record of a prepared change, then make the change. Nothing happens if the journal
    /// will not take it.
    fn commit(
        &self,
        core: &mut Core,
        actor: Actor,
        event: &Event,
        change: Change,
    ) -> Result<CommitFuture, OmsError> {
        let commit = self.append(core, actor, event)?;
        core.state.install(change);
        Ok(commit)
    }

    fn record(
        &self,
        core: &mut Core,
        actor: Actor,
        event: &Event,
    ) -> Result<CommitFuture, OmsError> {
        let change = core.state.prepare(event)?;
        self.commit(core, actor, event, change)
    }

    /// Make a change that only tightens, whether or not the journal will take its record.
    fn force(
        &self,
        core: &mut Core,
        actor: Actor,
        event: &Event,
    ) -> Result<CommitFuture, OmsError> {
        let change = core.state.prepare(event)?;
        let commit = self.append(core, actor, event);
        core.state.install(change);
        commit
    }

    /// Halt an account whose day's loss has reached the limit, if it is not halted already.
    fn trip_if_breached(
        &self,
        core: &mut Core,
        venue: &str,
    ) -> Option<Result<CommitFuture, OmsError>> {
        let limit = self.config.limits.max_daily_loss?;
        let today = (self.clock)();
        if core.state.recorded_trip(venue, today).is_some() {
            return None;
        }
        let trip = core.state.breach(venue, today, limit)?;
        let event = Event::LossHalt {
            venue: venue.to_string(),
            day: trip.day,
            loss: trip.loss,
            limit: trip.limit,
        };
        Some(self.force(core, own_actor(), &event))
    }

    /// Wait for a record to reach stable storage. If it cannot, the state in memory is ahead of
    /// the journal and the manager takes no more orders.
    async fn durable(&self, commit: CommitFuture) -> Result<(), OmsError> {
        match commit.await {
            Ok(_) => Ok(()),
            Err(error) => {
                self.lock()
                    .unavailable
                    .get_or_insert_with(|| error.to_string());
                Err(error.into())
            }
        }
    }

    /// Apply one lifecycle event to an order. A repeat is not recorded; a contradiction is
    /// recorded as an anomaly.
    fn step(
        &self,
        core: &mut Core,
        actor: Actor,
        id: &ClientOrderId,
        event: OrderEvent,
    ) -> Result<Step, OmsError> {
        let record = core.state.order(id)?;
        if already_known(record, &event) {
            return Ok(Step::Duplicate);
        }
        let venue = record.venue.clone();
        let name = event.name();
        let event = Event::Order {
            client_order_id: id.clone(),
            change: event,
        };
        match core.state.prepare(&event) {
            Ok(change) => Ok(Step::Recorded(self.commit(core, actor, &event, change)?)),
            Err(ApplyError::Transition(error)) => {
                let event = Event::anomaly(Anomaly {
                    venue,
                    client_order_id: Some(id.clone()),
                    detail: format!("'{name}' was reported: {error}"),
                });
                let change = core.state.prepare(&event)?;
                let commit = if change.redundant {
                    None
                } else {
                    Some(self.commit(core, actor, &event, change)?)
                };
                Ok(Step::Contradiction(error, commit))
            }
            Err(other) => Err(other.into()),
        }
    }

    /// Check an order against the limits and, if it passes, send it. The order is on stable
    /// storage before the venue hears of it.
    ///
    /// An `Err` means nothing was sent. An `Ok` means the venue was called, and says how it
    /// answered.
    pub async fn submit(
        &self,
        venue: &dyn Venue,
        order: NewOrder,
        mark: Option<Px>,
        actor: Actor,
    ) -> Result<Submitted, OmsError> {
        let account = venue.id().to_string();
        if !ORDER_VENUES.contains(&account.as_str()) {
            return Err(OmsError::VenueNotAllowed(account));
        }
        usable_name("an instrument", &order.instrument)?;
        let decided = {
            let mut core = self.lock();
            Self::available(&core)?;
            if core.state.orders.contains_key(&order.client_order_id) {
                return Err(OmsError::DuplicateOrder(order.client_order_id));
            }
            let today = (self.clock)();
            let limits = &self.config.limits;
            match risk::assess(&core.state, limits, &account, &order, mark, today) {
                Ok(price) => {
                    let event = Event::Submitted {
                        venue: account,
                        order: order.clone(),
                        valued_at: Some(price),
                        flatten: false,
                    };
                    Ok(self.record(&mut core, actor.clone(), &event)?)
                }
                Err(refusal) => {
                    let event = Event::RiskRejected {
                        venue: account,
                        order: order.clone(),
                        reason: refusal.to_string(),
                    };
                    Err((refusal, self.record(&mut core, actor.clone(), &event)))
                }
            }
        };
        match decided {
            Ok(commit) => self.send(venue, order, commit, actor).await,
            Err((refusal, recorded)) => {
                // The order is refused whether or not that can be written down.
                if let Ok(commit) = recorded {
                    let _ = self.durable(commit).await;
                }
                Err(OmsError::Refused(refusal))
            }
        }
    }

    /// The second half of a submission: wait for the record, call the venue, record the answer.
    async fn send(
        &self,
        venue: &dyn Venue,
        order: NewOrder,
        commit: CommitFuture,
        actor: Actor,
    ) -> Result<Submitted, OmsError> {
        let mut abandoned = Abandoned {
            oms: self,
            id: order.client_order_id.clone(),
            actor: actor.clone(),
            sent: false,
            armed: true,
        };
        if let Err(error) = self.durable(commit).await {
            abandoned.armed = false;
            return Err(error);
        }
        // Things may have changed while the record was being written.
        if let Some((refusal, withdrawn)) = self.withdraw(&order.client_order_id, &actor) {
            abandoned.armed = false;
            // Not sent either way; if this cannot be recorded, the order replays as unknown.
            let _ = self.settled(withdrawn).await;
            return Err(refusal);
        }
        abandoned.sent = true;
        let reply = venue.place(&order).await;
        abandoned.armed = false;
        let (outcome, event) = match reply {
            Ok(venue_order_id) => (
                Outcome::Accepted(venue_order_id.clone()),
                OrderEvent::Ack { venue_order_id },
            ),
            Err(VenueError::Refused(reason)) => (
                Outcome::Refused(reason.clone()),
                OrderEvent::Rejected { reason },
            ),
            Err(VenueError::Unknown(reason)) => (
                Outcome::Unknown(reason.clone()),
                OrderEvent::OutcomeUnknown { reason },
            ),
        };
        let journal_error = self
            .settle(&order.client_order_id, event, actor)
            .await
            .err()
            .map(|error| error.to_string());
        Ok(Submitted {
            client_order_id: order.client_order_id,
            outcome,
            journal_error,
        })
    }

    /// Why an order whose record has just become durable must not be sent after all. One that is
    /// still waiting to be sent is cancelled here.
    fn withdraw(
        &self,
        id: &ClientOrderId,
        actor: &Actor,
    ) -> Option<(OmsError, Result<Step, OmsError>)> {
        let mut core = self.lock();
        let record = match core.state.order(id) {
            Ok(record) => record,
            Err(error) => return Some((error.into(), Ok(Step::Duplicate))),
        };
        let state = record.life.state();
        if state != OrderState::Submitting {
            let changed = format!("order {id} became {state:?} before it could be sent");
            return Some((OmsError::Invalid(changed), Ok(Step::Duplicate)));
        }
        let refusal = if record.flatten {
            let order = &record.order;
            if !matches!(core.state.kill, Some((KillLevel::Flatten, _))) {
                Some(OmsError::Flatten("the kill switch was lifted".into()))
            } else if !core
                .state
                .still_reducing(&record.venue, &order.instrument, order.side)
            {
                Some(OmsError::Flatten(
                    "the position changed before the order could be sent".into(),
                ))
            } else {
                None
            }
        } else {
            let today = (self.clock)();
            core.state
                .halt(&record.venue, today, self.config.limits.max_daily_loss)
                .map(|halt| OmsError::Refused(halt.into()))
        }?;
        let cancelled = self.step(&mut core, actor.clone(), id, OrderEvent::Cancelled);
        Some((refusal, cancelled))
    }

    /// Record the venue's answer to a placement. The venue may have told us more through another
    /// channel before the answer arrived.
    async fn settle(
        &self,
        id: &ClientOrderId,
        event: OrderEvent,
        actor: Actor,
    ) -> Result<(), OmsError> {
        let step = {
            let mut core = self.lock();
            let state = core.state.order(id)?.life.state();
            if matches!(event, OrderEvent::OutcomeUnknown { .. }) && state != OrderState::Submitting
            {
                return Ok(());
            }
            self.step(&mut core, actor, id, event)
        };
        self.settled(step).await
    }

    /// Wait for whatever an order event wrote.
    async fn settled(&self, step: Result<Step, OmsError>) -> Result<(), OmsError> {
        match step? {
            Step::Recorded(commit) | Step::Contradiction(_, Some(commit)) => {
                self.durable(commit).await
            }
            Step::Duplicate | Step::Contradiction(_, None) => Ok(()),
        }
    }

    /// Take a report about an order from its venue, or a positive statement from a person about
    /// it. Trades go to [`record_fill`](Self::record_fill).
    pub async fn report(
        &self,
        venue: &str,
        id: &ClientOrderId,
        event: OrderEvent,
        actor: Actor,
    ) -> Result<Applied, OmsError> {
        if matches!(
            event,
            OrderEvent::Submit
                | OrderEvent::OutcomeUnknown { .. }
                | OrderEvent::RequestCancel
                | OrderEvent::Fill { .. }
        ) {
            return Err(OmsError::Invalid(format!(
                "'{}' cannot be reported",
                event.name()
            )));
        }
        let step = {
            let mut core = self.lock();
            Self::available(&core)?;
            self.owned_by(&core, id, venue)?;
            self.step(&mut core, actor, id, event)?
        };
        match step {
            Step::Duplicate => Ok(Applied::Duplicate),
            Step::Recorded(commit) => {
                self.durable(commit).await?;
                Ok(Applied::Recorded)
            }
            Step::Contradiction(error, commit) => {
                if let Some(commit) = commit {
                    self.durable(commit).await?;
                }
                Err(OmsError::Transition(error))
            }
        }
    }

    fn owned_by(&self, core: &Core, id: &ClientOrderId, venue: &str) -> Result<(), OmsError> {
        let record = core.state.order(id)?;
        if record.venue != venue {
            return Err(OmsError::WrongVenue {
                order: id.clone(),
                venue: record.venue.clone(),
            });
        }
        Ok(())
    }

    /// Take one trade from a venue. It counts once, whatever order the reports arrive in and
    /// however often they repeat.
    pub async fn record_fill(
        &self,
        venue: &str,
        fill: FillReport,
        actor: Actor,
    ) -> Result<FillOutcome, OmsError> {
        usable_name("a venue", venue)?;
        usable_name("an instrument", &fill.instrument)?;
        if !fill.quantity.is_positive() || !fill.price.is_positive() {
            return Err(OmsError::Invalid(format!(
                "trade {} has quantity {} at price {}; both must be positive",
                fill.trade_id, fill.quantity, fill.price
            )));
        }
        let (outcome, commit, tripped) = {
            let mut core = self.lock();
            Self::available(&core)?;
            let today = (self.clock)();
            let event = Event::Fill {
                trade: Trade {
                    venue: venue.to_string(),
                    client_order_id: fill.client_order_id,
                    venue_order_id: fill.venue_order_id,
                    instrument: fill.instrument,
                    side: fill.side,
                    trade_id: fill.trade_id,
                    quantity: fill.quantity,
                    price: fill.price,
                    fee: fill.fee,
                    // A venue's calendar ahead of ours must not move a loss out of sight.
                    day: fill.day.map_or(today, |day| day.min(today)),
                },
            };
            let change = core.state.prepare(&event)?;
            let outcome = change.fill.clone().unwrap_or(FillOutcome::Duplicate);
            let commit = if change.redundant {
                None
            } else {
                Some(self.commit(&mut core, actor, &event, change)?)
            };
            let tripped = self.trip_if_breached(&mut core, venue);
            (outcome, commit, tripped)
        };
        // The halt is written after the trade, so its commit covers both.
        let last = match tripped {
            Some(tripped) => Some(tripped?),
            None => commit,
        };
        if let Some(commit) = last {
            self.durable(commit).await?;
        }
        Ok(outcome)
    }

    pub fn order(&self, id: &ClientOrderId) -> Option<OrderRecord> {
        self.lock().state.orders.get(id).cloned()
    }

    pub fn exposure(&self, venue: &str, instrument: &str) -> Exposure {
        self.lock().state.exposure(venue, instrument)
    }

    pub fn position(&self, venue: &str, instrument: &str) -> Position {
        self.lock()
            .state
            .accounts
            .get(venue)
            .map(|account| account.position(instrument))
            .unwrap_or_default()
    }

    /// Every instrument the account holds a position in.
    pub fn positions(&self, venue: &str) -> BTreeMap<String, Position> {
        self.lock()
            .state
            .accounts
            .get(venue)
            .into_iter()
            .flat_map(|account| &account.positions)
            .filter(|(_, position)| !position.quantity.is_zero())
            .map(|(instrument, position)| (instrument.clone(), *position))
            .collect()
    }

    /// The order a venue knows under `venue_order_id`, working or finished.
    pub fn order_by_venue_id(
        &self,
        venue: &str,
        venue_order_id: &VenueOrderId,
    ) -> Option<OrderRecord> {
        self.lock()
            .state
            .named_order(venue, None, Some(venue_order_id))
            .cloned()
    }

    /// Net money moved on the account by fills, fees and recorded adjustments.
    pub fn cash(&self, venue: &str) -> Notional {
        self.lock()
            .state
            .accounts
            .get(venue)
            .map(|account| account.cash)
            .unwrap_or_default()
    }

    /// Realized P&L of the account on `day`, net of fees.
    pub fn realized_pnl(&self, venue: &str, day: NaiveDate) -> Notional {
        self.lock()
            .state
            .accounts
            .get(venue)
            .map(|account| account.realized_on(day))
            .unwrap_or_default()
    }

    /// [`realized_pnl`](Self::realized_pnl) of the current trading day.
    pub fn daily_pnl(&self, venue: &str) -> Notional {
        self.realized_pnl(venue, (self.clock)())
    }

    /// Everything a venue reported that does not fit the record.
    pub fn anomalies(&self) -> Vec<Anomaly> {
        self.lock().state.anomalies.clone()
    }

    /// Ask the venue to cancel an order. Cancelling reduces risk, so the request goes out
    /// whether or not it can be recorded, and without waiting for the disk.
    pub async fn cancel(
        &self,
        venue: &dyn Venue,
        id: &ClientOrderId,
        actor: Actor,
    ) -> Result<Cancellation, OmsError> {
        let (venue_order_id, requested) = {
            let mut core = self.lock();
            self.owned_by(&core, id, venue.id())?;
            let life = &core.state.order(id)?.life;
            let (state, venue_order_id) = (life.state(), life.venue_order_id().cloned());
            let requested = match state {
                OrderState::Open | OrderState::PartiallyFilled => {
                    Some(self.step(&mut core, actor.clone(), id, OrderEvent::RequestCancel))
                }
                // Asked before and not answered: ask again.
                OrderState::PendingCancel => None,
                other => return Err(OmsError::NotCancellable(other)),
            };
            (venue_order_id, requested)
        };
        let reply = venue.cancel(id, venue_order_id.as_ref()).await;
        let mut journal_error = match requested {
            Some(requested) => self.settled(requested).await.err(),
            None => None,
        };
        let outcome = match reply {
            Ok(()) => CancelOutcome::Requested,
            Err(VenueError::Unknown(reason)) => CancelOutcome::Unknown(reason),
            Err(VenueError::Refused(reason)) => {
                let event = OrderEvent::CancelRejected {
                    reason: reason.clone(),
                };
                let rejected = self.step(&mut self.lock(), actor, id, event);
                let error = self.settled(rejected).await.err();
                journal_error = journal_error.or(error);
                CancelOutcome::Refused(reason)
            }
        };
        Ok(Cancellation {
            outcome,
            journal_error: journal_error.map(|error| error.to_string()),
        })
    }

    /// Every order that may be working, to be looked up at its venue: after a restart, this is
    /// what has to be found out. Nothing is ever sent again.
    pub fn pending_lookups(&self) -> Vec<PendingLookup> {
        self.lock()
            .state
            .working_orders()
            .map(|record| PendingLookup {
                venue: record.venue.clone(),
                client_order_id: record.life.client_order_id().clone(),
                venue_order_id: record.life.venue_order_id().cloned(),
                state: record.life.state(),
            })
            .collect()
    }

    /// Ask the venue about an order by its client order id, and take what it says: the
    /// acknowledgement, the trades, then the state.
    pub async fn resolve(
        &self,
        venue: &dyn Venue,
        id: &ClientOrderId,
        actor: Actor,
    ) -> Result<Resolution, OmsError> {
        let account = venue.id().to_string();
        self.owned_by(&self.lock(), id, &account)?;
        let found = venue.lookup(id).await.map_err(OmsError::Venue)?;
        let Some(found) = found else {
            return Ok(Resolution::NotFound);
        };
        let ack = OrderEvent::Ack {
            venue_order_id: found.venue_order_id.clone(),
        };
        self.report(&account, id, ack, actor.clone()).await?;
        // A larger quantity makes room for the trades; a smaller one has to wait for them.
        if found.quantity > self.life_of(id)?.0 {
            self.follow_amendment(&account, id, found.quantity, actor.clone())
                .await?;
        }
        for mut fill in found.fills {
            fill.client_order_id = Some(id.clone());
            fill.venue_order_id
                .get_or_insert_with(|| found.venue_order_id.clone());
            self.record_fill(&account, fill, actor.clone()).await?;
        }
        let (quantity, filled, _) = self.life_of(id)?;
        let missing = found.filled.checked_sub(filled);
        if let Some(missing) = missing.filter(|missing| missing.is_positive()) {
            let anomaly = Anomaly {
                venue: account,
                client_order_id: Some(id.clone()),
                detail: format!(
                    "the venue reports {} filled, the trades seen add up to {filled}",
                    found.filled
                ),
            };
            self.note(anomaly, actor).await?;
            return Ok(Resolution::MissingTrades(missing));
        }
        if found.quantity < quantity {
            self.follow_amendment(&account, id, found.quantity, actor.clone())
                .await?;
        }
        let last = match found.state {
            VenueState::Working | VenueState::Filled => None,
            VenueState::Cancelled => Some(OrderEvent::Cancelled),
            VenueState::Rejected(reason) => Some(OrderEvent::Rejected { reason }),
            VenueState::Expired => Some(OrderEvent::Expired),
        };
        if let Some(event) = last {
            self.report(&account, id, event, actor).await?;
        }
        Ok(Resolution::Updated(self.life_of(id)?.2))
    }

    /// Take the venue's total quantity, where the order is in a state that can be amended. In any
    /// other state the final state or the trades matter more than the figure.
    async fn follow_amendment(
        &self,
        venue: &str,
        id: &ClientOrderId,
        quantity: Qty,
        actor: Actor,
    ) -> Result<(), OmsError> {
        let (_, filled, state) = self.life_of(id)?;
        if matches!(state, OrderState::Open | OrderState::PartiallyFilled) && quantity > filled {
            let amended = OrderEvent::Amended { quantity };
            self.report(venue, id, amended, actor).await?;
        }
        Ok(())
    }

    /// Quantity, filled quantity and state of an order.
    fn life_of(&self, id: &ClientOrderId) -> Result<(Qty, Qty, OrderState), OmsError> {
        let core = self.lock();
        let life = &core.state.order(id)?.life;
        Ok((life.quantity(), life.filled(), life.state()))
    }

    /// Put an anomaly on record, once.
    async fn note(&self, anomaly: Anomaly, actor: Actor) -> Result<(), OmsError> {
        let commit = {
            let mut core = self.lock();
            let event = Event::anomaly(anomaly);
            let change = core.state.prepare(&event)?;
            if change.redundant {
                return Ok(());
            }
            self.commit(&mut core, actor, &event, change)?
        };
        self.durable(commit).await
    }

    /// Why an account may not send new orders now, if it may not.
    pub fn halt(&self, venue: &str) -> Option<Halt> {
        let core = self.lock();
        let today = (self.clock)();
        core.state
            .halt(venue, today, self.config.limits.max_daily_loss)
    }

    /// Lift a daily loss halt before the day is over. For a person only. The loss stays on the
    /// books; the limit counts again from here.
    pub async fn clear_loss_halt(&self, venue: &str, actor: Actor) -> Result<(), OmsError> {
        let commit = {
            let mut core = self.lock();
            let today = (self.clock)();
            let limit = self.config.limits.max_daily_loss;
            let halted = core.state.recorded_trip(venue, today).is_some()
                || limit.is_some_and(|limit| core.state.breach(venue, today, limit).is_some());
            if !halted {
                return Ok(());
            }
            let event = Event::LossHaltCleared {
                venue: venue.to_string(),
                day: today,
                baseline: core.state.realized_on(venue, today),
            };
            self.record(&mut core, actor, &event)?
        };
        self.durable(commit).await
    }

    /// Turn the kill switch to at least `level`. It is in force on return, whether or not the
    /// journal works, and it never waits for the disk.
    pub fn kill(&self, level: KillLevel, reason: &str, actor: Actor) -> KillPlan {
        let mut core = self.lock();
        let level = core
            .state
            .kill
            .as_ref()
            .map_or(level, |(now, _)| level.max(*now));
        let event = Event::Kill {
            level,
            reason: reason.to_string(),
        };
        let recorded = self.force(&mut core, actor.clone(), &event);
        if matches!(recorded, Err(OmsError::Journal(JournalError::QueueFull))) {
            core.owed = encode(actor, &event).ok();
        }
        KillPlan {
            level,
            commands: kill::commands(&core.state),
            receipt: Receipt(recorded),
        }
    }

    pub fn kill_level(&self) -> Option<KillLevel> {
        self.lock().state.kill.as_ref().map(|(level, _)| *level)
    }

    /// What the kill switch still asks of the host. Take it again after carrying commands out,
    /// until it is empty.
    pub fn kill_commands(&self) -> Vec<KillCommand> {
        kill::commands(&self.lock().state)
    }

    /// Carry out a flatten command: the one way past a halt, and only while the kill switch is at
    /// flatten. The market order can only reduce the position, so it needs no price and no value
    /// limit. It is recorded before it is sent, like any other.
    pub async fn flatten(
        &self,
        venue: &dyn Venue,
        command: &FlattenCommand,
        params: BTreeMap<String, String>,
        actor: Actor,
    ) -> Result<Submitted, OmsError> {
        let account = venue.id().to_string();
        if !ORDER_VENUES.contains(&account.as_str()) {
            return Err(OmsError::VenueNotAllowed(account));
        }
        let refuse = |why: &str| Err(OmsError::Flatten(why.to_string()));
        if account != command.venue {
            return refuse("the command is for another venue");
        }
        let mut order = NewOrder::new(
            command.instrument.clone(),
            command.side,
            command.quantity,
            OrderKind::Market,
        );
        order.params = params;
        let commit = {
            let mut core = self.lock();
            Self::available(&core)?;
            if !matches!(core.state.kill, Some((KillLevel::Flatten, _))) {
                return refuse("the kill switch is not at flatten");
            }
            let fits = core
                .state
                .uncovered(&account, &command.instrument)
                .is_some_and(|(side, free)| {
                    side == command.side
                        && command.quantity.is_positive()
                        && command.quantity <= free
                });
            if !fits {
                return refuse("the order would not simply reduce what is left to close");
            }
            let event = Event::Submitted {
                venue: account,
                order: order.clone(),
                valued_at: None,
                flatten: true,
            };
            self.record(&mut core, actor.clone(), &event)?
        };
        self.send(venue, order, commit, actor).await
    }

    /// Lift the kill switch. For a person only.
    pub async fn resume(&self, actor: Actor) -> Result<(), OmsError> {
        let commit = {
            let mut core = self.lock();
            if core.state.kill.is_none() {
                return Ok(());
            }
            self.record(&mut core, actor, &Event::Resumed)?
        };
        self.durable(commit).await
    }

    /// Correct a position by hand, for what the fills cannot know: holdings from before APEX, a
    /// corporate action, a settled break. `change` is added at `price`; no P&L is realized.
    pub async fn adjust_position(
        &self,
        venue: &str,
        instrument: &str,
        change: Qty,
        price: Px,
        reason: &str,
        actor: Actor,
    ) -> Result<(), OmsError> {
        usable_name("a venue", venue)?;
        usable_name("an instrument", instrument)?;
        explained(reason)?;
        if change.is_zero() || !price.is_positive() {
            return Err(OmsError::Invalid(
                "an adjustment needs a change and a positive price".into(),
            ));
        }
        let event = Event::PositionAdjusted {
            venue: venue.to_string(),
            instrument: instrument.to_string(),
            change,
            price,
            reason: reason.to_string(),
        };
        self.write(actor, event).await
    }

    /// Add to or take from the cash book by hand: an opening balance, a transfer, a charge.
    pub async fn adjust_cash(
        &self,
        venue: &str,
        amount: Notional,
        reason: &str,
        actor: Actor,
    ) -> Result<(), OmsError> {
        usable_name("a venue", venue)?;
        explained(reason)?;
        let event = Event::CashAdjusted {
            venue: venue.to_string(),
            amount,
            reason: reason.to_string(),
        };
        self.write(actor, event).await
    }

    async fn write(&self, actor: Actor, event: Event) -> Result<(), OmsError> {
        let commit = self.record(&mut self.lock(), actor, &event)?;
        self.durable(commit).await
    }

    /// Compare the book and the working orders with a snapshot from the broker, and record what
    /// differs. Neither is changed.
    pub async fn reconcile(
        &self,
        venue: &str,
        snapshot: &BrokerSnapshot,
        cash_tolerance: Notional,
        actor: Actor,
    ) -> Result<Vec<Break>, OmsError> {
        usable_name("a venue", venue)?;
        let (breaks, commit) = {
            let mut core = self.lock();
            let breaks = reconcile::compare(&core.state, venue, snapshot, cash_tolerance)
                .ok_or_else(|| OmsError::Invalid("a snapshot figure is out of range".into()))?;
            let event = Event::Reconciled {
                venue: venue.to_string(),
                breaks: breaks.clone(),
            };
            let commit = self.record(&mut core, actor, &event)?;
            (breaks, commit)
        };
        self.durable(commit).await?;
        Ok(breaks)
    }

    /// What [`reconcile`](Self::reconcile) would report for `snapshot`, without recording it.
    pub fn compare(
        &self,
        venue: &str,
        snapshot: &BrokerSnapshot,
        cash_tolerance: Notional,
    ) -> Result<Vec<Break>, OmsError> {
        usable_name("a venue", venue)?;
        reconcile::compare(&self.lock().state, venue, snapshot, cash_tolerance)
            .ok_or_else(|| OmsError::Invalid("a snapshot figure is out of range".into()))
    }

    /// Why the manager stopped taking orders, if a journal failure stopped it.
    pub fn unavailable(&self) -> Option<String> {
        self.lock().unavailable.clone()
    }
}

/// A submission whose future was dropped, or whose venue call panicked, must not stay
/// `Submitting` for the rest of the run.
struct Abandoned<'a> {
    oms: &'a Oms,
    id: ClientOrderId,
    actor: Actor,
    /// Whether the venue may have been called.
    sent: bool,
    armed: bool,
}

impl Drop for Abandoned<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut core = self.oms.lock();
        let Ok(record) = core.state.order(&self.id) else {
            return;
        };
        if record.life.state() != OrderState::Submitting {
            return;
        }
        let event = if self.sent {
            OrderEvent::OutcomeUnknown {
                reason: "the submission was abandoned before the venue answered".into(),
            }
        } else {
            OrderEvent::Cancelled
        };
        // Queued, not awaited. If it is lost the order replays as `Submitting`, and so unknown.
        let _ = self
            .oms
            .step(&mut core, self.actor.clone(), &self.id, event);
    }
}
