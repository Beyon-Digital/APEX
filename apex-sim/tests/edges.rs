//! Timing at the edges: funding inside a bar, reports that are late, orders still on their way
//! when the data ends, and a strategy that never lets the venue rest.

mod common;

use apex_model::OrderState;
use apex_sim::{Context, Event, LatencyModel, OrderKind, OrderUpdate, Side, SimError, Strategy};
use chrono::TimeDelta;
use common::*;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn funding_inside_a_bar_is_paid_at_the_last_price() {
    let data = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        // Halfway through the next bar, which opens at 110.
        Event::funding(0, t(150), px("0.01")),
        bar(0, 2, ["110", "130", "110", "130"]),
    ];
    let result = run(
        &config(vec![perpetual("1")], "10000"),
        &data,
        &mut Script::new().buy(0, "2"),
    );
    // The open is the last price known at that moment, not the close still to come.
    assert_eq!(result.funding, money("-2.2"));
}

#[test]
fn the_order_manager_hears_of_a_fill_only_after_the_report_travels() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.latency = LatencyModel {
        report: TimeDelta::seconds(90),
        ..LatencyModel::ZERO
    };
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let mut strategy = Script::new().buy(0, "10");
    for n in 1..4 {
        let log = log.clone();
        strategy = strategy.at(n, move |ctx| log.borrow_mut().push(ctx.position(0)));
    }
    let data: Vec<_> = (0..4).map(|i| flat(0, i, "100")).collect();
    let result = run(&config, &data, &mut strategy);
    // Filled at 60 s, heard of at 150 s.
    assert_eq!(trades(&result), [trade(60, "10", "100")]);
    assert_eq!(*seen.borrow(), [qty("0"), qty("10"), qty("10")]);
    assert_eq!(strategy.updates[0].0, t(150));
}

#[test]
fn a_cancel_that_loses_the_race_leaves_a_filled_order() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.latency = LatencyModel {
        report: TimeDelta::seconds(90),
        ..LatencyModel::ZERO
    };
    let id = Rc::new(RefCell::new(None));
    let (set, get) = (id.clone(), id.clone());
    let mut strategy = Script::new()
        .at(0, move |ctx| {
            *set.borrow_mut() = Some(
                ctx.submit(0, Side::Buy, qty("10"), OrderKind::Market)
                    .unwrap(),
            );
        })
        .at(1, move |ctx| {
            ctx.cancel(&get.borrow().clone().unwrap()).unwrap()
        });
    let data: Vec<_> = (0..4).map(|i| flat(0, i, "100")).collect();
    let result = run(&config, &data, &mut strategy);
    let id = id.borrow().clone().unwrap();
    assert_eq!(result.order_state(&id), Some(OrderState::Filled));
    assert!(matches!(
        &strategy.updates[..],
        [
            (_, OrderUpdate::Filled { .. }),
            (_, OrderUpdate::CancelRejected { .. })
        ]
    ));
}

#[test]
fn an_order_still_on_its_way_when_the_data_ends_is_left_working() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.latency = LatencyModel {
        order: TimeDelta::hours(1),
        ..LatencyModel::ZERO
    };
    let result = run(
        &config,
        &[flat(0, 0, "100")],
        &mut Script::new().buy(0, "1"),
    );
    assert_eq!(result.fills, []);
    assert_eq!(
        result.orders.values().copied().collect::<Vec<_>>(),
        [OrderState::Open]
    );
}

#[test]
fn a_cancel_that_arrives_inside_a_bar_cannot_undo_what_the_bar_did() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.latency = LatencyModel {
        order: TimeDelta::seconds(30),
        ..LatencyModel::ZERO
    };
    for (low, filled) in [("85", true), ("95", false)] {
        let id = Rc::new(RefCell::new(None));
        let (set, get) = (id.clone(), id.clone());
        let mut strategy = Script::new()
            .at(0, move |ctx| {
                let limit = OrderKind::Limit { price: px("90") };
                *set.borrow_mut() = Some(ctx.submit(0, Side::Buy, qty("1"), limit).unwrap());
            })
            // Sent at 120 s, it arrives halfway through the bar that opens then.
            .at(1, move |ctx| {
                ctx.cancel(&get.borrow().clone().unwrap()).unwrap()
            });
        let data = [
            flat(0, 0, "100"),
            flat(0, 1, "100"),
            bar(0, 2, ["100", "100", low, "100"]),
            flat(0, 3, "80"),
        ];
        let result = run(&config, &data, &mut strategy);
        let id = id.borrow().clone().unwrap();
        // Heard of when the bar is judged, not before.
        assert_eq!(strategy.updates.last().unwrap().0, t(180));
        if filled {
            assert_eq!(trades(&result), [trade(180, "1", "90")]);
            assert_eq!(result.order_state(&id), Some(OrderState::Filled));
        } else {
            assert_eq!(result.fills, []);
            assert_eq!(result.order_state(&id), Some(OrderState::Cancelled));
        }
    }
}

/// Sends again the moment it is refused.
struct Stubborn;

impl Stubborn {
    fn sell(ctx: &mut Context<'_>) {
        ctx.submit(0, Side::Sell, qty("1"), OrderKind::Market)
            .unwrap();
    }
}

impl Strategy for Stubborn {
    fn on_data(&mut self, ctx: &mut Context<'_>, _: &Event) {
        Self::sell(ctx);
    }

    fn on_order(&mut self, ctx: &mut Context<'_>, _: &OrderUpdate) {
        Self::sell(ctx);
    }
}

#[test]
fn a_strategy_that_never_lets_an_instant_end_is_stopped() {
    let result = apex_sim::simulate(
        &config(vec![stock("INFY")], "1000"),
        &[flat(0, 0, "100")],
        &mut Stubborn,
    );
    assert_eq!(result.unwrap_err(), SimError::Runaway(t(60)));
}
