//! The order state machine. An order only ever changes through [`OrderLifecycle::apply`]; an event
//! that is not legal in the current state is an error and changes nothing.

use crate::{ClientOrderId, Notional, Px, Qty, Rounding, TradeId, VenueOrderId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderState {
    /// Known to APEX, nothing sent.
    Created,
    /// The submission is on record and is about to be, or has been, sent.
    Submitting,
    /// The outcome of the submission is not known: the order may be working at the venue.
    Unknown,
    /// Accepted by the venue, nothing filled.
    Open,
    PartiallyFilled,
    /// A cancel was requested and not yet answered. Fills can still arrive.
    PendingCancel,
    Filled,
    Cancelled,
    Rejected,
    Expired,
}

impl OrderState {
    pub fn is_terminal(self) -> bool {
        use OrderState::*;
        matches!(self, Filled | Cancelled | Rejected | Expired)
    }
}

/// Something that happened to an order. Serializes as `{"type": "...", ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OrderEvent {
    Submit,
    Ack {
        venue_order_id: VenueOrderId,
    },
    OutcomeUnknown {
        reason: String,
    },
    Fill {
        trade_id: TradeId,
        quantity: Qty,
        price: Px,
    },
    RequestCancel,
    CancelRejected {
        reason: String,
    },
    /// The venue accepted a new total quantity.
    Amended {
        quantity: Qty,
    },
    Cancelled,
    /// A positive statement that the order was refused. "Not found" is not one.
    Rejected {
        reason: String,
    },
    Expired,
}

impl OrderEvent {
    pub fn name(&self) -> &'static str {
        match self {
            OrderEvent::Submit => "submit",
            OrderEvent::Ack { .. } => "ack",
            OrderEvent::OutcomeUnknown { .. } => "outcome_unknown",
            OrderEvent::Fill { .. } => "fill",
            OrderEvent::RequestCancel => "request_cancel",
            OrderEvent::CancelRejected { .. } => "cancel_rejected",
            OrderEvent::Amended { .. } => "amended",
            OrderEvent::Cancelled => "cancelled",
            OrderEvent::Rejected { .. } => "rejected",
            OrderEvent::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransitionError {
    #[error("'{event}' is not possible for an order that is {state:?}")]
    Illegal {
        state: OrderState,
        event: &'static str,
    },
    #[error("the order was already acknowledged")]
    DuplicateAck,
    #[error("the order is known to the venue as {known}, not {reported}")]
    VenueIdMismatch {
        known: VenueOrderId,
        reported: VenueOrderId,
    },
    #[error("trade {0} was already counted")]
    DuplicateTrade(TradeId),
    #[error("a fill of {fill} on top of {filled} exceeds the order quantity {quantity}")]
    Overfill {
        quantity: Qty,
        filled: Qty,
        fill: Qty,
    },
    #[error("quantity must be positive")]
    NonPositiveQuantity,
    #[error("an order with fills cannot be rejected")]
    RejectedAfterFill,
    #[error("the new quantity does not exceed what has already filled")]
    AmendBelowFilled,
    #[error("the fill value is out of range")]
    Overflow,
}

/// One order as far as its life is concerned: its state, what filled and what the venue calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderLifecycle {
    client_order_id: ClientOrderId,
    quantity: Qty,
    state: OrderState,
    /// Whether a submission was ever put on record.
    sent: bool,
    filled: Qty,
    filled_notional: Notional,
    venue_order_id: Option<VenueOrderId>,
    trades: BTreeSet<TradeId>,
}

impl OrderLifecycle {
    pub fn new(client_order_id: ClientOrderId, quantity: Qty) -> Result<Self, TransitionError> {
        if !quantity.is_positive() {
            return Err(TransitionError::NonPositiveQuantity);
        }
        Ok(Self {
            client_order_id,
            quantity,
            state: OrderState::Created,
            sent: false,
            filled: Qty::ZERO,
            filled_notional: Notional::ZERO,
            venue_order_id: None,
            trades: BTreeSet::new(),
        })
    }

    pub fn client_order_id(&self) -> &ClientOrderId {
        &self.client_order_id
    }

    pub fn venue_order_id(&self) -> Option<&VenueOrderId> {
        self.venue_order_id.as_ref()
    }

    pub fn state(&self) -> OrderState {
        self.state
    }

    pub fn quantity(&self) -> Qty {
        self.quantity
    }

    pub fn filled(&self) -> Qty {
        self.filled
    }

    pub fn filled_notional(&self) -> Notional {
        self.filled_notional
    }

    /// Quantity not yet filled.
    pub fn remaining(&self) -> Qty {
        // `filled` never exceeds `quantity`, so this cannot fail.
        self.quantity.checked_sub(self.filled).unwrap_or(Qty::ZERO)
    }

