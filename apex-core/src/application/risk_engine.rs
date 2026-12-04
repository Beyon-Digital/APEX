use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use tracing::{error, warn};

use crate::domain::models::*;

/// Risk engine configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RiskConfig {
    /// Maximum value of a single order
    pub max_order_value: f64,
    /// Maximum position size as a fraction of portfolio (0.0 - 1.0)
    pub max_position_pct: f64,
    /// Maximum daily loss (absolute value) — HARD STOP
    pub max_daily_loss: f64,
    /// Window in ms to detect duplicate orders
    pub duplicate_window_ms: u64,
    /// Whether to strictly reject orders outside market hours
    pub strict_market_hours: bool,
    /// Largest position per symbol, in units, counting working orders. 0 = no limit.
    pub max_position_size: f64,
    /// Most symbols that may be held at once, per broker. 0 = no limit.
    pub max_open_positions: usize,
}

impl Default for RiskConfig {
    fn default() -> Self {
        Self {
            max_order_value: 500_000.0,
            max_position_pct: 0.20,
            max_daily_loss: 50_000.0,
            duplicate_window_ms: 500,
            strict_market_hours: false,
            max_position_size: 0.0,
            max_open_positions: 0,
        }
    }
}

/// Result of a risk check
#[derive(Debug, Clone, PartialEq)]
pub enum RiskVerdict {
    /// Order passed all risk checks
    Pass,
    /// Order rejected with reason
    Reject(String),
}

/// Recent order info for duplicate detection (used in check_duplicate)
#[derive(Debug, Clone)]
#[allow(dead_code)]
struct RecentOrder {
    symbol: String,
    side: OrderSide,
    order_type: OrderType,
    quantity: f64,
    price: Option<f64>,
    stop_price: Option<f64>,
    timestamp_ms: i64,
}

impl RecentOrder {
    fn new(order: &NewOrderRequest, timestamp_ms: i64) -> Self {
        Self {
            symbol: order.symbol.0.clone(),
            side: order.side.clone(),
            order_type: order.order_type.clone(),
            quantity: order.quantity,
            price: order.price,
            stop_price: order.stop_price,
            timestamp_ms,
        }
    }

    fn matches(&self, order: &NewOrderRequest) -> bool {
        self.symbol == order.symbol.0
            && self.side == order.side
            && self.order_type == order.order_type
            && nearly_equal(self.quantity, order.quantity)
            && same_optional_price(self.price, order.price)
            && same_optional_price(self.stop_price, order.stop_price)
    }
}

fn nearly_equal(left: f64, right: f64) -> bool {
    (left - right).abs() < 1e-9
}

fn same_optional_price(left: Option<f64>, right: Option<f64>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => nearly_equal(left, right),
        (None, None) => true,
        _ => false,
    }
}

/// What an account already has riding on a symbol when a new order is checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Exposure {
    /// Signed position held in the symbol (negative when short).
    pub position_qty: f64,
    /// Unfilled quantity of working and in-flight buy orders in the symbol.
    pub working_buy: f64,
    /// Unfilled quantity of working and in-flight sell orders in the symbol.
    pub working_sell: f64,
    /// Number of symbols the account holds a position in.
    pub open_positions: usize,
}

/// Risk state that must survive a restart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RiskState {
    /// Trading day the P&L figures belong to.
    pub day: Option<NaiveDate>,
    /// Realized P&L of that day, in hundredths.
    pub session_pnl_cents: i64,
    pub halted: bool,
    pub halt_reason: Option<String>,
    /// Day realized P&L already counted, per broker that reports its own figure.
    pub broker_realized: BTreeMap<String, f64>,
}

/// Where [`RiskState`] is kept between runs.
pub trait RiskStateStore: Send + Sync {
    /// `Ok(None)` when nothing was ever saved. `Err` when something was saved but cannot be
    /// trusted; trading then starts halted.
    fn load(&self) -> Result<Option<RiskState>, String>;
    fn save(&self, state: &RiskState) -> Result<(), String>;
}

/// [`RiskState`] in one JSON file, replaced atomically.
pub struct FileRiskStore {
    path: PathBuf,
}

