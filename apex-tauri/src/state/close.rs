//! Closing a position: reduce-only, behind the same safeguards as any order.
//!
//! The order manager checks the close against the broker's books and sends it; the live-trading
//! guard decides whether it may go.
//!
//! Design: `docs/superpowers/specs/2026-12-05-safe-close-design.md`.

use super::*;
use crate::dto::{ClosePreviewDto, OrderPreviewDto};
use apex_core::domain::models::{
    BrokerOrderParams, NewOrderRequest, OrderId, OrderSide, Position, PositionClose,
};

/// Float noise in a broker's quantities.
const DUST: f64 = 1e-9;

/// A position row as a message names it.
fn in_words(position: &Position) -> String {
    let side = match position.side {
        OrderSide::Buy => "long",
        OrderSide::Sell => "short",
    };
    let mut text = format!("{side} {}", position.quantity);
    if let Some(product) = &position.product {
        text.push_str(&format!(" {product}"));
    }
    if let Some(exchange) = &position.exchange {
        text.push_str(&format!(" on {exchange}"));
    }
    text
}

/// The close as it was asked for, before the broker has said how its position is closed. This is
/// what the audit trail records of a close refused that early.
fn as_asked(close: &PositionClose) -> NewOrderRequest {
    let named = close.product.is_some() || close.exchange.is_some();
    close.order(named.then(|| BrokerOrderParams {
        product: close.product.clone(),
        exchange: close.exchange.clone(),
        ..Default::default()
    }))
}

impl AppState {
    /// What a close would do now, and for a live broker the confirmation that sends it. An error
    /// means the broker's books do not allow it.
    pub async fn preview_close(
        &self,
        close: &PositionClose,
        broker_id: &str,
    ) -> std::result::Result<ClosePreviewDto, String> {
        if let Some(reason) = live_block_reason(broker_id) {
            return Err(reason.to_string());
        }
        let live = broker_id != "paper";
        let (order, held, working) = {
            let planned = self
                .otm
                .plan_close(broker_id, close)
                .await
                .map_err(|e| e.to_string())?;
            (planned.order().clone(), planned.held(), planned.working())
        };
        let (estimated_value, warnings) = self.preview_checks(broker_id, &order);
        let (confirmation_id, expires_in_secs) = if live && Self::confirmable(&warnings) {
            let (id, ttl) = self.live_guard.issue_close_confirmation(broker_id, close);
            (Some(id), ttl)
        } else {
            (None, 0)
        };
        Ok(ClosePreviewDto {
            order: OrderPreviewDto {
                broker_id: broker_id.to_string(),
                live,
                estimated_value,
                confirmation_id,
                expires_in_secs,
                warnings,
            },
            held,
            working,
        })
    }

    /// The open rows of a symbol at a broker, read now, in words.
    pub(crate) async fn describe_rows(
        &self,
        broker_id: &str,
        symbol: &str,
    ) -> std::result::Result<String, String> {
        self.otm.reconcile_positions(broker_id).await.map_err(|e| {
            format!("Could not read the {broker_id} positions ({e}); nothing was sent")
        })?;
        let rows: Vec<String> = self
            .otm
            .positions_in(broker_id, symbol)
            .iter()
            .map(in_words)
            .collect();
        Ok(if rows.is_empty() {
            format!("There is no open {symbol} position at {broker_id}.")
        } else {
            format!("Open in {symbol} at {broker_id}: {}.", rows.join("; "))
        })
    }

