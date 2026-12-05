//! The shadow order manager, fed with the events the app's order manager emits. The Zerodha
//! events are made up here; nothing contacts a broker.

use super::*;
use apex_model::{OrderState, Qty, VenueOrderId};
use apex_oms::{OrderRecord, Side};
use std::collections::BTreeMap;

pub fn submitted(
    broker: &str,
    request: &str,
    symbol: &str,
    side: &str,
    quantity: f64,
) -> OrderAuditEvent {
    event(
        broker,
        "",
        "submitted",
        json!({"request_id": request, "live": broker != "paper", "confirmed": null, "request": {
            "symbol": symbol, "side": side, "order_type": "market", "quantity": quantity,
            "price": null, "stop_price": null, "tag": null, "broker_params": null}}),
    )
}

fn accepted(broker: &str, request: &str) -> OrderAuditEvent {
    event(
        broker,
        "",
        "risk_accepted",
        json!({"request_id": request, "valued_price": 100.02}),
    )
}

fn acked(broker: &str, request: &str, order: &str) -> OrderAuditEvent {
    event(
        broker,
        order,
        "broker_ack",
        json!({"request_id": request, "broker_order_id": order}),
    )
}

/// An order as the app last saw it.
pub struct Seen<'a> {
    pub broker: &'a str,
    pub order: &'a str,
    pub symbol: &'a str,
    pub side: &'a str,
    pub quantity: f64,
    pub status: &'a str,
    pub filled: f64,
    pub average: f64,
}

impl Seen<'_> {
    pub fn event(&self, name: &str) -> OrderAuditEvent {
        event(
            self.broker,
            self.order,
            name,
            json!({"status": self.status, "filled_qty": self.filled, "avg_price": self.average,
                "symbol": self.symbol, "side": self.side, "order_type": "market",
                "quantity": self.quantity, "price": null, "stop_price": null, "tag": "manual",
                "rejection_reason": null}),
        )
    }
}

pub fn place(
    shadow: &Shadow,
    broker: &str,
    request: &str,
    order: &str,
    symbol: &str,
    quantity: f64,
) {
    shadow.observe(&submitted(broker, request, symbol, "buy", quantity), true);
    shadow.observe(&accepted(broker, request), true);
    shadow.observe(&acked(broker, request, order), true);
}

pub fn reliance(filled: f64, average: f64) -> Seen<'static> {
    Seen {
        broker: "zerodha",
        order: "250101000001",
        symbol: "RELIANCE.NS",
        side: "buy",
        quantity: 10.0,
        status: if filled >= 10.0 {
            "filled"
        } else {
            "partially_filled"
        },
        filled,
        average,
    }
}

fn paper_fill(order: &'static str, symbol: &'static str, quantity: f64) -> Seen<'static> {
    Seen {
        broker: "paper",
        order,
        symbol,
        side: "buy",
        quantity,
        status: "filled",
        filled: quantity,
        average: 100.05,
    }
}

pub fn positions(shadow: &Shadow, venue: &'static str) -> BTreeMap<String, String> {
    shadow
        .with_book(move |book| {
            book.positions(venue)
                .into_iter()
                .map(|(instrument, position)| (instrument, position.quantity.to_string()))
                .collect()
        })
        .expect("the shadow order manager is running")
}

fn held(list: &[(&str, &str)]) -> BTreeMap<String, String> {
    list.iter()
        .map(|(instrument, quantity)| (instrument.to_string(), quantity.to_string()))
        .collect()
}

fn order(shadow: &Shadow, venue: &'static str, venue_order_id: &'static str) -> OrderRecord {
    shadow
        .with_book(move |book| {
            book.order_by_venue_id(venue, &VenueOrderId::new(venue_order_id).unwrap())
        })
        .expect("the shadow order manager is running")
        .unwrap_or_else(|| panic!("no order {venue_order_id}"))
}

fn qty(text: &str) -> Qty {
    text.parse().unwrap()
}

fn clean(shadow: &Shadow) {
    let status = shadow.status();
    assert_eq!(status.failed_events, 0, "{status:?}");
    assert_eq!(status.shadow.anomalies, 0, "{status:?}");
}

