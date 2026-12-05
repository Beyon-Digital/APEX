//! What callers hand the order manager and what they read back.

use apex_model::{ClientOrderId, Notional, OrderLifecycle, Px, Qty, TradeId, VenueOrderId};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The venues that may be sent orders. Others can be read, never traded.
pub const ORDER_VENUES: [&str; 2] = ["paper", "zerodha"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }

    /// The change a trade of `quantity` on this side makes to a position.
    pub(crate) fn signed(self, quantity: Qty) -> Option<Qty> {
        match self {
            Side::Buy => Some(quantity),
            Side::Sell => quantity.checked_neg(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OrderKind {
    Market,
    Limit { price: Px },
    Stop { trigger: Px },
    StopLimit { trigger: Px, price: Px },
}

/// An order somebody wants sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewOrder {
    /// Chosen before anything happens, so that asking twice cannot send twice.
    pub client_order_id: ClientOrderId,
    pub instrument: String,
    pub side: Side,
    pub quantity: Qty,
    pub kind: OrderKind,
    /// Attributes only the venue understands, such as product or validity. Never credentials:
    /// they are written to the journal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

impl NewOrder {
    /// An order with a fresh client order id.
    pub fn new(instrument: impl Into<String>, side: Side, quantity: Qty, kind: OrderKind) -> Self {
        Self {
            client_order_id: ClientOrderId::generate(),
            instrument: instrument.into(),
            side,
            quantity,
            kind,
            params: BTreeMap::new(),
        }
    }
}

/// Pre-trade limits, applied to each account. `None` means no limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskLimits {
    pub max_order_value: Option<Notional>,
    /// Largest position per instrument, in units, counting orders that may be working.
    pub max_position_quantity: Option<Qty>,
    /// The same in money, at the price the new order is valued at.
    pub max_position_value: Option<Notional>,
    /// Most instruments that may be held or have working orders at once.
    pub max_open_positions: Option<usize>,
    /// The day's realized loss at which the account stops trading.
    pub max_daily_loss: Option<Notional>,
}

impl RiskLimits {
    /// No limits at all. There is deliberately no `Default`.
    pub fn unlimited() -> Self {
        Self {
            max_order_value: None,
            max_position_quantity: None,
            max_position_value: None,
            max_open_positions: None,
            max_daily_loss: None,
        }
    }
}

/// Why the risk gate would not let an order through.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("the kill switch is on: {0}")]
    Killed(String),
    #[error("the daily loss limit was reached on {day}: {loss} lost, {limit} allowed")]
    DailyLoss {
        day: NaiveDate,
        loss: Notional,
        limit: Notional,
    },
    #[error("quantity must be positive")]
    Quantity,
    #[error("no price is known to check the order against the limits")]
    UnknownPrice,
    #[error("order value {value} exceeds the limit of {limit}")]
    OrderValue { value: Notional, limit: Notional },
    #[error("the position could reach {would_reach} units, the limit is {limit}")]
    PositionQuantity { would_reach: Qty, limit: Qty },
    #[error("the position could be worth {would_reach}, the limit is {limit}")]
    PositionValue {
        would_reach: Notional,
        limit: Notional,
    },
    #[error("already at the limit of {limit} open positions")]
    OpenPositions { limit: usize },
    #[error("the order is too large to be valued")]
    OutOfRange,
}

/// One order as the manager knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderRecord {
    pub venue: String,
    pub order: NewOrder,
    /// State, fills and venue order id. Its quantity differs from `order.quantity` once the
    /// venue has accepted an amendment.
    pub life: OrderLifecycle,
    /// Sent by the flatten level of the kill switch.
    pub flatten: bool,
}

/// What an account has riding on one instrument.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exposure {
    /// Signed position from fills.
    pub position: Qty,
    /// Unfilled quantity of buy orders that may be working.
    pub working_buy: Qty,
    /// Unfilled quantity of sell orders that may be working.
    pub working_sell: Qty,
}

/// One trade as a venue reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillReport {
    /// The order it belongs to, by our id or by the venue's, when the venue says.
    pub client_order_id: Option<ClientOrderId>,
    pub venue_order_id: Option<VenueOrderId>,
    pub instrument: String,
    pub side: Side,
    pub trade_id: TradeId,
    pub quantity: Qty,
    pub price: Px,
    /// Charges on this trade; they count against the day's P&L.
    pub fee: Notional,
    /// The trading day of the trade. `None` means today.
    pub day: Option<NaiveDate>,
}

/// Something a venue reported that does not fit what is on record. Never silently absorbed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anomaly {
    pub venue: String,
    pub client_order_id: Option<ClientOrderId>,
    pub detail: String,
}

/// Why an account may not send new orders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Halt {
    Kill {
        level: crate::KillLevel,
        reason: String,
    },
    DailyLoss {
        day: NaiveDate,
        loss: Notional,
        limit: Notional,
    },
}
