//! The `oms.*` journal records. State is the fold of these and nothing else.

use crate::{Anomaly, NewOrder, Side};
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
        }
    }
}
