//! What an automated caller opened at a broker, so that it can close that and nothing else.
//!
//! Design: `docs/superpowers/specs/2026-12-05-automated-closes-design.md`.

use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};

use crate::domain::models::{BrokerOrderParams, Order, OrderSide, OrderStatus, Position};

/// Float noise in a broker's quantities.
const DUST: f64 = 1e-9;

/// The date in India, where the only live broker trades.
fn trading_day(at: DateTime<Utc>) -> chrono::NaiveDate {
    let india = FixedOffset::east_opt(5 * 3600 + 1800).expect("a fixed offset within a day");
    at.with_timezone(&india).date_naive()
}

/// An order a caller sent for a holding, and as much of its fill as has been read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnOrder {
    pub order_id: String,
    pub quantity: f64,
    pub filled: f64,
    /// Nothing more of it can fill, and `filled` is the whole of it.
    pub done: bool,
    pub sent_at: DateTime<Utc>,
}

impl OwnOrder {
    /// An order that went to the broker, with nothing known about its fill yet.
    pub fn sent(order_id: &str, quantity: f64) -> Self {
        Self {
            order_id: order_id.into(),
            quantity,
            filled: 0.0,
            done: false,
            sent_at: Utc::now(),
        }
    }

    /// An order taken to have filled in full.
    pub fn filled(order_id: &str, quantity: f64) -> Self {
        Self {
            filled: quantity,
            done: true,
            ..Self::sent(order_id, quantity)
        }
    }

    /// Take in what the broker says of the order.
    pub fn report(&mut self, order: &Order) {
        let done = matches!(
            order.status,
            OrderStatus::Filled | OrderStatus::Cancelled | OrderStatus::Rejected
        );
        if self.done && !done {
            return;
        }
        self.filled = self.filled.max(order.filled_qty);
        self.done = done;
    }
}

/// One position row a rule or a strategy session opened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Holding {
    pub broker_id: String,
    pub symbol: String,
    pub exchange: Option<String>,
    pub product: Option<String>,
    /// The side of the position.
    pub side: OrderSide,
    pub opened_at: DateTime<Utc>,
    /// The run of the app that opened it.
    pub run_id: String,
    /// The order that opened it.
    pub entry: OwnOrder,
    /// Every order sent to close it.
    #[serde(default)]
    pub exits: Vec<OwnOrder>,
}

impl Holding {
    /// The record of an opening order just sent. `row` is the position it lands in, as the
    /// broker's adapter describes it.
    pub fn new(
        broker_id: &str,
        symbol: &str,
        row: Option<BrokerOrderParams>,
        side: OrderSide,
        run_id: &str,
        order_id: &str,
        quantity: f64,
    ) -> Self {
        let row = row.unwrap_or_default();
        Self {
            broker_id: broker_id.into(),
            symbol: symbol.into(),
            exchange: row.exchange,
            product: row.product,
            side,
            opened_at: Utc::now(),
            run_id: run_id.into(),
            entry: OwnOrder::sent(order_id, quantity),
            exits: Vec::new(),
        }
    }

    /// How much of what was opened is still the caller's. A closing order whose fill is not
    /// known counts as filled in full, so doubt only makes the caller close less.
    pub fn owned(&self) -> f64 {
        let closed: f64 = self
            .exits
            .iter()
            .map(|exit| {
                if exit.done {
                    exit.filled
                } else {
                    exit.quantity
                }
            })
            .sum();
        (self.entry.filled.min(self.entry.quantity) - closed).max(0.0)
    }

    /// Whether every order of the holding has finished.
    pub fn settled(&self) -> bool {
        self.entry.done && self.exits.iter().all(|exit| exit.done)
    }

    /// Nothing is left of it and nothing more can happen to it.
    pub fn spent(&self) -> bool {
        self.settled() && self.owned() <= DUST
    }

    /// Whether `position` is the row this holding is in, apart from the spelling of its symbol.
    pub fn is_row(&self, position: &Position) -> bool {
        position.product == self.product
            && position.exchange == self.exchange
            && position.side == self.side
    }

    /// APEX's live orders last the day. One of an earlier trading day that was never seen to
    /// finish has ended: an opening order with what was read of it, a closing order taken to have
    /// filled in full.
    pub fn lapse(&mut self, now: DateTime<Utc>) {
        if self.broker_id == "paper" {
            return;
        }
        let over = |order: &OwnOrder| !order.done && trading_day(order.sent_at) < trading_day(now);
        if over(&self.entry) {
            self.entry.done = true;
        }
        for exit in self.exits.iter_mut().filter(|exit| over(exit)) {
            exit.filled = exit.quantity;
            exit.done = true;
        }
    }

