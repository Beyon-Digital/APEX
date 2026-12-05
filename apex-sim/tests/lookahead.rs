//! Proofs that a strategy cannot see, or trade on, anything that has not happened yet.

mod common;

use apex_sim::{
    simulate, Context, Data, Event, LatencyModel, OrderKind, Side, SimConfig, SimResult,
    SubmitError, Time,
};
use chrono::TimeDelta;
use common::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A made-up price path: a small generator of our own, so the data never changes under us.
fn walk(instrument: usize, bars: i64, seed: u64) -> Vec<Event> {
    let mut state = seed;
    let mut next = move |range: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % range
    };
    let mut price = 1_000u64;
    (0..bars)
        .map(|i| {
            let open = price + next(7) - 3;
            let close = open + next(21) - 10;
            let high = open.max(close) + next(5);
            let low = open.min(close) - next(5);
            price = close;
            let text = [open, high, low, close].map(|v| v.to_string());
            bar(instrument, i, [&text[0], &text[1], &text[2], &text[3]])
        })
        .collect()
}

fn two_instruments(bars: i64) -> Vec<Event> {
    let mut data = walk(0, bars, 7);
    data.extend(walk(1, bars, 11));
    data
}

fn config2() -> SimConfig {
    let mut second = future("NIFTY", "1", "0.1", "0.05");
    second.tick_size = Some(px("1"));
    config(vec![stock("INFY"), second], "1000000")
}

/// Trades often, in every way: follows the last move with market orders, rests limits and stops,
/// cancels old ones, and goes short in the future.
fn busy(ctx: &mut Context<'_>, event: &Event) {
    let i = event.instrument;
    let bars = ctx.bars(i);
    let n = bars.len();
    if n < 2 {
        return;
    }
    let up = bars[n - 1].close > bars[n - 2].close;
    let close = bars[n - 1].close;
    for order in ctx.working(i) {
        if n.is_multiple_of(3) {
            let _ = ctx.cancel(&order.client_order_id);
        }
    }
    let held = ctx.position(i);
    let (side, offset) = if up {
        (Side::Buy, px("-4"))
    } else {
        (Side::Sell, px("4"))
    };
    if i == 0 && side == Side::Sell && held < qty("5") {
        return;
    }
    let kind = match n % 4 {
        0 => OrderKind::Limit {
            price: close.checked_add(offset).unwrap(),
        },
        1 => OrderKind::Stop {
            trigger: close.checked_sub(offset).unwrap(),
        },
        _ => OrderKind::Market,
    };
    let _ = ctx.submit(i, side, qty("5"), kind);
}

fn decisions(result: &SimResult) -> Vec<(i64, String, serde_json::Value)> {
    result
        .journal
        .iter()
        // The first and last records describe the whole run.
        .filter(|record| !record.kind.starts_with("sim."))
        .map(|record| (record.ts_us, record.kind.clone(), record.payload.clone()))
        .collect()
}

/// Everything the shorter run did, the longer one did first, in the same order.
fn assert_prefix(short: &SimResult, long: &SimResult, cut: Time) {
    let (a, b) = (decisions(short), decisions(long));
    assert!(a.len() < b.len(), "the longer run must go on");
    assert_eq!(a[..], b[..a.len()]);
    assert!(b[a.len()..]
        .iter()
        .all(|(ts, ..)| *ts >= cut.timestamp_micros()));
    assert_eq!(short.fills[..], long.fills[..short.fills.len()]);
    assert!(long.fills[short.fills.len()..]
        .iter()
        .all(|fill| fill.time >= cut));
    let before = |result: &SimResult| -> Vec<_> {
        result
            .equity
            .iter()
            .filter(|point| point.time <= cut)
            .cloned()
            .collect()
    };
    assert_eq!(before(short), before(long));
}

#[test]
fn cutting_the_data_off_changes_nothing_before_the_cut() {
    let data = two_instruments(120);
    let long = run(&config2(), &data, &mut busy);
    assert!(long.fills.len() > 40, "{} fills", long.fills.len());
    for cut in [5, 33, 60, 97] {
        let end = t(60 * cut);
        let short: Vec<_> = data.iter().filter(|e| e.time <= end).cloned().collect();
        let result = run(&config2(), &short, &mut busy);
        assert_prefix(&result, &long, end);
    }
}

