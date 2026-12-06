use crate::domain::models::*;
use anyhow::Result;
use async_trait::async_trait;

use super::market_data::AdapterHealth;

/// A placement whose result is not known: the order may or may not be working at the broker
/// (timeout, dropped connection, server error, unreadable reply). It is not a rejection, and the
/// order must not be sent again until the broker has been asked.
#[derive(Debug, Clone)]
pub struct OutcomeUnknown {
    pub reason: String,
    /// The tag the order was sent with, when the broker can be searched by it.
    pub client_tag: Option<String>,
}

impl OutcomeUnknown {
    pub fn new(reason: impl Into<String>, client_tag: Option<String>) -> Self {
        Self {
            reason: reason.into(),
            client_tag,
        }
    }
}

impl std::fmt::Display for OutcomeUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Order outcome unknown: {}. It may be live; check the broker before sending it again.",
            self.reason
        )
    }
}

impl std::error::Error for OutcomeUnknown {}

/// An order as the broker lists it, with the margin product it carries.
#[derive(Debug, Clone)]
pub struct ListedOrder {
    pub order: Order,
    /// `None` when the broker has no products or did not name one.
    pub product: Option<String>,
}

/// Port trait for order execution (broker adapters)
#[async_trait]
pub trait ExecutionPort: Send + Sync {
    /// Place a new order. Return [`OutcomeUnknown`] when the order may have been accepted.
    async fn place_order(&self, order: &NewOrderRequest) -> Result<OrderId>;
    /// Find an order by the tag it was sent with, to settle an [`OutcomeUnknown`]. `None` means
    /// not found (or not searchable), never "it was not placed".
    async fn find_order_by_client_tag(&self, _tag: &str) -> Result<Option<Order>> {
        Ok(None)
    }
    /// Cancel an existing order
    async fn cancel_order(&self, order_id: &OrderId) -> Result<()>;
    /// Modify an existing order
    async fn modify_order(&self, order_id: &OrderId, params: &ModifyParams) -> Result<()>;
    /// Get the current status of an order
    async fn get_order_status(&self, order_id: &OrderId) -> Result<Order>;
    /// Get all current positions
    async fn get_positions(&self) -> Result<Vec<Position>>;
    /// Get account balance
    async fn get_account_balance(&self) -> Result<AccountBalance>;
    /// For simulated brokers, update quote state and identify eligible resting
    /// orders with an estimated execution price. Real brokers fill independently.
    async fn eligible_orders(&self, _quote: &Quote) -> Result<Vec<(Order, f64)>> {
        Ok(Vec::new())
    }
    /// Atomically fill or reject a previously identified resting order.
    async fn resolve_order(
        &self,
        _id: &OrderId,
        _quote: &Quote,
        _rejection_reason: Option<&str>,
    ) -> Result<Option<Order>> {
        Ok(None)
    }
    /// For simulated brokers: drop the quote held for a symbol, whose source was withdrawn.
    fn forget_quote(&self, _symbol: &Symbol) {}
    /// Latest execution quote, if the adapter maintains one.
    fn latest_quote(&self, _symbol: &Symbol) -> Option<Quote> {
        None
    }
    /// Orders currently working at the broker, including ones APEX never tracked
    /// (placed before a restart or from another app). Used by the kill switch.
    async fn list_open_orders(&self) -> Result<Vec<Order>> {
        Ok(Vec::new())
    }
    /// The broker's orders with their products: every working one, and as many finished ones as
    /// it lists. A reduce-only close reads this to see what could already be closing a position,
    /// so an unreadable list must be an error, never an empty one.
    async fn orders_with_product(&self) -> Result<Vec<ListedOrder>> {
        Ok(self
            .list_open_orders()
            .await?
            .into_iter()
            .map(|order| ListedOrder {
                order,
                product: None,
            })
            .collect())
    }
    /// The order fields that make a market order on the other side close `position` and nothing
    /// else. An error says why this position cannot be closed through APEX, which is the answer
    /// for every adapter that does not say how.
    fn close_params(&self, _position: &Position) -> Result<Option<BrokerOrderParams>> {
        Err(anyhow::anyhow!(
            "{} positions cannot be closed from APEX",
            self.broker_id()
        ))
    }
    /// The position an order lands in: the margin product and exchange the broker books it
    /// under. `None` for brokers without them.
    fn opens_in(&self, _order: &NewOrderRequest) -> Option<BrokerOrderParams> {
        None
    }
    /// Whether two symbols name the same instrument at this broker.
    fn same_instrument(&self, a: &str, b: &str) -> bool {
        a == b
    }
    /// True when [`realized_pnl`](Self::realized_pnl) is a real figure. Brokers
    /// that return `false` have their realized P&L derived from fills instead.
    fn reports_realized_pnl(&self) -> bool {
        false
    }
    /// The account's realized P&L for the day, or an error when it cannot be
    /// read right now (callers must not treat an error as zero).
    async fn realized_pnl(&self) -> Result<Option<f64>> {
        Ok(None)
    }
    /// Long-term holdings (delivery portfolio), for brokers that distinguish them
    /// from intraday positions.
    async fn get_holdings(&self) -> Result<Vec<Position>> {
        Ok(Vec::new())
    }
    /// Stream of order updates pushed by the broker (fills, rejections, cancels
    /// made elsewhere). `None` means the manager must poll.
    fn subscribe_order_updates(&self) -> Option<tokio::sync::broadcast::Receiver<Order>> {
        None
    }
    /// Unique broker identifier
    fn broker_id(&self) -> &'static str;
    /// Supported order types for this broker
    fn supported_order_types(&self) -> &[OrderType];
    /// Current health status
    fn health(&self) -> AdapterHealth;
    /// Whether the adapter is authenticated and ready for broker-side API calls.
    fn is_authenticated(&self) -> bool {
        true
    }
}
