//! APEX order manager: an event-sourced order store, a risk gate that reserves room for orders in
//! flight, a position and cash book built from fills, reconciliation, restart recovery and the
//! kill switch.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase3-oms-design.md`.

mod book;
mod error;
mod event;
mod kill;
mod log;
mod oms;
mod reconcile;
mod risk;
mod state;
mod types;
mod venue;

pub use book::Position;
pub use error::OmsError;
pub use kill::{FlattenCommand, KillCommand, KillLevel, KillPlan, Receipt};
pub use log::{CommitFuture, EventLog};
pub use oms::{
    Applied, CancelOutcome, Cancellation, Clock, FillOutcome, Oms, OmsConfig, Outcome,
    PendingLookup, Resolution, Submitted,
};
pub use reconcile::{Break, BrokerSnapshot, SnapshotOrder, SnapshotPosition};
pub use types::{
    Anomaly, Exposure, FillReport, Halt, NewOrder, OrderKind, OrderRecord, Refusal, RiskLimits,
    Side, ORDER_VENUES,
};
pub use venue::{Venue, VenueError, VenueOrder, VenueState};