#[test]
fn a_filled_paper_order_reaches_the_shadow_book() {
    let dir = Temp::new("book-paper");
    let shadow = start(&dir);
    assert!(shadow.status().shadow.running);

    place(&shadow, "paper", "r1", "PAPER-1", "AAPL", 2.0);
    shadow.observe(&paper_fill("PAPER-1", "AAPL", 2.0).event("fill"), true);

    assert_eq!(positions(&shadow, "paper"), held(&[("AAPL", "2")]));
    let order = order(&shadow, "paper", "PAPER-1");
    assert_eq!(order.life.state(), OrderState::Filled);
    assert_eq!(order.order.side, Side::Buy);
    assert!(order.life.client_order_id().as_str().starts_with("sh"));
    clean(&shadow);
    stop(&shadow);
    let records = records(&dir);
    for kind in [
        "app.submitted",
        "oms.submitted",
        "oms.order",
        "app.fill",
        "oms.fill",
    ] {
        assert!(!of_kind(&records, kind).is_empty(), "no {kind}");
    }
}

#[test]
fn cumulative_fills_become_one_trade_per_change_and_a_repeat_counts_once() {
    let dir = Temp::new("book-deltas");
    let shadow = start(&dir);
    // The user typed the bare symbol; Zerodha answers with its exchange.
    place(&shadow, "zerodha", "r1", "250101000001", "reliance", 10.0);

    shadow.observe(&reliance(4.0, 100.0).event("fill"), true);
    shadow.observe(&reliance(10.0, 106.0).event("fill"), true);
    shadow.observe(&reliance(10.0, 106.0).event("status"), true);
    // A slow poll that is behind.
    shadow.observe(&reliance(4.0, 100.0).event("status"), true);

    assert_eq!(
        positions(&shadow, "zerodha"),
        held(&[("RELIANCE.NS", "10")])
    );
    let cost = shadow
        .with_book(|book| book.position("zerodha", "RELIANCE.NS").cost.to_string())
        .unwrap();
    assert_eq!(cost, "1060");
    assert_eq!(
        order(&shadow, "zerodha", "250101000001").life.state(),
        OrderState::Filled
    );
    clean(&shadow);
    stop(&shadow);
    assert_eq!(of_kind(&records(&dir), "oms.fill").len(), 2);
}

#[test]
fn what_was_booked_before_a_restart_is_not_booked_again() {
    let dir = Temp::new("book-restart");
    let shadow = start(&dir);
    place(
        &shadow,
        "zerodha",
        "r1",
        "250101000001",
        "RELIANCE.NS",
        10.0,
    );
    shadow.observe(&reliance(4.0, 100.0).event("fill"), true);
    stop(&shadow);

    // After a restart the app's first report of the order carries the whole cumulative figure.
    let shadow = start(&dir);
    shadow.observe(&reliance(4.0, 100.0).event("fill"), true);
    assert_eq!(positions(&shadow, "zerodha"), held(&[("RELIANCE.NS", "4")]));
    shadow.observe(&reliance(6.0, 101.0).event("fill"), true);
    assert_eq!(positions(&shadow, "zerodha"), held(&[("RELIANCE.NS", "6")]));
    clean(&shadow);
    stop(&shadow);
}

#[test]
fn an_order_apex_did_not_place_is_booked_from_its_fills() {
    let dir = Temp::new("book-outside");
    let shadow = start(&dir);
    let mut outside = reliance(3.0, 100.0);
    outside.order = "EXT-1";
    outside.side = "sell";
    let mut report = outside.event("fill");
    report.actor = "external".into();
    report.source = None;
    shadow.observe(&report, true);
    stop(&shadow);

    // And the part already counted is remembered across a restart.
    let shadow = start(&dir);
    shadow.observe(&report, true);
    assert_eq!(
        positions(&shadow, "zerodha"),
        held(&[("RELIANCE.NS", "-3")])
    );
    clean(&shadow);
    stop(&shadow);
}