impl FileRiskStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl RiskStateStore for FileRiskStore {
    fn load(&self) -> Result<Option<RiskState>, String> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", self.path.display())),
        };
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn save(&self, state: &RiskState) -> Result<(), String> {
        use std::io::Write;
        let fail = |e: std::io::Error| format!("{}: {e}", self.path.display());
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        let temp = self.path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temp).map_err(fail)?;
        let text = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
        file.write_all(text.as_bytes()).map_err(fail)?;
        file.sync_all().map_err(fail)?;
        std::fs::rename(&temp, &self.path).map_err(fail)
    }
}

type Clock = Arc<dyn Fn() -> NaiveDate + Send + Sync>;
type HaltListener = Arc<dyn Fn(&str) + Send + Sync>;

/// The trading day, on this machine's calendar.
fn local_today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

const DAILY_LOSS_HALT: &str = "Max daily loss reached. Trading halted. Reset required via UI.";

/// Pre-trade risk engine — all checks are synchronous.
pub struct RiskEngine {
    config: RiskConfig,
    /// Day P&L, halt reason and broker baselines. Saved whenever it changes.
    state: Mutex<RiskState>,
    /// Hard halt flag — when true, ALL orders are rejected
    pub(crate) trading_halted: Arc<AtomicBool>,
    /// Recent orders for duplicate detection
    recent_orders: Arc<RwLock<Vec<RecentOrder>>>,
    store: Option<Arc<dyn RiskStateStore>>,
    today: Clock,
    halt_listener: RwLock<Option<HaltListener>>,
}

impl RiskEngine {
    /// A risk engine that keeps its state in memory only.
    pub fn new(config: RiskConfig) -> Self {
        Self::build(config, None, Arc::new(local_today))
    }

    /// A risk engine whose halt and day P&L survive a restart.
    pub fn with_store(config: RiskConfig, store: Arc<dyn RiskStateStore>) -> Self {
        Self::build(config, Some(store), Arc::new(local_today))
    }

    /// [`with_store`](Self::with_store) with an explicit source for the current trading day.
    pub fn with_store_and_clock(
        config: RiskConfig,
        store: Arc<dyn RiskStateStore>,
        today: Clock,
    ) -> Self {
        Self::build(config, Some(store), today)
    }

    fn build(config: RiskConfig, store: Option<Arc<dyn RiskStateStore>>, today: Clock) -> Self {
        let state = match store.as_ref().map(|s| s.load()) {
            None | Some(Ok(None)) => RiskState::default(),
            Some(Ok(Some(saved))) => saved,
            Some(Err(reason)) => {
                error!(%reason, "saved risk state is unreadable; starting halted");
                RiskState {
                    halted: true,
                    halt_reason: Some(format!(
                        "The saved risk state could not be read ({reason}). Check it, then reset."
                    )),
                    ..RiskState::default()
                }
            }
        };
        let engine = Self {
            config,
            trading_halted: Arc::new(AtomicBool::new(state.halted)),
            state: Mutex::new(state),
            recent_orders: Arc::new(RwLock::new(Vec::new())),
            store,
            today,
            halt_listener: RwLock::new(None),
        };
        engine.with_state(|_| {});
        engine
    }

    /// Called once each time the engine halts trading on its own.
    pub fn set_halt_listener(&self, listener: HaltListener) {
        *self
            .halt_listener
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(listener);
    }

    /// Roll the trading day, apply `change`, and save if anything differs.
    fn with_state<T>(&self, change: impl FnOnce(&mut RiskState) -> T) -> T {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = state.clone();
        let today = (self.today)();
        if state.day != Some(today) {
            state.day = Some(today);
            state.session_pnl_cents = 0;
            state.broker_realized.clear();
        }
        let result = change(&mut state);
        // Only on a change: an unrelated update must not undo a halt that is being applied.
        if state.halted != before.halted {
            self.trading_halted.store(state.halted, Ordering::SeqCst);
        }
        if *state != before {
            if let Some(store) = &self.store {
                if let Err(reason) = store.save(&state) {
                    error!(%reason, "could not save the risk state; it will be lost on restart");
                }
            }
        }
        result
    }

