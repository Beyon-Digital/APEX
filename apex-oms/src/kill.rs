//! Kill switch levels and the commands the host carries out for them.

use crate::state::State;
use crate::{OmsError, Side};
use apex_model::{ClientOrderId, OrderState, Qty, VenueOrderId};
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

/// The record of a kill, on its way to the disk. The kill itself is already in force.
pub struct Receipt(pub(crate) Result<crate::CommitFuture, OmsError>);

impl Receipt {
    /// Wait until the kill is on record, or learn that it could not be.
    pub async fn durable(self) -> Result<(), OmsError> {
        self.0?.await?;
        Ok(())
    }
}

/// A kill that is in force, and what is left to do for it.
pub struct KillPlan {
    /// The level now in force.
    pub level: KillLevel,
    pub commands: Vec<KillCommand>,
    pub receipt: Receipt,
}

/// What the kill switch still asks of the host, as the state stands.
pub(crate) fn commands(state: &State) -> Vec<KillCommand> {
    let mut commands = Vec::new();
    let Some((level, _)) = state.kill else {
        return commands;
    };
    if level < KillLevel::CancelAll {
        return commands;
    }
    for record in state.working_orders() {
        let venue = record.venue.clone();
        let client_order_id = record.life.client_order_id().clone();
        match record.life.state() {
            OrderState::Submitting | OrderState::Unknown => commands.push(KillCommand::Lookup {
                venue,
                client_order_id,
            }),
            // A flatten order is the way out; cancelling it would undo the level that sent it.
            _ if record.flatten && level == KillLevel::Flatten => {}
            _ => commands.push(KillCommand::Cancel {
                venue,
                client_order_id,
                venue_order_id: record.life.venue_order_id().cloned(),
            }),
        }
    }
    if level == KillLevel::Flatten {
        for (venue, account) in &state.accounts {
            for instrument in account.positions.keys() {
                if let Some((side, quantity)) = state.uncovered(venue, instrument) {
                    commands.push(KillCommand::Flatten(FlattenCommand {
                        venue: venue.clone(),
                        instrument: instrument.clone(),
                        side,
                        quantity,
                    }));
                }
            }
        }
    }
    commands
}
