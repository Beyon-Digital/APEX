//! Reduce-only closing of positions.
//!
//! A close is checked against the broker's own books at the moment it is sent: that position must
//! still be open on the same side, and what could already be closing it is taken off. It goes out
//! with the position's own product and exchange, so it can reduce that position and nothing else.
//!
//! Design: `docs/superpowers/specs/2026-12-05-safe-close-design.md`.

use std::collections::{HashMap, HashSet};

use super::*;

/// Float noise in a broker's quantities.
const DUST: f64 = 1e-9;

/// A close checked against the broker's books. While it is held no other close can be planned at
/// that broker, so what it checked still holds when [`send`](Self::send) sends it.
pub struct PlannedClose<'a> {
    otm: &'a OrderTradeManager,
    broker_id: String,
    order: NewOrderRequest,
    held: f64,
    working: f64,
    _closing: tokio::sync::OwnedMutexGuard<()>,
    _paper: Option<tokio::sync::MutexGuard<'a, ()>>,
}

impl PlannedClose<'_> {
    /// Exactly what will be sent.
    pub fn order(&self) -> &NewOrderRequest {
        &self.order
    }

    /// Name who is closing, in place of the plain close tag.
    pub fn tagged(mut self, tag: &str) -> Self {
        self.order.tag = Some(tag.to_string());
        self
    }

    /// What the broker held in the position when it was read.
    pub fn held(&self) -> f64 {
        self.held
    }

    /// How much of it orders already on their way could close.
    pub fn working(&self) -> f64 {
        self.working
    }

    /// Send it, through the same risk check, audit trail and tracking as any order.
    pub async fn send(self, ctx: AuditContext) -> Result<OrderId> {
        self.otm
            .submit_locked(self.order.clone(), &self.broker_id, ctx, true)
            .await
    }
}

fn direction(side: &OrderSide) -> &'static str {
    match side {
        OrderSide::Buy => "long",
        OrderSide::Sell => "short",
    }
}

impl OrderTradeManager {
    /// Every position a broker holds in `symbol`, one for each product.
    pub fn positions_in(&self, broker_id: &str, symbol: &str) -> Vec<Position> {
        let adapter = self.adapter(broker_id).ok();
        self.positions
            .iter()
            .filter(|p| {
                p.broker_id == broker_id
                    && adapter.as_ref().map_or(p.symbol.0 == symbol, |adapter| {
                        adapter.same_instrument(&p.symbol.0, symbol)
                    })
            })
            .map(|p| p.clone())
            .collect()
    }

    /// What a broker holds in `symbol` across its products: long is positive, short negative.
    pub fn signed_quantity(&self, broker_id: &str, symbol: &str) -> f64 {
        self.positions_in(broker_id, symbol)
            .iter()
            .map(signed)
            .filter(|quantity| quantity.is_finite())
            .sum()
    }

    /// Whether two symbols name the same instrument at a broker.
    pub fn same_instrument(&self, broker_id: &str, a: &str, b: &str) -> bool {
        self.adapter(broker_id)
            .map_or(a == b, |adapter| adapter.same_instrument(a, b))
    }

    /// Whether APEX knows of an order in `symbol` that is still working at a broker, or may be.
    pub fn has_working_order(&self, broker_id: &str, symbol: &str) -> bool {
        self.open_orders.iter().any(|order| {
            order.broker_id == broker_id
                && !is_final(&order.status)
                && self.same_instrument(broker_id, &order.symbol.0, symbol)
        })
    }

    /// The position an order would land in at a broker.
    pub fn position_row(
        &self,
        broker_id: &str,
        order: &NewOrderRequest,
    ) -> Result<Option<BrokerOrderParams>> {
        Ok(self.adapter(broker_id)?.opens_in(order))
    }

    /// An order as the broker has it now. A live order APEX is tracking is brought up to date.
    pub async fn order_report(&self, broker_id: &str, order_id: &OrderId) -> Result<Order> {
        let mut order = self.adapter(broker_id)?.get_order_status(order_id).await?;
        order.broker_id = broker_id.to_string();
        if broker_id != "paper"
            && self
                .open_orders
                .contains_key(&order_key(broker_id, &order_id.0))
        {
            self.apply_broker_order_update(order.clone()).await;
        }
        Ok(order)
    }

