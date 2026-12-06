//! What an adapter can do, in the shape an interface needs: it can then ask instead of keeping
//! its own list of broker ids.

use serde::{Deserialize, Serialize};

use super::instrument::AssetClass;
use super::models::OrderType;

/// How far an adapter can be relied on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Maturity {
    Stable,
    /// Known defects or unverified: never takes live orders.
    Experimental,
}

/// What kind of prices a feed delivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedQuality {
    Delayed,
    Live,
    Exchange,
    /// Whatever an installed plugin sends; the app cannot say how good it is.
    Plugin,
}

impl FeedQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            FeedQuality::Delayed => "delayed",
            FeedQuality::Live => "live",
            FeedQuality::Exchange => "exchange",
            FeedQuality::Plugin => "plugin",
        }
    }
}

/// How long an order may work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeInForce {
    Day,
}

/// The string an order request names an order type with.
pub fn order_type_id(order_type: &OrderType) -> &'static str {
    match order_type {
        OrderType::Market => "market",
        OrderType::Limit => "limit",
        OrderType::Stop => "stop",
        OrderType::StopLimit => "stop_limit",
        OrderType::TrailingStop => "trailing_stop",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarketDataCapability {
    /// The id quotes from this feed are labelled with.
    pub feed_id: String,
    pub feed_name: String,
    pub quality: FeedQuality,
    /// Whether a real order book can be shown for it.
    pub depth: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderFieldOption {
    pub value: String,
    pub label: String,
}

/// An extra input an order for this adapter can take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderField {
    /// The order request field it fills.
    pub key: String,
    pub label: String,
    pub options: Vec<OrderFieldOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionCapability {
    /// Orders are simulated and never reach a market.
    pub simulated: bool,
    pub order_types: Vec<String>,
    /// What is actually sent with an order; empty when nothing is sent or modelled.
    pub time_in_force: Vec<TimeInForce>,
    pub order_fields: Vec<OrderField>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShortingCapability {
    /// The adapter can sell what is not held.
    pub supported: bool,
    /// And the current configuration permits it.
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveOrderEntry {
    pub allowed: bool,
    /// Why live orders cannot be placed, when they cannot.
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterCapabilities {
    pub id: String,
    pub display_name: String,
    /// Two letters, for narrow columns.
    pub short_name: String,
    pub maturity: Maturity,
    pub asset_classes: Vec<AssetClass>,
    /// Has a credential form.
    pub configurable: bool,
    pub market_data: Option<MarketDataCapability>,
    pub execution: Option<ExecutionCapability>,
    pub shorting: ShortingCapability,
    pub live_order_entry: LiveOrderEntry,
}
