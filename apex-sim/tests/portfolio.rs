//! P&L, fees, margin, funding, drawdown and annualisation, each worked out by hand.

mod common;

use apex_sim::{
    simulate, BarInterval, Event, OrderKind, OrderUpdate, Refusal, RiskLimits, Side, SimError,
    SubmitError, TradingCalendar,
};
use chrono::{NaiveTime, TimeDelta, TimeZone, Utc, Weekday};
use common::*;
use std::cell::RefCell;
use std::rc::Rc;

fn near(value: f64, expected: f64) -> bool {
    (value - expected).abs() < 1e-9 * expected.abs().max(1.0)
}

#[test]
fn a_short_pays_its_fees_and_keeps_the_fall() {
    let mut spec = stock("INFY");
    spec.shortable = true;
    spec.fees = "zerodha-nse-equity-intraday".into();
    let data = [
        flat(0, 0, "200"),
        flat(0, 1, "200"),
        flat(0, 2, "180"),
        flat(0, 3, "180"),
    ];
    let result = run(
        &config(vec![spec], "100000"),
        &data,
        &mut Script::new().sell(0, "10").buy(2, "10"),
    );
    assert_eq!(
        trades(&result),
        [trade(60, "-10", "200"), trade(180, "10", "180")]
    );
    assert_eq!(result.fills[0].fee, money("1.280452"));
    assert_eq!(result.fills[1].fee, money("0.7564068"));
    assert_eq!(result.fees, money("2.0368588"));
    assert_eq!(result.realized_pnl, money("197.9631412"));
    assert_eq!(result.final_equity, money("100197.9631412"));
    assert_eq!(result.positions, [qty("0")]);
    assert!(
        result.warnings.iter().any(|w| w.contains("unverified")),
        "{:?}",
        result.warnings
    );
}

#[test]
fn a_contract_multiplier_scales_orders_and_pnl() {
    let data = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        flat(0, 2, "110"),
        flat(0, 3, "110"),
    ];
    let result = run(
        &config(vec![future("NIFTY", "50", "0.1", "0.05")], "100000"),
        &data,
        &mut Script::new().buy(0, "2").sell(2, "2"),
    );
    // 2 contracts of 50 units each, up 10.
    assert_eq!(result.final_equity, money("101000"));
    assert_eq!(result.realized_pnl, money("1000"));
    assert_eq!(result.fills[0].quantity, qty("2"));
    let submitted = result
        .journal
        .iter()
        .find(|r| r.kind == "oms.submitted")
        .unwrap();
    // The order manager counts units, so its money is right.
    assert_eq!(submitted.payload["order"]["quantity"], "100");
}

#[test]
fn equity_marks_every_instrument_at_its_own_price() {
    let data = [
        flat(0, 0, "100"),
        flat(1, 0, "50"),
        flat(0, 1, "100"),
        flat(1, 1, "50"),
        flat(0, 2, "120"),
        flat(1, 2, "50"),
        flat(0, 3, "120"),
        flat(1, 3, "40"),
    ];
    let mut strategy = Script::new()
        .buy(0, "10")
        .order(0, 1, Side::Sell, "5", OrderKind::Market);
    let config = config(
        vec![stock("INFY"), future("NIFTY", "10", "0.1", "0.05")],
        "10000",
    );
    let result = run(&config, &data, &mut strategy);
    let equity: Vec<_> = result.equity.iter().map(|p| p.equity).collect();
    assert_eq!(
        equity,
        [
            money("10000"),
            money("10000"),
            money("10200"),
            money("10700")
        ]
    );
    assert_eq!(result.positions, [qty("10"), qty("-5")]);
}

fn daily(day: u32, open: &str, close: &str) -> Event {
    // 09:15 to 15:30 in India, Monday 7 December 2026 onwards.
    let start = Utc.with_ymd_and_hms(2026, 12, 7 + day, 3, 45, 0).unwrap();
    let (high, low) = if px(open) > px(close) {
        (open, close)
    } else {
        (close, open)
    };
    bar_at(
        0,
        start,
        start + TimeDelta::minutes(375),
        [open, high, low, close],
        "1000",
    )
}

fn nse() -> TradingCalendar {
    let at = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
    let week = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
    ];
    TradingCalendar::new(19_800, &[(at(9, 15), at(15, 30))], &week, 252).unwrap()
}

