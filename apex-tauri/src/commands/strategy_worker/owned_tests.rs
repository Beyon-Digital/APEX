//! A strategy session closes what its own orders opened, in that row and product, and nothing
//! else.

use super::*;
use crate::test_kite::{app, App, Fill};

fn trader(broker: &str, symbol: &str, quantity: f64) -> SessionTrader {
    let source = crate::order_audit::strategy_source(None, "strategies/s.py");
    let mut trader = SessionTrader::new("strategies/s.py", symbol, broker, quantity, source);
    // Do not sit waiting for an order the mock leaves working.
    trader.polls = 1;
    trader
}

/// An armed live app with a session trading 3 INFY.
async fn live(name: &str) -> (App, SessionTrader) {
    let app = app(name).await;
    app.state.live_guard.set_armed(true);
    (app, trader("zerodha", "INFY.NS", 3.0))
}

async fn signal(app: &App, trader: &mut SessionTrader, long: bool) -> (String, Result<(), String>) {
    let (lines, result) = trader.signal(&app.state, long, 100.0).await;
    (lines.join("\n"), result)
}

async fn stop(app: &App, trader: &mut SessionTrader) -> (String, Result<(), String>) {
    let (lines, result) = trader.stop(&app.state).await;
    (lines.join("\n"), result)
}

#[tokio::test]
async fn an_exit_signal_closes_the_row_the_session_opened() {
    let (app, mut trader) = live("session-exit").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    assert!(app
        .books()
        .sent(0, &["transaction_type=BUY", "product=CNC"]));
    app.books().holds("MIS", -5);

    let (log, result) = signal(&app, &mut trader, false).await;
    result.unwrap();
    assert!(
        app.books().sent(
            1,
            &[
                "transaction_type=SELL",
                "product=CNC",
                "exchange=NSE",
                "quantity=3"
            ]
        ),
        "{log}"
    );
    assert_eq!(app.rows(), (0, -5));
    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert_eq!(app.posted(), 2, "{log}");
}

#[tokio::test]
async fn a_stop_closes_only_what_the_session_bought() {
    let (app, mut trader) = live("session-stop").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    app.books().holds("CNC", 8);

    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert!(
        app.books()
            .sent(1, &["transaction_type=SELL", "product=CNC", "quantity=3"]),
        "{log}"
    );
    assert_eq!(app.books().held("CNC"), 5);
    assert!(app
        .trail
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|e| e.event == "submitted"
            && e.actor == "strategy"
            && e.data["request"]["tag"] == "strategy-stop:strategies/s.py"));
}

#[tokio::test]
async fn a_stop_after_the_position_was_closed_in_kite_sends_nothing() {
    let (app, mut trader) = live("session-gone").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    app.books().holds("CNC", 0);

    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert_eq!(app.posted(), 1, "{log}");
    assert!(log.contains("closed outside"), "{log}");
}