    /// APEX's own orders that could be closing a position: those working or of unknown outcome,
    /// and those still on their way to the broker. Keyed by order id.
    fn own_claims(
        &self,
        adapter: &Arc<dyn ExecutionPort>,
        broker_id: &str,
        symbol: &str,
        side: &OrderSide,
        product: Option<&str>,
    ) -> HashMap<String, f64> {
        let mut claims = HashMap::new();
        for entry in self.open_orders.iter() {
            let order = entry.value();
            let sent_as = self.order_products.get(entry.key()).map(|p| p.clone());
            if order.broker_id == broker_id
                && order.side == *side
                && !is_final(&order.status)
                && adapter.same_instrument(&order.symbol.0, symbol)
                && may_reduce(sent_as.as_deref(), product)
            {
                claims.insert(
                    order.id.0.clone(),
                    (order.quantity - order.filled_qty).max(0.0),
                );
            }
        }
        let reserved = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for r in reserved.iter() {
            if r.broker_id == broker_id
                && r.side == *side
                && adapter.same_instrument(&r.symbol, symbol)
                && may_reduce(r.product.as_deref(), product)
            {
                claims.insert(format!("in-flight-{}", r.id), r.quantity);
            }
        }
        claims
    }

    /// Check a close against what the broker holds and has working right now. Nothing is sent
    /// until [`PlannedClose::send`]. An error means nothing may be sent, and says why.
    pub async fn plan_close(
        &self,
        broker_id: &str,
        close: &PositionClose,
    ) -> Result<PlannedClose<'_>> {
        let quantity = close.quantity;
        if !(quantity.is_finite() && quantity > 0.0) {
            return Err(anyhow!("Enter a quantity above zero; nothing was sent"));
        }
        let adapter = self.adapter(broker_id)?;
        let lock = self
            .closing
            .entry(broker_id.to_string())
            .or_default()
            .clone();
        let closing = lock.lock_owned().await;
        let paper = if broker_id == "paper" {
            Some(self.paper_operations.lock().await)
        } else {
            None
        };

        let symbol = &close.symbol.0;
        let product = close.product.as_deref();
        let side = close.order_side();
        let mut own = self.own_claims(&adapter, broker_id, symbol, &side, product);
        // Orders before positions: one that fills between the two reads is then counted twice,
        // which refuses too much, and never missed, which would send too much.
        let listed = adapter.orders_with_product().await.map_err(|e| {
            anyhow!("Could not read the orders at {broker_id} ({e}); nothing was sent")
        })?;
        let rows = adapter.get_positions().await.map_err(|e| {
            anyhow!("Could not read the positions at {broker_id} ({e}); nothing was sent")
        })?;
        own.extend(self.own_claims(&adapter, broker_id, symbol, &side, product));
        self.store_positions(broker_id, rows.clone());

        let label = match product {
            Some(product) => format!("{symbol} {product}"),
            None => symbol.clone(),
        };
        let row = rows
            .into_iter()
            .find(|p| {
                p.quantity > 0.0
                    && p.product == close.product
                    && p.exchange == close.exchange
                    && adapter.same_instrument(&p.symbol.0, symbol)
            })
            .ok_or_else(|| {
                anyhow!("The {label} position is no longer open at {broker_id}; nothing was sent")
            })?;
        if row.side != close.side {
            return Err(anyhow!(
                "The {label} position is now {}, not {}; nothing was sent",
                direction(&row.side),
                direction(&close.side)
            ));
        }
        let params = adapter.close_params(&row)?;

        let mut working = 0.0;
        let mut known = HashSet::new();
        for ListedOrder {
            order,
            product: sent_as,
        } in &listed
        {
            known.insert(order.id.0.as_str());
            if order.side == side
                && !is_final(&order.status)
                && adapter.same_instrument(&order.symbol.0, symbol)
                && may_reduce(sent_as.as_deref(), product)
            {
                working += (order.quantity - order.filled_qty).max(0.0);
            }
        }
        let mut unresolved = false;
        for (id, remaining) in &own {
            if !known.contains(id.as_str()) {
                working += remaining;
                unresolved |= id.starts_with("unknown-");
            }
        }