    /// An ordinary order goes out in the broker's default product, so one sent without a person
    /// looking at it cannot stand in for an exit. A live order on the other side of any open row
    /// of its symbol is refused, as is one when the rows cannot be read.
    pub(crate) async fn refuse_a_possible_exit(
        &self,
        order: &NewOrderRequest,
        broker_id: &str,
        source: OrderSource,
    ) -> std::result::Result<(), String> {
        if broker_id == "paper" {
            return Ok(());
        }
        let ctx = self.order_audit_context(order, broker_id, &LiveAuth::Unattended, Some(source));
        let refused = |stage: &str, reason: String| {
            self.otm
                .audit_refused_order(order, broker_id, &ctx, stage, &reason);
            Err(reason)
        };
        if let Some(reason) = live_block_reason(broker_id) {
            return refused("experimental_adapter", reason.to_string());
        }
        if let Err(reason) = self.live_guard.check_order(order) {
            return refused("live_guard", reason);
        }
        if let Err(error) = self.otm.reconcile_positions(broker_id).await {
            return refused(
                "reduce_only",
                format!(
                    "Could not read the {broker_id} positions ({error}), so this order might be an exit; nothing was sent"
                ),
            );
        }
        let against: Vec<String> = self
            .otm
            .positions_in(broker_id, &order.symbol.0)
            .iter()
            .filter(|p| p.quantity > 0.0 && p.side != order.side)
            .map(in_words)
            .collect();
        if against.is_empty() {
            return Ok(());
        }
        refused(
            "reduce_only",
            format!(
                "{broker_id} holds {} {} on the other side of this order. An ordinary order goes out in the default product and might not close it, or might open another position; nothing was sent. To exit or reduce it use close_position with that row's side, product and exchange",
                order.symbol.0,
                against.join("; ")
            ),
        )
    }

    /// Send a close a person asked for. A live broker needs live trading armed and the
    /// confirmation of exactly this close; the broker's books are read again before anything goes.
    pub async fn guarded_close(
        &self,
        close: PositionClose,
        broker_id: &str,
        confirmation: Option<&str>,
    ) -> std::result::Result<OrderId, String> {
        let source = crate::order_audit::manual_source();
        let auth = LiveAuth::Manual(confirmation);
        self.send_close(close, broker_id, auth, source, None, 0.0)
            .await
            .map_err(SendFailure::into_message)
    }

    /// Send a close for an automation, a strategy session or the Copilot: the same close behind
    /// the same safeguards, authorised as their orders are. `tag` names the caller on the order.
    /// Nothing is sent when the position holds less than `on_record`.
    pub(crate) async fn unattended_close(
        &self,
        close: PositionClose,
        broker_id: &str,
        source: OrderSource,
        tag: &str,
        on_record: f64,
    ) -> std::result::Result<OrderId, SendFailure> {
        let auth = LiveAuth::Unattended;
        self.send_close(close, broker_id, auth, source, Some(tag), on_record)
            .await
    }

    async fn send_close(
        &self,
        close: PositionClose,
        broker_id: &str,
        auth: LiveAuth<'_>,
        source: OrderSource,
        tag: Option<&str>,
        on_record: f64,
    ) -> std::result::Result<OrderId, SendFailure> {
        let mut asked = as_asked(&close);
        if let Some(tag) = tag {
            asked.tag = Some(tag.to_string());
        }
        let ctx = self.order_audit_context(&asked, broker_id, &auth, Some(source));
        let refused = |order: &NewOrderRequest, stage: &str, reason: String| {
            self.otm
                .audit_refused_order(order, broker_id, &ctx, stage, &reason);
            SendFailure::NotSent(reason)
        };
        if let Some(reason) = live_block_reason(broker_id) {
            return Err(refused(&asked, "experimental_adapter", reason.to_string()));
        }
        let live = broker_id != "paper";
        let disarms = self.live_guard.disarms();
        if live {
            self.live_guard
                .check_order(&asked)
                .and_then(|()| {
                    let LiveAuth::Manual(confirmation) = auth else {
                        return Ok(());
                    };
                    let id = confirmation.ok_or_else(|| {
                        "The close was not confirmed. Review and confirm it first.".to_string()
                    })?;
                    self.live_guard
                        .consume_close_confirmation(id, broker_id, &close)
                })
                .map_err(|reason| refused(&asked, "live_guard", reason))?;
        }
        let planned = self
            .otm
            .plan_close(broker_id, &close)
            .await
            .map_err(|e| refused(&asked, "reduce_only", e.to_string()))?;
        if planned.held() + DUST < on_record {
            let reason = format!(
                "The position is {}, less than the {on_record} on record as opened by rules and strategies; nothing was sent",
                planned.held()
            );
            return Err(refused(planned.order(), "ownership", reason));
        }
        let planned = match tag {
            Some(tag) => planned.tagged(tag),
            None => planned,
        };
        if !live {
            return planned
                .send(ctx.clone())
                .await
                .map_err(|e| SendFailure::NotSent(e.to_string()));
        }
        // Reading the broker took a moment: the guard is asked again before anything goes.
        let order = planned.order().clone();
        let slot = if self.live_guard.disarms() != disarms {
            Err("Live trading was disarmed while the broker was being read; nothing was sent. Review and confirm the close again.".to_string())
        } else {
            self.live_guard
                .check_order(&order)
                .and_then(|()| self.live_guard.reserve())
        }
        .map_err(|reason| refused(&order, "live_guard", reason))?;
        let sent = planned.send(ctx.clone()).await;
        self.settle_live_submission(sent, slot, broker_id).await
    }
}

