//! The level 2 model: walking the book, and waiting a turn in it.

mod common;

use apex_md::{MdEvent, Side as Depth};
use apex_refdata::InstrumentId;
use apex_sim::{Context, Event, FillModel, Liquidity, OrderKind, Side};
use common::*;

const ID: InstrumentId = InstrumentId(0);

fn at(second: i64, event: MdEvent) -> Event {
    let ns = t(second).timestamp_nanos_opt().unwrap() as u64;
    Event::book(0, event.with_exchange_ts(ns))
}

/// A snapshot as of `seq` with bids and asks given as (price, size).
fn snapshot(second: i64, seq: u64, bids: &[(&str, &str)], asks: &[(&str, &str)]) -> Vec<Event> {
    let mut events = vec![at(second, MdEvent::snapshot_begin(ID, seq))];
    for (side, levels) in [(Depth::Bid, bids), (Depth::Ask, asks)] {
        for (price, size) in levels {
            let level = MdEvent::snapshot_level(ID, seq, side, px(price), qty(size));
            events.push(at(second, level));
        }
    }
    let count = (bids.len() + asks.len()) as u32;
    events.push(at(second, MdEvent::snapshot_end(ID, seq, count)));
    events
}

fn delta(second: i64, seq: u64, side: Depth, price: &str, size: &str) -> Event {
    at(second, MdEvent::delta(ID, seq, side, px(price), qty(size)))
}

/// A print; the side is the aggressor's, `Ask` for a seller.
fn print(second: i64, aggressor: Depth, price: &str, size: &str) -> Event {
    at(
        second,
        MdEvent::trade(ID, 0, aggressor, px(price), qty(size)),
    )
}

fn deep() -> apex_sim::SimConfig {
    let mut spec = stock("INFY");
    spec.fill = FillModel::QueuePosition;
    config(vec![spec], "1000000")
}

fn book() -> Vec<Event> {
    snapshot(
        0,
        1,
        &[("100", "10"), ("99", "20")],
        &[("101", "5"), ("102", "10")],
    )
}

fn limit(price: &str) -> OrderKind {
    OrderKind::Limit { price: px(price) }
}

/// Buy `quantity` at `price` as soon as the book is seen.
fn bid(quantity: &str, price: &str) -> Script {
    Script::new().order(0, 0, Side::Buy, quantity, limit(price))
}

#[test]
fn a_market_order_walks_the_book_and_takes_nothing_twice() {
    let mut data = book();
    // The best offer is renewed.
    data.push(delta(1, 2, Depth::Ask, "101", "5"));
    let seen = data.len() - 1;
    let mut strategy = Script::new().buy(0, "8").buy(0, "5").buy(seen, "2");
    let result = run(&deep(), &data, &mut strategy);
    assert_eq!(
        trades(&result),
        [
            trade(0, "5", "101"),
            trade(0, "3", "102"),
            trade(0, "5", "102"),
            trade(1, "2", "101")
        ]
    );
    assert!(result.fills.iter().all(|f| f.liquidity == Liquidity::Taker));
}

#[test]
fn what_the_book_cannot_give_waits_for_more() {
    let mut data = book();
    data.push(delta(1, 2, Depth::Ask, "103", "50"));
    let result = run(&deep(), &data, &mut Script::new().buy(0, "20"));
    assert_eq!(
        trades(&result),
        [
            trade(0, "5", "101"),
            trade(0, "10", "102"),
            trade(1, "5", "103")
        ]
    );
}

#[test]
fn a_resting_order_waits_behind_what_was_shown_at_its_price() {
    let mut data = book();
    data.extend([
        print(1, Depth::Ask, "100", "4"),
        delta(1, 2, Depth::Bid, "100", "6"),
        // A buyer's print at the price is not against bids, nor is one of unknown side.
        print(2, Depth::Bid, "100", "50"),
        print(2, Depth::Unknown, "100", "50"),
        // The rest of the queue, exactly.
        print(3, Depth::Ask, "100", "6"),
        print(4, Depth::Ask, "100", "3"),
        print(5, Depth::Ask, "100", "9"),
    ]);
    let result = run(&deep(), &data, &mut bid("5", "100"));
    assert_eq!(
        trades(&result),
        [trade(4, "3", "100"), trade(5, "2", "100")]
    );
    assert!(result.fills.iter().all(|f| f.liquidity == Liquidity::Maker));
}

