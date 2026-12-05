//! CSV import: everything about a file is stated, and what is wrong with it is reported.

mod common;

use apex_data::{
    read_csv, AmbiguousTime, Bar, BarColumns, BarSize, BarTiming, CsvSpec, DataError,
    ImportOptions, ImportReport, InstrumentFrom, Layout, SideColumn, Stamp, StoredBar, TimeFormat,
    TimeSpec, Window, Zone,
};
use apex_md::{EventKind, MdEvent, Side};
use apex_refdata::InstrumentId;
use chrono::{DateTime, NaiveTime, TimeZone, Utc};
use common::*;
use std::path::PathBuf;

fn file(dir: &TempDir, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn local(columns: &[&str], pattern: &str, zone: &str) -> TimeSpec {
    TimeSpec {
        columns: columns.iter().map(|c| c.to_string()).collect(),
        format: pattern.parse().unwrap(),
        zone: Some(zone.parse().unwrap()),
        ambiguous: AmbiguousTime::Refuse,
    }
}

fn ohlcv() -> BarColumns {
    BarColumns {
        open: "o".into(),
        high: "h".into(),
        low: "l".into(),
        close: "c".into(),
        volume: Some("v".into()),
    }
}

/// One-minute bars of INFY stamped with their opening time in India.
fn minutes() -> CsvSpec {
    CsvSpec::new(
        InstrumentFrom::Key(equity("INFY")),
        local(&["time"], "%Y-%m-%d %H:%M", "Asia/Kolkata"),
        Layout::Bars {
            timing: BarTiming::Intraday {
                size: BarSize::Seconds(60),
                stamp: Stamp::Open,
            },
            columns: ohlcv(),
        },
    )
}

const GOOD: &str = "time,o,h,l,c,v\n\
                    2026-12-07 09:15,100,101,99.5,100.5,1200\n\
                    2026-12-07 09:16,100.5,102,100.5,101.05,800\n";

fn bar(open: &str, close: &str, ohlc: [&str; 4], volume: Option<&str>) -> Bar {
    let [o, h, l, c] = ohlc.map(px);
    Bar {
        open_time: utc(open),
        close_time: utc(close),
        open: o,
        high: h,
        low: l,
        close: c,
        volume: volume.map(qty),
    }
}

fn import(
    store: &apex_data::Store,
    source: &str,
    path: &std::path::Path,
    spec: &CsvSpec,
) -> ImportReport {
    store
        .import(
            source,
            read_csv(path, spec).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap()
}

fn bars(store: &apex_data::Store, source: &str) -> Vec<StoredBar> {
    store.read_bars(source, None, None, &Window::all()).unwrap()
}

#[test]
fn bars_are_read_in_the_stated_zone_and_kept_exactly() {
    let (dir, store) = store();
    let report = import(&store, "nse", &file(&dir, "a.csv", GOOD), &minutes());
    assert!(report.refusals.is_empty(), "{:?}", report.refusals);
    assert_eq!((report.rows, report.accepted, report.rejected), (2, 2, 0));
    assert_eq!(report.segment, Some(1));
    let summary = &report.instruments[0];
    assert_eq!(summary.instrument, equity("INFY"));
    assert_eq!(summary.records, 2);
    assert_eq!(summary.first, Some(utc("2026-12-07T03:45:00Z")));
    assert_eq!(summary.last, Some(utc("2026-12-07T03:47:00Z")));
    let stored = bars(&store, "nse");
    assert_eq!(
        stored[1],
        StoredBar {
            instrument: equity("INFY"),
            size: BarSize::Seconds(60),
            bar: bar(
                "2026-12-07T03:46:00Z",
                "2026-12-07T03:47:00Z",
                ["100.5", "102", "100.5", "101.05"],
                Some("800")
            ),
        }
    );
}

#[test]
fn a_close_stamp_names_the_end_of_the_bar() {
    let (dir, store) = store();
    let mut spec = minutes();
    spec.layout = Layout::Bars {
        timing: BarTiming::Intraday {
            size: BarSize::Seconds(60),
            stamp: Stamp::Close,
        },
        columns: ohlcv(),
    };
    import(&store, "nse", &file(&dir, "a.csv", GOOD), &spec);
    assert_eq!(
        bars(&store, "nse")[0].bar.close_time,
        utc("2026-12-07T03:45:00Z")
    );
}

#[test]
fn daily_bars_take_their_hours_from_the_stated_session() {
    let (dir, store) = store();
    let spec = CsvSpec::new(
        InstrumentFrom::Column("key".into()),
        local(&["date"], "%d/%m/%Y", "+05:30"),
        Layout::Bars {
            timing: BarTiming::Daily {
                open: NaiveTime::from_hms_opt(9, 15, 0).unwrap(),
                close: NaiveTime::from_hms_opt(15, 30, 0).unwrap(),
            },
            columns: BarColumns {
                volume: None,
                ..ohlcv()
            },
        },
    );
    let text = "key,date,o,h,l,c,note\n\
                EQ:XNSE:INFY,07/12/2026,100,110,90,105,x\n\
                eq:xnse:tcs,07/12/2026,200,210,190,205,y\n";
    let report = import(&store, "eod", &file(&dir, "d.csv", text), &spec);
    assert_eq!(report.unused_columns, ["note"]);
    let stored = bars(&store, "eod");
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[1].instrument, equity("TCS"));
    assert_eq!(stored[0].size, BarSize::Day);
    assert_eq!(
        stored[0].bar,
        bar(
            "2026-12-07T03:45:00Z",
            "2026-12-07T10:00:00Z",
            ["100", "110", "90", "105"],
            None
        )
    );
}

#[test]
fn a_time_zone_is_stated_or_the_file_is_not_read() {
    let dir = TempDir::new();
    let path = file(&dir, "a.csv", GOOD);
    let refused = |spec: &CsvSpec| match read_csv(&path, spec) {
        Err(DataError::Invalid(reason)) => reason,
        other => panic!("{other:?}"),
    };
    let mut spec = minutes();
    spec.time.zone = None;
    assert!(refused(&spec).contains("time zone"));
    // A format with its own offset, or an epoch, must not be given one.
    for format in ["rfc3339", "epoch-ms", "%Y-%m-%d %H:%M%:z"] {
        let mut spec = minutes();
        spec.time.format = format.parse().unwrap();
        assert!(refused(&spec).contains("zone"), "{format}");
    }
    // A zone name that only looks right.
    assert!("IST".parse::<Zone>().is_err());
    assert!("+5".parse::<Zone>().is_err());
    assert!("%Y-%m-%d %H:%M %Z".parse::<TimeFormat>().is_err());
    // A date alone cannot time an intraday bar.
    let mut spec = minutes();
    spec.time.format = "%Y-%m-%d".parse().unwrap();
    assert!(refused(&spec).contains("time of day"));
}

#[test]
fn columns_are_the_ones_named() {
    let dir = TempDir::new();
    for (text, wanted) in [
        ("time,o,h,l,close,v\n", "'c'"),
        ("time,o,h,l,c,v,v\n", "twice"),
        ("", "'time'"),
    ] {
        let error = read_csv(&file(&dir, "a.csv", text), &minutes()).unwrap_err();
        assert!(error.to_string().contains(wanted), "{error}");
    }
    let mut spec = minutes();
    spec.layout = Layout::Bars {
        timing: BarTiming::Intraday {
            size: BarSize::Seconds(60),
            stamp: Stamp::Open,
        },
        columns: BarColumns {
            low: "h".into(),
            ..ohlcv()
        },
    };
    let error = read_csv(&file(&dir, "a.csv", GOOD), &spec).unwrap_err();
    assert!(error.to_string().contains("'h'"), "{error}");
}

const BAD: &str = "time,o,h,l,c,v\n\
    2026-12-07 09:15,100,101,99,100,10\n\
    2026-12-07 09:16,100,99,99,100,10\n\
    2026-12-07 09:17,0,101,99,100,10\n\
    2026-12-07 09:18,100,101,99,\"1,000\",10\n\
    2026-12-07 09:19,100,101,99,100,-1\n\
    2026-12-07 9h20,100,101,99,100,10\n\
    2026-12-07 09:21,100,101,99,100\n\
    2026-12-07 09:22,100,101,99,100,\n\
    1969-12-31 09:15,100,101,99,100,10\n\
    2026-12-07 09:23,100,101,99,1.0000000000001,10\n\
    2026-12-07 09:24,100,101,99,100,10\n";

#[test]
fn one_bad_row_means_nothing_is_imported_unless_skipping_is_chosen() {
    let (dir, store) = store();
    let path = file(&dir, "bad.csv", BAD);
    let report = import(&store, "nse", &path, &minutes());
    assert_eq!((report.rows, report.accepted, report.rejected), (11, 2, 9));
    assert_eq!(report.segment, None);
    assert!(report.refusals[0].contains("9 rows"));
    let lines: Vec<u64> = report.issues.iter().map(|issue| issue.line).collect();
    assert_eq!(lines, [3, 4, 5, 6, 7, 8, 9, 10, 11]);
    let columns: Vec<_> = report
        .issues
        .iter()
        .map(|issue| issue.column.as_deref())
        .collect();
    assert_eq!(
        columns,
        [
            Some("h"),
            Some("o"),
            Some("c"),
            Some("v"),
            Some("time"),
            None,
            Some("v"),
            Some("time"),
            Some("c")
        ]
    );
    assert!(store.sources().unwrap().is_empty() || bars_absent(&store));

    let report = store
        .import(
            "nse",
            read_csv(&path, &minutes()).unwrap(),
            &ImportOptions {
                skip_rejected: true,
                dry_run: false,
            },
        )
        .unwrap();
    assert!(report.refusals.is_empty());
    assert_eq!(report.rejected, 9);
    assert_eq!(bars(&store, "nse").len(), 2);
}

fn bars_absent(store: &apex_data::Store) -> bool {
    matches!(
        store.read_bars("nse", None, None, &Window::all()),
        Err(DataError::NoSource(_))
    )
}

#[test]
fn a_dry_run_writes_nothing() {
    let (dir, store) = store();
    let report = store
        .import(
            "nse",
            read_csv(&file(&dir, "a.csv", GOOD), &minutes()).unwrap(),
            &ImportOptions {
                skip_rejected: false,
                dry_run: true,
            },
        )
        .unwrap();
    assert!(report.refusals.is_empty() && report.dry_run);
    assert_eq!(report.segment, None);
    assert!(store.sources().unwrap().is_empty());
}

#[test]
fn repeated_and_overlapping_bars_are_never_chosen_between() {
    let (dir, store) = store();
    let text = "time,o,h,l,c,v\n\
        2026-12-07 09:15,100,101,99,100,10\n\
        2026-12-07 09:15,100,101,99,100,10\n\
        2026-12-07 09:16,100,101,99,100,10\n\
        2026-12-07 09:16,100,101,99,101,10\n\
        2026-12-07 09:17,100,101,99,100,10\n";
    let mut spec = minutes();
    let report = store
        .import(
            "nse",
            read_csv(&file(&dir, "a.csv", text), &spec).unwrap(),
            &ImportOptions {
                skip_rejected: true,
                dry_run: false,
            },
        )
        .unwrap();
    // The exact copy goes; of two that disagree, both go.
    assert_eq!(report.rejected, 3);
    assert_eq!(bars(&store, "nse").len(), 2);

    spec.layout = Layout::Bars {
        timing: BarTiming::Intraday {
            size: BarSize::Seconds(300),
            stamp: Stamp::Open,
        },
        columns: ohlcv(),
    };
    let report = import(&store, "other", &file(&dir, "b.csv", GOOD), &spec);
    assert_eq!(report.rejected, 1);
    assert!(report.issues[0].reason.contains("overlaps"));
}

#[test]
fn rows_out_of_order_need_permission_to_be_sorted() {
    let (dir, store) = store();
    let text = "time,o,h,l,c,v\n\
        2026-12-07 09:16,100,101,99,100,10\n\
        2026-12-07 09:15,100,101,99,100,10\n";
    let path = file(&dir, "r.csv", text);
    let report = import(&store, "nse", &path, &minutes());
    assert_eq!(report.segment, None);
    assert!(report.refusals[0].contains("line 3"), "{report:?}");
    let mut spec = minutes();
    spec.sort = true;
    let report = import(&store, "nse", &path, &spec);
    assert!(report.warnings.iter().any(|w| w.contains("sorted")));
    let stored = bars(&store, "nse");
    assert!(stored[0].bar.open_time < stored[1].bar.open_time);
}

#[test]
fn the_same_file_or_the_same_bars_are_not_imported_twice() {
    let (dir, store) = store();
    let first = file(&dir, "a.csv", GOOD);
    import(&store, "nse", &first, &minutes());
    let again = import(&store, "nse", &first, &minutes());
    assert!(again.refusals.iter().any(|r| r.contains("already")));
    assert_eq!(again.segment, None);
    let overlapping = file(
        &dir,
        "b.csv",
        "time,o,h,l,c,v\n2026-12-07 09:16,1,1,1,1,1\n",
    );
    let report = import(&store, "nse", &overlapping, &minutes());
    assert!(report.refusals[0].contains("already held"), "{report:?}");
    let later = file(
        &dir,
        "c.csv",
        "time,o,h,l,c,v\n2026-12-07 09:17,1,1,1,1,1\n",
    );
    assert_eq!(import(&store, "nse", &later, &minutes()).segment, Some(2));
    assert_eq!(bars(&store, "nse").len(), 3);
    // Another source may hold its own version.
    assert_eq!(import(&store, "nse2", &first, &minutes()).segment, Some(1));
}

#[test]
fn clock_changes_are_refused_unless_a_side_is_chosen() {
    let (dir, store) = store();
    // New York leaves summer time at 02:00 on 1 November 2026, and enters it on 8 March.
    let text = "time,o,h,l,c,v\n\
        2026-03-08 02:30,1,1,1,1,1\n\
        2026-11-01 01:30,1,1,1,1,1\n";
    let path = file(&dir, "dst.csv", text);
    let mut spec = minutes();
    spec.time = local(&["time"], "%Y-%m-%d %H:%M", "America/New_York");
    let report = import(&store, "us", &path, &spec);
    assert_eq!(report.rejected, 2);
    assert!(report.issues[0].reason.contains("does not exist"));
    assert!(report.issues[1].reason.contains("twice"));
    for (policy, expected) in [
        (AmbiguousTime::Earliest, "2026-11-01T05:30:00Z"),
        (AmbiguousTime::Latest, "2026-11-01T06:30:00Z"),
    ] {
        spec.time.ambiguous = policy;
        let parsed = read_csv(&path, &spec).unwrap();
        assert_eq!(parsed.report().rejected, 1);
        assert_eq!(parsed.report().instruments[0].first, Some(utc(expected)));
    }
}

fn trades(zone: Option<&str>, format: &str) -> CsvSpec {
    let mut spec = CsvSpec::new(
        InstrumentFrom::Column("sym".into()),
        TimeSpec {
            columns: vec!["ts".into()],
            format: format.parse().unwrap(),
            zone: zone.map(|z| z.parse().unwrap()),
            ambiguous: AmbiguousTime::Refuse,
        },
        Layout::Trades {
            price: "px".into(),
            qty: "qty".into(),
            side: Some(SideColumn {
                column: "side".into(),
                buy: "B".into(),
                sell: "S".into(),
            }),
        },
    );
    spec.delimiter = b';';
    spec
}

fn all_events(store: &apex_data::Store, source: &str) -> Vec<MdEvent> {
    let mut events = Vec::new();
    store
        .replay_events(source, &Window::all(), ids, |_, e| events.push(*e))
        .unwrap();
    events
}

fn print(id: InstrumentId, ms: u64, side: Side, price: &str) -> MdEvent {
    MdEvent::trade(id, 0, side, px(price), qty("5")).with_exchange_ts(ms * 1_000_000)
}

#[test]
fn trades_keep_the_side_the_file_states_and_nothing_it_does_not() {
    let (dir, store) = store();
    // 1 700 000 000 000 ms.
    let text = "\u{feff}ts;sym;px;qty;side\n\
        1700000000000;EQ:XNSE:INFY;10;5;B\n\
        1700000000002;EQ:XNSE:INFY;11;5;\n\
        1700000000001;EQ:XNSE:TCS;20;5;S\n\
        1700000000001;EQ:XNSE:TCS;20;5;S\n";
    let report = import(
        &store,
        "ticks",
        &file(&dir, "t.csv", text),
        &trades(None, "epoch-ms"),
    );
    assert!(report.refusals.is_empty(), "{report:?}");
    // Two equal prints are possible, so both stay.
    assert!(report.warnings.iter().any(|w| w.contains("identical")));
    assert_eq!(
        all_events(&store, "ticks"),
        [
            print(A, 1_700_000_000_000, Side::Bid, "10"),
            print(B, 1_700_000_000_001, Side::Ask, "20"),
            print(B, 1_700_000_000_001, Side::Ask, "20"),
            print(A, 1_700_000_000_002, Side::Unknown, "11"),
        ]
    );
    let unknown = "ts;sym;px;qty;side\n1800000000000;EQ:XNSE:INFY;10;5;buy\n";
    let report = import(
        &store,
        "ticks",
        &file(&dir, "u.csv", unknown),
        &trades(None, "epoch-ms"),
    );
    assert_eq!(report.issues[0].column.as_deref(), Some("side"));
}

#[test]
fn tick_files_may_not_overlap_and_replay_merged_by_time() {
    let (dir, store) = store();
    let spec = trades(Some("UTC"), "%Y-%m-%d %H:%M:%S%.f");
    let header = "ts;sym;px;qty;side\n";
    let row = |second: &str, symbol: &str, price: &str| {
        format!("2026-12-07 10:00:{second};EQ:XNSE:{symbol};{price};5;B\n")
    };
    let first = [header, &row("05", "INFY", "1"), &row("09", "INFY", "2")].concat();
    // Later in the day for INFY, earlier for TCS.
    let second = [header, &row("01", "TCS", "3"), &row("20", "INFY", "4")].concat();
    import(&store, "ticks", &file(&dir, "1.csv", &first), &spec);
    let report = import(&store, "ticks", &file(&dir, "2.csv", &second), &spec);
    assert!(report.refusals.is_empty(), "{report:?}");
    let prices: Vec<_> = all_events(&store, "ticks")
        .iter()
        .map(|e| e.price().unwrap().to_string())
        .collect();
    assert_eq!(prices, ["3", "1", "2", "4"]);
    let inside = [header, &row("07", "INFY", "9")].concat();
    let report = import(&store, "ticks", &file(&dir, "3.csv", &inside), &spec);
    assert!(report.refusals[0].contains("overlap"), "{report:?}");
}

#[test]
fn a_quote_row_is_one_batch_and_an_empty_side_stays_unknown() {
    let (dir, store) = store();
    let spec = CsvSpec::new(
        InstrumentFrom::Key(equity("INFY")),
        local(&["d", "t"], "%Y%m%d %H%M%S", "UTC"),
        Layout::Quotes {
            bid: "bid".into(),
            ask: "ask".into(),
            bid_qty: Some("bq".into()),
            ask_qty: None,
        },
    );
    let text = "d,t,bid,ask,bq\n\
        20261207,100000,99,101,7\n\
        20261207,100001,,101,\n\
        20261207,100002,102,101,1\n\
        20261207,100003,,,\n";
    let report = store
        .import(
            "q",
            read_csv(&file(&dir, "q.csv", text), &spec).unwrap(),
            &ImportOptions {
                skip_rejected: true,
                dry_run: false,
            },
        )
        .unwrap();
    assert_eq!(report.rejected, 1);
    assert!(report.warnings.iter().any(|w| w.contains("no bid")));
    assert!(report.warnings.iter().any(|w| w.contains("crossed")));
    let events = all_events(&store, "q");
    assert_eq!(events.len(), 6);
    assert_eq!(
        events[0],
        MdEvent::new(EventKind::BestBid, A, 0)
            .with_price(px("99"))
            .with_qty(qty("7"))
            .with_exchange_ts(ns(0))
            .more_follows()
    );
    assert_eq!(
        events[1],
        MdEvent::new(EventKind::BestAsk, A, 0)
            .with_price(px("101"))
            .with_exchange_ts(ns(0))
    );
    assert_eq!(events[2].price(), None);
    assert_eq!(events[2].qty(), None);
}

#[test]
fn imported_and_captured_data_do_not_share_a_source() {
    let (dir, store) = store();
    capture(&store, "feed", &[trade(A, 1, "1", "1")]);
    let path = file(&dir, "a.csv", GOOD);
    let error = store
        .import(
            "feed",
            read_csv(&path, &minutes()).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap_err();
    assert!(matches!(error, DataError::SourceMismatch { .. }), "{error}");
    import(&store, "nse", &path, &minutes());
    assert!(matches!(
        apex_data::CaptureWriter::open(&store, "nse", Default::default()),
        Err(DataError::SourceMismatch { .. })
    ));
    assert!(matches!(
        store.replay_events("nse", &Window::all(), ids, |_, _| {}),
        Err(DataError::SourceMismatch { .. })
    ));
}

#[test]
fn bars_can_be_asked_for_by_instrument_size_and_time() {
    let (dir, store) = store();
    import(&store, "nse", &file(&dir, "a.csv", GOOD), &minutes());
    let second = Utc.with_ymd_and_hms(2026, 12, 7, 3, 46, 0).unwrap();
    let window = Window {
        from: Some(second),
        to: None,
    };
    let infy = equity("INFY");
    let found = store
        .read_bars("nse", Some(&infy), Some(BarSize::Seconds(60)), &window)
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].bar.open_time, second);
    for (instrument, size) in [(Some(equity("TCS")), None), (None, Some(BarSize::Day))] {
        let found = store
            .read_bars("nse", instrument.as_ref(), size, &Window::all())
            .unwrap();
        assert!(found.is_empty());
    }
}
