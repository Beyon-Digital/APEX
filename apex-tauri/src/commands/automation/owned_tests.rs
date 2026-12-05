//! A rule closes what it opened, in that row and product, and nothing else.

use super::*;
use crate::commands::signal_policy::Target;
use crate::test_kite::{app, App, Fill};
use apex_core::application::automation::AutomationKind;

/// A rule that is on, a live one as its owner's confirmation leaves it.
fn add(app: &App, broker: &str, symbol: &str, allow_short: bool) -> String {
    let rule = app.state.automations.add_rule(
        "r".into(),
        AutomationKind::ModelSignal,
        symbol.into(),
        "m".into(),
        60,
        10.0,
        0.5,
        broker.into(),
        allow_short,
    );
    app.state
        .automations
        .switch_on(&rule.id, &rule.definition())
        .unwrap();
    rule.id
}

async fn run(app: &App, id: &str, desired: Target) -> String {
    let rule = app.state.automations.get(id).unwrap();
    act_on_target(&rule, desired, "test", &app.state, &mut None).await
}

fn orders_today(app: &App, id: &str) -> u32 {
    app.state.automations.get(id).unwrap().orders_today
}

/// An armed live rule on INFY.
async fn live(name: &str, allow_short: bool) -> (App, String) {
    let app = app(name).await;
    app.state.live_guard.set_armed(true);
    let id = add(&app, "zerodha", "INFY.NS", allow_short);
    (app, id)
}

#[tokio::test]
async fn a_long_is_exited_in_the_row_the_rule_opened_whatever_the_net_figure_says() {
    let (app, id) = live("rule-long", false).await;
    run(&app, &id, Target::Long).await;
    assert!(app
        .books()
        .sent(0, &["transaction_type=BUY", "product=CNC"]));
    // Someone else is short 4 intraday: the net figure is 6.
    app.books().holds("MIS", -4);

    let result = run(&app, &id, Target::Flat).await;
    assert!(
        app.books().sent(
            1,
            &[
                "transaction_type=SELL",
                "product=CNC",
                "exchange=NSE",
                "order_type=MARKET",
                "quantity=10"
            ]
        ),
        "{result}"
    );
    assert_eq!(app.rows(), (0, -4));
    assert_eq!(orders_today(&app, &id), 2);
    assert_eq!(app.state.live_guard.orders_today(), 2);
}

#[tokio::test]
async fn a_short_is_covered_in_full_in_its_own_row() {
    let (app, id) = live("rule-short", true).await;
    run(&app, &id, Target::Short).await;
    assert!(app
        .books()
        .sent(0, &["transaction_type=SELL", "product=MIS"]));
    app.books().holds("CNC", 4);

    let result = run(&app, &id, Target::Flat).await;
    assert!(
        app.books()
            .sent(1, &["transaction_type=BUY", "product=MIS", "quantity=10"]),
        "{result}"
    );
    assert_eq!(app.rows(), (4, 0));
}

#[tokio::test]
async fn a_position_the_rule_did_not_open_is_never_closed() {
    let (app, id) = live("rule-foreign", true).await;
    for (product, quantity, desired) in [
        ("MIS", 10, Target::Flat),
        ("CNC", 10, Target::Flat),
        ("CNC", 10, Target::Short),
        ("MIS", -10, Target::Long),
        ("MIS", -10, Target::Flat),
    ] {
        app.books().rows.clear();
        app.books().holds(product, quantity);
        let result = run(&app, &id, desired).await;
        assert!(
            result.starts_with("blocked:") && result.contains("did not open"),
            "{product} {quantity} {desired:?}: {result}"
        );
    }
    assert_eq!(app.posted(), 0);
    assert_eq!(app.state.live_guard.orders_today(), 0);
    assert_eq!(orders_today(&app, &id), 0);
}

#[tokio::test]
async fn a_row_that_something_else_traded_is_ambiguous_and_a_closed_one_is_forgotten() {
    let (app, id) = live("rule-changed", false).await;
    run(&app, &id, Target::Long).await;

    app.books().holds("CNC", 4);
    let result = run(&app, &id, Target::Flat).await;
    assert!(
        result.starts_with("blocked:") && result.contains('4') && result.contains("10"),
        "{result}"
    );
    assert_eq!(app.posted(), 1);

    // All of it gone: closed outside the rule.
    app.books().holds("CNC", 0);
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("outside"), "{result}");
    // Whatever appears in that row afterwards is not the rule's.
    app.books().holds("CNC", 10);
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn an_exit_closes_no_more_than_the_rule_opened() {
    let (app, id) = live("rule-more", false).await;
    run(&app, &id, Target::Long).await;
    // The person buys 7 more in the same product.
    app.books().holds("CNC", 17);

    run(&app, &id, Target::Flat).await;
    assert!(app
        .books()
        .sent(1, &["transaction_type=SELL", "quantity=10"]));
    assert_eq!(app.books().held("CNC"), 7);
    // The rest is not the rule's, on this run or any later one.
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(app.posted(), 2);
}

