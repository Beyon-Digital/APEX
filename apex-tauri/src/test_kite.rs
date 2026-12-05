//! The whole app with Zerodha played by a local mock server that keeps books: an order placed
//! fills (or not), and its fill moves the position row of its own exchange and product.

use std::sync::{Arc, Mutex};

use apex_adapters::execution::zerodha_execution::ZerodhaExecutionAdapter;
use apex_adapters::kite::instruments::InstrumentMaster;
use apex_adapters::kite::KiteSession;
use apex_core::domain::models::{Quote, Symbol};
use apex_core::ports::audit::{OrderAuditEvent, OrderAuditSink};
use serde_json::{json, Value};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::state::AppState;

/// What the mock does with the next orders placed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Fill {
    /// Fills in full at once.
    #[default]
    All,
    /// Stays working with this much filled.
    Working(i64),
    /// Rejected, nothing filled.
    Rejected,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub exchange: String,
    pub symbol: String,
    pub product: String,
    pub quantity: i64,
}

#[derive(Default)]
pub struct Books {
    pub rows: Vec<Row>,
    pub orders: Vec<Value>,
    /// Bodies of the orders posted.
    pub posted: Vec<String>,
    pub fill: Fill,
    /// Answer a placement with a gateway timeout, and fail the reads of the order book that follow.
    pub lose_reply: bool,
    pub book_unreadable: u32,
    pub positions_down: bool,
    /// Answer a placement with a gateway timeout while the order book stays readable and
    /// does not list the order.
    pub gateway_timeout: bool,
    /// How long a placement takes to be answered.
    pub slow_placement: std::time::Duration,
}

impl Books {
    fn move_row(&mut self, exchange: &str, symbol: &str, product: &str, change: i64) {
        match self
            .rows
            .iter_mut()
            .find(|r| r.exchange == exchange && r.symbol == symbol && r.product == product)
        {
            Some(row) => row.quantity += change,
            None => self.rows.push(Row {
                exchange: exchange.into(),
                symbol: symbol.into(),
                product: product.into(),
                quantity: change,
            }),
        }
    }

    /// What is held in INFY in a product: long is positive.
    pub fn held(&self, product: &str) -> i64 {
        self.rows
            .iter()
            .filter(|r| r.symbol == "INFY" && r.product == product)
            .map(|r| r.quantity)
            .sum()
    }

    /// Set the INFY row of a product, as a trade made in Kite would.
    pub fn holds(&mut self, product: &str, quantity: i64) {
        let change = quantity - self.held(product);
        self.move_row("NSE", "INFY", product, change);
    }

    /// A working limit order in INFY that APEX did not place.
    pub fn works(&mut self, side: &str, product: &str, quantity: i64) {
        let id = format!("9{:010}", self.orders.len() + 1);
        self.orders
            .push(json!({"order_id": id, "status": "OPEN", "exchange": "NSE",
            "tradingsymbol": "INFY", "product": product, "transaction_type": side,
            "order_type": "LIMIT", "quantity": quantity, "filled_quantity": 0, "price": 100.0}));
    }

    /// Fill more of an order and finish it with `status`.
    pub fn finish(&mut self, index: usize, filled: i64, status: &str) {
        let order = self.orders[index].clone();
        let text = |key: &str| order[key].as_str().unwrap_or_default().to_string();
        let more = filled - order["filled_quantity"].as_i64().unwrap_or(0);
        let sign = if text("transaction_type") == "BUY" {
            1
        } else {
            -1
        };
        self.move_row(
            &text("exchange"),
            &text("tradingsymbol"),
            &text("product"),
            sign * more,
        );
        self.orders[index]["filled_quantity"] = filled.into();
        self.orders[index]["status"] = status.into();
    }

    /// Whether the order posted at `index` carried every one of these form fields.
    pub fn sent(&self, index: usize, fields: &[&str]) -> bool {
        self.posted.get(index).is_some_and(|body| {
            fields
                .iter()
                .all(|field| body.split('&').any(|pair| pair == *field))
        })
    }
}

pub type Shared = Arc<Mutex<Books>>;

#[derive(Default)]
pub struct Trail(pub Mutex<Vec<OrderAuditEvent>>);

impl OrderAuditSink for Trail {
    fn record(&self, event: OrderAuditEvent) -> Result<(), String> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}