#[test]
fn cancellations_are_taken_to_be_behind() {
    let mut data = book();
    data.extend([
        // More joins behind, then some leaves: the ten ahead are still taken to be there, but
        // for what no longer fits in the level.
        delta(1, 2, Depth::Bid, "100", "30"),
        delta(1, 3, Depth::Bid, "100", "12"),
        print(2, Depth::Ask, "100", "10"),
        delta(3, 4, Depth::Bid, "100", "7"),
        print(4, Depth::Ask, "100", "1"),
    ]);
    let result = run(&deep(), &data, &mut bid("5", "100"));
    assert_eq!(trades(&result), [trade(4, "1", "100")]);

    // A level that shrinks below what was ahead brings the turn nearer.
    let mut data = book();
    data.extend([
        delta(1, 2, Depth::Bid, "100", "2"),
        print(2, Depth::Ask, "100", "3"),
    ]);
    let result = run(&deep(), &data, &mut bid("5", "100"));
    assert_eq!(trades(&result), [trade(2, "1", "100")]);
}

#[test]
fn a_trade_or_an_offer_through_the_price_fills() {
    let mut data = book();
    data.push(print(1, Depth::Unknown, "99.5", "2"));
    data.push(delta(2, 2, Depth::Bid, "100", "0"));
    data.push(delta(3, 3, Depth::Ask, "99.5", "1"));
    let result = run(&deep(), &data, &mut bid("5", "100"));
    // Two from the print, then no more than is offered through the price.
    assert_eq!(
        trades(&result),
        [trade(1, "2", "100"), trade(3, "1", "100")]
    );
}

#[test]
fn our_own_orders_queue_one_behind_the_other() {
    let mut data = book();
    data.push(print(1, Depth::Ask, "100", "18"));
    let strategy = &mut bid("5", "100").order(0, 0, Side::Buy, "5", limit("100"));
    let result = run(&deep(), &data, strategy);
    assert_eq!(
        trades(&result),
        [trade(1, "5", "100"), trade(1, "3", "100")]
    );
}

#[test]
fn a_marketable_limit_takes_up_to_its_price_and_rests_the_remainder() {
    let mut data = book();
    data.push(print(1, Depth::Ask, "101", "1"));
    let result = run(&deep(), &data, &mut bid("8", "101"));
    assert_eq!(
        trades(&result),
        [trade(0, "5", "101"), trade(1, "1", "101")]
    );
    assert_eq!(result.fills[0].liquidity, Liquidity::Taker);
    assert_eq!(result.fills[1].liquidity, Liquidity::Maker);
}

#[test]
fn nothing_executes_against_a_book_with_a_gap() {
    let mut data = book();
    // Sequence 2 is missing.
    data.push(delta(1, 3, Depth::Ask, "101", "7"));
    let seen = data.len() - 1;
    data.push(print(2, Depth::Ask, "100", "1"));
    data.extend(snapshot(5, 9, &[("100", "4")], &[("104", "10")]));
    let result = run(&deep(), &data, &mut Script::new().buy(seen, "3"));
    assert_eq!(trades(&result), [trade(5, "3", "104")]);

    // A resting order's place is capped by what the new snapshot shows.
    let mut data = book();
    data.push(delta(1, 3, Depth::Bid, "100", "10"));
    data.extend(snapshot(2, 9, &[("100", "4")], &[("101", "5")]));
    data.push(print(3, Depth::Ask, "100", "5"));
    let result = run(&deep(), &data, &mut bid("5", "100"));
    assert_eq!(trades(&result), [trade(3, "1", "100")]);
}

#[test]
fn a_stop_goes_to_the_book_after_the_print_that_set_it_off() {
    let mut data = book();
    data.push(print(1, Depth::Ask, "99", "1"));
    data.push(delta(2, 2, Depth::Bid, "100", "1"));
    let strategy = &mut Script::new().buy(0, "3").order(
        1,
        0,
        Side::Sell,
        "3",
        OrderKind::Stop { trigger: px("99") },
    );
    let result = run(&deep(), &data, strategy);
    assert_eq!(
        trades(&result),
        [
            trade(0, "3", "101"),
            trade(2, "-1", "100"),
            trade(2, "-2", "99")
        ]
    );
}

#[test]
fn the_strategy_sees_the_book_as_delivered() {
    let mut data = book();
    data.push(delta(1, 2, Depth::Bid, "100.5", "3"));
    let last = data.len() - 1;
    let mut count = 0;
    let mut strategy = move |ctx: &mut Context<'_>, _: &Event| {
        let best = ctx.book(0).and_then(|book| book.best_bid()).unwrap();
        let expected = if count == last { "100.5" } else { "100" };
        assert_eq!(best.price, px(expected));
        count += 1;
    };
    run(&deep(), &data, &mut strategy);
}
