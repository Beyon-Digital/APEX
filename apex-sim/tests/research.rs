//! Sweeps, and walk-forward that fits on one window and tests on the next.

mod common;

use apex_sim::{
    best, grid, sweep, walk_forward, Context, Event, OrderKind, Params, Side, SimConfig, SimError,
    SimResult, Strategy, WalkForward,
};
use chrono::{TimeDelta, TimeZone, Utc};
use common::*;

fn day(n: i64) -> apex_sim::Time {
    Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 0).unwrap() + TimeDelta::days(n)
}

/// Daily bars that open where the last one closed.
fn days(closes: &[&str]) -> Vec<Event> {
    let mut open = closes[0];
    closes
        .iter()
        .enumerate()
        .map(|(i, &close)| {
            let (high, low) = if px(open) > px(close) {
                (open, close)
            } else {
                (close, open)
            };
            let n = i as i64;
            let event = bar_at(0, day(n), day(n + 1), [open, high, low, close], "100");
            open = close;
            event
        })
        .collect()
}

/// Up for four days, down for two, then up again.
const PATH: [&str; 8] = ["100", "110", "120", "130", "100", "70", "80", "90"];

fn trading() -> SimConfig {
    config(vec![future("NIFTY", "1", "0.1", "0.05")], "10000")
}

/// Hold `direction` contracts.
struct Hold(i64);

impl Strategy for Hold {
    fn on_data(&mut self, ctx: &mut Context<'_>, _: &Event) {
        let working = ctx
            .working(0)
            .iter()
            .map(|order| match order.side {
                Side::Buy => order.remaining.raw(),
                Side::Sell => -order.remaining.raw(),
            })
            .sum::<i128>();
        let wanted = apex_model::Qty::from_int(self.0).raw() - ctx.position(0).raw() - working;
        if wanted == 0 {
            return;
        }
        let side = if wanted > 0 { Side::Buy } else { Side::Sell };
        let size = apex_model::Qty::from_raw(wanted.abs());
        // Refused while warming up.
        let _ = ctx.submit(0, side, size, OrderKind::Market);
    }
}

fn hold(params: &Params) -> Hold {
    Hold(params["direction"] as i64)
}

fn gain(result: &SimResult) -> Option<f64> {
    Some(result.metrics.total_return)
}

fn directions() -> Vec<Params> {
    grid(&[("direction", &[-1.0, 1.0])])
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12
}

#[test]
fn a_grid_is_every_combination_in_a_fixed_order() {
    let all = grid(&[("b", &[1.0, 2.0]), ("a", &[10.0, 20.0, 30.0])]);
    let pairs: Vec<(f64, f64)> = all.iter().map(|p| (p["b"], p["a"])).collect();
    assert_eq!(
        pairs,
        [
            (1.0, 10.0),
            (1.0, 20.0),
            (1.0, 30.0),
            (2.0, 10.0),
            (2.0, 20.0),
            (2.0, 30.0)
        ]
    );
    assert_eq!(grid(&[]), [Params::new()]);
    assert!(grid(&[("a", &[])]).is_empty());
}

#[test]
fn a_sweep_runs_every_set_and_ranks_by_the_objective() {
    let params = grid(&[("direction", &[1.0, 3.0, 2.0])]);
    let data = days(&["100", "100", "110"]);
    let trials = sweep(&trading(), &data, &params, hold, gain).unwrap();
    let scores: Vec<f64> = trials.iter().map(|t| t.score.unwrap()).collect();
    assert!(near(scores[0], 0.001) && near(scores[1], 0.003) && near(scores[2], 0.002));
    assert_eq!(best(&trials).unwrap().params["direction"], 3.0);
    // Equal scores: the first. No score: never best.
    let level = sweep(&trading(), &data, &params, hold, |_| Some(1.0)).unwrap();
    assert_eq!(best(&level).unwrap().params["direction"], 1.0);
    let none = sweep(&trading(), &data, &params, hold, |_| Some(f64::NAN)).unwrap();
    assert!(best(&none).is_none());
}

