//! The order manager: one lock around the state, the journal in front of every venue call.
//!
//! The lock is held to decide, record and apply, and never across an `await`, so the order of the
//! records in the journal is the order of the changes. A change is visible before its record is
//! durable; that is safe because nothing is sent before its own record is durable, and the journal
//! never makes a record durable ahead of an earlier one.

use crate::event::{Event, Trade, PREFIX};
use crate::risk;
use crate::state::{ApplyError, Change, State};
use crate::{
    Anomaly, CommitFuture, EventLog, Exposure, FillReport, NewOrder, OmsError, OrderRecord,
    Position, RiskLimits, Venue, VenueError, ORDER_VENUES,
};
use apex_journal::{Actor, ActorKind, JournalError, NewEvent, Record};
use apex_model::{
    ClientOrderId, Notional, OrderEvent, OrderState, Px, TransitionError, VenueOrderId,
};
use chrono::NaiveDate;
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

struct Core {
    state: State,
    /// Why nothing more can be recorded.
    unavailable: Option<String>,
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
        Ok(Oms {
            log,
            config,
            clock,
            core: Mutex::new(Core {
                state,
                unavailable: None,
            }),
        })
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
        self.log.append(encode(actor, event)?).map_err(|error| {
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
            match risk::assess(&core.state, &self.config.limits, &account, &order, mark) {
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
            self.step(&mut core, actor, id, event)?
        };
        match step {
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
        let (outcome, commit) = {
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
            (outcome, commit)
        };
        if let Some(commit) = commit {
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
