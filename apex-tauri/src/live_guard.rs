//! Safeguards for orders sent to live (non-paper) brokers.
//!
//! * Live trading must be armed explicitly; it disarms on restart.
//! * Manual live orders need a confirmation id from `preview_order`, bound to
//!   the exact order, so the confirm dialog cannot be bypassed from the UI.
//!   A close needs one from `preview_close_position`, bound to the exact close.
//! * Per-order quantity and per-day order-count caps apply to manual,
//!   automated and AI-placed live orders alike.
//! * Switching a live automation on needs one from `preview_enable_automation`, bound to the
//!   rule definition that was shown.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use apex_core::domain::models::{NewOrderRequest, OrderSide, OrderType, PositionClose};
use chrono::{NaiveDate, Utc};

use crate::config::LiveConfig;

const CONFIRMATION_TTL: Duration = Duration::from_secs(60);

struct DayCounter {
    date: NaiveDate,
    orders: u32,
}

pub struct LiveTradingGuard {
    armed: AtomicBool,
    disarms: AtomicU64,
    limits: LiveConfig,
    counter: Mutex<DayCounter>,
    confirmations: Mutex<HashMap<String, (String, Instant)>>,
}

/// Why a confirmation did not hold.
enum Refused {
    Unknown,
    Expired,
    Changed,
}

/// Holds one unit of the daily order budget; call `refund` if the order never
/// reached the broker.
pub struct OrderSlot<'a> {
    guard: &'a LiveTradingGuard,
    date: NaiveDate,
}

impl OrderSlot<'_> {
    pub fn refund(self) {
        let mut counter = self
            .guard
            .counter
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if counter.date == self.date {
            counter.orders = counter.orders.saturating_sub(1);
        }
    }
}

