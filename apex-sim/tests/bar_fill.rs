//! The next-bar fill model and the order life around it.

mod common;

use apex_model::OrderState;
use apex_sim::{
    simulate, FillModel, LatencyModel, Liquidity, NextBar, OrderKind, OrderUpdate, Refusal,
    RiskLimits, Side, SimError, Slippage, SubmitError,
};
use chrono::TimeDelta;
use common::*;
use std::cell::RefCell;
use std::rc::Rc;

/// Three bars with a gap between each close and the next open.
fn gapping() -> Vec<apex_sim::Event> {
    vec![
        bar(0, 0, ["100", "105", "99", "104"]),
        bar(0, 1, ["110", "112", "108", "111"]),
        bar(0, 2, ["115", "120", "113", "118"]),
    ]
}

#[test]
fn an_order_decided_on_a_close_fills_at_the_next_open() {
    let config = config(vec![stock("INFY")], "100000");
    let mut strategy = Script::new().buy(0, "10");
    let result = run(&config, &gapping(), &mut strategy);
    // Not 104, the close that was decided on.
    assert_eq!(trades(&result), [trade(60, "10", "110")]);
    assert_eq!(result.fills[0].liquidity, Liquidity::Taker);
    // 100 000 - 1 100 + 10 x 118.
    assert_eq!(result.final_equity, money("100080"));
    assert_eq!(result.cash, money("98900"));
    assert_eq!(result.positions, [qty("10")]);
    // Told at the time of the fill, after the open.
    assert_eq!(strategy.updates.len(), 1);
    assert_eq!(strategy.updates[0].0, t(60));
}

#[test]
fn an_order_on_the_last_bar_never_fills() {
    let config = config(vec![stock("INFY")], "100000");
    let result = run(&config, &gapping(), &mut Script::new().buy(2, "10"));
    assert_eq!(result.fills, []);
    assert_eq!(result.final_equity, money("100000"));
}

#[test]
fn slippage_is_adverse_and_lands_on_the_tick() {
    let mut spec = stock("INFY");
    spec.tick_size = Some(px("0.05"));
    spec.fill = FillModel::NextBar(NextBar {
        slippage: Slippage::Rate(px("0.001")),
        ..NextBar::default()
    });
    let config = config(vec![spec], "100000");
    let data = [flat(0, 0, "100"), flat(0, 1, "110"), flat(0, 2, "110")];
    let result = run(
        &config,
        &data,
        &mut Script::new().buy(0, "10").sell(1, "10"),
    );
    // 110.11 up to 110.15; 109.89 down to 109.85.
    assert_eq!(
        trades(&result),
        [trade(60, "10", "110.15"), trade(120, "-10", "109.85")]
    );
}

#[test]
fn a_resting_limit_needs_the_price_to_trade_through_it() {
    let data = [
        flat(0, 0, "110"),
        bar(0, 1, ["108", "109", "105", "106"]),
        bar(0, 2, ["107", "108", "104", "105"]),
    ];
    let limit = || OrderKind::Limit { price: px("105") };
    let strict = config(vec![stock("INFY")], "100000");
    let result = run(
        &strict,
        &data,
        &mut Script::new().order(0, 0, Side::Buy, "10", limit()),
    );
    // Touched on bar 1, traded through on bar 2: filled at the limit, as a maker, at its close.
    assert_eq!(trades(&result), [trade(180, "10", "105")]);
    assert_eq!(result.fills[0].liquidity, Liquidity::Maker);

    let mut spec = stock("INFY");
    spec.fill = FillModel::NextBar(NextBar {
        fill_on_touch: true,
        ..NextBar::default()
    });
    let result = run(
        &config(vec![spec], "100000"),
        &data,
        &mut Script::new().order(0, 0, Side::Buy, "10", limit()),
    );
    assert_eq!(trades(&result), [trade(120, "10", "105")]);
}

#[test]
fn a_limit_the_open_has_passed_fills_at_the_open() {
    let data = [flat(0, 0, "110"), bar(0, 1, ["100", "101", "99", "100"])];
    let config = config(vec![stock("INFY")], "100000");
    let limit = OrderKind::Limit { price: px("105") };
    let result = run(
        &config,
        &data,
        &mut Script::new().order(0, 0, Side::Buy, "10", limit),
    );
    assert_eq!(trades(&result), [trade(60, "10", "100")]);
}