pub fn quote(symbol: &str) -> Quote {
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

fn ok(data: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
}

fn field(body: &str, key: &str) -> String {
    body.split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
        .unwrap_or_default()
}

fn place(books: &Shared, body: String) -> ResponseTemplate {
    let mut books = books.lock().unwrap();
    books.posted.push(body.clone());
    if books.gateway_timeout {
        return ResponseTemplate::new(504);
    }
    if books.lose_reply {
        // Every retry of the order book read that follows fails too.
        books.book_unreadable = 3;
        return ResponseTemplate::new(504);
    }
    let id = format!("26120500{:05}", books.orders.len() + 1);
    let quantity: i64 = field(&body, "quantity").parse().unwrap_or(0);
    let fill = books.fill;
    books.orders.push(json!({"order_id": id, "status": "OPEN",
        "exchange": field(&body, "exchange"), "tradingsymbol": field(&body, "tradingsymbol"),
        "product": field(&body, "product"), "transaction_type": field(&body, "transaction_type"),
        "order_type": field(&body, "order_type"), "quantity": quantity, "filled_quantity": 0,
        "tag": field(&body, "tag")}));
    let index = books.orders.len() - 1;
    match fill {
        Fill::All => books.finish(index, quantity, "COMPLETE"),
        Fill::Working(filled) => books.finish(index, filled, "OPEN"),
        Fill::Rejected => books.finish(index, 0, "REJECTED"),
    }
    ok(json!({"order_id": id})).set_delay(books.slow_placement)
}

async fn kite() -> (MockServer, Shared) {
    let server = MockServer::start().await;
    let books = Shared::default();
    let held = books.clone();
    Mock::given(method("GET"))
        .and(path("/portfolio/positions"))
        .respond_with(move |_: &Request| {
            let books = held.lock().unwrap();
            if books.positions_down {
                return ResponseTemplate::new(500);
            }
            let net: Vec<Value> = books
                .rows
                .iter()
                .filter(|r| r.quantity != 0)
                .map(|r| {
                    json!({"exchange": r.exchange, "tradingsymbol": r.symbol,
                        "product": r.product, "quantity": r.quantity,
                        "average_price": 100.0, "pnl": 0.0})
                })
                .collect();
            ok(json!({ "net": net }))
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
            place(&placed, String::from_utf8_lossy(&request.body).into_owned())
        })
        .mount(&server)
        .await;
    let one = books.clone();
    Mock::given(method("GET"))
        .and(path_regex("^/orders/[0-9]+$"))
        .respond_with(move |request: &Request| {
            let id = request.url.path().rsplit('/').next().unwrap_or_default();
            match one
                .lock()
                .unwrap()
                .orders
                .iter()
                .find(|o| o["order_id"] == id)
            {
                Some(order) => ok(json!([order])),
                None => ResponseTemplate::new(400),
            }
        })
        .mount(&server)
        .await;
    let cancelled = books.clone();
    Mock::given(method("DELETE"))
        .and(path_regex("^/orders/regular/[0-9]+$"))
        .respond_with(move |request: &Request| {
            let id = request.url.path().rsplit('/').next().unwrap_or_default();
            let mut books = cancelled.lock().unwrap();
            if let Some(order) = books.orders.iter_mut().find(|o| o["order_id"] == id) {
                order["status"] = "CANCELLED".into();
            }
            ok(json!({ "order_id": id }))
        })
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/portfolio/holdings"))
        .respond_with(ok(json!([])))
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

pub struct App {
    pub state: AppState,
    pub paths: crate::commands::python_runtime::RuntimePaths,
    pub books: Shared,
    pub trail: Arc<Trail>,
    _server: MockServer,
}

impl App {
    pub fn posted(&self) -> usize {
        self.books.lock().unwrap().posted.len()
    }

    pub fn books(&self) -> std::sync::MutexGuard<'_, Books> {
        self.books.lock().unwrap()
    }

    /// INFY as the mock holds it: delivery, then intraday.
    pub fn rows(&self) -> (i64, i64) {
        let books = self.books();
        (books.held("CNC"), books.held("MIS"))
    }
}

/// An app whose Zerodha is the mock, flat, with automations and shorting allowed live and live
/// trading not yet armed.
pub async fn app(name: &str) -> App {
    let (mut state, paths) = crate::commands::copilot_tools::test_support::state(name).await;
    state.automations_cfg.allow_live_trading = true;
    state.automations_cfg.allow_live_shorting = true;
    let (server, books) = kite().await;
    let session =
        KiteSession::with_base_url("key".into(), Some("tok".into()), server.uri()).unwrap();
    state.otm.register_execution(
        "zerodha".into(),
        Arc::new(ZerodhaExecutionAdapter::from_shared(
            session,
            Arc::new(InstrumentMaster::new()),
        )),
    );
    for symbol in ["INFY.NS", "AAPL"] {
        let mark = quote(symbol);
        state.paper.update_quote(&mark);
        state.aggregator.quote_cache().insert(symbol.into(), mark);
    }
    let trail = Arc::new(Trail::default());
    state.otm.set_audit_sink(trail.clone());
    App {
        state,
        paths,
        books,
        trail,
        _server: server,
    }
}