#[cfg(test)]
mod tests {
    //! A close through the whole app, with Zerodha played by a local mock server.

    use crate::state::{AppState, LiveAuth};
    use apex_adapters::execution::zerodha_execution::ZerodhaExecutionAdapter;
    use apex_adapters::kite::instruments::InstrumentMaster;
    use apex_adapters::kite::KiteSession;
    use apex_core::domain::models::*;
    use apex_core::ports::audit::{OrderAuditEvent, OrderAuditSink};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// What the mock Kite holds and has been asked.
    #[derive(Default)]
    struct Books {
        positions: Vec<Value>,
        orders: Vec<Value>,
        /// Bodies of the orders posted.
        posted: Vec<String>,
        /// Answer a placement with a gateway timeout, and fail the next read of the order book.
        lose_reply: bool,
        book_unreadable: u32,
        slow_positions: Duration,
    }

    type Shared = Arc<Mutex<Books>>;

    fn ok(data: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
    }

    async fn kite() -> (MockServer, Shared) {
        let server = MockServer::start().await;
        let books = Shared::default();
        let held = books.clone();
        Mock::given(method("GET"))
            .and(path("/portfolio/positions"))
            .respond_with(move |_: &Request| {
                let books = held.lock().unwrap();
                ok(json!({"net": books.positions})).set_delay(books.slow_positions)
            })
            .mount(&server)
            .await;
        let listed = books.clone();
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(move |_: &Request| {
                let mut books = listed.lock().unwrap();
                if books.book_unreadable > 0 {
                    books.book_unreadable -= 1;
                    return ResponseTemplate::new(500);
                }
                ok(Value::Array(books.orders.clone()))
            })
            .mount(&server)
            .await;
        let placed = books.clone();
        Mock::given(method("POST"))
            .and(path("/orders/regular"))
            .respond_with(move |request: &Request| {
                let mut books = placed.lock().unwrap();
                books
                    .posted
                    .push(String::from_utf8_lossy(&request.body).into_owned());
                if books.lose_reply {
                    // Every retry of the order book read that follows fails too.
                    books.book_unreadable = 3;
                    return ResponseTemplate::new(504);
                }
                ok(json!({"order_id": format!("2612050000{}", books.posted.len())}))
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path_regex("^/orders/[0-9]+$"))
            .respond_with(|request: &Request| {
                let id = request.url.path().rsplit('/').next().unwrap_or_default();
                ok(json!([{"order_id": id, "status": "OPEN", "exchange": "NSE",
                    "tradingsymbol": "INFY", "product": "MIS", "transaction_type": "SELL",
                    "order_type": "MARKET", "quantity": 1, "filled_quantity": 0}]))
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user/margins"))
            .respond_with(ok(json!({"equity": {
                "available": {"cash": 1_000_000.0, "live_balance": 1_000_000.0},
                "utilised": {"debits": 0.0}}})))
            .mount(&server)
            .await;
        (server, books)
    }

    fn position(product: &str, quantity: i64) -> Value {
        json!({"exchange": "NSE", "tradingsymbol": "INFY", "product": product,
               "quantity": quantity, "average_price": 1500.0, "pnl": 0.0})
    }

    #[derive(Default)]
    struct Trail(Mutex<Vec<OrderAuditEvent>>);

    impl OrderAuditSink for Trail {
        fn record(&self, event: OrderAuditEvent) -> Result<(), String> {
            self.0.lock().unwrap().push(event);
            Ok(())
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

    /// An app whose Zerodha is the mock, holding INFY: 10 intraday and 4 delivery.
    async fn app(name: &str) -> (AppState, MockServer, Shared, Arc<Trail>) {
        let (state, _) = crate::commands::copilot_tools::test_support::state(name).await;
        let (server, books) = kite().await;
        books.lock().unwrap().positions = vec![position("MIS", 10), position("CNC", 4)];
        let session =
            KiteSession::with_base_url("key".into(), Some("tok".into()), server.uri()).unwrap();
        state.otm.register_execution(
            "zerodha".into(),
            Arc::new(ZerodhaExecutionAdapter::from_shared(
                session,
                Arc::new(InstrumentMaster::new()),
            )),
        );
        state
            .aggregator
            .quote_cache()
            .insert("INFY.NS".into(), quote("INFY.NS"));
        let trail = Arc::new(Trail::default());
        state.otm.set_audit_sink(trail.clone());
        (state, server, books, trail)
    }

    fn close(product: &str, quantity: f64) -> PositionClose {
        PositionClose {
            symbol: Symbol("INFY.NS".into()),
            exchange: Some("NSE".into()),
            product: Some(product.into()),
            side: OrderSide::Buy,
            quantity,
        }
    }

    async fn confirmed(state: &AppState, wanted: &PositionClose) -> String {
        let preview = state.preview_close(wanted, "zerodha").await.unwrap();
        preview
            .order
            .confirmation_id
            .unwrap_or_else(|| panic!("no confirmation: {:?}", preview.order.warnings))
    }

    async fn refused(
        state: &AppState,
        wanted: &PositionClose,
        confirmation: Option<&str>,
    ) -> String {
        match state
            .guarded_close(wanted.clone(), "zerodha", confirmation)
            .await
        {
            Ok(id) => panic!("{wanted:?} was sent as {}", id.0),
            Err(error) => error,
        }
    }

    fn posted(books: &Shared) -> Vec<String> {
        books.lock().unwrap().posted.clone()
    }

    #[tokio::test]
    async fn a_live_close_needs_arming_and_a_confirmation_and_sends_the_positions_product() {
        let (state, _server, books, trail) = app("close-live").await;
        let wanted = close("MIS", 10.0);

        let preview = state.preview_close(&wanted, "zerodha").await.unwrap();
        assert!(preview.order.live);
        assert_eq!(preview.order.confirmation_id, None);
        assert!(preview.order.warnings[0].contains("not armed"));
        assert_eq!((preview.held, preview.working), (10.0, 0.0));
        assert_eq!(preview.order.estimated_value, Some(1000.0));
        assert!(refused(&state, &wanted, None).await.contains("not armed"));

        state.live_guard.set_armed(true);
        assert!(refused(&state, &wanted, None).await.contains("confirm"));
        let id = confirmed(&state, &wanted).await;
        assert!(posted(&books).is_empty(), "nothing is sent by a preview");

        state
            .guarded_close(wanted.clone(), "zerodha", Some(&id))
            .await
            .unwrap();
        let body = posted(&books).remove(0);
        for field in [
            "tradingsymbol=INFY",
            "exchange=NSE",
            "product=MIS",
            "transaction_type=SELL",
            "order_type=MARKET",
            "quantity=10",
        ] {
            assert!(body.split('&').any(|pair| pair == field), "{field}: {body}");
        }
        assert_eq!(state.live_guard.orders_today(), 1);

        // Spent.
        assert!(refused(&state, &wanted, Some(&id))
            .await
            .contains("confirm"));
        assert_eq!(posted(&books).len(), 1);

        let events = trail.0.lock().unwrap();
        let submitted = events
            .iter()
            .find(|e| e.event == "submitted" && e.data["confirmed"] == true)
            .expect("the sent close is on record");
        assert_eq!(submitted.actor, "user");
        assert_eq!(submitted.data["request"]["broker_params"]["product"], "MIS");
        assert!(events
            .iter()
            .any(|e| e.event == "risk_rejected" && e.data["stage"] == "live_guard"));
    }

    #[tokio::test]
    async fn a_confirmation_covers_exactly_one_close_and_no_order() {
        let (state, _server, books, _) = app("close-bound").await;
        state.live_guard.set_armed(true);
        let wanted = close("MIS", 4.0);
        let mut other_quantity = wanted.clone();
        other_quantity.quantity = 5.0;
        let other_product = close("CNC", 4.0);
        let mut other_side = wanted.clone();
        other_side.side = OrderSide::Sell;
        for changed in [other_quantity, other_product, other_side] {
            let id = confirmed(&state, &wanted).await;
            let error = refused(&state, &changed, Some(&id)).await;
            assert!(error.contains("changed"), "{changed:?}: {error}");
        }

        // The confirmation of an ordinary order of the same shape is not one for a close.
        let order = wanted.order(Some(BrokerOrderParams {
            product: Some("MIS".into()),
            exchange: Some("NSE".into()),
            ..Default::default()
        }));
        let (order_id, _) = state.live_guard.issue_confirmation("zerodha", &order);
        assert!(refused(&state, &wanted, Some(&order_id))
            .await
            .contains("changed"));
        let close_id = confirmed(&state, &wanted).await;
        let error = state
            .guarded_submit(order, "zerodha", LiveAuth::Manual(Some(&close_id)))
            .await
            .unwrap_err();
        assert!(error.contains("changed"), "{error}");
        assert!(posted(&books).is_empty());
        assert_eq!(state.live_guard.orders_today(), 0);
    }

    #[tokio::test]
    async fn the_position_is_read_again_when_the_close_is_sent() {
        let (state, _server, books, trail) = app("close-reread").await;
        state.live_guard.set_armed(true);
        let wanted = close("MIS", 10.0);

        let id = confirmed(&state, &wanted).await;
        books.lock().unwrap().positions = vec![position("MIS", 4)];
        let error = refused(&state, &wanted, Some(&id)).await;
        assert!(error.contains('4') && error.contains("10"), "{error}");

        let id = confirmed(&state, &close("MIS", 4.0)).await;
        books.lock().unwrap().positions = vec![position("CNC", 4)];
        let error = refused(&state, &close("MIS", 4.0), Some(&id)).await;
        assert!(error.contains("no longer open"), "{error}");
        let error = state
            .preview_close(&close("MIS", 4.0), "zerodha")
            .await
            .unwrap_err();
        assert!(error.contains("no longer open"), "{error}");

        assert!(posted(&books).is_empty());
        assert_eq!(state.live_guard.orders_today(), 0);
        assert!(trail
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.event == "risk_rejected" && e.data["stage"] == "reduce_only"));
    }

    #[tokio::test]
    async fn a_close_keeps_the_caps_and_the_risk_checks() {
        let (state, _server, books, _) = app("close-caps").await;
        state.live_guard.set_armed(true);

        let most = state.live_guard.max_qty_per_order();
        books.lock().unwrap().positions = vec![position("MIS", most as i64 + 1)];
        let preview = state
            .preview_close(&close("MIS", most + 1.0), "zerodha")
            .await
            .unwrap();
        assert_eq!(preview.order.confirmation_id, None);
        assert!(refused(&state, &close("MIS", most + 1.0), Some("x"))
            .await
            .contains("per-order limit"));

        books.lock().unwrap().positions = vec![position("MIS", 10)];
        let wanted = close("MIS", 10.0);
        let id = confirmed(&state, &wanted).await;
        let spent: Vec<_> = (0..state.live_guard.max_orders_per_day())
            .map(|_| state.live_guard.reserve().unwrap())
            .collect();
        assert!(refused(&state, &wanted, Some(&id))
            .await
            .contains("Daily live order limit"));
        spent.into_iter().for_each(|slot| slot.refund());

        let id = confirmed(&state, &wanted).await;
        state.risk.halt();
        let error = refused(&state, &wanted, Some(&id)).await;
        assert!(error.contains("Risk check failed"), "{error}");
        assert_eq!(state.live_guard.orders_today(), 0, "the slot is given back");
        assert!(posted(&books).is_empty());
    }

    #[tokio::test]
    async fn disarming_while_the_broker_is_being_read_stops_the_close() {
        let (state, _server, books, _) = app("close-disarm").await;
        state.live_guard.set_armed(true);
        let wanted = close("MIS", 10.0);
        for arm_again in [false, true] {
            state.live_guard.set_armed(true);
            books.lock().unwrap().slow_positions = Duration::ZERO;
            let id = confirmed(&state, &wanted).await;
            books.lock().unwrap().slow_positions = Duration::from_millis(600);
            let (error, ()) = tokio::join!(refused(&state, &wanted, Some(&id)), async {
                tokio::time::sleep(Duration::from_millis(250)).await;
                state.live_guard.set_armed(false);
                if arm_again {
                    state.live_guard.set_armed(true);
                }
            });
            assert!(error.contains("disarmed"), "{error}");
        }
        assert!(posted(&books).is_empty());
        assert_eq!(state.live_guard.orders_today(), 0);
    }

    #[tokio::test]
    async fn an_unknown_outcome_keeps_its_place_and_is_not_sent_again() {
        let (state, _server, books, _) = app("close-unknown").await;
        state.live_guard.set_armed(true);
        let wanted = close("MIS", 10.0);
        let id = confirmed(&state, &wanted).await;
        books.lock().unwrap().lose_reply = true;
        let error = refused(&state, &wanted, Some(&id)).await;
        assert!(error.contains("outcome unknown"), "{error}");
        assert_eq!(state.live_guard.orders_today(), 1, "it may be live");

        books.lock().unwrap().book_unreadable = 0;
        let error = state.preview_close(&wanted, "zerodha").await.unwrap_err();
        assert!(error.contains("unknown outcome"), "{error}");
        assert_eq!(posted(&books).len(), 1);
    }

    #[tokio::test]
    async fn a_broker_that_takes_no_orders_cannot_be_sent_a_close() {
        let (state, _server, books, _) = app("close-blocked").await;
        state.live_guard.set_armed(true);
        for broker in ["angel_one", "groww", "binance", "nobody"] {
            let error = state
                .preview_close(&close("MIS", 1.0), broker)
                .await
                .unwrap_err();
            assert!(error.contains("disabled"), "{broker}: {error}");
            let error = state
                .guarded_close(close("MIS", 1.0), broker, None)
                .await
                .unwrap_err();
            assert!(error.contains("disabled"), "{broker}: {error}");
        }
        assert!(posted(&books).is_empty());
    }

    #[tokio::test]
    async fn a_paper_position_is_closed_and_never_turned_round() {
        let (state, _) = crate::commands::copilot_tools::test_support::state("close-paper").await;
        let mark = quote("AAPL");
        state.paper.update_quote(&mark);
        state
            .aggregator
            .quote_cache()
            .insert("AAPL".into(), mark.clone());
        let buy = NewOrderRequest {
            symbol: Symbol("AAPL".into()),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity: 10.0,
            price: None,
            stop_price: None,
            tag: None,
            broker_params: None,
        };
        state
            .guarded_submit(buy, "paper", LiveAuth::Manual(None))
            .await
            .unwrap();
        let wanted = |quantity| PositionClose {
            symbol: Symbol("AAPL".into()),
            exchange: None,
            product: None,
            side: OrderSide::Buy,
            quantity,
        };

        let preview = state.preview_close(&wanted(4.0), "paper").await.unwrap();
        assert!(!preview.order.live && preview.order.warnings.is_empty());
        assert_eq!(preview.held, 10.0);
        state
            .guarded_close(wanted(4.0), "paper", None)
            .await
            .unwrap();
        assert_eq!(state.otm.signed_quantity("paper", "AAPL"), 6.0);

        let error = state
            .guarded_close(wanted(7.0), "paper", None)
            .await
            .unwrap_err();
        assert!(error.contains('6'), "{error}");
        assert_eq!(state.otm.signed_quantity("paper", "AAPL"), 6.0);
        assert_eq!(state.live_guard.orders_today(), 0);
    }
}
