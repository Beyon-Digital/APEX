//! Replay into the simulator: a run on stored data is the run on the data itself.

mod common;

use apex_data::{
    read_csv, AmbiguousTime, BarColumns, BarSize, BarTiming, CsvSpec, DataError, ImportOptions,
    InstrumentFrom, Layout, SimQuery, SimTime, Stamp, TimeFormat, TimeSpec,
};
use apex_md::{EventKind, Level, MdEvent, Side as Depth};
use apex_sim::{
    simulate, BarInterval, Context, Event, FeeBook, FeeSchedule, FillModel, InstrumentSpec,
    OrderKind, Quote, Side, SimConfig, SimResult, TickFill, TradingCalendar,
};
use common::*;

fn spec(symbol: &str, fill: FillModel) -> InstrumentSpec {
    let mut spec = InstrumentSpec::equity(equity(symbol), "INR", "free");
    spec.fill = fill;
    spec
}

fn config(instruments: Vec<InstrumentSpec>) -> SimConfig {
    let mut config = SimConfig::new(
        instruments,
        "INR",
        "100000".parse().unwrap(),
        TradingCalendar::always_open(),
        BarInterval::Days(1),
    );
    let mut fees = FeeBook::new();
    let from = chrono::NaiveDate::from_ymd_opt(2000, 1, 1).unwrap();
    fees.add(FeeSchedule::free("free", "INR", from)).unwrap();
    config.fees = fees;
    config
}

/// Buy five at the first sight of anything, then bid for five more.
fn run(config: &SimConfig, data: &[Event]) -> SimResult {
    let mut seen = 0;
    let mut strategy = move |ctx: &mut Context<'_>, _: &Event| {
        if seen == 3 {
            ctx.submit(0, Side::Buy, qty("5"), OrderKind::Market)
                .unwrap();
            ctx.submit(
                0,
                Side::Buy,
                qty("5"),
                OrderKind::Limit { price: px("100") },
            )
            .unwrap();
        }
        seen += 1;
    };
    simulate(config, data, &mut strategy).unwrap()
}

fn book_stream() -> Vec<MdEvent> {
    let at = |event: MdEvent, second| {
        event
            .with_exchange_ts(ns(second))
            .with_recv_ts(ns(second) + 2_000_000)
    };
    vec![
        at(MdEvent::snapshot_begin(A, 1), 0),
        at(
            MdEvent::snapshot_level(A, 1, Depth::Bid, px("100"), qty("10")),
            0,
        ),
        at(
            MdEvent::snapshot_level(A, 1, Depth::Ask, px("101"), qty("50")),
            0,
        ),
        at(MdEvent::snapshot_end(A, 1, 2), 0),
        at(MdEvent::delta(A, 2, Depth::Ask, px("101"), qty("40")), 1),
        // Not an instrument of the run.
        trade(B, 1, "5", "1"),
        at(MdEvent::trade(A, 0, Depth::Ask, px("100"), qty("30")), 2),
        // State the book model has no use for.
        at(
            MdEvent::new(EventKind::DayVolume, A, 0).with_qty(qty("30")),
            2,
        ),
        at(MdEvent::delta(A, 3, Depth::Bid, px("99"), qty("4")), 3),
    ]
}

#[test]
fn a_replayed_book_runs_exactly_as_the_events_themselves() {
    let (_dir, store) = store();
    capture(&store, "depth", &book_stream());
    let config = config(vec![spec("INFY", FillModel::QueuePosition)]);
    for (time, stamp) in [(SimTime::Exchange, None), (SimTime::Received, Some(()))] {
        let feed = store
            .sim_feed("depth", &config.instruments, &SimQuery::new(time))
            .unwrap();
        assert_eq!(feed.left_out_events, 1);
        let direct: Vec<Event> = book_stream()
            .into_iter()
            .filter(|e| e.instrument() == A && e.kind() != EventKind::DayVolume)
            .map(|e| {
                let mut event = Event::book(0, e);
                if stamp.is_some() {
                    event.time += chrono::TimeDelta::milliseconds(2);
                }
                event
            })
            .collect();
        let replayed = run(&config, &feed.events);
        let original = run(&config, &direct);
        assert!(!replayed.fills.is_empty());
        assert_eq!(replayed.journal_hash, original.journal_hash);
        assert_eq!(replayed.fills, original.fills);
    }
}