    /// Why the record can no longer be trusted to describe what the broker holds.
    pub fn void_reason(&self, now: DateTime<Utc>, run_id: &str) -> Option<String> {
        if self.broker_id == "paper" {
            return (self.run_id != run_id).then(|| {
                "it was opened in the paper account of an earlier run of APEX".to_string()
            });
        }
        // Only NRML positions are carried overnight as positions: MIS is squared off, and
        // delivery moves to holdings, so a row seen on a later day is another trade.
        let carried = self.product.as_deref() == Some("NRML");
        (!carried && trading_day(self.opened_at) < trading_day(now)).then(|| {
            "it was opened on an earlier trading day, and that position is not carried overnight"
                .to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{OrderId, OrderType, Symbol};
    use chrono::TimeZone;

    fn holding(product: Option<&str>) -> Holding {
        let row = product.map(|product| BrokerOrderParams {
            product: Some(product.into()),
            exchange: Some("NSE".into()),
            ..Default::default()
        });
        let broker = if product.is_some() {
            "zerodha"
        } else {
            "paper"
        };
        Holding::new(broker, "INFY.NS", row, OrderSide::Buy, "run-1", "e1", 10.0)
    }

    fn report(status: OrderStatus, filled: f64) -> Order {
        Order {
            id: OrderId("e1".into()),
            symbol: Symbol("INFY.NS".into()),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity: 10.0,
            price: None,
            stop_price: None,
            status,
            filled_qty: filled,
            avg_price: 0.0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            broker_id: "zerodha".into(),
            source: "api".into(),
            rejection_reason: None,
        }
    }

    #[test]
    fn what_is_owned_is_the_entry_fill_less_the_exits() {
        let mut held = holding(Some("CNC"));
        assert_eq!((held.owned(), held.settled()), (0.0, false));
        held.entry
            .report(&report(OrderStatus::PartiallyFilled, 4.0));
        assert_eq!((held.owned(), held.settled()), (4.0, false));
        held.entry.report(&report(OrderStatus::Cancelled, 6.0));
        assert_eq!((held.owned(), held.settled()), (6.0, true));
        // A final report is not taken back by an older one.
        held.entry.report(&report(OrderStatus::Open, 2.0));
        assert_eq!((held.owned(), held.settled()), (6.0, true));

        // An exit counts in full until its end is known.
        held.exits.push(OwnOrder::sent("x1", 4.0));
        assert_eq!((held.owned(), held.settled()), (2.0, false));
        held.exits[0].report(&report(OrderStatus::PartiallyFilled, 1.0));
        assert_eq!(held.owned(), 2.0);
        held.exits[0].report(&report(OrderStatus::Cancelled, 1.0));
        assert_eq!((held.owned(), held.spent()), (5.0, false));
        held.exits.push(OwnOrder::filled("x2", 9.0));
        assert_eq!((held.owned(), held.spent()), (0.0, true));
    }

    #[test]
    fn a_holding_is_one_row_of_one_product_exchange_and_side() {
        let held = holding(Some("CNC"));
        let mut row = Position {
            symbol: Symbol("INFY.NS".into()),
            quantity: 10.0,
            avg_price: 1.0,
            side: OrderSide::Buy,
            pnl: 0.0,
            pnl_pct: 0.0,
            broker_id: "zerodha".into(),
            product: Some("CNC".into()),
            exchange: Some("NSE".into()),
        };
        assert!(held.is_row(&row));
        for change in [
            |r: &mut Position| r.product = Some("MIS".into()),
            |r: &mut Position| r.exchange = Some("BSE".into()),
            |r: &mut Position| r.side = OrderSide::Sell,
            |r: &mut Position| r.product = None,
        ] {
            let mut other = row.clone();
            change(&mut other);
            assert!(!held.is_row(&other), "{other:?}");
        }
        row.product = None;
        row.exchange = None;
        assert!(holding(None).is_row(&row));
    }

    #[test]
    fn a_holding_is_void_when_the_row_seen_could_be_another_trade() {
        // 15:00 IST on 5 December.
        let opened = Utc.with_ymd_and_hms(2026, 12, 5, 9, 30, 0).unwrap();
        // 23:59 IST the same day, and 00:01 IST the next.
        let same_day = Utc.with_ymd_and_hms(2026, 12, 5, 18, 29, 0).unwrap();
        let next_day = Utc.with_ymd_and_hms(2026, 12, 5, 18, 31, 0).unwrap();
        for product in ["CNC", "MIS", "MTF"] {
            let mut held = holding(Some(product));
            held.opened_at = opened;
            // A live record outlives a restart.
            assert_eq!(held.void_reason(same_day, "run-2"), None, "{product}");
            assert!(held.void_reason(next_day, "run-1").is_some(), "{product}");
        }
        let mut carried = holding(Some("NRML"));
        carried.opened_at = opened;
        assert_eq!(carried.void_reason(next_day, "run-2"), None);

        let mut paper = holding(None);
        paper.opened_at = opened;
        assert_eq!(paper.void_reason(next_day, "run-1"), None);
        assert!(paper.void_reason(same_day, "run-2").is_some());
    }

    #[test]
    fn an_order_of_an_earlier_day_that_was_never_seen_to_finish_has_ended() {
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 6, 0, 0).unwrap();
        let mut held = holding(Some("NRML"));
        held.entry.filled = 4.0;
        held.exits.push(OwnOrder::sent("x1", 3.0));
        held.entry.sent_at = now;
        held.exits[0].sent_at = now;
        held.lapse(now);
        assert!(!held.settled(), "today's orders may still be working");
        let tomorrow = now + chrono::Duration::days(1);
        held.lapse(tomorrow);
        assert_eq!((held.settled(), held.owned()), (true, 1.0));

        let mut paper = holding(None);
        paper.entry.sent_at = now;
        paper.lapse(tomorrow);
        assert!(!paper.settled());
    }

    #[test]
    fn a_holding_survives_being_stored() {
        let mut held = holding(Some("MIS"));
        held.exits.push(OwnOrder::filled("x", 1.0));
        let text = serde_json::to_string(&held).unwrap();
        assert_eq!(serde_json::from_str::<Holding>(&text).unwrap(), held);
    }
}
