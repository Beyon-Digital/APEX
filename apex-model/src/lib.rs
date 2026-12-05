//! APEX order-core value types: exact prices and quantities, order identifiers and the order
//! state machine. No I/O, no clocks, no floating point.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase3-journal-oms-design.md`.

mod fixed;
mod ids;
mod order;

pub use fixed::{Notional, ParseFixedError, Px, Qty, Rounding, DECIMALS, SCALE};
pub use ids::{ClientOrderId, IdError, TradeId, VenueOrderId};
pub use order::{OrderEvent, OrderLifecycle, OrderState, TransitionError};