    /// Add a P&L change to the day's total and halt on a breach. Returns whether it halted now.
    fn add_pnl(state: &mut RiskState, change: f64, max_daily_loss: f64) -> bool {
        state.session_pnl_cents += (change * 100.0).round() as i64;
        let pnl = state.session_pnl_cents as f64 / 100.0;
        if state.halted || pnl >= -max_daily_loss {
            return false;
        }
        warn!("MAX DAILY LOSS BREACHED: {pnl:.2}. Halting all trading.");
        state.halted = true;
        state.halt_reason = Some(format!(
            "Max daily loss reached ({pnl:.2} against a limit of {max_daily_loss:.2})"
        ));
        true
    }

    fn announce_halt(&self) {
        let listener = self
            .halt_listener
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let (Some(listener), Some(reason)) = (listener, self.halt_reason()) {
            listener(&reason);
        }
    }

    /// Why trading is halted, when it is.
    pub fn halt_reason(&self) -> Option<String> {
        self.with_state(|state| state.halt_reason.clone())
    }

    fn track_and_detect_duplicate(&self, order: &NewOrderRequest) -> bool {
        if self.config.duplicate_window_ms == 0 {
            return false;
        }

        let now_ms = Utc::now().timestamp_millis();
        let window_ms = self.config.duplicate_window_ms as i64;
        let mut recent_orders = self
            .recent_orders
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        recent_orders.retain(|recent| now_ms.saturating_sub(recent.timestamp_ms) <= window_ms);

        if recent_orders.iter().any(|recent| recent.matches(order)) {
            return true;
        }

        recent_orders.push(RecentOrder::new(order, now_ms));
        false
    }

    /// Pre-trade risk check — MUST be called before every order submission.
    /// Assumes nothing is held or working; use [`check_with`](Self::check_with) when something is.
    #[tracing::instrument(skip(self, order, account), fields(symbol = %order.symbol.0))]
    pub fn check(&self, order: &NewOrderRequest, account: &AccountBalance) -> RiskVerdict {
        self.check_inner(order, account, &Exposure::default(), true)
    }

    /// [`check`](Self::check) counting the position and working orders already in the symbol.
    #[tracing::instrument(skip(self, order, account, exposure), fields(symbol = %order.symbol.0))]
    pub fn check_with(
        &self,
        order: &NewOrderRequest,
        account: &AccountBalance,
        exposure: &Exposure,
    ) -> RiskVerdict {
        self.check_inner(order, account, exposure, true)
    }

    /// Revalidate a resting order at its current execution price. It is not a
    /// new submission, so duplicate-submission detection must not run again.
    /// `exposure` must not include the order being revalidated.
    pub fn check_resting(
        &self,
        order: &NewOrderRequest,
        account: &AccountBalance,
        exposure: &Exposure,
    ) -> RiskVerdict {
        self.check_inner(order, account, exposure, false)
    }