#[tokio::test]
async fn a_row_smaller_than_the_session_bought_is_left_alone_and_said_so() {
    let (app, mut trader) = live("session-less").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    app.books().holds("CNC", 1);

    let (log, result) = signal(&app, &mut trader, false).await;
    result.unwrap();
    assert!(
        log.contains("not sent") && log.contains("cannot tell"),
        "{log}"
    );
    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert!(log.contains("NOT closed"), "{log}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_stop_cancels_a_working_entry_and_closes_what_filled() {
    let (app, mut trader) = live("session-working").await;
    app.books().fill = Fill::Working(2);
    signal(&app, &mut trader, true).await.1.unwrap();
    assert!(trader.busy());
    // The person's own delivery shares in the same row.
    app.books().holds("CNC", 12);
    app.books().fill = Fill::All;

    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert!(
        app.books()
            .sent(1, &["transaction_type=SELL", "quantity=2"]),
        "{log}"
    );
    assert_eq!(app.books().held("CNC"), 10);
}

#[tokio::test]
async fn a_partly_filled_entry_is_what_the_next_exit_closes() {
    let (app, mut trader) = live("session-partial").await;
    app.books().fill = Fill::Working(2);
    signal(&app, &mut trader, true).await.1.unwrap();
    app.books().finish(0, 2, "CANCELLED");
    app.books().fill = Fill::All;
    let log = trader.resolve(&app.state).await.join("\n");
    assert!(!trader.busy(), "{log}");

    let (log, result) = signal(&app, &mut trader, false).await;
    result.unwrap();
    assert!(
        app.books()
            .sent(1, &["transaction_type=SELL", "quantity=2"]),
        "{log}"
    );
}

#[tokio::test]
async fn after_an_exit_of_unknown_outcome_the_session_sends_nothing_more() {
    let (app, mut trader) = live("session-unknown").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    app.books().lose_reply = true;
    let error = signal(&app, &mut trader, false).await.1.unwrap_err();
    assert!(error.contains("outcome unknown"), "{error}");
    assert_eq!(app.state.live_guard.orders_today(), 2, "it may be live");

    app.books().lose_reply = false;
    app.books().book_unreadable = 0;
    let (log, _) = stop(&app, &mut trader).await;
    assert!(log.contains("NOT closed"), "{log}");
    assert_eq!(app.posted(), 2);
}

#[tokio::test]
async fn a_disarmed_account_is_left_as_it_is_at_stop() {
    let (app, mut trader) = live("session-disarmed").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    app.state.live_guard.set_armed(false);

    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert!(
        log.contains("NOT closed") && log.contains("not armed"),
        "{log}"
    );
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_rule_and_a_session_on_one_row_each_count_the_other() {
    use apex_core::application::automation::AutomationKind;
    use apex_core::application::holding::{Holding, OwnOrder};
    let (app, mut trader) = live("session-and-rule").await;
    signal(&app, &mut trader, true).await.1.unwrap();
    let rule = app.state.automations.add_rule(
        "r".into(),
        AutomationKind::ModelSignal,
        "INFY.NS".into(),
        "m".into(),
        60,
        5.0,
        0.5,
        "zerodha".into(),
        false,
    );
    // Only a rule that is on is counted, a live one as its owner's confirmation leaves it.
    app.state
        .automations
        .switch_on(&rule.id, &rule.definition())
        .unwrap();
    let row = app.state.otm.position_row(
        "zerodha",
        &NewOrderRequest {
            symbol: Symbol("INFY.NS".into()),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity: 5.0,
            price: None,
            stop_price: None,
            tag: None,
            broker_params: None,
        },
    );
    let mut held = Holding::new(
        "zerodha",
        "NSE:INFY",
        row.unwrap(),
        OrderSide::Buy,
        &app.state.run_id,
        "r1",
        5.0,
    );
    held.entry = OwnOrder::filled("r1", 5.0);
    app.state.automations.set_holding(&rule.id, Some(held));
    // 3 of the session's and 5 of the rule's are on record; the broker shows 6.
    app.books().holds("CNC", 6);

    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert!(log.contains("NOT closed") && log.contains('8'), "{log}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_paper_session_opens_and_closes_as_before() {
    let app = app("session-paper").await;
    let mut trader = trader("paper", "AAPL", 3.0);
    let held = |app: &App| app.state.otm.signed_quantity("paper", "AAPL");

    signal(&app, &mut trader, true).await.1.unwrap();
    assert_eq!(held(&app), 3.0);
    signal(&app, &mut trader, false).await.1.unwrap();
    assert_eq!(held(&app), 0.0);
    signal(&app, &mut trader, true).await.1.unwrap();
    let (log, result) = stop(&app, &mut trader).await;
    result.unwrap();
    assert_eq!(held(&app), 0.0, "{log}");
    assert_eq!(app.posted(), 0, "nothing reached Zerodha");
}

#[tokio::test]
async fn a_lost_reply_still_ends_the_session_when_the_order_is_not_listed() {
    let (app, mut trader) = live("session-timeout").await;
    app.books().gateway_timeout = true;
    let error = signal(&app, &mut trader, true).await.1.unwrap_err();
    assert!(error.contains("outcome unknown"), "{error}");
}