        let held = row.quantity;
        let closable = (held - working).max(0.0);
        if quantity > closable + DUST {
            if working <= 0.0 {
                return Err(anyhow!(
                    "The {label} position is {held}, so {quantity} cannot be closed; nothing was sent"
                ));
            }
            let doubt = if unresolved {
                format!(" One of them has an unknown outcome: check {broker_id}.")
            } else {
                String::new()
            };
            return Err(anyhow!(
                "Only {closable} of the {held} in {label} can be closed: working orders already cover {working}. Cancel them or close less; nothing was sent.{doubt}"
            ));
        }

        Ok(PlannedClose {
            otm: self,
            broker_id: broker_id.to_string(),
            order: close.order(params),
            held,
            working,
            _closing: closing,
            _paper: paper,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::application::risk_engine::RiskConfig;
    use crate::ports::audit::{OrderAuditEvent, OrderAuditSink};
    use crate::ports::execution::OutcomeUnknown;
    use std::sync::Mutex;
    use tokio::sync::Notify;

    /// A broker whose books the test writes, in the shape Zerodha's are read.
    #[derive(Default)]
    struct Broker {
        positions: Mutex<Vec<Position>>,
        orders: Mutex<Vec<ListedOrder>>,
        placed: Mutex<Vec<NewOrderRequest>>,
        calls: Mutex<Vec<&'static str>>,
        unreadable: Mutex<Option<&'static str>>,
        /// Lose the reply to a placement.
        unclear: Mutex<bool>,
        /// List an accepted order as working, as a real broker would.
        lists_accepted: Mutex<bool>,
        gate: Mutex<Option<(Arc<Notify>, Arc<Notify>)>>,
    }

    impl Broker {
        fn holds(&self, rows: Vec<Position>) {
            *self.positions.lock().unwrap() = rows;
        }
        fn lists(&self, orders: Vec<ListedOrder>) {
            *self.orders.lock().unwrap() = orders;
        }
        fn placed(&self) -> Vec<NewOrderRequest> {
            self.placed.lock().unwrap().clone()
        }
        fn read(&self, what: &'static str) -> Result<()> {
            self.calls.lock().unwrap().push(what);
            if *self.unreadable.lock().unwrap() == Some(what) {
                return Err(anyhow!("{what} could not be read"));
            }
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl ExecutionPort for Broker {
        async fn place_order(&self, order: &NewOrderRequest) -> Result<OrderId> {
            self.calls.lock().unwrap().push("place");
            let id = {
                let mut placed = self.placed.lock().unwrap();
                placed.push(order.clone());
                format!("B-{}", placed.len())
            };
            let gate = self.gate.lock().unwrap().clone();
            if let Some((entered, release)) = gate {
                entered.notify_one();
                release.notified().await;
            }
            if *self.unclear.lock().unwrap() {
                return Err(OutcomeUnknown::new("timed out", Some("tag".into())).into());
            }
            if *self.lists_accepted.lock().unwrap() {
                let mut accepted = listed(&id, order.side.clone(), order.quantity, None);
                accepted.order.symbol = order.symbol.clone();
                accepted.product = order.broker_params.as_ref().and_then(|p| p.product.clone());
                self.orders.lock().unwrap().push(accepted);
            }
            Ok(OrderId(id))
        }
        async fn cancel_order(&self, _: &OrderId) -> Result<()> {
            Ok(())
        }
        async fn modify_order(&self, _: &OrderId, _: &ModifyParams) -> Result<()> {
            Ok(())
        }
        async fn get_order_status(&self, id: &OrderId) -> Result<Order> {
            self.orders
                .lock()
                .unwrap()
                .iter()
                .find(|o| o.order.id == *id)
                .map(|o| o.order.clone())
                .ok_or_else(|| anyhow!("not listed yet"))
        }
        async fn get_positions(&self) -> Result<Vec<Position>> {
            self.read("positions")?;
            Ok(self.positions.lock().unwrap().clone())
        }
        async fn orders_with_product(&self) -> Result<Vec<ListedOrder>> {
            self.read("orders")?;
            Ok(self.orders.lock().unwrap().clone())
        }
        fn close_params(&self, position: &Position) -> Result<Option<BrokerOrderParams>> {
            Ok(Some(BrokerOrderParams {
                product: position.product.clone(),
                exchange: position.exchange.clone(),
                ..Default::default()
            }))
        }
        fn same_instrument(&self, a: &str, b: &str) -> bool {
            a.trim_end_matches(".NS") == b.trim_end_matches(".NS")
        }
        async fn get_account_balance(&self) -> Result<AccountBalance> {
            Ok(AccountBalance {
                total_value: 1_000_000.0,
                cash: 1_000_000.0,
                margin_used: 0.0,
                margin_available: 1_000_000.0,
                unrealized_pnl: 0.0,
                realized_pnl: 0.0,
                currency: "INR".into(),
            })
        }
        fn broker_id(&self) -> &'static str {
            "zerodha"
        }
        fn supported_order_types(&self) -> &[OrderType] {
            &[OrderType::Market, OrderType::Limit]
        }
        fn health(&self) -> AdapterHealth {
            AdapterHealth::Healthy
        }
    }

    #[derive(Default)]
    struct Trail(Mutex<Vec<OrderAuditEvent>>);

    impl OrderAuditSink for Trail {
        fn record(&self, event: OrderAuditEvent) -> Result<(), String> {
            self.0.lock().unwrap().push(event);
            Ok(())
        }
    }

    fn row(symbol: &str, product: &str, quantity: f64) -> Position {
        Position {
            symbol: Symbol(symbol.into()),
            quantity: quantity.abs(),
            avg_price: 100.0,
            side: if quantity < 0.0 {
                OrderSide::Sell
            } else {
                OrderSide::Buy
            },
            pnl: 0.0,
            pnl_pct: 0.0,
            broker_id: "zerodha".into(),
            product: Some(product.into()),
            exchange: Some("NSE".into()),
        }
    }

    fn listed(id: &str, side: OrderSide, quantity: f64, product: Option<&str>) -> ListedOrder {
        ListedOrder {
            order: Order {
                id: OrderId(id.into()),
                symbol: Symbol("INFY.NS".into()),
                side,
                order_type: OrderType::Limit,
                quantity,
                price: Some(100.0),
                stop_price: None,
                status: OrderStatus::Open,
                filled_qty: 0.0,
                avg_price: 0.0,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
                broker_id: "zerodha".into(),
                source: "api".into(),
                rejection_reason: None,
            },
            product: product.map(Into::into),
        }
    }

    fn close(product: &str, side: OrderSide, quantity: f64) -> PositionClose {
        PositionClose {
            symbol: Symbol("INFY.NS".into()),
            exchange: Some("NSE".into()),
            product: Some(product.into()),
            side,
            quantity,
        }
    }

    fn sell_down(quantity: f64) -> PositionClose {
        close("MIS", OrderSide::Buy, quantity)
    }

    fn order(symbol: &str, side: OrderSide, quantity: f64) -> NewOrderRequest {
        NewOrderRequest {
            symbol: Symbol(symbol.into()),
            side,
            order_type: OrderType::Limit,
            quantity,
            price: Some(100.0),
            stop_price: None,
            tag: None,
            broker_params: None,
        }
    }

    fn quote(symbol: &str) -> Quote {
        Quote {
            symbol: Symbol(symbol.into()),
            bid: 100.0,
            ask: 100.0,
            last: 100.0,
            open: 100.0,
            high: 100.0,
            low: 100.0,
            volume: 1,
            change_pct: 0.0,
            vwap: 100.0,
            updated_at: chrono::Utc::now(),
        }
    }

    fn rig_with(config: RiskConfig) -> (Arc<OrderTradeManager>, Arc<Broker>, Arc<RiskEngine>) {
        let risk = Arc::new(RiskEngine::new(RiskConfig {
            duplicate_window_ms: 0,
            ..config
        }));
        let otm = OrderTradeManager::new(risk.clone(), Arc::new(MessageBus::new()));
        let cache = Arc::new(DashMap::new());
        for symbol in ["INFY.NS", "TCS.NS", "SBIN.NS"] {
            cache.insert(symbol.to_string(), quote(symbol));
        }
        otm.set_quote_cache(cache);
        let broker = Arc::new(Broker::default());
        otm.register_execution("zerodha".into(), broker.clone());
        (Arc::new(otm), broker, risk)
    }

    /// An exit must stay possible when no verified price exists for the symbol: a close only
    /// reduces, so the cached price may value it.
    #[tokio::test]
    async fn a_live_close_is_still_possible_without_a_verified_price() {
        let (otm, broker, _) = rig();
        otm.set_live_price_source(Arc::new(|_: &str| None));
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        otm.plan_close("zerodha", &sell_down(10.0))
            .await
            .unwrap()
            .send(AuditContext::new("user", None))
            .await
            .unwrap();
        assert_eq!(broker.placed().len(), 1);
    }

    fn rig() -> (Arc<OrderTradeManager>, Arc<Broker>, Arc<RiskEngine>) {
        rig_with(RiskConfig::default())
    }

    /// Wait for an order to reach the broker, failing instead of hanging if none does.
    async fn reached(entered: &Notify) {
        tokio::time::timeout(std::time::Duration::from_secs(10), entered.notified())
            .await
            .expect("no order reached the broker");
    }

    async fn send(otm: &OrderTradeManager, wanted: &PositionClose) -> Result<OrderId> {
        otm.plan_close("zerodha", wanted)
            .await?
            .send(AuditContext::new("user", None))
            .await
    }

    async fn refused(otm: &OrderTradeManager, wanted: &PositionClose) -> String {
        match send(otm, wanted).await {
            Ok(id) => panic!("{wanted:?} was sent as {}", id.0),
            Err(error) => error.to_string(),
        }
    }

    // ---- positions by product ----

    #[tokio::test]
    async fn each_product_is_kept_and_closing_one_leaves_the_other() {
        let (otm, broker, _) = rig();
        broker.holds(vec![
            row("INFY.NS", "CNC", 60.0),
            row("INFY.NS", "MIS", -20.0),
        ]);
        otm.reconcile_positions("zerodha").await.unwrap();
        assert_eq!(otm.get_positions().len(), 2);
        assert_eq!(otm.positions_in("zerodha", "INFY.NS").len(), 2);
        assert_eq!(otm.signed_quantity("zerodha", "INFY.NS"), 40.0);
        assert_eq!(
            otm.signed_quantity("zerodha", "INFY"),
            40.0,
            "same instrument"
        );
        assert_eq!(otm.signed_quantity("zerodha", "TCS.NS"), 0.0);

        let mut updates = otm.bus.subscribe(Topic::PositionUpdate);
        broker.holds(vec![row("INFY.NS", "CNC", 60.0)]);
        otm.reconcile_positions("zerodha").await.unwrap();
        assert_eq!(otm.signed_quantity("zerodha", "INFY.NS"), 60.0);
        let mut gone = Vec::new();
        while let Ok(BusMessage::PositionData(p)) = updates.try_recv() {
            if p.quantity == 0.0 {
                gone.push(p.product);
            }
        }
        assert_eq!(gone, [Some("MIS".to_string())]);
    }

    #[tokio::test]
    async fn the_signed_quantity_reads_direction_and_ignores_nonsense() {
        let (otm, broker, _) = rig();
        for (quantity, expected) in [(7.0, 7.0), (-7.0, -7.0), (f64::NAN, 0.0)] {
            broker.holds(vec![row("INFY.NS", "MIS", quantity)]);
            otm.reconcile_positions("zerodha").await.unwrap();
            assert_eq!(otm.signed_quantity("zerodha", "INFY.NS"), expected);
        }
    }

    #[tokio::test]
    async fn the_position_size_limit_sees_every_product_of_a_symbol() {
        let (otm, broker, _) = rig_with(RiskConfig {
            max_position_size: 100.0,
            ..Default::default()
        });
        broker.holds(vec![
            row("INFY.NS", "CNC", 60.0),
            row("INFY.NS", "MIS", 40.0),
        ]);
        otm.reconcile_positions("zerodha").await.unwrap();
        for symbol in ["INFY.NS", "INFY"] {
            let error = otm
                .submit_order(order(symbol, OrderSide::Buy, 1.0), "zerodha")
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains("101"), "{symbol}: {error}");
        }
        assert!(broker.placed().is_empty());
    }

    #[tokio::test]
    async fn the_open_positions_limit_counts_symbols_not_products() {
        let (otm, broker, _) = rig_with(RiskConfig {
            max_open_positions: 2,
            ..Default::default()
        });
        broker.holds(vec![row("INFY.NS", "CNC", 1.0), row("INFY.NS", "MIS", 1.0)]);
        otm.reconcile_positions("zerodha").await.unwrap();
        otm.submit_order(order("TCS.NS", OrderSide::Buy, 1.0), "zerodha")
            .await
            .expect("one symbol held, so a second may be opened");

        // A long and a short that cancel out are still a symbol being held.
        broker.holds(vec![
            row("INFY.NS", "CNC", 10.0),
            row("INFY.NS", "MIS", -10.0),
            row("TCS.NS", "CNC", 1.0),
        ]);
        otm.reconcile_positions("zerodha").await.unwrap();
        let error = otm
            .submit_order(order("SBIN.NS", OrderSide::Buy, 1.0), "zerodha")
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("open positions"), "{error}");
    }

    // ---- reduce-only close ----

    #[tokio::test]
    async fn a_close_is_a_market_order_on_the_other_side_with_the_positions_product() {
        let (otm, broker, _) = rig();
        broker.holds(vec![
            row("INFY.NS", "CNC", 4.0),
            row("INFY.NS", "MIS", -10.0),
        ]);
        send(&otm, &close("MIS", OrderSide::Sell, 10.0))
            .await
            .unwrap();
        let sent = broker.placed().remove(0);
        assert_eq!(sent.side, OrderSide::Buy);
        assert_eq!(sent.order_type, OrderType::Market);
        assert_eq!(sent.quantity, 10.0);
        assert_eq!((sent.price, sent.stop_price), (None, None));
        let params = sent.broker_params.expect("product and exchange");
        assert_eq!(params.product.as_deref(), Some("MIS"));
        assert_eq!(params.exchange.as_deref(), Some("NSE"));
    }

    #[tokio::test]
    async fn the_broker_is_read_again_orders_first() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        send(&otm, &sell_down(10.0)).await.unwrap();
        let calls = broker.calls.lock().unwrap().clone();
        assert_eq!(&calls[..3], ["orders", "positions", "place"], "{calls:?}");
    }