#[test]
fn drawdown_sharpe_and_returns_match_the_hand_figures() {
    let data = [
        daily(0, "100", "100"),
        daily(1, "100", "110"),
        daily(2, "110", "99"),
        daily(3, "99", "108.9"),
    ];
    let mut config = config(vec![stock("INFY")], "1000");
    config.calendar = nse();
    let result = run(&config, &data, &mut Script::new().buy(0, "10"));
    let equity: Vec<_> = result.equity.iter().map(|p| p.equity).collect();
    assert_eq!(
        equity,
        [money("1000"), money("1100"), money("990"), money("1089")]
    );
    let drawdown: Vec<_> = result.equity.iter().map(|p| p.drawdown).collect();
    assert_eq!(
        drawdown,
        [money("0"), money("0"), money("110"), money("11")]
    );
    assert_eq!(result.max_drawdown, money("110"));

    let m = &result.metrics;
    // Returns 0, +10%, -10%, +10%: mean 0.025, sample deviation sqrt(0.0275 / 3).
    let deviation = (0.0275f64 / 3.0).sqrt();
    assert_eq!((m.periods, m.periods_per_year), (4, 252.0));
    assert!(near(m.total_return, 0.089));
    assert!(near(m.max_drawdown, 0.1));
    assert!(near(m.sharpe.unwrap(), 0.025 / deviation * 252f64.sqrt()));
    assert!(near(
        m.annualised_volatility.unwrap(),
        deviation * 252f64.sqrt()
    ));
    // Downside deviation sqrt(0.01 / 4) = 0.05.
    assert!(near(m.sortino.unwrap(), 0.5 * 252f64.sqrt()));
    assert!(near(
        m.annualised_return.unwrap(),
        1.089f64.powf(63.0) - 1.0
    ));
}

#[test]
fn the_same_returns_annualise_by_the_bar_actually_used() {
    let start = Utc.with_ymd_and_hms(2026, 12, 7, 3, 45, 0).unwrap();
    let five = |i: i64, open: &str, close: &str| {
        let from = start + TimeDelta::minutes(5 * i);
        let (high, low) = if px(open) > px(close) {
            (open, close)
        } else {
            (close, open)
        };
        bar_at(
            0,
            from,
            from + TimeDelta::minutes(5),
            [open, high, low, close],
            "9",
        )
    };
    let data = [
        five(0, "100", "100"),
        five(1, "100", "110"),
        five(2, "110", "99"),
        five(3, "99", "108.9"),
    ];
    let mut config = config(vec![stock("INFY")], "1000");
    config.calendar = nse();
    config.interval = BarInterval::Intraday(TimeDelta::minutes(5));
    let result = run(&config, &data, &mut Script::new().buy(0, "10"));
    let deviation = (0.0275f64 / 3.0).sqrt();
    assert_eq!(result.metrics.periods_per_year, 75.0 * 252.0);
    assert!(near(
        result.metrics.sharpe.unwrap(),
        0.025 / deviation * (75.0f64 * 252.0).sqrt()
    ));

    // A shorter interval than the bars would invent periods.
    config.interval = BarInterval::Intraday(TimeDelta::minutes(1));
    assert!(matches!(
        simulate(&config, &data, &mut Script::new()),
        Err(SimError::Data { .. })
    ));
}

#[test]
fn data_on_days_the_calendar_does_not_trade_is_pointed_out() {
    let mut config = config(vec![stock("INFY")], "1000");
    config.calendar = nse();
    // The 12th is a Saturday.
    let result = run(
        &config,
        &[daily(4, "100", "100"), daily(5, "100", "100")],
        &mut Script::new(),
    );
    assert!(
        result.warnings.iter().any(|w| w.contains("calendar")),
        "{:?}",
        result.warnings
    );
    let weekdays = run(&config, &[daily(0, "100", "100")], &mut Script::new());
    assert_eq!(weekdays.warnings, Vec::<String>::new());
}

#[test]
fn figures_that_are_not_defined_are_absent() {
    let result = run(
        &config(vec![stock("INFY")], "1000"),
        &[flat(0, 0, "100"), flat(0, 1, "100")],
        &mut Script::new(),
    );
    // One day, no movement.
    assert_eq!(result.metrics.periods, 1);
    assert_eq!(result.metrics.sharpe, None);
    assert_eq!(result.metrics.annualised_volatility, None);
    assert_eq!(result.metrics.total_return, 0.0);
}

#[test]
fn margin_limits_what_can_be_opened() {
    let data = [flat(0, 0, "100"), flat(0, 1, "100")];
    // A contract is worth 10 000 and needs 1 000: ten fit in 10 000, an eleventh does not.
    let result = run(
        &config(vec![future("NIFTY", "100", "0.1", "0.05")], "10000"),
        &data,
        &mut Script::new().buy(0, "10").buy(0, "1"),
    );
    assert_eq!(trades(&result), [trade(60, "10", "100")]);
    assert_eq!(result.refusals.len(), 1);
    assert!(result.refusals[0].reason.contains("margin"));
}