#[test]
fn the_tick_model_gets_trades_and_a_quote_for_each_batch_that_moved_one() {
    let (_dir, store) = store();
    let best = |kind, second, price: Option<&str>, size: Option<&str>| {
        let mut event = MdEvent::new(kind, A, 0).with_exchange_ts(ns(second));
        if let Some(price) = price {
            event = event.with_price(px(price));
        }
        if let Some(size) = size {
            event = event.with_qty(qty(size));
        }
        event
    };
    capture(
        &store,
        "ticks",
        &[
            best(EventKind::BestBid, 1, Some("99"), Some("10")).more_follows(),
            best(EventKind::BestAsk, 1, Some("101"), Some("20")),
            trade(A, 2, "101", "3"),
            // A price with no size cannot be filled against.
            best(EventKind::BestBid, 3, Some("100"), None),
            best(EventKind::LastPrice, 4, Some("100"), None),
            best(EventKind::BestAsk, 5, None, None),
        ],
    );
    let config = config(vec![spec("INFY", FillModel::Tick(TickFill::default()))]);
    let feed = store
        .sim_feed(
            "ticks",
            &config.instruments,
            &SimQuery::new(SimTime::Exchange),
        )
        .unwrap();
    let level = |price, size| {
        Some(Level {
            price: px(price),
            qty: qty(size),
        })
    };
    let quote = |second, bid, ask| Event::quote(0, t(second), Quote { bid, ask });
    assert_eq!(
        feed.events,
        [
            quote(1, level("99", "10"), level("101", "20")),
            Event::trade(0, t(2), px("101"), qty("3"), Some(Side::Buy)),
            quote(3, None, level("101", "20")),
            quote(5, None, None),
        ]
    );
    assert_eq!((feed.unsized_quotes, feed.left_out_events), (1, 1));
    run(&config, &feed.events);
}

fn bar_spec(volume: bool) -> CsvSpec {
    CsvSpec::new(
        InstrumentFrom::Key(equity("INFY")),
        TimeSpec {
            columns: vec!["time".into()],
            format: TimeFormat::Rfc3339,
            zone: None,
            ambiguous: AmbiguousTime::Refuse,
        },
        Layout::Bars {
            timing: BarTiming::Intraday {
                size: BarSize::Seconds(60),
                stamp: Stamp::Open,
            },
            columns: BarColumns {
                open: "o".into(),
                high: "h".into(),
                low: "l".into(),
                close: "c".into(),
                volume: volume.then(|| "v".into()),
            },
        },
    )
}

const BARS: &str = "time,o,h,l,c,v\n\
    2026-12-07T10:00:00Z,100,102,99,101,1000\n\
    2026-12-07T10:01:00Z,101,103,100,102,1000\n\
    2026-12-07T10:02:00Z,102,104,101,103,1000\n\
    2026-12-07T10:03:00Z,103,105,102,104,1000\n\
    2026-12-07T10:04:00Z,104,106,103,105,1000\n";

#[test]
fn imported_bars_run_on_the_next_bar_model() {
    let (dir, store) = store();
    let path = dir.join("bars.csv");
    std::fs::write(&path, BARS).unwrap();
    let parsed = read_csv(&path, &bar_spec(true)).unwrap();
    store
        .import("bars", parsed, &ImportOptions::default())
        .unwrap();
    let config = config(vec![
        InstrumentSpec::equity(equity("INFY"), "INR", "free"),
        InstrumentSpec::equity(equity("TCS"), "INR", "free"),
    ]);
    let feed = store
        .sim_feed(
            "bars",
            &config.instruments,
            &SimQuery::new(SimTime::Exchange),
        )
        .unwrap();
    assert!(feed.warnings[0].contains("EQ:XNSE:TCS"));
    let direct: Vec<Event> = (0..5)
        .map(|i| {
            let price = |add: i64| apex_model::Px::from_int(100 + i + add);
            Event::bar(
                0,
                apex_sim::Bar {
                    open_time: t(60 * i),
                    close_time: t(60 * (i + 1)),
                    open: price(0),
                    high: price(2),
                    low: price(-1),
                    close: price(1),
                    volume: qty("1000"),
                },
            )
        })
        .collect();
    assert_eq!(feed.events, direct);
    let result = run(&config, &feed.events);
    assert!(!result.fills.is_empty());
    assert_eq!(result.journal_hash, run(&config, &direct).journal_hash);
}

#[test]
fn what_the_simulator_would_have_to_assume_is_refused() {
    let (dir, store) = store();
    let path = dir.join("bars.csv");
    std::fs::write(&path, BARS).unwrap();
    let parsed = read_csv(&path, &bar_spec(false)).unwrap();
    store
        .import("novolume", parsed, &ImportOptions::default())
        .unwrap();
    let bars = [InstrumentSpec::equity(equity("INFY"), "INR", "free")];
    let refused = |source: &str, specs: &[InstrumentSpec], time| match store.sim_feed(
        source,
        specs,
        &SimQuery::new(time),
    ) {
        Err(DataError::Invalid(reason)) => reason,
        Err(other) => panic!("{other}"),
        Ok(feed) => panic!("{} events", feed.events.len()),
    };
    assert!(refused("novolume", &bars, SimTime::Exchange).contains("volume"));
    // Bars cannot feed a tick model.
    let ticking = [spec("INFY", FillModel::Tick(TickFill::default()))];
    assert!(refused("novolume", &ticking, SimTime::Exchange).contains("fill model"));
    // Nor events the next-bar model.
    capture(&store, "ticks", &[trade(A, 1, "1", "1")]);
    assert!(refused("ticks", &bars, SimTime::Exchange).contains("fill model"));
    // Data that was never received here has no receive time to go by.
    capture(
        &store,
        "unreceived",
        &[trade(A, 1, "1", "1").with_recv_ts(0)],
    );
    assert!(refused("unreceived", &ticking, SimTime::Received).contains("receive"));
}