#[test]
fn changing_the_future_changes_nothing_before_it() {
    let data = two_instruments(120);
    let cut = t(60 * 50);
    let mut other = data.clone();
    for event in &mut other {
        if event.time > cut {
            if let Data::Bar(bar) = &mut event.data {
                let shift = |p: apex_model::Px| p.checked_add(px("500")).unwrap();
                bar.open = shift(bar.open);
                bar.high = shift(bar.high);
                bar.low = shift(bar.low);
                bar.close = shift(bar.close);
            }
        }
    }
    let (a, b) = (
        run(&config2(), &data, &mut busy),
        run(&config2(), &other, &mut busy),
    );
    let until = |result: &SimResult| -> Vec<_> {
        decisions(result)
            .into_iter()
            .filter(|(ts, ..)| *ts < cut.timestamp_micros())
            .collect()
    };
    assert!(!until(&a).is_empty());
    assert_eq!(until(&a), until(&b));
    let fills = |result: &SimResult| -> Vec<_> {
        result
            .fills
            .iter()
            .filter(|fill| fill.time < cut)
            .cloned()
            .collect()
    };
    assert_eq!(fills(&a), fills(&b));
    assert_ne!(a.final_equity, b.final_equity);
}

#[test]
fn nothing_visible_is_later_than_now() {
    for delay in [0, 7, 90] {
        let mut config = config2();
        config.latency = LatencyModel {
            data: TimeDelta::seconds(delay),
            ..LatencyModel::ZERO
        };
        let calls = Rc::new(RefCell::new(0));
        let count = calls.clone();
        let mut strategy = move |ctx: &mut Context<'_>, event: &Event| {
            *count.borrow_mut() += 1;
            assert_eq!(ctx.now(), event.time + TimeDelta::seconds(delay));
            let bars = ctx.bars(event.instrument);
            for instrument in 0..2 {
                for bar in ctx.bars(instrument) {
                    assert!(bar.close_time + TimeDelta::seconds(delay) <= ctx.now());
                }
            }
            // The newest bar is the one being delivered, and instruments that close together
            // are there together.
            let Data::Bar(newest) = &event.data else {
                unreachable!("only bars are fed")
            };
            assert_eq!(bars.last(), Some(newest));
            assert_eq!(ctx.bars(0).len(), ctx.bars(1).len());
            assert_eq!(ctx.last_price(event.instrument), Some(newest.close));
        };
        run(&config, &two_instruments(30), &mut strategy);
        assert_eq!(*calls.borrow(), 60);
    }
}

#[test]
fn every_fill_comes_after_the_decision_from_a_price_not_yet_seen() {
    let result = run(&config2(), &two_instruments(120), &mut busy);
    let data = two_instruments(120);
    let mut market = 0;
    for fill in &result.fills {
        let id = fill.client_order_id.as_ref().unwrap();
        let submitted = result
            .journal
            .iter()
            .find(|r| {
                r.kind == "oms.submitted" && r.payload["order"]["client_order_id"] == id.as_str()
            })
            .unwrap();
        assert!(fill.time.timestamp_micros() >= submitted.ts_us);
        if submitted.payload["order"]["kind"]["type"] == "market" {
            market += 1;
            // The open of the first bar that starts when the order was sent.
            let open = data
                .iter()
                .filter(|e| e.instrument == fill.instrument)
                .find_map(|e| match &e.data {
                    Data::Bar(b) if b.open_time.timestamp_micros() >= submitted.ts_us => Some(b),
                    _ => None,
                })
                .unwrap();
            assert_eq!((fill.time, fill.price), (open.open_time, open.open));
        }
    }
    assert!(market > 10);
}

#[test]
fn nothing_can_be_traded_during_warm_up() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.trade_from = Some(t(180));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let mut strategy = move |ctx: &mut Context<'_>, _: &Event| {
        let sent = ctx.submit(0, Side::Buy, qty("1"), OrderKind::Market);
        log.borrow_mut().push((ctx.can_trade(), sent.map(|_| ())));
    };
    let data: Vec<_> = (0..5).map(|i| flat(0, i, "100")).collect();
    let result = simulate(&config, &data, &mut strategy).unwrap();
    assert_eq!(
        seen.borrow()[..3],
        [
            (false, Err(SubmitError::Warmup)),
            (false, Err(SubmitError::Warmup)),
            (true, Ok(()))
        ]
    );
    // Equity is observed only after trading may start.
    assert_eq!(result.equity.first().unwrap().time, t(240));
    assert_eq!(result.fills.first().unwrap().time, t(180));
}