#[tokio::test]
async fn two_rules_on_one_row_that_no_longer_covers_both_send_nothing() {
    let (app, first) = live("rule-two", false).await;
    let second = add(&app, "zerodha", "INFY.NS", false);
    // Long and short elsewhere cancel out, so each rule sees nothing to sit on top of.
    run(&app, &first, Target::Long).await;
    app.books().holds("MIS", -10);
    run(&app, &second, Target::Long).await;
    assert_eq!(app.books().held("CNC"), 20);
    app.books().holds("CNC", 13);

    for id in [&first, &second] {
        let result = run(&app, id, Target::Flat).await;
        assert!(result.starts_with("blocked:"), "{result}");
    }
    assert_eq!(app.posted(), 2);
}

#[tokio::test]
async fn a_live_exit_keeps_arming_the_caps_and_the_audit_trail() {
    let (app, id) = live("rule-guards", false).await;
    run(&app, &id, Target::Long).await;

    app.state.live_guard.set_armed(false);
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("not armed"), "{result}");

    app.state.live_guard.set_armed(true);
    let spent: Vec<_> = (1..app.state.live_guard.max_orders_per_day())
        .map(|_| app.state.live_guard.reserve().unwrap())
        .collect();
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("Daily live order limit"), "{result}");
    spent.into_iter().for_each(|slot| slot.refund());

    app.state.risk.halt();
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("Risk check failed"), "{result}");
    assert_eq!(app.posted(), 1);
    assert_eq!(app.state.live_guard.orders_today(), 1);
    assert_eq!(orders_today(&app, &id), 1);

    let events = app.trail.0.lock().unwrap();
    assert!(events.iter().any(|e| e.event == "risk_rejected"
        && e.data["stage"] == "live_guard"
        && e.actor == "automation"));
}

#[tokio::test]
async fn a_cover_is_still_refused_when_live_shorting_is_off() {
    let (mut app, id) = live("rule-cover-off", true).await;
    run(&app, &id, Target::Short).await;
    app.state.automations_cfg.allow_live_shorting = false;
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("live shorting is disabled"), "{result}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn the_rules_daily_cap_covers_its_exits() {
    let (mut app, id) = live("rule-cap", false).await;
    app.state.automations_cfg.max_orders_per_day = 1;
    run(&app, &id, Target::Long).await;
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("daily order cap"), "{result}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_working_order_on_the_row_stops_the_exit() {
    let (app, id) = live("rule-working", false).await;
    run(&app, &id, Target::Long).await;
    app.books().works("SELL", "CNC", 10);
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("working orders"), "{result}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn an_exit_of_unknown_outcome_keeps_its_place_and_is_not_sent_again() {
    let (app, id) = live("rule-unknown", false).await;
    run(&app, &id, Target::Long).await;
    app.books().lose_reply = true;
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("outcome unknown"), "{result}");
    assert_eq!(app.state.live_guard.orders_today(), 2, "it may be live");
    assert_eq!(orders_today(&app, &id), 2);

    app.books().book_unreadable = 0;
    app.books().lose_reply = false;
    run(&app, &id, Target::Flat).await;
    run(&app, &id, Target::Flat).await;
    assert_eq!(app.posted(), 2);
}