#[test]
fn equity_below_maintenance_is_liquidated_by_the_venue() {
    let data = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        bar(0, 2, ["100", "100", "94", "94"]),
        flat(0, 3, "94"),
    ];
    let mut strategy = Script::new().buy(0, "1").order(
        1,
        0,
        Side::Sell,
        "1",
        OrderKind::Limit { price: px("200") },
    );
    let result = run(
        &config(vec![future("NIFTY", "100", "0.1", "0.05")], "1000"),
        &data,
        &mut strategy,
    );
    // Equity 400 against a maintenance charge of 470.
    assert_eq!(
        trades(&result),
        [trade(60, "1", "100"), trade(180, "-1", "94")]
    );
    assert_eq!(result.fills[1].client_order_id, None);
    assert_eq!(result.liquidations, 1);
    assert_eq!(result.positions, [qty("0")]);
    assert_eq!(result.final_equity, money("400"));
    assert!(strategy
        .updates
        .iter()
        .any(|(_, u)| matches!(u, OrderUpdate::Cancelled { .. })));
}

#[test]
fn perpetual_funding_is_paid_by_longs_to_shorts() {
    let data = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        Event::funding(0, t(150), px("0.01")),
        flat(0, 3, "100"),
    ];
    for (side, paid, equity) in [(Side::Buy, "-2", "9998"), (Side::Sell, "2", "10002")] {
        let result = run(
            &config(vec![perpetual("1")], "10000"),
            &data,
            &mut Script::new().order(0, 0, side, "2", OrderKind::Market),
        );
        assert_eq!(result.funding, money(paid));
        assert_eq!(result.final_equity, money(equity));
    }
}

#[test]
fn the_live_daily_loss_halt_stops_the_day_and_lifts_the_next() {
    let mut config = config(vec![stock("INFY")], "100000");
    config.limits = RiskLimits {
        max_daily_loss: Some(money("100")),
        ..RiskLimits::unlimited()
    };
    let data = [
        flat(0, 0, "100"),
        flat(0, 1, "100"),
        flat(0, 2, "80"),
        flat(0, 3, "80"),
        flat(0, 4, "80"),
        // The next day.
        flat(0, 900, "80"),
    ];
    let outcomes = Rc::new(RefCell::new(Vec::new()));
    let ask = |out: Rc<RefCell<Vec<Submitted>>>| {
        move |ctx: &mut apex_sim::Context<'_>| {
            out.borrow_mut()
                .push(ctx.submit(0, Side::Buy, qty("1"), OrderKind::Market));
        }
    };
    let mut strategy = Script::new()
        .buy(0, "10")
        .sell(2, "10")
        .at(4, ask(outcomes.clone()))
        .at(5, ask(outcomes.clone()));
    run(&config, &data, &mut strategy);
    let outcomes = outcomes.borrow();
    assert!(matches!(
        outcomes[0],
        Err(SubmitError::Refused(Refusal::DailyLoss { .. }))
    ));
    assert!(outcomes[1].is_ok());
}

#[test]
fn a_run_that_cannot_be_accounted_for_is_refused() {
    let refused = |config: &apex_sim::SimConfig, data: &[Event]| {
        simulate(config, data, &mut Script::new()).unwrap_err()
    };
    let data = [flat(0, 0, "100")];

    let mut other = stock("INFY");
    other.currency = "USD".into();
    assert!(matches!(
        refused(&config(vec![other], "1000"), &data),
        SimError::Config(_)
    ));

    let mut unknown = stock("INFY");
    unknown.fees = "nobody".into();
    assert!(matches!(
        refused(&config(vec![unknown], "1000"), &data),
        SimError::Config(_)
    ));

    // No version of these charges was in force in 2024's January.
    let mut early = stock("INFY");
    early.fees = "zerodha-nse-equity-delivery".into();
    let old = Utc.with_ymd_and_hms(2024, 1, 2, 4, 0, 0).unwrap();
    let past = [bar_at(0, old, old + TimeDelta::minutes(1), ["1"; 4], "1")];
    assert!(matches!(
        refused(&config(vec![early], "1000"), &past),
        SimError::Config(_)
    ));

    // The future expired on 31 December.
    let late = Utc.with_ymd_and_hms(2027, 1, 4, 4, 0, 0).unwrap();
    let after = [bar_at(0, late, late + TimeDelta::minutes(1), ["1"; 4], "1")];
    assert!(matches!(
        refused(
            &config(vec![future("NIFTY", "1", "0.1", "0.05")], "1000"),
            &after
        ),
        SimError::Data { .. }
    ));

    assert!(matches!(
        refused(
            &config(vec![stock("INFY")], "1000"),
            &[Event::funding(0, t(0), px("0.01"))]
        ),
        SimError::Data { .. }
    ));
}
