//! The `oms.*` journal records. State is the fold of these and nothing else.

use crate::{Anomaly, Break, KillLevel, NewOrder, Side};
use apex_model::{ClientOrderId, Notional, OrderEvent, Px, Qty, TradeId, VenueOrderId};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

pub(crate) const PREFIX: &str = "oms.";

/// A venue trade as recorded: a [`FillReport`](crate::FillReport) with its account and its day
/// decided.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Trade {
    pub venue: String,
    pub client_order_id: Option<ClientOrderId>,
    pub venue_order_id: Option<VenueOrderId>,
    pub instrument: String,
    pub side: Side,
    pub trade_id: TradeId,
    pub quantity: Qty,
    pub price: Px,
    pub fee: Notional,
    pub day: NaiveDate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(crate) enum Event {
    /// A run started.
    Opened,
    /// An order exists and is about to be sent.
    Submitted {
        venue: String,
        order: NewOrder,
        /// The price the risk gate valued it at.
        valued_at: Option<Px>,
        flatten: bool,
    },
    /// Refused before being sent. Kept for the audit; changes nothing.
    RiskRejected {
        venue: String,
        order: NewOrder,
        reason: String,
    },
    /// A lifecycle event other than a fill.
    Order {
        client_order_id: ClientOrderId,
        change: OrderEvent,
    },
    Fill {
        trade: Trade,
    },
    /// A report that contradicts the record. Nothing else changed.
    Anomaly {
        venue: String,
        client_order_id: Option<ClientOrderId>,
        detail: String,
    },
    /// The day's realized loss reached the limit.
    LossHalt {
        venue: String,
        day: NaiveDate,
        loss: Notional,
        limit: Notional,
    },
    /// A person lifted a loss halt. `baseline` is the realized P&L at that moment; the limit
    /// counts from there.
    LossHaltCleared {
        venue: String,
        day: NaiveDate,
        baseline: Notional,
    },
    Kill {
        level: KillLevel,
        reason: String,
    },
    /// A person lifted the kill switch.
    Resumed,
    PositionAdjusted {
        venue: String,
        instrument: String,
        change: Qty,
        price: Px,
        reason: String,
    },
    CashAdjusted {
        venue: String,
        amount: Notional,
        reason: String,
    },
    /// What a reconciliation found. Kept for the audit; changes nothing.
    Reconciled {
        venue: String,
        breaks: Vec<Break>,
    },
}

impl Event {
    pub fn anomaly(anomaly: Anomaly) -> Self {
        Event::Anomaly {
            venue: anomaly.venue,
            client_order_id: anomaly.client_order_id,
            detail: anomaly.detail,
        }
    }

    /// The journal record kind.
    pub fn kind(&self) -> &'static str {
        match self {
            Event::Opened => "oms.opened",
            Event::Submitted { .. } => "oms.submitted",
            Event::RiskRejected { .. } => "oms.risk_rejected",
            Event::Order { .. } => "oms.order",
            Event::Fill { .. } => "oms.fill",
            Event::Anomaly { .. } => "oms.anomaly",
            Event::LossHalt { .. } => "oms.loss_halt",
            Event::LossHaltCleared { .. } => "oms.loss_halt_cleared",
            Event::Kill { .. } => "oms.kill",
            Event::Resumed => "oms.resumed",
            Event::PositionAdjusted { .. } => "oms.position_adjusted",
            Event::CashAdjusted { .. } => "oms.cash_adjusted",
            Event::Reconciled { .. } => "oms.reconciled",
        }
    }
}