#[test]
fn stops_fill_at_the_trigger_or_the_gap_beyond_it() {
    let config = config(vec![stock("INFY")], "100000");
    let stop = || OrderKind::Stop { trigger: px("95") };
    let entry = || {
        Script::new()
            .buy(0, "10")
            .order(1, 0, Side::Sell, "10", stop())
    };

    let reached = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        bar(0, 2, ["98", "99", "94", "96"]),
    ];
    let result = run(&config, &reached, &mut entry());
    assert_eq!(
        trades(&result),
        [trade(60, "10", "100"), trade(180, "-10", "95")]
    );

    let gapped = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        bar(0, 2, ["90", "92", "89", "91"]),
    ];
    let result = run(&config, &gapped, &mut entry());
    assert_eq!(
        trades(&result),
        [trade(60, "10", "100"), trade(120, "-10", "90")]
    );
}

#[test]
fn a_stop_limit_triggered_inside_a_bar_rests_from_the_next() {
    let data = [
        flat(0, 0, "100"),
        // Reaches the trigger and falls through the limit: the order of the two is not known.
        bar(0, 1, ["100", "106", "98", "101"]),
        bar(0, 2, ["103", "104", "101", "102"]),
    ];
    let kind = OrderKind::StopLimit {
        trigger: px("105"),
        price: px("102"),
    };
    let result = run(
        &config(vec![stock("INFY")], "100000"),
        &data,
        &mut Script::new().order(0, 0, Side::Buy, "10", kind),
    );
    assert_eq!(trades(&result), [trade(180, "10", "102")]);
}

#[test]
fn no_more_than_a_share_of_the_volume_fills() {
    let mut spec = stock("INFY");
    spec.fill = FillModel::NextBar(NextBar {
        max_volume_share: Some(px("0.1")),
        ..NextBar::default()
    });
    let data: Vec<_> = (0..4)
        .map(|i| bar_at(0, t(60 * i), t(60 * (i + 1)), ["100"; 4], "50"))
        .collect();
    let result = run(
        &config(vec![spec], "100000"),
        &data,
        &mut Script::new().buy(0, "12"),
    );
    assert_eq!(
        trades(&result),
        [
            trade(60, "5", "100"),
            trade(120, "5", "100"),
            trade(180, "2", "100")
        ]
    );
}

#[test]
fn order_latency_misses_a_contiguous_open_but_not_one_after_a_gap() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.latency = LatencyModel {
        order: TimeDelta::seconds(1),
        ..LatencyModel::ZERO
    };
    let contiguous = [flat(0, 0, "100"), flat(0, 1, "101"), flat(0, 2, "102")];
    let result = run(&config, &contiguous, &mut Script::new().buy(0, "1"));
    assert_eq!(trades(&result), [trade(120, "1", "102")]);

    let gapped = [flat(0, 0, "100"), flat(0, 5, "101")];
    let result = run(&config, &gapped, &mut Script::new().buy(0, "1"));
    assert_eq!(trades(&result), [trade(300, "1", "101")]);
}

#[test]
fn an_order_in_answer_to_an_open_gets_no_open_price() {
    let data = [
        flat(0, 0, "100"),
        bar(0, 1, ["100", "112", "99", "111"]),
        flat(0, 2, "111"),
    ];
    let mut done = false;
    let mut strategy = Script::new().buy(0, "10").on_update(move |ctx, update| {
        if matches!(
            update,
            OrderUpdate::Filled {
                side: Side::Buy,
                ..
            }
        ) && !done
        {
            done = true;
            // A marketable sell: the open it answers is gone, so it gets its limit and no more.
            let limit = OrderKind::Limit { price: px("90") };
            ctx.submit(0, Side::Sell, qty("5"), limit).unwrap();
            // A market order waits for the next open.
            ctx.submit(0, Side::Sell, qty("5"), OrderKind::Market)
                .unwrap();
        }
    });
    let result = run(&config(vec![stock("INFY")], "100000"), &data, &mut strategy);
    assert_eq!(
        trades(&result),
        [
            trade(60, "10", "100"),
            trade(120, "-5", "90"),
            trade(120, "-5", "111")
        ]
    );
}

