//! The port to a broker or the paper simulator.

use crate::{FillReport, NewOrder};
use apex_model::{ClientOrderId, Qty, VenueOrderId};
use async_trait::async_trait;

/// Why a request to a venue did not succeed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VenueError {
    /// A positive statement that the venue did not and will not act on it.
    #[error("refused by the venue: {0}")]
    Refused(String),
    /// Anything else: timeout, dropped connection, server error, unreadable reply. It may have
    /// happened.
    #[error("outcome unknown: {0}")]
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VenueState {
    Working,
    Filled,
    Cancelled,
    Rejected(String),
    Expired,
}

/// One order as the venue reports it on lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenueOrder {
    pub venue_order_id: VenueOrderId,
    /// Total order quantity as the venue has it.
    pub quantity: Qty,
    /// Cumulative filled quantity as the venue has it.
    pub filled: Qty,
    /// The trades behind `filled`, as far as the venue can list them.
    pub fills: Vec<FillReport>,
    pub state: VenueState,
}

// The lint fires on the `#[must_use]` that the macro adds to every method.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Venue: Send + Sync {
    /// Names the account; orders and positions are kept under it.
    fn id(&self) -> &str;

    /// Send an order, tagged with its client order id.
    async fn place(&self, order: &NewOrder) -> Result<VenueOrderId, VenueError>;

    /// Ask for an order to be cancelled. Success means the request was taken, not that the order
    /// is cancelled; that arrives as a report.
    async fn cancel(
        &self,
        client_order_id: &ClientOrderId,
        venue_order_id: Option<&VenueOrderId>,
    ) -> Result<(), VenueError>;

    /// Search for an order by client order id. `Ok(None)` means not found, never "not placed".
    async fn lookup(&self, client_order_id: &ClientOrderId) -> Result<Option<VenueOrder>, String>;
}
