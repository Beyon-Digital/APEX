//! The shadow's book against the app's positions.

use super::book::{place, positions, reliance, Seen};
use super::*;
use std::time::Instant;

fn app(broker: &str, symbol: &str, quantity: f64) -> AppPosition {
    AppPosition {
        broker_id: broker.into(),
        symbol: symbol.into(),
        quantity,
    }
}

fn both(positions: Vec<AppPosition>) -> AppBook {
    AppBook {
        brokers: vec!["paper".into(), "zerodha".into()],
        positions,
    }
}

fn holding(shadow: &Shadow, quantity: f64) {
    place(shadow, "paper", "r1", "PAPER-1", "AAPL", quantity);
    let seen = Seen {
        broker: "paper",
        order: "PAPER-1",
        symbol: "AAPL",
        side: "buy",
        quantity,
        status: "filled",
        filled: quantity,
        average: 100.05,
    };
    shadow.observe(&seen.event("fill"), true);
}

fn found(shadow: &Shadow) -> Vec<(String, String, String, String)> {
    shadow
        .status()
        .breaks
        .into_iter()
        .map(|b| (b.broker_id, b.instrument, b.book, b.app))
        .collect()
}

#[test]
fn matching_positions_are_no_break() {
    let dir = Temp::new("match");
    let shadow = start(&dir);
    holding(&shadow, 2.0);
    shadow.observe(&reliance(10.0, 100.0).event("fill"), true);
    for _ in 0..3 {
        shadow.compare_now(both(vec![
            app("paper", "AAPL", 2.0),
            // Two rows of one instrument add up; the adapter's spelling is not required.
            app("zerodha", "RELIANCE.NS", 4.0),
            app("zerodha", "RELIANCE", 6.0),
        ]));
    }
    let status = shadow.status();
    assert!(status.breaks.is_empty(), "{:?}", status.breaks);
    assert!(status.shadow.last_compared_at.is_some());
    stop(&shadow);
    assert!(of_kind(&records(&dir), "oms.reconciled").is_empty());
    assert!(activity(&dir.0, "journal.break").is_empty());
}

#[test]
fn products_that_cancel_each_other_out_are_no_break_against_a_flat_book() {
    let dir = Temp::new("offset");
    let shadow = start(&dir);
    for _ in 0..3 {
        shadow.compare_now(both(vec![
            app("zerodha", "RELIANCE.NS", 10.0),
            app("zerodha", "RELIANCE.NS", -10.0),
        ]));
    }
    assert!(found(&shadow).is_empty(), "{:?}", found(&shadow));
    assert_eq!(shadow.status().failed_events, 0);
    stop(&shadow);
}

#[test]
fn a_difference_seen_twice_is_a_break_and_is_said_once() {
    let dir = Temp::new("break");
    let shadow = start(&dir);
    holding(&shadow, 2.0);
    let differs = || both(vec![app("paper", "AAPL", 5.0), app("paper", "MSFT", -1.0)]);

    shadow.compare_now(differs());
    assert!(
        found(&shadow).is_empty(),
        "one sighting may be a fill in flight"
    );
    shadow.compare_now(differs());

    let expected = vec![
        ("paper".into(), "AAPL".into(), "2".into(), "5".into()),
        ("paper".into(), "MSFT".into(), "0".into(), "-1".into()),
    ];
    assert_eq!(found(&shadow), expected);
    shadow.compare_now(differs());
    assert_eq!(found(&shadow), expected);
    // Nothing was corrected.
    assert_eq!(positions(&shadow, "paper")["AAPL"], "2");
    stop(&shadow);
    let said = activity(&dir.0, "journal.break");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(!said[0].ok);
    let details = said[0].details.as_deref().unwrap();
    assert!(
        details.contains("AAPL") && details.contains("MSFT"),
        "{details}"
    );
    assert_eq!(of_kind(&records(&dir), "oms.reconciled").len(), 1);
}

#[test]
fn a_difference_that_does_not_last_is_not_a_break_and_a_break_that_ends_is_cleared() {
    let dir = Temp::new("clear");
    let shadow = start(&dir);
    holding(&shadow, 2.0);
    let right = || both(vec![app("paper", "AAPL", 2.0)]);
    let wrong = |quantity| both(vec![app("paper", "AAPL", quantity)]);

    shadow.compare_now(wrong(0.0));
    shadow.compare_now(right());
    shadow.compare_now(wrong(0.0));
    // Still moving: not the same figures twice.
    shadow.compare_now(wrong(1.0));
    assert!(found(&shadow).is_empty());
    shadow.compare_now(wrong(1.0));
    assert_eq!(found(&shadow).len(), 1);

    // A broker that cannot be asked keeps what was last found about it.
    shadow.compare_now(AppBook {
        brokers: vec![],
        positions: vec![],
    });
    assert_eq!(found(&shadow).len(), 1);

    shadow.compare_now(right());
    assert!(found(&shadow).is_empty());
    stop(&shadow);
    assert_eq!(activity(&dir.0, "journal.break").len(), 1);
    assert_eq!(activity(&dir.0, "journal.break_cleared").len(), 1);
}

#[test]
fn only_brokers_that_were_asked_are_compared_and_float_dust_is_no_difference() {
    let dir = Temp::new("asked");
    let shadow = start(&dir);
    holding(&shadow, 0.3);
    shadow.observe(&reliance(10.0, 100.0).event("fill"), true);
    for _ in 0..3 {
        shadow.compare_now(AppBook {
            brokers: vec!["paper".into(), "binance".into()],
            positions: vec![app("paper", "AAPL", 0.1 + 0.2), app("binance", "BTC", 1.0)],
        });
    }
    assert!(found(&shadow).is_empty(), "{:?}", found(&shadow));
    assert!(shadow.status().shadow.last_compared_at.is_some());
    assert_eq!(shadow.status().failed_events, 0);
    stop(&shadow);
}

#[test]
fn the_app_positions_are_compared_on_a_timer() {
    let dir = Temp::new("timer");
    let mut options = options(&dir);
    options.compare_every = Duration::from_millis(30);
    let shadow = Shadow::start(options);
    shadow.watch_positions(|| both(vec![app("paper", "AAPL", 7.0)]));

    let began = Instant::now();
    while found(&shadow).is_empty() {
        assert!(began.elapsed() < Duration::from_secs(20), "no comparison");
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(
        found(&shadow),
        vec![("paper".into(), "AAPL".into(), "0".into(), "7".into())]
    );
    stop(&shadow);
}