#[test]
fn a_report_that_overtakes_the_acknowledgement_is_still_counted_once() {
    let dir = Temp::new("book-race");
    let shadow = start(&dir);
    shadow.observe(
        &submitted("zerodha", "r1", "RELIANCE.NS", "buy", 10.0),
        true,
    );
    shadow.observe(&accepted("zerodha", "r1"), true);
    shadow.observe(&reliance(10.0, 100.0).event("fill"), true);
    shadow.observe(&acked("zerodha", "r1", "250101000001"), true);

    assert_eq!(
        positions(&shadow, "zerodha"),
        held(&[("RELIANCE.NS", "10")])
    );
    assert_eq!(
        order(&shadow, "zerodha", "250101000001").life.state(),
        OrderState::Filled
    );
    clean(&shadow);
    stop(&shadow);
}

#[test]
fn an_order_of_unknown_outcome_is_kept_and_named_when_it_is_found() {
    let dir = Temp::new("book-unknown");
    let shadow = start(&dir);
    shadow.observe(
        &submitted("zerodha", "r1", "RELIANCE.NS", "buy", 10.0),
        true,
    );
    shadow.observe(&accepted("zerodha", "r1"), true);
    shadow.observe(
        &event(
            "zerodha",
            "unknown-r1",
            "outcome_unknown",
            json!({"request_id": "r1", "reason": "timed out", "client_tag": "apex1"}),
        ),
        true,
    );
    let pending = shadow.with_book(|book| book.pending_lookups()).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, OrderState::Unknown);
    stop(&shadow);

    // Found after a restart: the request id still names the order.
    let shadow = start(&dir);
    shadow.observe(
        &event(
            "zerodha",
            "250101000001",
            "outcome_resolved",
            json!({"unknown_order_id": "unknown-r1", "broker_order_id": "250101000001"}),
        ),
        true,
    );
    shadow.observe(&reliance(10.0, 100.0).event("fill"), true);
    assert_eq!(
        order(&shadow, "zerodha", "250101000001").life.state(),
        OrderState::Filled
    );
    clean(&shadow);
    stop(&shadow);
}

#[test]
fn refused_orders_leave_the_book_alone() {
    let dir = Temp::new("book-refused");
    let shadow = start(&dir);
    shadow.observe(&submitted("paper", "r1", "AAPL", "buy", 2.0), true);
    shadow.observe(
        &event(
            "paper",
            "",
            "risk_rejected",
            json!({"request_id": "r1", "reason": "no"}),
        ),
        true,
    );
    shadow.observe(&submitted("zerodha", "r2", "TCS", "buy", 1.0), true);
    shadow.observe(&accepted("zerodha", "r2"), true);
    shadow.observe(
        &event(
            "zerodha",
            "",
            "rejected",
            json!({"request_id": "r2", "stage": "broker", "reason": "insufficient funds"}),
        ),
        true,
    );

    assert!(positions(&shadow, "paper").is_empty());
    assert!(shadow
        .with_book(|book| book.pending_lookups())
        .unwrap()
        .is_empty());
    clean(&shadow);
    stop(&shadow);
    let records = records(&dir);
    // The risk engine's refusal is not an order of the shadow's; the broker's refusal is.
    assert_eq!(of_kind(&records, "oms.submitted").len(), 1);
    assert_eq!(
        of_kind(&records, "oms.order")[0].payload["change"]["type"],
        "rejected"
    );
}

#[test]
fn an_amendment_and_a_cancel_reach_the_shadow_order() {
    let dir = Temp::new("book-cancel");
    let shadow = start(&dir);
    place(&shadow, "paper", "r1", "PAPER-1", "AAPL", 2.0);
    let mut seen = paper_fill("PAPER-1", "AAPL", 3.0);
    seen.status = "open";
    seen.filled = 0.0;
    seen.average = 0.0;
    shadow.observe(&seen.event("modified"), true);
    assert_eq!(order(&shadow, "paper", "PAPER-1").life.quantity(), qty("3"));
    shadow.observe(
        &event("paper", "PAPER-1", "cancel_requested", json!({})),
        true,
    );
    seen.status = "cancelled";
    shadow.observe(&seen.event("cancelled"), true);

    assert_eq!(
        order(&shadow, "paper", "PAPER-1").life.state(),
        OrderState::Cancelled
    );
    assert!(positions(&shadow, "paper").is_empty());
    clean(&shadow);
    stop(&shadow);
}

