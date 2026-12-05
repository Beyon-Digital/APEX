//! The tick model: trades and top-of-book quotes.

mod common;

use apex_md::Level;
use apex_sim::{
    Event, FillModel, InstrumentSpec, LatencyModel, Liquidity, OrderKind, Quote, Side, Slippage,
    TickFill,
};
use chrono::TimeDelta;
use common::*;

fn ticking(model: TickFill) -> InstrumentSpec {
    let mut spec = stock("INFY");
    spec.fill = FillModel::Tick(model);
    spec
}

fn level(price: &str, quantity: &str) -> Option<Level> {
    Some(Level {
        price: px(price),
        qty: qty(quantity),
    })
}

fn quote(second: i64, bid: &str, ask: &str) -> Event {
    sized(second, bid, "100", ask, "100")
}

fn sized(second: i64, bid: &str, bid_qty: &str, ask: &str, ask_qty: &str) -> Event {
    Event::quote(
        0,
        t(second),
        Quote {
            bid: level(bid, bid_qty),
            ask: level(ask, ask_qty),
        },
    )
}

fn print(second: i64, price: &str, quantity: &str) -> Event {
    Event::trade(0, t(second), px(price), qty(quantity), None)
}

fn plain() -> apex_sim::SimConfig {
    config(vec![ticking(TickFill::default())], "100000")
}

fn limit(price: &str) -> OrderKind {
    OrderKind::Limit { price: px(price) }
}

#[test]
fn a_market_order_takes_the_next_quote_not_the_one_it_saw() {
    let data = [quote(0, "99", "101"), quote(1, "100", "102")];
    let result = run(&plain(), &data, &mut Script::new().buy(0, "10"));
    assert_eq!(trades(&result), [trade(1, "10", "102")]);
    assert_eq!(result.fills[0].liquidity, Liquidity::Taker);
    // Marked at the middle of the last quote: 100 000 - 1 020 + 1 010.
    assert_eq!(result.final_equity, money("99990"));
}

#[test]
fn size_is_bounded_by_the_quote_and_shared_in_arrival_order() {
    let data = [
        quote(0, "99", "101"),
        sized(1, "100", "5", "102", "10"),
        sized(2, "100", "5", "103", "10"),
    ];
    let result = run(&plain(), &data, &mut Script::new().buy(0, "6").buy(0, "9"));
    assert_eq!(
        trades(&result),
        [
            trade(1, "6", "102"),
            trade(1, "4", "102"),
            trade(2, "5", "103")
        ]
    );
}

#[test]
fn without_quotes_a_market_order_takes_the_next_trade() {
    let mut spec = ticking(TickFill {
        slippage: Slippage::Ticks(1),
        ..TickFill::default()
    });
    spec.tick_size = Some(px("0.05"));
    let data = [
        print(0, "100", "50"),
        print(1, "101", "4"),
        print(2, "102", "50"),
    ];
    let result = run(
        &config(vec![spec], "100000"),
        &data,
        &mut Script::new().buy(0, "10"),
    );
    assert_eq!(
        trades(&result),
        [trade(1, "4", "101.05"), trade(2, "6", "102.05")]
    );
}

#[test]
fn a_resting_limit_needs_a_trade_through_it_or_a_quote_that_reaches_it() {
    let data = [
        quote(0, "100", "102"),
        quote(1, "100", "101"),
        print(2, "100", "50"),
        print(3, "99.5", "3"),
        quote(4, "98", "99"),
    ];
    let strategy = || Script::new().order(0, 0, Side::Buy, "10", limit("100"));
    let result = run(&plain(), &data, &mut strategy());
    // Three from the print through it; the rest at the limit when the offer comes through.
    assert_eq!(
        trades(&result),
        [trade(3, "3", "100"), trade(4, "7", "100")]
    );
    assert!(result.fills.iter().all(|f| f.liquidity == Liquidity::Maker));

    let touching = ticking(TickFill {
        fill_on_touch: true,
        ..TickFill::default()
    });
    let result = run(&config(vec![touching], "100000"), &data, &mut strategy());
    assert_eq!(trades(&result), [trade(2, "10", "100")]);
}

#[test]
fn a_marketable_limit_takes_the_first_quote_it_meets() {
    let data = [quote(0, "99", "101"), quote(1, "100", "102")];
    let result = run(
        &plain(),
        &data,
        &mut Script::new().order(0, 0, Side::Buy, "10", limit("105")),
    );
    assert_eq!(trades(&result), [trade(1, "10", "102")]);
    assert_eq!(result.fills[0].liquidity, Liquidity::Taker);
}

#[test]
fn a_stop_triggers_on_a_trade_and_executes_from_the_next_event() {
    let data = [
        quote(0, "99", "101"),
        quote(1, "99", "101"),
        // A quote below the trigger does not set it off where there are trades.
        print(2, "100", "1"),
        quote(3, "94", "96"),
        print(4, "94", "1"),
        quote(5, "92", "93"),
    ];
    let stop = OrderKind::Stop { trigger: px("95") };
    let result = run(
        &plain(),
        &data,
        &mut Script::new()
            .buy(0, "10")
            .order(1, 0, Side::Sell, "10", stop),
    );
    assert_eq!(
        trades(&result),
        [trade(1, "10", "101"), trade(5, "-10", "92")]
    );
}

#[test]
fn an_order_meets_only_what_happens_after_it_arrives() {
    let mut config = plain();
    config.latency = LatencyModel {
        order: TimeDelta::milliseconds(1_500),
        ..LatencyModel::ZERO
    };
    let data = [
        quote(0, "99", "101"),
        quote(1, "99", "90"),
        quote(2, "99", "103"),
    ];
    let result = run(&config, &data, &mut Script::new().buy(0, "1"));
    assert_eq!(trades(&result), [trade(2, "1", "103")]);
}