#[tokio::test]
async fn an_entry_is_waited_for_and_only_what_filled_is_the_rules() {
    let (app, id) = live("rule-partial", false).await;
    app.books().fill = Fill::Working(0);
    run(&app, &id, Target::Long).await;
    let result = run(&app, &id, Target::Flat).await;
    assert!(
        result.contains("still working") || result.contains("not finished"),
        "{result}"
    );
    assert_eq!(app.posted(), 1);

    app.books().finish(0, 6, "CANCELLED");
    // The person holds 5 more of their own in the same product.
    app.books().holds("CNC", 11);
    app.books().fill = Fill::All;
    // The status poller brings the order up to date, as it does in the app.
    for _ in 0..80 {
        if app
            .state
            .otm
            .open_orders()
            .iter()
            .all(|o| o.status == apex_core::domain::models::OrderStatus::Cancelled)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let result = run(&app, &id, Target::Flat).await;
    assert!(
        app.books()
            .sent(1, &["transaction_type=SELL", "quantity=6"]),
        "{result}"
    );
    assert_eq!(app.books().held("CNC"), 5);
}

#[tokio::test]
async fn a_rejected_entry_leaves_the_rule_nothing_to_close() {
    let (app, id) = live("rule-rejected", false).await;
    app.books().fill = Fill::Rejected;
    run(&app, &id, Target::Long).await;
    app.books().fill = Fill::All;
    app.books().holds("CNC", 10);
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_record_from_an_earlier_day_is_not_trusted_with_todays_row() {
    let (app, id) = live("rule-day", false).await;
    run(&app, &id, Target::Long).await;
    let mut holding = app.state.automations.get(&id).unwrap().holding.unwrap();
    holding.opened_at -= chrono::Duration::days(2);
    app.state.automations.set_holding(&id, Some(holding));

    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_paper_rule_exits_its_own_position_and_no_other() {
    let app = app("rule-paper").await;
    let id = add(&app, "paper", "AAPL", false);
    let held = |app: &App| app.state.otm.signed_quantity("paper", "AAPL");

    run(&app, &id, Target::Long).await;
    assert_eq!(held(&app), 10.0);
    run(&app, &id, Target::Flat).await;
    assert_eq!(held(&app), 0.0);

    // A position the person opened.
    let buy = NewOrderRequest {
        symbol: Symbol("AAPL".into()),
        side: OrderSide::Buy,
        order_type: OrderType::Market,
        quantity: 3.0,
        price: None,
        stop_price: None,
        tag: None,
        broker_params: None,
    };
    app.state
        .guarded_submit(buy, "paper", crate::state::LiveAuth::Manual(None))
        .await
        .unwrap();
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(held(&app), 3.0);

    // A record from an earlier run of the app says nothing about this paper account.
    run(&app, &id, Target::Long).await;
    let mut stale = apex_core::application::holding::Holding::new(
        "paper",
        "AAPL",
        None,
        OrderSide::Buy,
        "an-earlier-run",
        "gone",
        3.0,
    );
    stale.entry = apex_core::application::holding::OwnOrder::filled("gone", 3.0);
    app.state.automations.set_holding(&id, Some(stale));
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(held(&app), 3.0);
    assert_eq!(app.posted(), 0, "nothing reached Zerodha");
}

#[tokio::test]
async fn an_exit_is_on_record_before_it_is_answered() {
    let (app, id) = live("rule-write-ahead", false).await;
    run(&app, &id, Target::Long).await;
    app.books().slow_placement = std::time::Duration::from_millis(900);
    // Were APEX to stop here, what is on disk must not let the rule close the same again.
    let (_, owned) = tokio::join!(run(&app, &id, Target::Flat), async {
        while app.posted() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        app.state
            .automations
            .get(&id)
            .unwrap()
            .holding
            .map(|h| h.owned())
    });
    assert_eq!(owned, Some(0.0));
}

#[tokio::test]
async fn a_record_that_no_longer_fits_is_forgotten() {
    let (app, id) = live("rule-misfit", false).await;
    let record = |symbol: &str, product: &str, days: i64| {
        let mut held = apex_core::application::holding::Holding::new(
            "zerodha",
            symbol,
            Some(apex_core::domain::models::BrokerOrderParams {
                product: Some(product.into()),
                exchange: Some("NSE".into()),
                ..Default::default()
            }),
            OrderSide::Buy,
            &app.state.run_id,
            "999",
            10.0,
        );
        held.opened_at -= chrono::Duration::days(days);
        held.entry.sent_at = held.opened_at;
        held
    };
    // Another symbol: what a restore of the rule leaves behind.
    app.state
        .automations
        .set_holding(&id, Some(record("TCS.NS", "CNC", 0)));
    run(&app, &id, Target::Flat).await;
    assert_eq!(app.state.automations.get(&id).unwrap().holding, None);

    // An opening order of an earlier day that can no longer be read.
    app.books().holds("NRML", 10);
    app.state
        .automations
        .set_holding(&id, Some(record("INFY.NS", "NRML", 3)));
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(app.state.automations.get(&id).unwrap().holding, None);

    // So is a closing order of an earlier day: it is taken to have filled, and the rule carries
    // on rather than waiting for it for ever.
    let mut closing = record("INFY.NS", "NRML", 5);
    closing.entry = apex_core::application::holding::OwnOrder::filled("998", 10.0);
    let mut exit = apex_core::application::holding::OwnOrder::sent("997", 10.0);
    exit.sent_at -= chrono::Duration::days(3);
    closing.exits.push(exit);
    app.state.automations.set_holding(&id, Some(closing));
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("did not open"), "{result}");
    assert_eq!(app.state.automations.get(&id).unwrap().holding, None);

    // One of today's is waited for.
    app.state
        .automations
        .set_holding(&id, Some(record("INFY.NS", "NRML", 0)));
    let result = run(&app, &id, Target::Flat).await;
    assert!(result.contains("could not be read"), "{result}");
    assert!(app.state.automations.get(&id).unwrap().holding.is_some());
    assert_eq!(app.posted(), 0);
}