#[test]
fn the_paper_account_starts_empty_with_each_run_and_a_live_one_does_not() {
    let dir = Temp::new("book-paper-restart");
    let shadow = start(&dir);
    place(&shadow, "paper", "r1", "PAPER-1", "AAPL", 2.0);
    shadow.observe(&paper_fill("PAPER-1", "AAPL", 2.0).event("fill"), true);
    place(&shadow, "paper", "r2", "PAPER-2", "AAPL", 5.0);
    place(
        &shadow,
        "zerodha",
        "r3",
        "250101000001",
        "RELIANCE.NS",
        10.0,
    );
    shadow.observe(&reliance(10.0, 100.0).event("fill"), true);
    stop(&shadow);

    let shadow = start(&dir);
    // The app cancels what was left over from the last run and says so; no fill comes of it.
    let mut orphan = paper_fill("PAPER-2", "AAPL", 5.0);
    orphan.status = "cancelled";
    orphan.filled = 1.0;
    let mut report = orphan.event("cancelled");
    report.actor = "system".into();
    report.source = Some(OrderAuditSource::new("startup_cleanup", "previous_session"));
    shadow.observe(&report, true);

    assert!(positions(&shadow, "paper").is_empty());
    assert_eq!(
        order(&shadow, "paper", "PAPER-2").life.state(),
        OrderState::Cancelled
    );
    assert_eq!(
        positions(&shadow, "zerodha"),
        held(&[("RELIANCE.NS", "10")])
    );
    clean(&shadow);
    stop(&shadow);
    let records = records(&dir);
    let reset = &of_kind(&records, "oms.position_adjusted")[0].payload;
    assert!(reset["reason"].as_str().unwrap().contains("paper"));
}

#[test]
fn other_brokers_are_recorded_and_never_reach_the_book() {
    let dir = Temp::new("book-other");
    let shadow = start(&dir);
    let mut seen = reliance(3.0, 100.0);
    seen.broker = "binance";
    shadow.observe(&seen.event("fill"), true);
    assert!(positions(&shadow, "binance").is_empty());
    clean(&shadow);
    stop(&shadow);
    let records = records(&dir);
    assert_eq!(of_kind(&records, "app.fill").len(), 1);
    assert!(of_kind(&records, "oms.fill").is_empty());
}

#[test]
fn an_event_the_book_cannot_read_is_counted_and_still_recorded() {
    let dir = Temp::new("book-bad");
    let shadow = start(&dir);
    let mut seen = reliance(3.0, 0.0);
    seen.order = "NOPRICE";
    shadow.observe(&seen.event("fill"), true);
    shadow.flush();
    assert_eq!(shadow.status().failed_events, 1);
    stop(&shadow);
    assert_eq!(of_kind(&records(&dir), "app.fill").len(), 1);
}

#[test]
fn events_are_still_recorded_when_the_order_history_cannot_be_replayed() {
    let dir = Temp::new("book-history");
    stop(&start(&dir));
    let key = apex_journal::DeviceKey::load_or_create(&dir.key()).unwrap();
    let journal =
        apex_journal::Journal::open(&dir.journal(), &key, apex_journal::Options::default())
            .unwrap();
    let bogus = apex_journal::NewEvent::new(
        apex_journal::Actor::new(apex_journal::ActorKind::System, "test"),
        "oms.order",
        json!({"event": "nonsense"}),
    );
    drop(journal.append(bogus).unwrap());
    journal.close().unwrap();

    let shadow = start(&dir);
    shadow.observe(&event("paper", "", "submitted", intent("r1")), true);
    shadow.flush();

    let status = shadow.status();
    assert_eq!(status.state, JournalState::Open, "{status:?}");
    assert!(!status.shadow.running);
    assert!(status
        .shadow
        .error
        .as_deref()
        .unwrap()
        .contains("cannot be applied"));
    assert_eq!(activity(&dir.0, "journal.shadow_unavailable").len(), 1);
    stop(&shadow);
    assert_eq!(of_kind(&records(&dir), "app.submitted").len(), 1);
}