#[test]
fn a_cancelled_order_does_not_fill() {
    let data = [flat(0, 0, "100"), flat(0, 1, "100"), flat(0, 2, "80")];
    let id = Rc::new(RefCell::new(None));
    let (set, get) = (id.clone(), id.clone());
    let mut strategy = Script::new()
        .at(0, move |ctx| {
            let limit = OrderKind::Limit { price: px("90") };
            *set.borrow_mut() = Some(ctx.submit(0, Side::Buy, qty("10"), limit).unwrap());
            assert_eq!(ctx.working(0).len(), 1);
        })
        .at(1, move |ctx| {
            let id = get.borrow().clone().unwrap();
            ctx.cancel(&id).unwrap();
        })
        .at(2, move |ctx| assert!(ctx.working(0).is_empty()));
    let result = run(&config(vec![stock("INFY")], "100000"), &data, &mut strategy);
    assert_eq!(result.fills, []);
    let id = id.borrow().clone().unwrap();
    assert_eq!(
        strategy.updates,
        [(
            t(120),
            OrderUpdate::Cancelled {
                client_order_id: id.clone()
            }
        )]
    );
    assert_eq!(result.order_state(&id), Some(OrderState::Cancelled));
}

#[test]
fn the_venue_refuses_what_a_venue_would() {
    let mut spec = stock("INFY");
    spec.tick_size = Some(px("0.05"));
    spec.lot_size = Some(qty("25"));
    let data = [flat(0, 0, "100"), flat(0, 1, "100")];
    let outcomes = Rc::new(RefCell::new(Vec::new()));
    let seen = outcomes.clone();
    let mut strategy = Script::new().at(0, move |ctx| {
        let mut out = seen.borrow_mut();
        out.push(ctx.submit(0, Side::Buy, qty("10"), OrderKind::Market));
        let off_tick = OrderKind::Limit {
            price: px("100.02"),
        };
        out.push(ctx.submit(0, Side::Buy, qty("25"), off_tick));
        out.push(ctx.submit(0, Side::Sell, qty("25"), OrderKind::Market));
    });
    let result = run(&config(vec![spec], "100000"), &data, &mut strategy);
    let outcomes = outcomes.borrow();
    assert!(matches!(&outcomes[0], Err(SubmitError::Venue(why)) if why.contains("lot")));
    assert!(matches!(&outcomes[1], Err(SubmitError::Venue(why)) if why.contains("tick")));
    // Shorting is decided when the order arrives.
    let short = outcomes[2].clone().unwrap();
    assert!(matches!(
        &strategy.updates[..],
        [(_, OrderUpdate::Rejected { client_order_id, reason })]
            if *client_order_id == short && reason.contains("short")
    ));
    assert_eq!(result.fills, []);
    assert_eq!(result.refusals.len(), 3);
}

#[test]
fn the_live_risk_gate_decides_first() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.limits = RiskLimits {
        max_position_quantity: Some(qty("5")),
        ..RiskLimits::unlimited()
    };
    let refused = Rc::new(RefCell::new(None));
    let seen = refused.clone();
    let mut strategy = Script::new().at(0, move |ctx| {
        *seen.borrow_mut() = Some(ctx.submit(0, Side::Buy, qty("6"), OrderKind::Market));
    });
    let result = run(
        &config,
        &[flat(0, 0, "100"), flat(0, 1, "100")],
        &mut strategy,
    );
    assert!(matches!(
        refused.borrow().clone().unwrap(),
        Err(SubmitError::Refused(Refusal::PositionQuantity { .. }))
    ));
    assert_eq!(result.fills, []);
    assert!(result
        .journal
        .iter()
        .any(|record| record.kind == "oms.risk_rejected"));
}

#[test]
fn data_that_cannot_be_right_is_refused() {
    let config = config(vec![stock("INFY")], "100000");
    let bad = |data: &[apex_sim::Event]| {
        matches!(
            simulate(&config, data, &mut Script::new()),
            Err(SimError::Data { .. })
        )
    };
    // Overlapping bars, a high below the close, an unknown instrument.
    assert!(bad(&[flat(0, 1, "100"), flat(0, 0, "100")]));
    assert!(bad(&[bar(0, 0, ["100", "101", "99", "102"])]));
    assert!(bad(&[flat(1, 0, "100")]));
    // A quote where bars are expected.
    assert!(bad(&[apex_sim::Event::trade(
        0,
        t(0),
        px("100"),
        qty("1"),
        None
    )]));
}