fn plan(anchored: bool) -> WalkForward {
    WalkForward {
        train_days: 4,
        test_days: 2,
        anchored,
    }
}

#[test]
fn walk_forward_fits_on_one_window_and_tests_on_the_next() {
    let report = walk_forward(
        &trading(),
        &days(&PATH),
        &plan(false),
        &directions(),
        hold,
        gain,
    )
    .unwrap();
    assert_eq!(report.folds.len(), 2);
    assert_eq!(report.unused_days, 0);

    let first = &report.folds[0];
    assert_eq!(first.train, (date(2026, 12, 7), date(2026, 12, 10)));
    assert_eq!(first.test, (date(2026, 12, 11), date(2026, 12, 12)));
    // Fitted on the rise, so long into the fall. A fit that saw the test would be short.
    assert_eq!(first.chosen["direction"], 1.0);
    assert!(near(first.in_sample_score, 0.003));
    assert!(near(first.out_of_sample_score.unwrap(), -0.006));
    // The training days warm it up: it trades at the first test open, and only test days count.
    assert_eq!(first.out_of_sample.fills[0].time, day(4));
    assert_eq!(first.out_of_sample.fills[0].price, px("130"));
    assert_eq!(first.out_of_sample.equity.len(), 2);

    let second = &report.folds[1];
    assert_eq!(second.train, (date(2026, 12, 9), date(2026, 12, 12)));
    assert_eq!(second.chosen["direction"], -1.0);
    assert!(near(second.out_of_sample_score.unwrap(), -0.002));

    // The tests chained: 0.994 x 0.998 - 1.
    assert_eq!(report.out_of_sample.periods, 4);
    assert!(near(report.out_of_sample.total_return, 0.994 * 0.998 - 1.0));
}

#[test]
fn what_comes_after_a_training_window_cannot_change_its_fit() {
    let fit = |closes: &[&str]| {
        walk_forward(
            &trading(),
            &days(closes),
            &plan(false),
            &directions(),
            hold,
            gain,
        )
        .unwrap()
    };
    let mut other = PATH;
    other[4..].copy_from_slice(&["500", "600", "700", "800"]);
    let (a, b) = (fit(&PATH), fit(&other));
    assert_eq!(a.folds[0].chosen, b.folds[0].chosen);
    assert_eq!(a.folds[0].in_sample, b.folds[0].in_sample);
    assert_eq!(a.folds[0].in_sample_hash, b.folds[0].in_sample_hash);
    assert_ne!(
        a.folds[0].out_of_sample_score,
        b.folds[0].out_of_sample_score
    );
}

#[test]
fn an_anchored_walk_keeps_its_start_and_leftover_days_are_reported() {
    let mut closes = PATH.to_vec();
    closes.push("95");
    let report = walk_forward(
        &trading(),
        &days(&closes),
        &plan(true),
        &directions(),
        hold,
        gain,
    )
    .unwrap();
    assert_eq!(report.folds[1].train.0, date(2026, 12, 7));
    assert_eq!(report.folds[1].train.1, date(2026, 12, 12));
    assert_eq!(report.unused_days, 1);
}

#[test]
fn a_walk_that_cannot_be_done_honestly_is_refused() {
    let run = |config: &SimConfig, plan: WalkForward, objective: fn(&SimResult) -> Option<f64>| {
        walk_forward(config, &days(&PATH), &plan, &directions(), hold, objective).unwrap_err()
    };
    let long = WalkForward {
        train_days: 8,
        test_days: 1,
        anchored: false,
    };
    assert!(matches!(run(&trading(), long, gain), SimError::Config(_)));
    let empty = WalkForward {
        train_days: 4,
        test_days: 0,
        anchored: false,
    };
    assert!(matches!(run(&trading(), empty, gain), SimError::Config(_)));
    let mut warming = trading();
    warming.trade_from = Some(day(1));
    assert!(matches!(
        run(&warming, plan(false), gain),
        SimError::Config(_)
    ));
    assert_eq!(
        run(&trading(), plan(false), |_| None),
        SimError::Unscored { fold: 0 }
    );
}
