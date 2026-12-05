use anyhow::{anyhow, Result};
use apex_core::{
    domain::models::*,
    ports::{
        execution::{ExecutionPort, ListedOrder, OutcomeUnknown},
        market_data::AdapterHealth,
    },
};
use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;
use std::sync::Arc;
use tracing::{debug, info};

use crate::kite::instruments::InstrumentMaster;
use crate::kite::orders::{kite_order_type, order_from_json};
use crate::kite::{parse_symbol, to_apex_symbol, AmbiguousOutcome, Bucket, KiteSession};

/// Zerodha Kite execution adapter
///
/// Order placement, modification, cancellation, positions, holdings and funds
/// via Kite Connect v3. Shares its [`KiteSession`] (token, rate limits,
/// health) with the market-data adapter and the KiteTicker feed.
pub struct ZerodhaExecutionAdapter {
    session: Arc<KiteSession>,
    instruments: Arc<InstrumentMaster>,
}

impl ZerodhaExecutionAdapter {
    /// Create an adapter with its own session.
    ///
    /// # Arguments
    /// * `api_key` - Zerodha API key
    /// * `access_token` - Access token after login
    pub fn new(api_key: String, access_token: Option<String>) -> Result<Self> {
        Ok(Self::from_shared(
            KiteSession::new(api_key, access_token)?,
            Arc::new(InstrumentMaster::new()),
        ))
    }

    /// Create an adapter on a session shared with the market-data adapter.
    pub fn from_shared(session: Arc<KiteSession>, instruments: Arc<InstrumentMaster>) -> Self {
        Self {
            session,
            instruments,
        }
    }

    pub fn session(&self) -> &Arc<KiteSession> {
        &self.session
    }

    pub fn set_access_token(&self, token: String) {
        self.session.set_token(token);
    }

    pub fn clear_access_token(&self) {
        self.session.clear_token();
    }

    pub fn is_authenticated(&self) -> bool {
        self.session.is_authenticated()
    }

    fn require_auth(&self) -> Result<()> {
        if self.session.is_authenticated() {
            Ok(())
        } else {
            Err(anyhow!("Not authenticated with Zerodha. Log in again."))
        }
    }

