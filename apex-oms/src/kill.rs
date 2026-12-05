//! Kill switch levels and the commands the host carries out for them.

use crate::Side;
use apex_model::{ClientOrderId, Qty, VenueOrderId};
use serde::{Deserialize, Serialize};

/// Each level includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KillLevel {
    /// No new orders.
    Halt,
    /// Halt and cancel every order that may be working.
    CancelAll,
    /// Cancel all and close every position.
    Flatten,
}

/// A reducing market order that would close what is not already being closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlattenCommand {
    pub venue: String,
    pub instrument: String,
    pub side: Side,
    pub quantity: Qty,
}

/// Something the host has to do for the kill switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillCommand {
    /// Call [`Oms::cancel`](crate::Oms::cancel).
    Cancel {
        venue: String,
        client_order_id: ClientOrderId,
        venue_order_id: Option<VenueOrderId>,
    },
    /// The outcome of this order is not known: call [`Oms::resolve`](crate::Oms::resolve), then
    /// take a new plan.
    Lookup {
        venue: String,
        client_order_id: ClientOrderId,
    },
    /// Call [`Oms::flatten`](crate::Oms::flatten).
    Flatten(FlattenCommand),
}