    fn check_inner(
        &self,
        order: &NewOrderRequest,
        account: &AccountBalance,
        exposure: &Exposure,
        check_duplicate: bool,
    ) -> RiskVerdict {
        // 1. FIRST CHECK: Is trading halted? This is UNBYPASSABLE.
        if self.trading_halted.load(Ordering::SeqCst) {
            return RiskVerdict::Reject(DAILY_LOSS_HALT.into());
        }

        // 2. Check session P&L against max daily loss
        let breached =
            self.with_state(|state| Self::add_pnl(state, 0.0, self.config.max_daily_loss));
        if breached {
            self.announce_halt();
            return RiskVerdict::Reject(DAILY_LOSS_HALT.into());
        }

        // 3. An order that cannot be valued cannot be checked, so it is refused.
        if !(order.quantity.is_finite() && order.quantity > 0.0) {
            return RiskVerdict::Reject("Quantity must be a positive number".into());
        }
        let Some(price) = order
            .price
            .or(order.stop_price)
            .filter(|p| p.is_finite() && *p > 0.0)
        else {
            return RiskVerdict::Reject(format!(
                "No price available to check the order in {} against risk limits",
                order.symbol.0
            ));
        };

        // 4. Order value
        let order_value = order.quantity * price;
        if order_value > self.config.max_order_value {
            return RiskVerdict::Reject(format!(
                "Order value {:.2} exceeds max allowed {:.2}",
                order_value, self.config.max_order_value
            ));
        }

        // 5. The position this could leave behind, if it and every working order on its side fill.
        // Position limits never stand in the way of reducing a position.
        let held = exposure.position_qty;
        let worst = match order.side {
            OrderSide::Buy => held + exposure.working_buy + order.quantity,
            OrderSide::Sell => held - exposure.working_sell - order.quantity,
        };
        if worst.abs() > held.abs() + 1e-9 {
            let size = self.config.max_position_size;
            if size > 0.0 && worst.abs() > size + 1e-9 {
                return RiskVerdict::Reject(format!(
                    "The position would reach {} units, max allowed is {size}",
                    worst.abs()
                ));
            }
            if account.total_value > 0.0 {
                let position_pct = worst.abs() * price / account.total_value;
                if position_pct > self.config.max_position_pct {
                    return RiskVerdict::Reject(format!(
                        "Position would be {:.1}% of portfolio, max allowed is {:.1}%",
                        position_pct * 100.0,
                        self.config.max_position_pct * 100.0
                    ));
                }
            }
            let opens_symbol =
                held == 0.0 && exposure.working_buy == 0.0 && exposure.working_sell == 0.0;
            let limit = self.config.max_open_positions;
            if opens_symbol && limit > 0 && exposure.open_positions >= limit {
                return RiskVerdict::Reject(format!(
                    "Already at the limit of {limit} open positions"
                ));
            }
        }

        // 6. Check for accidental duplicate submissions within the configured debounce window.
        if check_duplicate && self.track_and_detect_duplicate(order) {
            return RiskVerdict::Reject(format!(
                "Potential duplicate order detected within {} ms window",
                self.config.duplicate_window_ms
            ));
        }

        RiskVerdict::Pass
    }

    /// Update session P&L (called after each fill)
    pub fn update_pnl(&self, pnl_change: f64) {
        let halted_now =
            self.with_state(|state| Self::add_pnl(state, pnl_change, self.config.max_daily_loss));
        if halted_now {
            self.announce_halt();
        }
    }

    /// Count a broker's own day realized P&L. Only the change since the figure last counted is
    /// added, including after a restart.
    pub fn apply_broker_realized(&self, broker_id: &str, realized_now: f64) {
        let halted_now = self.with_state(|state| {
            let previous = state
                .broker_realized
                .insert(broker_id.to_string(), realized_now)
                .unwrap_or(0.0);
            Self::add_pnl(state, realized_now - previous, self.config.max_daily_loss)
        });
        if halted_now {
            self.announce_halt();
        }
    }

    /// Get current session P&L
    pub fn session_pnl(&self) -> f64 {
        self.with_state(|state| state.session_pnl_cents as f64 / 100.0)
    }

    /// Halt trading immediately (kill switch). Cleared only by `reset_halt`.
    pub fn halt(&self) {
        // The flag goes up first: nothing may wait on the disk to stop trading.
        self.trading_halted.store(true, Ordering::SeqCst);
        self.with_state(|state| {
            state.halted = true;
            state
                .halt_reason
                .get_or_insert_with(|| "Halted by the kill switch".into());
        });
    }

    /// Check if trading is halted
    pub fn is_halted(&self) -> bool {
        self.trading_halted.load(Ordering::SeqCst)
    }