    /// Default margin product: delivery for cash equities, normal for derivatives.
    fn default_product(exchange: &str) -> &'static str {
        match exchange {
            "NSE" | "BSE" => "CNC",
            _ => "NRML",
        }
    }

    /// The exchange and margin product an order goes out with.
    fn booked_under(order: &NewOrderRequest) -> (String, String) {
        let params = order.broker_params.as_ref();
        let exchange = params
            .and_then(|p| p.exchange.clone())
            .unwrap_or_else(|| parse_symbol(&order.symbol.0).exchange);
        let product = params
            .and_then(|p| p.product.clone())
            .unwrap_or_else(|| Self::default_product(&exchange).to_string());
        (exchange, product)
    }

    /// Kite tags are alphanumeric and at most 20 characters. Every order gets a
    /// unique one (a short readable prefix from the caller's tag plus random hex) so
    /// that, if the reply to a placement is lost, the order can be found afterwards
    /// instead of being sent a second time.
    fn unique_tag(tag: Option<&str>) -> String {
        let prefix: String = tag
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(6)
            .collect();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        format!("{prefix}{}", &suffix[..14])
    }

    /// Build the form body for `POST /orders/{variety}`.
    fn order_form(order: &NewOrderRequest) -> Result<(String, Vec<(&'static str, String)>)> {
        let order_type = kite_order_type(&order.order_type)
            .ok_or_else(|| anyhow!("Zerodha does not support trailing stop orders"))?;
        if !(order.quantity.is_finite() && order.quantity > 0.0) || order.quantity.fract() != 0.0 {
            return Err(anyhow!("Zerodha quantity must be a positive whole number"));
        }
        let parsed = parse_symbol(&order.symbol.0);
        let params = order.broker_params.clone().unwrap_or_default();
        let (exchange, product) = Self::booked_under(order);
        let variety = params
            .variety
            .clone()
            .unwrap_or_else(|| "regular".to_string());

        let mut form = vec![
            ("tradingsymbol", parsed.tradingsymbol),
            ("exchange", exchange),
            (
                "transaction_type",
                match order.side {
                    OrderSide::Buy => "BUY".to_string(),
                    OrderSide::Sell => "SELL".to_string(),
                },
            ),
            ("order_type", order_type.to_string()),
            ("quantity", (order.quantity as u64).to_string()),
            ("product", product),
            (
                "validity",
                params.validity.unwrap_or_else(|| "DAY".to_string()),
            ),
        ];
        match order.order_type {
            OrderType::Limit | OrderType::StopLimit => {
                let price = order
                    .price
                    .filter(|p| *p > 0.0)
                    .ok_or_else(|| anyhow!("A limit price is required"))?;
                form.push(("price", price.to_string()));
            }
            _ => {}
        }
        if matches!(order.order_type, OrderType::Stop | OrderType::StopLimit) {
            let trigger = order
                .stop_price
                .filter(|p| *p > 0.0)
                .ok_or_else(|| anyhow!("A stop trigger price is required"))?;
            form.push(("trigger_price", trigger.to_string()));
        }
        form.push(("tag", Self::unique_tag(order.tag.as_deref())));
        Ok((variety, form))
    }

    fn position_from_json(v: &Value, broker: &str) -> Option<Position> {
        let quantity = v.get("quantity").and_then(|q| q.as_f64())?;
        if quantity == 0.0 {
            return None;
        }
        let number = |key: &str| v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let text = |key: &str| {
            v.get(key)
                .and_then(|x| x.as_str())
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let average = number("average_price");
        let pnl = number("pnl");
        let abs_qty = quantity.abs();
        // Units per unit of quantity: 1 for equities, the lot value for commodities.
        let multiplier = Some(number("multiplier"))
            .filter(|m| *m > 0.0)
            .unwrap_or(1.0);
        let pnl_pct = if average > 0.0 {
            pnl / (average * abs_qty * multiplier) * 100.0
        } else {
            0.0
        };
        let exchange = text("exchange");
        let symbol = text("tradingsymbol")?;
        Some(Position {
            symbol: Symbol(to_apex_symbol(
                exchange.as_deref().unwrap_or_default(),
                &symbol,
            )),
            quantity: abs_qty,
            avg_price: average,
            side: if quantity > 0.0 {
                OrderSide::Buy
            } else {
                OrderSide::Sell
            },
            pnl,
            pnl_pct,
            broker_id: broker.to_string(),
            product: text("product"),
            exchange,
        })
    }
}

/// Kite reports one `net` row for each instrument and product, and each is a position of its own.
/// A reply that repeats one is refused: keeping either row would misstate what is held.
fn one_row_per_product(rows: Vec<Position>) -> Result<Vec<Position>> {
    let mut seen = std::collections::HashSet::new();
    for row in &rows {
        if !seen.insert((row.symbol.0.clone(), row.product.clone())) {
            return Err(anyhow!(
                "Zerodha listed {} twice for product {}",
                row.symbol.0,
                row.product.as_deref().unwrap_or("(none)")
            ));
        }
    }
    Ok(rows)
}

/// Products whose positions a plain order on the other side closes. Cover and bracket orders
/// (CO, BO) are exited through their own orders.
const CLOSABLE_PRODUCTS: &[&str] = &["CNC", "MIS", "NRML", "MTF"];

#[async_trait]
impl ExecutionPort for ZerodhaExecutionAdapter {
    async fn place_order(&self, order: &NewOrderRequest) -> Result<OrderId> {
        self.require_auth()?;
        let (variety, form) = Self::order_form(order)?;
        let tag = form
            .iter()
            .find(|(k, _)| *k == "tag")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let data = match self
            .session
            .send_form(
                Method::POST,
                &format!("/orders/{variety}"),
                &form,
                Bucket::Orders,
            )
            .await
        {
            Ok(data) => data,
            Err(error) if error.downcast_ref::<AmbiguousOutcome>().is_some() => {
                // The order may have been accepted. Look it up by its unique tag.
                return match self.find_order_by_tag(&tag).await {
                    Ok(Some(id)) => {
                        info!("Order {id} was placed; recovered it after an unclear reply");
                        Ok(OrderId(id))
                    }
                    Ok(None) => Err(anyhow!("Zerodha did not place the order ({error})")),
                    Err(_) => Err(OutcomeUnknown::new(error.to_string(), Some(tag)).into()),
                };
            }
            Err(error) => return Err(error),
        };
        let id = data
            .get("order_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Kite did not return an order_id"))?;
        info!("Placed order {id} with Zerodha");
        Ok(OrderId(id.to_string()))
    }

    async fn find_order_by_client_tag(&self, tag: &str) -> Result<Option<Order>> {
        self.require_auth()?;
        match self.find_order_by_tag(tag).await? {
            Some(id) => self.get_order_status(&OrderId(id)).await.map(Some),
            None => Ok(None),
        }
    }

    async fn cancel_order(&self, order_id: &OrderId) -> Result<()> {
        self.require_auth()?;
        // Cancelling needs the order's variety; look it up (defaults to regular).
        let variety = self
            .order_variety(order_id)
            .await
            .unwrap_or_else(|_| "regular".into());
        self.session
            .send_form(
                Method::DELETE,
                &format!("/orders/{variety}/{}", order_id.0),
                &[],
                Bucket::Orders,
            )
            .await?;
        info!("Cancelled order {} with Zerodha", order_id.0);
        Ok(())
    }

    async fn modify_order(&self, order_id: &OrderId, params: &ModifyParams) -> Result<()> {
        self.require_auth()?;
        let mut form: Vec<(&str, String)> = Vec::new();
        if let Some(qty) = params.quantity {
            if qty.fract() != 0.0 || qty <= 0.0 {
                return Err(anyhow!("Zerodha quantity must be a positive whole number"));
            }
            form.push(("quantity", (qty as u64).to_string()));
        }
        if let Some(price) = params.price {
            form.push(("price", price.to_string()));
        }
        if let Some(trigger) = params.stop_price {
            form.push(("trigger_price", trigger.to_string()));
        }
        if form.is_empty() {
            return Err(anyhow!("Nothing to modify"));
        }
        let variety = self
            .order_variety(order_id)
            .await
            .unwrap_or_else(|_| "regular".into());
        self.session
            .send_form(
                Method::PUT,
                &format!("/orders/{variety}/{}", order_id.0),
                &form,
                Bucket::Orders,
            )
            .await?;
        info!("Modified order {} with Zerodha", order_id.0);
        Ok(())
    }

    async fn get_order_status(&self, order_id: &OrderId) -> Result<Order> {
        self.require_auth()?;
        // /orders/{id} returns the order's state history; the last entry is current.
        let data = self
            .session
            .get(&format!("/orders/{}", order_id.0), &[], Bucket::General)
            .await?;
        data.as_array()
            .and_then(|history| history.last())
            .and_then(order_from_json)
            .ok_or_else(|| anyhow!("Order {} not found", order_id.0))
    }

    async fn get_positions(&self) -> Result<Vec<Position>> {
        self.require_auth()?;
        let data = self
            .session
            .get("/portfolio/positions", &[], Bucket::General)
            .await?;
        // A reply without the list is not a flat account.
        let net = data
            .get("net")
            .and_then(|n| n.as_array())
            .ok_or_else(|| anyhow!("Kite did not list net positions"))?;
        let positions = one_row_per_product(
            net.iter()
                .filter_map(|p| Self::position_from_json(p, "zerodha"))
                .collect(),
        )?;
        debug!("Fetched {} positions from Zerodha", positions.len());
        Ok(positions)
    }

    async fn list_open_orders(&self) -> Result<Vec<Order>> {
        self.require_auth()?;
        let data = self.session.get("/orders", &[], Bucket::General).await?;
        Ok(data
            .as_array()
            .map(|orders| {
                orders
                    .iter()
                    .filter_map(order_from_json)
                    .filter(|o| {
                        matches!(
                            o.status,
                            OrderStatus::Pending | OrderStatus::Open | OrderStatus::PartiallyFilled
                        )
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn orders_with_product(&self) -> Result<Vec<ListedOrder>> {
        self.require_auth()?;
        let data = self.session.get("/orders", &[], Bucket::General).await?;
        data.as_array()
            .ok_or_else(|| anyhow!("Kite did not list orders"))?
            .iter()
            .map(|row| {
                let order = order_from_json(row)
                    .ok_or_else(|| anyhow!("Kite listed an order without an id"))?;
                let product = row
                    .get("product")
                    .and_then(|p| p.as_str())
                    .filter(|p| !p.is_empty())
                    .map(str::to_string);
                Ok(ListedOrder { order, product })
            })
            .collect()
    }

    fn close_params(&self, position: &Position) -> Result<Option<BrokerOrderParams>> {
        let symbol = &position.symbol.0;
        let product = position.product.as_deref().ok_or_else(|| {
            anyhow!("Zerodha did not name the product of {symbol}; close it in Kite")
        })?;
        if !CLOSABLE_PRODUCTS.contains(&product) {
            return Err(anyhow!(
                "{symbol} is held as {product}, which a plain order cannot close; exit it in Kite"
            ));
        }
        let exchange = position
            .exchange
            .as_deref()
            .filter(|exchange| *exchange == parse_symbol(symbol).exchange)
            .ok_or_else(|| {
                anyhow!("APEX cannot tell which exchange {symbol} trades on; close it in Kite")
            })?;
        Ok(Some(BrokerOrderParams {
            product: Some(product.to_string()),
            exchange: Some(exchange.to_string()),
            ..Default::default()
        }))
    }

    fn opens_in(&self, order: &NewOrderRequest) -> Option<BrokerOrderParams> {
        let (exchange, product) = Self::booked_under(order);
        Some(BrokerOrderParams {
            product: Some(product),
            exchange: Some(exchange),
            ..Default::default()
        })
    }

    fn same_instrument(&self, a: &str, b: &str) -> bool {
        parse_symbol(a) == parse_symbol(b)
    }

    fn reports_realized_pnl(&self) -> bool {
        true
    }

    async fn realized_pnl(&self) -> Result<Option<f64>> {
        self.require_auth()?;
        // An error here propagates: an unreadable P&L must never count as zero.
        let positions = self
            .session
            .get("/portfolio/positions", &[], Bucket::General)
            .await?;
        let total = positions
            .get("net")
            .and_then(|n| n.as_array())
            .map(|net| {
                net.iter()
                    .map(|p| p.get("realised").and_then(|x| x.as_f64()).unwrap_or(0.0))
                    .sum()
            })
            .unwrap_or(0.0);
        Ok(Some(total))
    }

    async fn get_holdings(&self) -> Result<Vec<Position>> {
        self.require_auth()?;
        let data = self
            .session
            .get("/portfolio/holdings", &[], Bucket::General)
            .await?;
        Ok(data
            .as_array()
            .map(|holdings| {
                holdings
                    .iter()
                    .filter_map(|h| {
                        let qty = h.get("quantity").and_then(|q| q.as_f64()).unwrap_or(0.0)
                            + h.get("t1_quantity").and_then(|q| q.as_f64()).unwrap_or(0.0);
                        let mut h = h.clone();
                        h.as_object_mut()?.insert("quantity".into(), qty.into());
                        Self::position_from_json(&h, "zerodha")
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn get_account_balance(&self) -> Result<AccountBalance> {
        self.require_auth()?;
        let data = self
            .session
            .get("/user/margins", &[], Bucket::General)
            .await?;
        let equity = data
            .get("equity")
            .ok_or_else(|| anyhow!("No equity margin data"))?;
        let amount = |group: &str, key: &str| {
            equity
                .get(group)
                .and_then(|g| g.get(key))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
        };
        let cash = amount("available", "cash");
        let live_balance = equity
            .get("available")
            .and_then(|g| g.get("live_balance"))
            .and_then(|v| v.as_f64())
            .unwrap_or(cash);
        let used = amount("utilised", "debits");

        // P&L comes from the day's net positions; a failure here must not hide balances.
        let (realized, unrealized) = match self
            .session
            .get("/portfolio/positions", &[], Bucket::General)
            .await
        {
            Ok(positions) => positions
                .get("net")
                .and_then(|n| n.as_array())
                .map(|net| {
                    net.iter().fold((0.0, 0.0), |(r, u), p| {
                        (
                            r + p.get("realised").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            u + p.get("unrealised").and_then(|x| x.as_f64()).unwrap_or(0.0),
                        )
                    })
                })
                .unwrap_or((0.0, 0.0)),
            Err(_) => (0.0, 0.0),
        };

        Ok(AccountBalance {
            total_value: cash + used,
            cash,
            margin_used: used,
            margin_available: live_balance,
            unrealized_pnl: unrealized,
            realized_pnl: realized,
            currency: "INR".to_string(),
        })
    }

    fn subscribe_order_updates(&self) -> Option<tokio::sync::broadcast::Receiver<Order>> {
        Some(self.session.subscribe_orders())
    }

    fn broker_id(&self) -> &'static str {
        "zerodha"
    }

    fn supported_order_types(&self) -> &[OrderType] {
        &[
            OrderType::Market,
            OrderType::Limit,
            OrderType::Stop,
            OrderType::StopLimit,
        ]
    }

    fn health(&self) -> AdapterHealth {
        self.session.health()
    }

    fn is_authenticated(&self) -> bool {
        ZerodhaExecutionAdapter::is_authenticated(self)
    }
}

impl ZerodhaExecutionAdapter {
    /// The id of the order placed with `tag`, if Zerodha has it.
    async fn find_order_by_tag(&self, tag: &str) -> Result<Option<String>> {
        if tag.is_empty() {
            return Ok(None);
        }
        let data = self.session.get("/orders", &[], Bucket::General).await?;
        Ok(data.as_array().and_then(|orders| {
            orders
                .iter()
                .find(|o| o.get("tag").and_then(|t| t.as_str()) == Some(tag))
                .and_then(|o| o.get("order_id").and_then(|i| i.as_str()).map(String::from))
        }))
    }

    /// Variety of an existing order (regular, amo, co, iceberg), needed in the
    /// cancel/modify URL. Reads it from the order's history.
    async fn order_variety(&self, order_id: &OrderId) -> Result<String> {
        let data = self
            .session
            .get(&format!("/orders/{}", order_id.0), &[], Bucket::General)
            .await?;
        data.as_array()
            .and_then(|h| h.last())
            .and_then(|o| o.get("variety"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Unknown order variety"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn adapter(server: &MockServer) -> ZerodhaExecutionAdapter {
        let session =
            KiteSession::with_base_url("key".into(), Some("tok".into()), server.uri()).unwrap();
        ZerodhaExecutionAdapter::from_shared(session, Arc::new(InstrumentMaster::new()))
    }

    fn limit_buy() -> NewOrderRequest {
        NewOrderRequest {
            symbol: Symbol("RELIANCE.NS".into()),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            quantity: 1.0,
            price: Some(1200.5),
            stop_price: None,
            tag: Some("apex-manual!".into()),
            broker_params: None,
        }
    }

    #[test]
    fn order_form_maps_fields() {
        let (variety, form) = ZerodhaExecutionAdapter::order_form(&limit_buy()).unwrap();
        assert_eq!(variety, "regular");
        let get = |k: &str| {
            form.iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("tradingsymbol"), Some("RELIANCE"));
        assert_eq!(get("exchange"), Some("NSE"));
        assert_eq!(get("product"), Some("CNC"));
        assert_eq!(get("order_type"), Some("LIMIT"));
        assert_eq!(get("price"), Some("1200.5"));
        let tag = get("tag").unwrap();
        assert!(
            tag.starts_with("apexma")
                && tag.len() <= 20
                && tag.chars().all(|c| c.is_ascii_alphanumeric()),
            "{tag}"
        );
        assert_eq!(get("trigger_price"), None);
    }

    #[test]
    fn order_form_validates_inputs() {
        let mut order = limit_buy();
        order.quantity = 1.5;
        assert!(ZerodhaExecutionAdapter::order_form(&order).is_err());
        let mut order = limit_buy();
        order.price = None;
        assert!(ZerodhaExecutionAdapter::order_form(&order).is_err());
        let mut order = limit_buy();
        order.order_type = OrderType::Stop;
        order.stop_price = None;
        assert!(ZerodhaExecutionAdapter::order_form(&order).is_err());
        let mut order = limit_buy();
        order.order_type = OrderType::TrailingStop;
        assert!(ZerodhaExecutionAdapter::order_form(&order).is_err());
    }

    #[test]
    fn broker_params_override_defaults() {
        let mut order = limit_buy();
        order.broker_params = Some(BrokerOrderParams {
            product: Some("MIS".into()),
            ..Default::default()
        });
        let (_, form) = ZerodhaExecutionAdapter::order_form(&order).unwrap();
        assert!(form.iter().any(|(k, v)| *k == "product" && v == "MIS"));
    }

    #[tokio::test]
    async fn place_order_posts_form_encoded_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders/regular"))
            .and(header("Authorization", "token key:tok"))
            .and(header("X-Kite-Version", "3"))
            .and(header("content-type", "application/x-www-form-urlencoded"))
            .and(body_string_contains("tradingsymbol=RELIANCE"))
            .and(body_string_contains("order_type=LIMIT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"status": "success", "data": {"order_id": "151220000000000"}}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let id = adapter(&server).place_order(&limit_buy()).await.unwrap();
        assert_eq!(id.0, "151220000000000");
    }

    #[tokio::test]
    async fn token_exception_clears_session() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders/regular"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "status": "error",
                "message": "Incorrect `api_key` or `access_token`.",
                "error_type": "TokenException"
            })))
            .mount(&server)
            .await;
        let adapter = adapter(&server);
        let err = adapter.place_order(&limit_buy()).await.unwrap_err();
        assert!(err.to_string().contains("TokenException"));
        assert!(!adapter.is_authenticated());
        assert!(adapter.session().token_expired());
        assert!(matches!(adapter.health(), AdapterHealth::Unhealthy(_)));
    }

    #[tokio::test]
    async fn order_exception_is_not_retried_and_keeps_session() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders/regular"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "status": "error",
                "message": "Insufficient funds.",
                "error_type": "InputException"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let adapter = adapter(&server);
        let err = adapter.place_order(&limit_buy()).await.unwrap_err();
        assert!(err.to_string().contains("Insufficient funds"));
        assert!(adapter.is_authenticated());
    }

    #[tokio::test]
    async fn order_status_uses_latest_history_entry() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders/42"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "data": [
                    {"order_id": "42", "status": "OPEN", "exchange": "NSE", "tradingsymbol": "TCS",
                     "transaction_type": "BUY", "order_type": "LIMIT", "quantity": 10,
                     "filled_quantity": 0, "price": 3000.0, "average_price": 0},
                    {"order_id": "42", "status": "COMPLETE", "exchange": "NSE", "tradingsymbol": "TCS",
                     "transaction_type": "BUY", "order_type": "LIMIT", "quantity": 10,
                     "filled_quantity": 10, "price": 3000.0, "average_price": 2999.5}
                ]
            })))
            .mount(&server)
            .await;
        let order = adapter(&server)
            .get_order_status(&OrderId("42".into()))
            .await
            .unwrap();
        assert_eq!(order.status, OrderStatus::Filled);
        assert_eq!(order.filled_qty, 10.0);
        assert_eq!(order.avg_price, 2999.5);
        assert_eq!(order.symbol.0, "TCS.NS");
    }

    #[tokio::test]
    async fn cancel_uses_order_variety() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders/7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "data": [{"order_id": "7", "variety": "amo", "status": "AMO REQ RECEIVED"}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/orders/amo/7"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"status": "success", "data": {"order_id": "7"}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        adapter(&server)
            .cancel_order(&OrderId("7".into()))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn positions_and_balance() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/portfolio/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "data": {"net": [
                    {"exchange": "NSE", "tradingsymbol": "INFY", "quantity": -5, "average_price": 1500.0,
                     "pnl": 25.0, "realised": 10.0, "unrealised": 15.0},
                    {"exchange": "NSE", "tradingsymbol": "TCS", "quantity": 0, "average_price": 0.0,
                     "pnl": 0.0, "realised": 5.0, "unrealised": 0.0}
                ]}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user/margins"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "data": {"equity": {
                    "available": {"cash": 100000.0, "live_balance": 99000.0},
                    "utilised": {"debits": 1000.0}
                }}
            })))
            .mount(&server)
            .await;
        let adapter = adapter(&server);
        let positions = adapter.get_positions().await.unwrap();
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].symbol.0, "INFY.NS");
        assert_eq!(positions[0].side, OrderSide::Sell);
        let balance = adapter.get_account_balance().await.unwrap();
        assert_eq!(balance.cash, 100000.0);
        assert_eq!(balance.margin_available, 99000.0);
        assert_eq!(balance.realized_pnl, 15.0);
        assert_eq!(balance.unrealized_pnl, 15.0);
    }

    #[tokio::test]
    async fn unauthenticated_calls_fail_fast() {
        let adapter = ZerodhaExecutionAdapter::new("key".into(), None).unwrap();
        assert!(adapter.place_order(&limit_buy()).await.is_err());
        assert!(adapter.get_positions().await.is_err());
    }

    /// Stand up a Kite whose order POST answers `post_status` after "accepting" the
    /// order, remembering the tag it carried, and whose order book then lists (or omits) it.
    async fn kite_that_accepts_then_fails(
        post_status: u16,
        list_the_order: bool,
    ) -> (MockServer, std::sync::Arc<std::sync::Mutex<String>>) {
        let server = MockServer::start().await;
        let seen_tag = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let capture = seen_tag.clone();
        Mock::given(method("POST"))
            .and(path("/orders/regular"))
            .respond_with(move |req: &wiremock::Request| {
                let body = String::from_utf8_lossy(&req.body).to_string();
                let tag = body
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("tag="))
                    .unwrap_or("")
                    .to_string();
                *capture.lock().unwrap() = tag;
                ResponseTemplate::new(post_status)
            })
            .expect(1) // an ambiguous placement is never retried
            .mount(&server)
            .await;
        let read = seen_tag.clone();
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(move |_: &wiremock::Request| {
                let data = if list_the_order {
                    json!([{"order_id": "RECOVERED-1", "tag": read.lock().unwrap().clone(), "status": "OPEN"}])
                } else {
                    json!([{"order_id": "OTHER", "tag": "someoneelse", "status": "OPEN"}])
                };
                ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
            })
            .mount(&server)
            .await;
        (server, seen_tag)
    }

    #[tokio::test]
    async fn a_5xx_on_placement_recovers_the_order_by_its_tag() {
        let (server, tag) = kite_that_accepts_then_fails(502, true).await;
        let id = adapter(&server).place_order(&limit_buy()).await.unwrap();
        assert_eq!(
            id.0, "RECOVERED-1",
            "the order was accepted, so it must not be reported as failed"
        );
        let tag = tag.lock().unwrap().clone();
        assert!(
            tag.starts_with("apexma") && tag.len() <= 20,
            "unique tag, got {tag:?}"
        );
    }

    #[tokio::test]
    async fn a_5xx_with_no_matching_order_is_reported_as_not_placed() {
        let (server, _) = kite_that_accepts_then_fails(504, false).await;
        let err = adapter(&server)
            .place_order(&limit_buy())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("did not place"), "{err}");
    }

    #[tokio::test]
    async fn every_placement_carries_a_different_tag() {
        let a = ZerodhaExecutionAdapter::order_form(&limit_buy()).unwrap().1;
        let b = ZerodhaExecutionAdapter::order_form(&limit_buy()).unwrap().1;
        let tag = |f: &Vec<(&'static str, String)>| {
            f.iter().find(|(k, _)| *k == "tag").unwrap().1.clone()
        };
        assert_ne!(tag(&a), tag(&b));
    }

    #[tokio::test]
    async fn an_unreadable_order_book_after_an_unclear_reply_says_the_outcome_is_unknown() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders/regular"))
            .respond_with(ResponseTemplate::new(504))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let err = adapter(&server)
            .place_order(&limit_buy())
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("outcome unknown") && text.contains("before sending it again"),
            "{text}"
        );
        let unknown = err
            .downcast_ref::<OutcomeUnknown>()
            .expect("typed, so the order manager does not record it as a rejection");
        assert!(unknown.client_tag.as_deref().unwrap().starts_with("apexma"));
    }

    #[tokio::test]
    async fn an_order_can_be_found_again_by_its_tag() {
        let server = MockServer::start().await;
        let row = json!({"order_id": "RECOVERED-1", "tag": "apexma123", "status": "OPEN",
            "tradingsymbol": "INFY", "exchange": "NSE", "transaction_type": "BUY",
            "order_type": "LIMIT", "quantity": 1, "price": 1500.0});
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"status": "success", "data": [row.clone()]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders/RECOVERED-1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"status": "success", "data": [row]})),
            )
            .mount(&server)
            .await;
        let zerodha = adapter(&server);

        let found = zerodha.find_order_by_client_tag("apexma123").await.unwrap();
        assert_eq!(found.unwrap().id.0, "RECOVERED-1");
        assert!(zerodha
            .find_order_by_client_tag("nobody")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn open_orders_and_realized_pnl_come_from_the_broker() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status":"success","data":[
                {"order_id":"1","status":"OPEN","exchange":"NSE","tradingsymbol":"TCS","transaction_type":"BUY",
                 "order_type":"LIMIT","quantity":1,"filled_quantity":0,"price":3000.0},
                {"order_id":"2","status":"COMPLETE","exchange":"NSE","tradingsymbol":"TCS","transaction_type":"BUY",
                 "order_type":"LIMIT","quantity":1,"filled_quantity":1,"price":3000.0}]})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/portfolio/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status":"success","data":{"net":[
                {"tradingsymbol":"A","quantity":0,"realised":12.5},{"tradingsymbol":"B","quantity":1,"realised":-2.5}]}})))
            .mount(&server)
            .await;
        let adapter = adapter(&server);
        let open = adapter.list_open_orders().await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id.0, "1");
        assert!(adapter.reports_realized_pnl());
        assert_eq!(adapter.realized_pnl().await.unwrap(), Some(10.0));
    }

    #[tokio::test]
    async fn an_unreadable_pnl_is_an_error_not_zero() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/portfolio/positions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        assert!(adapter(&server).realized_pnl().await.is_err());
    }

    fn net(rows: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(200)
            .set_body_json(json!({"status": "success", "data": {"net": rows}}))
    }

    async fn kite_holding(rows: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/portfolio/positions"))
            .respond_with(net(rows))
            .mount(&server)
            .await;
        server
    }

    fn row(positions: &[Position], symbol: &str, product: &str) -> Position {
        positions
            .iter()
            .find(|p| p.symbol.0 == symbol && p.product.as_deref() == Some(product))
            .unwrap_or_else(|| panic!("no {product} row of {symbol} in {positions:?}"))
            .clone()
    }

    #[tokio::test]
    async fn each_product_is_its_own_position_with_its_own_price_and_pnl() {
        let server = kite_holding(json!([
            {"exchange": "NSE", "tradingsymbol": "INFY", "product": "CNC", "quantity": 10,
             "average_price": 1400.0, "pnl": 200.0},
            {"exchange": "NSE", "tradingsymbol": "INFY", "product": "MIS", "quantity": 5,
             "average_price": 1600.0, "pnl": -40.0},
            {"exchange": "MCX", "tradingsymbol": "CRUDEOIL26DECFUT", "product": "NRML",
             "quantity": -2, "average_price": 6000.0, "multiplier": 100, "pnl": 1200.0},
            {"exchange": "NSE", "tradingsymbol": "TCS", "product": "CNC", "quantity": 0,
             "average_price": 0.0, "pnl": 15.0}
        ]))
        .await;
        let positions = adapter(&server).get_positions().await.unwrap();
        assert_eq!(positions.len(), 3, "{positions:?}");

        let delivery = row(&positions, "INFY.NS", "CNC");
        assert_eq!(
            (delivery.quantity, delivery.avg_price, delivery.pnl),
            (10.0, 1400.0, 200.0)
        );
        assert_eq!(delivery.exchange.as_deref(), Some("NSE"));
        assert!((delivery.pnl_pct - 200.0 / 14_000.0 * 100.0).abs() < 1e-9);

        let intraday = row(&positions, "INFY.NS", "MIS");
        assert_eq!(
            (intraday.quantity, intraday.avg_price, intraday.pnl),
            (5.0, 1600.0, -40.0)
        );
        assert!((intraday.pnl_pct - -40.0 / 8_000.0 * 100.0).abs() < 1e-9);

        let crude = row(&positions, "MCX:CRUDEOIL26DECFUT", "NRML");
        assert_eq!((crude.side.clone(), crude.quantity), (OrderSide::Sell, 2.0));
        assert_eq!(crude.exchange.as_deref(), Some("MCX"));
        // A lot is a hundred units: 1,200 on 12,00,000 of crude.
        assert!((crude.pnl_pct - 0.1).abs() < 1e-9, "{}", crude.pnl_pct);
    }

    #[tokio::test]
    async fn a_long_and_a_short_in_two_products_are_both_reported() {
        let server = kite_holding(json!([
            {"exchange": "NSE", "tradingsymbol": "INFY", "product": "CNC", "quantity": 10,
             "average_price": 1400.0, "pnl": 0.0},
            {"exchange": "NSE", "tradingsymbol": "INFY", "product": "MIS", "quantity": -10,
             "average_price": 1500.0, "pnl": 0.0}
        ]))
        .await;
        let positions = adapter(&server).get_positions().await.unwrap();
        assert_eq!(row(&positions, "INFY.NS", "CNC").side, OrderSide::Buy);
        assert_eq!(row(&positions, "INFY.NS", "MIS").side, OrderSide::Sell);
    }

    #[tokio::test]
    async fn two_rows_for_one_product_are_an_error_not_a_silent_overwrite() {
        let twice = json!({"exchange": "NSE", "tradingsymbol": "INFY", "product": "MIS",
                           "quantity": 1, "average_price": 1.0, "pnl": 0.0});
        let server = kite_holding(json!([twice.clone(), twice])).await;
        let error = adapter(&server).get_positions().await.unwrap_err();
        assert!(error.to_string().contains("twice"), "{error}");
    }

    #[tokio::test]
    async fn a_position_list_that_cannot_be_read_is_an_error_not_flat() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/portfolio/positions"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": {}})),
            )
            .mount(&server)
            .await;
        assert!(adapter(&server).get_positions().await.is_err());
    }

    fn held(exchange: Option<&str>, product: Option<&str>, symbol: &str) -> Position {
        Position {
            symbol: Symbol(symbol.into()),
            quantity: 1.0,
            avg_price: 1.0,
            side: OrderSide::Buy,
            pnl: 0.0,
            pnl_pct: 0.0,
            broker_id: "zerodha".into(),
            product: product.map(Into::into),
            exchange: exchange.map(Into::into),
        }
    }

    #[test]
    fn a_position_is_closed_with_its_own_product_and_exchange() {
        let zerodha = ZerodhaExecutionAdapter::new("key".into(), None).unwrap();
        for (symbol, exchange, product) in [
            ("INFY.NS", "NSE", "CNC"),
            ("INFY.BO", "BSE", "MIS"),
            ("NFO:NIFTY26DECFUT", "NFO", "NRML"),
            ("INFY.NS", "NSE", "MTF"),
        ] {
            let params = zerodha
                .close_params(&held(Some(exchange), Some(product), symbol))
                .unwrap()
                .expect("Zerodha orders name a product");
            assert_eq!(params.product.as_deref(), Some(product));
            assert_eq!(params.exchange.as_deref(), Some(exchange));
            assert_eq!((params.variety, params.validity), (None, None));
        }
    }

    #[test]
    fn a_position_that_cannot_be_named_exactly_is_not_closed() {
        let zerodha = ZerodhaExecutionAdapter::new("key".into(), None).unwrap();
        for (position, why) in [
            (held(Some("NSE"), None, "INFY.NS"), "product"),
            (held(None, Some("CNC"), "INFY.NS"), "exchange"),
            (held(Some("NSE"), Some("CO"), "INFY.NS"), "in Kite"),
            (held(Some("NSE"), Some("BO"), "INFY.NS"), "in Kite"),
            (held(Some("NFO"), Some("NRML"), "INFY.NS"), "exchange"),
        ] {
            let error = zerodha.close_params(&position).unwrap_err().to_string();
            assert!(error.contains(why), "{position:?}: {error}");
        }
    }

    #[test]
    fn spellings_of_one_instrument_are_the_same() {
        let zerodha = ZerodhaExecutionAdapter::new("key".into(), None).unwrap();
        for other in ["RELIANCE", "reliance.ns", "NSE:RELIANCE"] {
            assert!(zerodha.same_instrument("RELIANCE.NS", other), "{other}");
        }
        for other in ["RELIANCE.BO", "TCS.NS", "NFO:RELIANCE"] {
            assert!(!zerodha.same_instrument("RELIANCE.NS", other), "{other}");
        }
    }

    #[tokio::test]
    async fn listed_orders_carry_their_product_working_or_not() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status":"success","data":[
                {"order_id":"1","status":"OPEN","exchange":"NSE","tradingsymbol":"INFY","product":"MIS",
                 "transaction_type":"SELL","order_type":"LIMIT","quantity":5,"filled_quantity":2,"price":1500.0},
                {"order_id":"2","status":"COMPLETE","exchange":"NSE","tradingsymbol":"INFY","product":"CNC",
                 "transaction_type":"SELL","order_type":"MARKET","quantity":1,"filled_quantity":1}]})))
            .mount(&server)
            .await;
        let listed = adapter(&server).orders_with_product().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].product.as_deref(), Some("MIS"));
        assert_eq!(listed[0].order.symbol.0, "INFY.NS");
        assert_eq!(listed[0].order.filled_qty, 2.0);
        assert_eq!(listed[1].order.status, OrderStatus::Filled);
    }

    #[tokio::test]
    async fn an_order_list_that_cannot_be_read_is_an_error_not_an_empty_list() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"status": "success", "data": null})),
            )
            .mount(&server)
            .await;
        assert!(adapter(&server).orders_with_product().await.is_err());
    }
}