    pub fn average_fill_price(&self, rounding: Rounding) -> Option<Px> {
        self.filled_notional.checked_div_qty(self.filled, rounding)
    }

    /// Whether the order may be live at the venue, and so counts against limits and the kill
    /// switch.
    pub fn may_be_working(&self) -> bool {
        use OrderState::*;
        matches!(
            self.state,
            Submitting | Unknown | Open | PartiallyFilled | PendingCancel
        )
    }

    /// Apply one event and return the new state. On error nothing changes.
    pub fn apply(&mut self, event: &OrderEvent) -> Result<OrderState, TransitionError> {
        use OrderState::*;
        let state = self.state;
        let illegal = TransitionError::Illegal {
            state,
            event: event.name(),
        };
        match event {
            OrderEvent::Submit => match state {
                Created => {
                    self.sent = true;
                    self.state = Submitting;
                }
                _ => return Err(illegal),
            },
            OrderEvent::Ack { venue_order_id } => {
                if !self.sent || state == Rejected {
                    return Err(illegal);
                }
                if let Some(known) = &self.venue_order_id {
                    return Err(if known == venue_order_id {
                        TransitionError::DuplicateAck
                    } else {
                        TransitionError::VenueIdMismatch {
                            known: known.clone(),
                            reported: venue_order_id.clone(),
                        }
                    });
                }
                self.venue_order_id = Some(venue_order_id.clone());
                // Otherwise a late acknowledgement: it only names the order.
                if matches!(state, Submitting | Unknown) {
                    self.state = Open;
                }
            }
            OrderEvent::OutcomeUnknown { .. } => match state {
                Submitting => self.state = Unknown,
                _ => return Err(illegal),
            },
            OrderEvent::Fill {
                trade_id,
                quantity,
                price,
            } => {
                // Late fills after a cancel or expiry are real; fills of an order never sent, or
                // refused, are a contradiction.
                if !self.sent || state == Rejected {
                    return Err(illegal);
                }
                self.add_fill(trade_id, *quantity, *price)?;
                self.state = if self.filled == self.quantity {
                    Filled
                } else {
                    match state {
                        PendingCancel | Cancelled | Expired => state,
                        _ => PartiallyFilled,
                    }
                };
            }
            OrderEvent::RequestCancel => match state {
                Open | PartiallyFilled => self.state = PendingCancel,
                _ => return Err(illegal),
            },
            OrderEvent::CancelRejected { .. } => match state {
                PendingCancel if self.filled.is_zero() => self.state = Open,
                PendingCancel => self.state = PartiallyFilled,
                _ => return Err(illegal),
            },
            OrderEvent::Amended { quantity } => match state {
                Open | PartiallyFilled => {
                    if *quantity <= self.filled {
                        return Err(TransitionError::AmendBelowFilled);
                    }
                    self.quantity = *quantity;
                }
                _ => return Err(illegal),
            },
            OrderEvent::Cancelled => match state {
                Created | Submitting | Unknown | Open | PartiallyFilled | PendingCancel => {
                    self.state = Cancelled
                }
                _ => return Err(illegal),
            },
            OrderEvent::Rejected { .. } => match state {
                Created | Submitting | Unknown | Open | PendingCancel => {
                    if !self.filled.is_zero() {
                        return Err(TransitionError::RejectedAfterFill);
                    }
                    self.state = Rejected;
                }
                _ => return Err(illegal),
            },
            OrderEvent::Expired => match state {
                Submitting | Unknown | Open | PartiallyFilled | PendingCancel => {
                    self.state = Expired
                }
                _ => return Err(illegal),
            },
        }
        Ok(self.state)
    }

    fn add_fill(
        &mut self,
        trade_id: &TradeId,
        quantity: Qty,
        price: Px,
    ) -> Result<(), TransitionError> {
        if !quantity.is_positive() {
            return Err(TransitionError::NonPositiveQuantity);
        }
        if self.trades.contains(trade_id) {
            return Err(TransitionError::DuplicateTrade(trade_id.clone()));
        }
        let filled = self
            .filled
            .checked_add(quantity)
            .filter(|total| *total <= self.quantity)
            .ok_or(TransitionError::Overfill {
                quantity: self.quantity,
                filled: self.filled,
                fill: quantity,
            })?;
        let notional = price
            .checked_notional(quantity, Rounding::HalfEven)
            .and_then(|value| self.filled_notional.checked_add(value))
            .ok_or(TransitionError::Overflow)?;
        self.filled = filled;
        self.filled_notional = notional;
        self.trades.insert(trade_id.clone());
        Ok(())
    }
}