    /// Reset the trading halt — ONLY callable from explicit UI action
    pub fn reset_halt(&self) {
        warn!("Trading halt reset by user action");
        self.with_state(|state| {
            state.halted = false;
            state.halt_reason = None;
            // Reset session P&L
            state.session_pnl_cents = 0;
        });
        self.recent_orders
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Get the risk configuration
    pub fn config(&self) -> &RiskConfig {
        &self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;
    use std::time::Duration;

    fn default_account() -> AccountBalance {
        AccountBalance {
            total_value: 1_000_000.0,
            cash: 500_000.0,
            margin_used: 500_000.0,
            margin_available: 500_000.0,
            unrealized_pnl: 0.0,
            realized_pnl: 0.0,
            currency: "INR".into(),
        }
    }

    fn market_buy(symbol: &str, qty: f64) -> NewOrderRequest {
        NewOrderRequest {
            symbol: Symbol(symbol.into()),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity: qty,
            price: None,
            stop_price: None,
            tag: None,
            broker_params: None,
        }
    }

    fn limit_buy(symbol: &str, qty: f64, price: f64) -> NewOrderRequest {
        NewOrderRequest {
            symbol: Symbol(symbol.into()),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            quantity: qty,
            price: Some(price),
            stop_price: None,
            tag: None,
            broker_params: None,
        }
    }

    #[test]
    fn test_basic_order_passes() {
        let engine = RiskEngine::new(RiskConfig::default());
        let account = default_account();
        let order = limit_buy("AAPL", 10.0, 150.0);
        assert_eq!(engine.check(&order, &account), RiskVerdict::Pass);
    }

    #[test]
    fn an_order_with_no_price_is_rejected_not_waved_through() {
        let engine = RiskEngine::new(RiskConfig::default());
        let verdict = engine.check(&market_buy("AAPL", 10.0), &default_account());
        assert!(rejected_with(&verdict, "No price"), "{verdict:?}");
    }

    #[test]
    fn test_max_order_value_rejected() {
        let engine = RiskEngine::new(RiskConfig {
            max_order_value: 100_000.0,
            ..RiskConfig::default()
        });
        let account = default_account();
        // Order value = 1000 * 150 = 150,000 > 100,000
        let order = limit_buy("AAPL", 1000.0, 150.0);
        match engine.check(&order, &account) {
            RiskVerdict::Reject(msg) => assert!(msg.contains("exceeds max")),
            _ => panic!("Expected rejection"),
        }
    }

    #[test]
    fn test_max_position_pct_rejected() {
        let engine = RiskEngine::new(RiskConfig {
            max_position_pct: 0.10, // 10%
            ..RiskConfig::default()
        });
        let account = default_account(); // total_value = 1,000,000
                                         // Order value = 500 * 250 = 125,000 = 12.5% > 10%
        let order = limit_buy("RELIANCE", 500.0, 250.0);
        match engine.check(&order, &account) {
            RiskVerdict::Reject(msg) => assert!(msg.contains("portfolio")),
            _ => panic!("Expected rejection"),
        }
    }

    #[test]
    fn test_max_daily_loss_halts_trading() {
        let engine = RiskEngine::new(RiskConfig {
            max_daily_loss: 1000.0,
            ..RiskConfig::default()
        });

        // Simulate a loss
        engine.update_pnl(-1500.0);

        assert!(engine.is_halted());
        assert!(engine.session_pnl() < -1000.0);

        // All subsequent orders should be rejected
        let account = default_account();
        let order = market_buy("AAPL", 1.0);
        match engine.check(&order, &account) {
            RiskVerdict::Reject(msg) => assert!(msg.contains("halted")),
            _ => panic!("Expected halt rejection"),
        }
    }

    #[test]
    fn test_halt_is_unbypassable() {
        let engine = RiskEngine::new(RiskConfig {
            max_daily_loss: 100.0,
            ..RiskConfig::default()
        });

        engine.update_pnl(-200.0);
        assert!(engine.is_halted());

        // Even a tiny order should be rejected
        let account = default_account();
        let order = limit_buy("AAPL", 0.001, 1.0);
        assert!(matches!(
            engine.check(&order, &account),
            RiskVerdict::Reject(_)
        ));
    }

    #[test]
    fn test_reset_halt() {
        let engine = RiskEngine::new(RiskConfig {
            max_daily_loss: 100.0,
            ..RiskConfig::default()
        });

        engine.update_pnl(-200.0);
        assert!(engine.is_halted());

        // Reset via UI action
        engine.reset_halt();
        assert!(!engine.is_halted());
        assert!((engine.session_pnl() - 0.0).abs() < 0.01);

        // Orders should pass again
        let account = default_account();
        let order = limit_buy("AAPL", 1.0, 150.0);
        assert_eq!(engine.check(&order, &account), RiskVerdict::Pass);
    }

    #[test]
    fn test_pnl_accumulation() {
        let engine = RiskEngine::new(RiskConfig::default());
        engine.update_pnl(100.0);
        engine.update_pnl(-50.0);
        engine.update_pnl(25.0);
        assert!((engine.session_pnl() - 75.0).abs() < 0.01);
    }

    #[test]
    fn test_halt_checked_first() {
        // The halt flag must be checked FIRST, before any other logic
        let engine = RiskEngine::new(RiskConfig {
            max_daily_loss: 100.0,
            ..RiskConfig::default()
        });

        // Halt trading
        engine.trading_halted.store(true, Ordering::SeqCst);

        // Even with a perfectly valid order and large account, it should reject
        let account = AccountBalance {
            total_value: 10_000_000.0,
            cash: 10_000_000.0,
            margin_used: 0.0,
            margin_available: 10_000_000.0,
            unrealized_pnl: 0.0,
            realized_pnl: 0.0,
            currency: "INR".into(),
        };
        let order = limit_buy("AAPL", 1.0, 1.0);
        match engine.check(&order, &account) {
            RiskVerdict::Reject(msg) => assert!(msg.contains("halted")),
            _ => panic!("Expected halt rejection even with valid order"),
        }
    }

    #[test]
    fn test_duplicate_order_rejected_within_window() {
        let engine = RiskEngine::new(RiskConfig {
            duplicate_window_ms: 500,
            ..RiskConfig::default()
        });
        let account = default_account();
        let order = limit_buy("AAPL", 10.0, 150.0);

        assert_eq!(engine.check(&order, &account), RiskVerdict::Pass);

        match engine.check(&order, &account) {
            RiskVerdict::Reject(message) => assert!(message.contains("duplicate")),
            RiskVerdict::Pass => panic!("Expected duplicate order rejection"),
        }
    }

    #[test]
    fn test_duplicate_order_allowed_after_window_expires() {
        let engine = RiskEngine::new(RiskConfig {
            duplicate_window_ms: 10,
            ..RiskConfig::default()
        });
        let account = default_account();
        let order = limit_buy("AAPL", 10.0, 150.0);

        assert_eq!(engine.check(&order, &account), RiskVerdict::Pass);
        sleep(Duration::from_millis(20));
        assert_eq!(engine.check(&order, &account), RiskVerdict::Pass);
    }

    fn rejected_with(verdict: &RiskVerdict, text: &str) -> bool {
        matches!(verdict, RiskVerdict::Reject(reason) if reason.contains(text))
    }

    fn holding(position: f64) -> Exposure {
        Exposure {
            position_qty: position,
            open_positions: 1,
            ..Exposure::default()
        }
    }

    // ── limits count what is already held and working ──

    #[test]
    fn the_portfolio_limit_counts_the_position_already_held() {
        let engine = RiskEngine::new(RiskConfig {
            max_position_pct: 0.10,
            ..RiskConfig::default()
        });
        // 200 more at 250 is 5% alone, but 300 are already held: 12.5% in total.
        let verdict = engine.check_with(
            &limit_buy("RELIANCE", 200.0, 250.0),
            &default_account(),
            &holding(300.0),
        );
        assert!(rejected_with(&verdict, "portfolio"), "{verdict:?}");
    }

    #[test]
    fn working_orders_on_the_same_side_count_towards_the_position_limit() {
        let engine = RiskEngine::new(RiskConfig {
            max_position_size: 100.0,
            ..RiskConfig::default()
        });
        let working = Exposure {
            working_buy: 80.0,
            ..Exposure::default()
        };
        let verdict =
            engine.check_with(&limit_buy("AAPL", 30.0, 10.0), &default_account(), &working);
        assert!(rejected_with(&verdict, "position"), "{verdict:?}");
    }

    #[test]
    fn an_order_that_reduces_an_oversized_position_is_allowed() {
        let engine = RiskEngine::new(RiskConfig {
            max_position_size: 100.0,
            max_position_pct: 0.01,
            max_open_positions: 1,
            ..RiskConfig::default()
        });
        let mut exit = limit_buy("AAPL", 400.0, 100.0);
        exit.side = OrderSide::Sell;
        assert_eq!(
            engine.check_with(&exit, &default_account(), &holding(500.0)),
            RiskVerdict::Pass
        );
    }

    #[test]
    fn no_new_symbol_once_the_open_position_limit_is_reached() {
        let engine = RiskEngine::new(RiskConfig {
            max_open_positions: 2,
            ..RiskConfig::default()
        });
        let full = Exposure {
            open_positions: 2,
            ..Exposure::default()
        };
        let verdict = engine.check_with(&limit_buy("NEW", 1.0, 10.0), &default_account(), &full);
        assert!(rejected_with(&verdict, "open positions"), "{verdict:?}");
    }

    // ── the daily stop survives a restart ──

    #[derive(Default)]
    struct MemoryStore {
        saved: std::sync::Mutex<Option<RiskState>>,
        unreadable: bool,
    }

    impl RiskStateStore for MemoryStore {
        fn load(&self) -> Result<Option<RiskState>, String> {
            if self.unreadable {
                return Err("garbled".into());
            }
            Ok(self.saved.lock().unwrap().clone())
        }
        fn save(&self, state: &RiskState) -> Result<(), String> {
            *self.saved.lock().unwrap() = Some(state.clone());
            Ok(())
        }
    }

    fn day(d: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn engine_on(store: &Arc<MemoryStore>, d: u32) -> RiskEngine {
        RiskEngine::with_store_and_clock(
            RiskConfig {
                max_daily_loss: 1000.0,
                ..RiskConfig::default()
            },
            store.clone(),
            Arc::new(move || day(d)),
        )
    }

    #[test]
    fn a_daily_loss_halt_and_the_loss_survive_a_restart() {
        let store = Arc::new(MemoryStore::default());
        engine_on(&store, 4).update_pnl(-1500.0);

        let restarted = engine_on(&store, 4);

        assert!(restarted.is_halted());
        assert_eq!(restarted.session_pnl(), -1500.0);
        assert!(restarted.halt_reason().unwrap().contains("daily loss"));
    }

    #[test]
    fn a_new_trading_day_clears_the_loss_but_not_the_halt() {
        let store = Arc::new(MemoryStore::default());
        engine_on(&store, 4).update_pnl(-1500.0);

        let next_day = engine_on(&store, 5);

        assert_eq!(next_day.session_pnl(), 0.0);
        assert!(next_day.is_halted(), "only a person clears a halt");
    }

    #[test]
    fn the_kill_switch_halt_and_its_reset_are_both_remembered() {
        let store = Arc::new(MemoryStore::default());
        engine_on(&store, 4).halt();
        let restarted = engine_on(&store, 4);
        assert!(restarted.is_halted());
        restarted.reset_halt();
        assert!(!engine_on(&store, 4).is_halted());
    }

    #[test]
    fn saved_state_that_cannot_be_read_halts_trading() {
        let store = Arc::new(MemoryStore {
            unreadable: true,
            ..MemoryStore::default()
        });
        let engine = engine_on(&store, 4);
        assert!(engine.is_halted());
        assert!(engine.halt_reason().unwrap().contains("garbled"));
    }

    #[test]
    fn a_brokers_day_pnl_is_not_counted_again_after_a_restart() {
        let store = Arc::new(MemoryStore::default());
        engine_on(&store, 4).apply_broker_realized("zerodha", -600.0);

        let restarted = engine_on(&store, 4);
        restarted.apply_broker_realized("zerodha", -600.0);

        assert_eq!(restarted.session_pnl(), -600.0);
        assert!(!restarted.is_halted());
    }

    #[test]
    fn an_automatic_halt_is_announced_once() {
        let engine = RiskEngine::new(RiskConfig {
            max_daily_loss: 1000.0,
            ..RiskConfig::default()
        });
        let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = heard.clone();
        engine.set_halt_listener(Arc::new(move |reason: &str| {
            sink.lock().unwrap().push(reason.to_string())
        }));

        engine.update_pnl(-1500.0);
        engine.update_pnl(-10.0);

        assert_eq!(heard.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_risk_file_round_trips_and_rejects_garbage() {
        let dir = std::env::temp_dir().join(format!("apex-risk-{}", uuid::Uuid::new_v4()));
        let store = FileRiskStore::new(dir.join("risk_state.json"));
        assert_eq!(store.load().unwrap(), None);
        let state = RiskState {
            halted: true,
            session_pnl_cents: -5,
            ..RiskState::default()
        };
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap(), Some(state));
        std::fs::write(dir.join("risk_state.json"), "{not json").unwrap();
        assert!(store.load().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