    #[tokio::test]
    async fn a_position_that_shrank_or_went_or_turned_is_not_closed_from_the_old_figure() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        otm.reconcile_positions("zerodha").await.unwrap();

        broker.holds(vec![row("INFY.NS", "MIS", 4.0)]);
        let error = refused(&otm, &sell_down(10.0)).await;
        assert!(error.contains('4') && error.contains("10"), "{error}");
        // The fresh figure replaced the old one.
        assert_eq!(otm.signed_quantity("zerodha", "INFY.NS"), 4.0);

        broker.holds(Vec::new());
        let error = refused(&otm, &sell_down(4.0)).await;
        assert!(error.contains("no longer open"), "{error}");

        broker.holds(vec![row("INFY.NS", "MIS", -4.0)]);
        let error = refused(&otm, &sell_down(4.0)).await;
        assert!(error.contains("now short"), "{error}");

        // Held, but under another product: closing "MIS" there would open one.
        broker.holds(vec![row("INFY.NS", "CNC", 4.0)]);
        let error = refused(&otm, &sell_down(4.0)).await;
        assert!(error.contains("no longer open"), "{error}");
        assert!(broker.placed().is_empty());
    }

    #[tokio::test]
    async fn nonsense_quantities_are_refused() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        for quantity in [0.0, -1.0, f64::NAN, f64::INFINITY, 10.5] {
            refused(&otm, &sell_down(quantity)).await;
        }
        assert!(broker.placed().is_empty());
    }

    #[tokio::test]
    async fn orders_already_closing_the_position_are_taken_off_what_can_be_closed() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        let mut part_filled = listed("w1", OrderSide::Sell, 8.0, Some("MIS"));
        part_filled.order.status = OrderStatus::PartiallyFilled;
        part_filled.order.filled_qty = 5.0;
        let mut done = listed("w5", OrderSide::Sell, 10.0, Some("MIS"));
        done.order.status = OrderStatus::Filled;
        broker.lists(vec![
            part_filled,                                      // 3 still to sell
            listed("w2", OrderSide::Sell, 2.0, None),         // product not named: counted
            listed("w3", OrderSide::Sell, 10.0, Some("CNC")), // another product
            listed("w4", OrderSide::Buy, 10.0, Some("MIS")),  // adds to the position
            done,
        ]);
        let error = refused(&otm, &sell_down(6.0)).await;
        assert!(error.contains("working") && error.contains('5'), "{error}");
        assert!(broker.placed().is_empty());

        let planned = otm.plan_close("zerodha", &sell_down(5.0)).await.unwrap();
        assert_eq!((planned.held(), planned.working()), (10.0, 5.0));
        planned.send(AuditContext::new("user", None)).await.unwrap();
        assert_eq!(broker.placed()[0].quantity, 5.0);
    }

    #[tokio::test]
    async fn two_closes_at_once_cannot_both_send_the_whole_position() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        *broker.lists_accepted.lock().unwrap() = true;
        let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        *broker.gate.lock().unwrap() = Some((entered.clone(), release.clone()));

        let first = {
            let otm = otm.clone();
            tokio::spawn(async move { send(&otm, &sell_down(10.0)).await })
        };
        reached(&entered).await;
        let second = {
            let otm = otm.clone();
            tokio::spawn(async move { send(&otm, &sell_down(10.0)).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!second.is_finished(), "waits for the first");
        *broker.gate.lock().unwrap() = None;
        release.notify_one();

        first.await.unwrap().unwrap();
        let error = second.await.unwrap().unwrap_err().to_string();
        assert!(error.contains("working"), "{error}");
        assert_eq!(broker.placed().len(), 1);
    }

    #[tokio::test]
    async fn an_order_still_on_its_way_counts_against_the_close() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        otm.reconcile_positions("zerodha").await.unwrap();
        let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        *broker.gate.lock().unwrap() = Some((entered.clone(), release.clone()));
        let ticket = {
            let otm = otm.clone();
            tokio::spawn(async move {
                otm.submit_order(order("INFY", OrderSide::Sell, 7.0), "zerodha")
                    .await
            })
        };
        reached(&entered).await;
        *broker.gate.lock().unwrap() = None;

        let error = refused(&otm, &sell_down(4.0)).await;
        assert!(error.contains('7'), "{error}");
        release.notify_one();
        ticket.await.unwrap().unwrap();

        // Placed but not in the broker's list yet: still counted.
        let error = refused(&otm, &sell_down(4.0)).await;
        assert!(error.contains('7'), "{error}");
        assert_eq!(broker.placed().len(), 1);

        // Once the broker says it is finished it stops counting.
        let mut done = listed("B-1", OrderSide::Sell, 7.0, None);
        done.order.status = OrderStatus::Cancelled;
        broker.lists(vec![done]);
        send(&otm, &sell_down(10.0)).await.unwrap();
    }

    #[tokio::test]
    async fn an_unknown_outcome_blocks_sending_the_same_close_again() {
        let (otm, broker, _) = rig();
        broker.holds(vec![
            row("INFY.NS", "MIS", 10.0),
            row("INFY.NS", "CNC", 3.0),
        ]);
        *broker.unclear.lock().unwrap() = true;
        let error = send(&otm, &sell_down(10.0)).await.unwrap_err();
        assert!(error.downcast_ref::<OutcomeUnknown>().is_some(), "{error}");
        let tracked = otm.open_orders();
        assert_eq!(tracked.len(), 1);
        assert!(tracked[0].id.0.starts_with("unknown-"));

        *broker.unclear.lock().unwrap() = false;
        let error = refused(&otm, &sell_down(1.0)).await;
        assert!(error.contains("unknown outcome"), "{error}");
        assert_eq!(broker.placed().len(), 1);
        // It was sent as MIS, so the delivery position is not held up by it.
        send(&otm, &close("CNC", OrderSide::Buy, 3.0))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn nothing_is_sent_when_the_broker_cannot_be_read() {
        let (otm, broker, _) = rig();
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        for what in ["orders", "positions"] {
            *broker.unreadable.lock().unwrap() = Some(what);
            let error = refused(&otm, &sell_down(1.0)).await;
            assert!(error.contains(what), "{error}");
        }
        assert!(broker.placed().is_empty());
    }

    #[tokio::test]
    async fn a_close_is_risk_checked_and_audited_like_any_order() {
        let (otm, broker, risk) = rig();
        let trail = Arc::new(Trail::default());
        otm.set_audit_sink(trail.clone());
        broker.holds(vec![row("INFY.NS", "MIS", 10.0)]);
        send(&otm, &sell_down(2.0)).await.unwrap();
        {
            let events = trail.0.lock().unwrap();
            let submitted = events.iter().find(|e| e.event == "submitted").unwrap();
            assert_eq!(submitted.data["request"]["broker_params"]["product"], "MIS");
            assert!(events.iter().any(|e| e.event == "risk_accepted"));
        }
        risk.halt();
        let error = refused(&otm, &sell_down(2.0)).await;
        assert!(error.contains("Risk check failed"), "{error}");
        assert_eq!(broker.placed().len(), 1);
    }
}