impl LiveTradingGuard {
    pub fn new(limits: LiveConfig) -> Self {
        Self {
            armed: AtomicBool::new(false),
            disarms: AtomicU64::new(0),
            limits,
            counter: Mutex::new(DayCounter {
                date: Utc::now().date_naive(),
                orders: 0,
            }),
            confirmations: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_armed(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    pub fn set_armed(&self, armed: bool) {
        self.armed.store(armed, Ordering::SeqCst);
        if !armed {
            self.disarms.fetch_add(1, Ordering::SeqCst);
            self.confirmations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
    }

    pub fn orders_today(&self) -> u32 {
        let mut counter = self.counter.lock().unwrap_or_else(PoisonError::into_inner);
        Self::roll(&mut counter);
        counter.orders
    }

    pub fn max_orders_per_day(&self) -> u32 {
        self.limits.max_orders_per_day
    }

    pub fn max_qty_per_order(&self) -> f64 {
        self.limits.max_qty_per_order
    }

    fn roll(counter: &mut DayCounter) {
        let today = Utc::now().date_naive();
        if counter.date != today {
            counter.date = today;
            counter.orders = 0;
        }
    }

    /// Armed state and quantity cap, without touching the daily budget.
    pub fn check_order(&self, order: &NewOrderRequest) -> Result<(), String> {
        if !self.is_armed() {
            return Err(
                "Live trading is not armed. Arm it in the Live panel before sending live orders."
                    .to_string(),
            );
        }
        if order.quantity > self.limits.max_qty_per_order {
            return Err(format!(
                "Quantity {} exceeds the live per-order limit of {}",
                order.quantity, self.limits.max_qty_per_order
            ));
        }
        Ok(())
    }

    /// Modifying a live order is gated like placing one: armed, and the new
    /// quantity within the per-order cap.
    pub fn check_modify(&self, new_quantity: Option<f64>) -> Result<(), String> {
        if !self.is_armed() {
            return Err(
                "Live trading is not armed. Arm it before changing live orders.".to_string(),
            );
        }
        if let Some(quantity) = new_quantity {
            if quantity > self.limits.max_qty_per_order {
                return Err(format!(
                    "Quantity {quantity} exceeds the live per-order limit of {}",
                    self.limits.max_qty_per_order
                ));
            }
        }
        Ok(())
    }

    /// Take one unit of today's order budget.
    pub fn reserve(&self) -> Result<OrderSlot<'_>, String> {
        let mut counter = self.counter.lock().unwrap_or_else(PoisonError::into_inner);
        Self::roll(&mut counter);
        if counter.orders >= self.limits.max_orders_per_day {
            return Err(format!(
                "Daily live order limit reached ({})",
                self.limits.max_orders_per_day
            ));
        }
        counter.orders += 1;
        Ok(OrderSlot {
            guard: self,
            date: counter.date,
        })
    }

    /// Identifies exactly what the user confirmed.
    pub fn fingerprint(broker_id: &str, order: &NewOrderRequest) -> String {
        let side = match order.side {
            OrderSide::Buy => "buy",
            OrderSide::Sell => "sell",
        };
        let kind = match order.order_type {
            OrderType::Market => "market",
            OrderType::Limit => "limit",
            OrderType::Stop => "stop",
            OrderType::StopLimit => "stoplimit",
            OrderType::TrailingStop => "trailing",
        };
        let product = order
            .broker_params
            .as_ref()
            .and_then(|p| p.product.as_deref())
            .unwrap_or("");
        format!(
            "{broker_id}|{}|{side}|{kind}|{}|{:?}|{:?}|{product}",
            order.symbol.0, order.quantity, order.price, order.stop_price
        )
    }

    /// Identifies exactly the close the user confirmed. No order's fingerprint can equal it:
    /// those start with a broker id.
    fn close_fingerprint(broker_id: &str, close: &PositionClose) -> String {
        let side = match close.side {
            OrderSide::Buy => "long",
            OrderSide::Sell => "short",
        };
        format!(
            "close-position|{broker_id}|{}|{}|{}|{side}|{}",
            close.symbol.0,
            close.exchange.as_deref().unwrap_or(""),
            close.product.as_deref().unwrap_or(""),
            close.quantity
        )
    }

    pub fn issue_confirmation(&self, broker_id: &str, order: &NewOrderRequest) -> (String, u64) {
        self.issue(Self::fingerprint(broker_id, order))
    }

    /// A confirmation bound to exactly this close.
    pub fn issue_close_confirmation(
        &self,
        broker_id: &str,
        close: &PositionClose,
    ) -> (String, u64) {
        self.issue(Self::close_fingerprint(broker_id, close))
    }

    /// Identifies exactly the live automation the user was shown, by its definition. No order's or
    /// close's fingerprint can equal it.
    fn automation_fingerprint(definition: &str) -> String {
        format!("switch-automation-on|{definition}")
    }

    /// A confirmation to switch on exactly the live automation with this definition
    /// (`AutomationRule::definition`).
    pub fn issue_automation_confirmation(&self, definition: &str) -> (String, u64) {
        self.issue(Self::automation_fingerprint(definition))
    }

    fn issue(&self, fingerprint: String) -> (String, u64) {
        let id = uuid::Uuid::new_v4().to_string();
        let mut confirmations = self
            .confirmations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        confirmations.retain(|_, (_, at)| at.elapsed() < CONFIRMATION_TTL);
        confirmations.insert(id.clone(), (fingerprint, Instant::now()));
        (id, CONFIRMATION_TTL.as_secs())
    }

    /// Single-use: a confirmation is consumed whether or not it matches.
    pub fn consume_confirmation(
        &self,
        id: &str,
        broker_id: &str,
        order: &NewOrderRequest,
    ) -> Result<(), String> {
        self.consume(id, &Self::fingerprint(broker_id, order))
    }

    /// [`consume_confirmation`](Self::consume_confirmation) for a close.
    pub fn consume_close_confirmation(
        &self,
        id: &str,
        broker_id: &str,
        close: &PositionClose,
    ) -> Result<(), String> {
        self.consume(id, &Self::close_fingerprint(broker_id, close))
    }

    /// [`consume_confirmation`](Self::consume_confirmation) for switching a live automation on.
    pub fn consume_automation_confirmation(
        &self,
        id: &str,
        definition: &str,
    ) -> Result<(), String> {
        self.spend(id, &Self::automation_fingerprint(definition))
            .map_err(|refused| {
                match refused {
                    Refused::Unknown => {
                        "Switching this live automation on was not confirmed. Review and confirm it first."
                    }
                    Refused::Expired => "The confirmation expired. Review and confirm again.",
                    Refused::Changed => {
                        "The automation changed after it was confirmed. Review and confirm again."
                    }
                }
                .to_string()
            })
    }

    fn consume(&self, id: &str, wanted: &str) -> Result<(), String> {
        self.spend(id, wanted).map_err(|refused| {
            match refused {
                Refused::Unknown => "Order was not confirmed. Review and confirm it first.",
                Refused::Expired => "Order confirmation expired. Review and confirm again.",
                Refused::Changed => {
                    "Order changed after it was confirmed. Review and confirm again."
                }
            }
            .to_string()
        })
    }

    fn spend(&self, id: &str, wanted: &str) -> Result<(), Refused> {
        let entry = self
            .confirmations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        match entry {
            None => Err(Refused::Unknown),
            Some((_, at)) if at.elapsed() >= CONFIRMATION_TTL => Err(Refused::Expired),
            Some((fingerprint, _)) if fingerprint != wanted => Err(Refused::Changed),
            Some(_) => Ok(()),
        }
    }

    /// Make every pending confirmation `by` older.
    #[cfg(test)]
    pub fn age_confirmations(&self, by: Duration) {
        for (_, at) in self
            .confirmations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values_mut()
        {
            *at = at.checked_sub(by).expect("the clock reaches back that far");
        }
    }

    /// How often live trading has been disarmed. A change between two readings means every
    /// confirmation from before it is void, whether or not trading is armed again.
    pub fn disarms(&self) -> u64 {
        self.disarms.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apex_core::domain::models::Symbol;

    fn order(qty: f64) -> NewOrderRequest {
        NewOrderRequest {
            symbol: Symbol("RELIANCE.NS".into()),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            quantity: qty,
            price: Some(100.0),
            stop_price: None,
            tag: None,
            broker_params: None,
        }
    }

    fn guard(max_orders: u32, max_qty: f64) -> LiveTradingGuard {
        LiveTradingGuard::new(LiveConfig {
            max_orders_per_day: max_orders,
            max_qty_per_order: max_qty,
        })
    }

    #[test]
    fn a_panic_while_holding_a_lock_does_not_stop_the_guard_working() {
        let g = guard(5, 10.0);
        std::thread::scope(|scope| {
            let _ = scope
                .spawn(|| {
                    let _counter = g.counter.lock().unwrap();
                    let _confirmations = g.confirmations.lock().unwrap();
                    panic!("while holding the locks");
                })
                .join();
        });
        g.set_armed(false);
        assert_eq!(g.orders_today(), 0);
        g.reserve().unwrap().refund();
        let (id, _) = g.issue_confirmation("zerodha", &order(1.0));
        assert!(g.consume_confirmation(&id, "zerodha", &order(1.0)).is_ok());
    }

    #[test]
    fn disarmed_by_default_and_enforces_quantity() {
        let g = guard(5, 10.0);
        assert!(g.check_order(&order(1.0)).is_err());
        g.set_armed(true);
        assert!(g.check_order(&order(10.0)).is_ok());
        assert!(g.check_order(&order(11.0)).is_err());
    }

    #[test]
    fn daily_budget_and_refund() {
        let g = guard(2, 10.0);
        let a = g.reserve().unwrap();
        let _b = g.reserve().unwrap();
        assert!(g.reserve().is_err());
        a.refund();
        assert_eq!(g.orders_today(), 1);
        assert!(g.reserve().is_ok());
    }

    #[test]
    fn confirmation_is_single_use_and_bound_to_the_order() {
        let g = guard(5, 10.0);
        let (id, _) = g.issue_confirmation("zerodha", &order(1.0));
        assert!(g.consume_confirmation(&id, "zerodha", &order(2.0)).is_err());
        // Consumed by the failed attempt.
        assert!(g.consume_confirmation(&id, "zerodha", &order(1.0)).is_err());

        let (id, _) = g.issue_confirmation("zerodha", &order(1.0));
        assert!(g.consume_confirmation(&id, "zerodha", &order(1.0)).is_ok());
        assert!(g.consume_confirmation(&id, "zerodha", &order(1.0)).is_err());
        assert!(g
            .consume_confirmation("bogus", "zerodha", &order(1.0))
            .is_err());
    }

    fn close(quantity: f64) -> PositionClose {
        PositionClose {
            symbol: Symbol("RELIANCE.NS".into()),
            exchange: Some("NSE".into()),
            product: Some("MIS".into()),
            side: OrderSide::Buy,
            quantity,
        }
    }

    #[test]
    fn a_close_confirmation_is_single_use_and_bound_to_every_part_of_the_close() {
        let g = guard(5, 10.0);
        let wanted = close(4.0);
        let changes: [fn(&mut PositionClose); 5] = [
            |c| c.quantity = 5.0,
            |c| c.product = Some("CNC".into()),
            |c| c.exchange = Some("BSE".into()),
            |c| c.symbol = Symbol("TCS.NS".into()),
            |c| c.side = OrderSide::Sell,
        ];
        for change in changes {
            let mut other = wanted.clone();
            change(&mut other);
            let (id, ttl) = g.issue_close_confirmation("zerodha", &wanted);
            assert!(ttl > 0);
            assert!(g
                .consume_close_confirmation(&id, "zerodha", &other)
                .is_err());
            assert!(
                g.consume_close_confirmation(&id, "zerodha", &wanted)
                    .is_err(),
                "spent by the failed attempt"
            );
        }
        let (id, _) = g.issue_close_confirmation("zerodha", &wanted);
        assert!(g.consume_close_confirmation(&id, "paper", &wanted).is_err());
        let (id, _) = g.issue_close_confirmation("zerodha", &wanted);
        assert!(g
            .consume_close_confirmation(&id, "zerodha", &wanted)
            .is_ok());
        assert!(g
            .consume_close_confirmation(&id, "zerodha", &wanted)
            .is_err());
    }

    #[test]
    fn an_order_confirmation_and_a_close_confirmation_are_not_interchangeable() {
        let g = guard(5, 10.0);
        let wanted = close(4.0);
        let sent = wanted.order(None);
        let (id, _) = g.issue_confirmation("zerodha", &sent);
        assert!(g
            .consume_close_confirmation(&id, "zerodha", &wanted)
            .is_err());
        let (id, _) = g.issue_close_confirmation("zerodha", &wanted);
        assert!(g.consume_confirmation(&id, "zerodha", &sent).is_err());
    }

    #[test]
    fn an_automation_confirmation_is_single_use_bound_expiring_and_its_own_kind() {
        let g = guard(5, 10.0);
        let (id, ttl) = g.issue_automation_confirmation("rule one");
        assert!(ttl > 0);
        assert!(g.consume_confirmation(&id, "zerodha", &order(1.0)).is_err());
        let (id, _) = g.issue_automation_confirmation("rule one");
        assert!(g.consume_automation_confirmation(&id, "rule two").is_err());
        assert!(
            g.consume_automation_confirmation(&id, "rule one").is_err(),
            "spent by the failed attempt"
        );
        let (id, _) = g.issue_automation_confirmation("rule one");
        assert!(g.consume_automation_confirmation(&id, "rule one").is_ok());
        assert!(g.consume_automation_confirmation(&id, "rule one").is_err());
        let (order_id, _) = g.issue_confirmation("zerodha", &order(1.0));
        assert!(g
            .consume_automation_confirmation(&order_id, "rule one")
            .is_err());
        let (id, _) = g.issue_automation_confirmation("rule one");
        g.age_confirmations(CONFIRMATION_TTL);
        let refused = g.consume_automation_confirmation(&id, "rule one");
        assert!(refused.unwrap_err().contains("expired"));
    }

    #[test]
    fn every_disarm_is_counted_and_drops_close_confirmations() {
        let g = guard(5, 10.0);
        g.set_armed(true);
        let before = g.disarms();
        let (id, _) = g.issue_close_confirmation("zerodha", &close(1.0));
        g.set_armed(false);
        g.set_armed(true);
        assert!(g.disarms() > before);
        assert!(g
            .consume_close_confirmation(&id, "zerodha", &close(1.0))
            .is_err());
    }

    #[test]
    fn disarming_invalidates_pending_confirmations() {
        let g = guard(5, 10.0);
        g.set_armed(true);
        let (id, _) = g.issue_confirmation("zerodha", &order(1.0));
        g.set_armed(false);
        assert!(g.consume_confirmation(&id, "zerodha", &order(1.0)).is_err());
    }

    #[test]
    fn modifying_needs_arming_and_respects_the_quantity_cap() {
        let g = guard(5, 10.0);
        assert!(g.check_modify(Some(5.0)).is_err(), "disarmed");
        g.set_armed(true);
        assert!(g.check_modify(Some(10.0)).is_ok());
        assert!(g.check_modify(None).is_ok());
        assert!(
            g.check_modify(Some(1000.0)).is_err(),
            "cannot inflate a small order past the cap"
        );
    }
}
