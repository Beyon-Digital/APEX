//! The catalog: what is held, from when to when, what is missing and what is doubtful.

mod common;

use apex_data::{
    read_csv, AmbiguousTime, BarColumns, BarSize, BarTiming, CaptureOptions, CatalogOptions,
    Content, CsvSpec, Gap, GapKind, Grade, ImportOptions, InstrumentFrom, Layout, Origin,
    SourceEntry, Stamp, Store, TimeFormat, TimeSpec,
};
use apex_md::{MdEvent, Side};
use common::*;
use std::time::Duration;

fn catalog(store: &Store) -> Vec<SourceEntry> {
    store.catalog(&CatalogOptions::default()).unwrap().sources
}

fn only(store: &Store) -> SourceEntry {
    let mut sources = catalog(store);
    assert_eq!(sources.len(), 1);
    sources.remove(0)
}

fn gap(kind: GapKind, from: i64, to: i64) -> Gap {
    Gap {
        kind,
        from: t(from),
        to: t(to),
    }
}

#[test]
fn a_clean_capture_is_listed_by_instrument_with_its_range() {
    let (_dir, store) = store();
    capture(
        &store,
        "feed",
        &[
            trade(A, 1, "1", "1"),
            trade(B, 2, "2", "1"),
            trade(A, 30, "3", "1"),
        ],
    );
    let source = only(&store);
    assert_eq!(source.name, "feed");
    assert_eq!(
        (source.origin, source.content),
        (Some(Origin::Capture), Some(Content::Events))
    );
    assert_eq!((source.segments, source.grade), (1, Grade::Ok));
    assert_eq!(source.problems, Vec::<String>::new());
    assert!(source.bytes > 0);
    let [infy, tcs] = &source.instruments[..] else {
        panic!("{source:?}");
    };
    assert_eq!(infy.instrument, equity("INFY"));
    assert_eq!((infy.records, infy.trades, infy.book_events), (2, 2, 0));
    assert_eq!((infy.first, infy.last), (Some(t(1)), Some(t(30))));
    assert_eq!((tcs.records, tcs.first), (1, Some(t(2))));
    assert!(infy.gaps.is_empty());
}

#[test]
fn silences_lost_book_updates_and_restarts_are_gaps() {
    let (_dir, store) = store();
    let at = |event: MdEvent, second| event.with_exchange_ts(ns(second)).with_recv_ts(ns(second));
    let delta = |seq, second| {
        at(
            MdEvent::delta(A, seq, Side::Bid, px("100"), qty("1")),
            second,
        )
    };
    let snapshot = |seq, second| {
        [
            at(MdEvent::snapshot_begin(A, seq), second),
            at(
                MdEvent::snapshot_level(A, seq, Side::Ask, px("101"), qty("1")),
                second,
            ),
            at(MdEvent::snapshot_end(A, seq, 1), second),
        ]
    };
    let mut first = snapshot(1, 0).to_vec();
    // 3 is missing.
    first.extend([delta(2, 1), delta(4, 2)]);
    first.extend(snapshot(10, 3));
    // Silent for 100 s.
    first.push(delta(11, 103));
    capture(&store, "depth", &first);
    capture(&store, "depth", &snapshot(1, 200));
    let source = only(&store);
    let book = &source.instruments[0];
    assert_eq!(
        book.gaps,
        [
            gap(GapKind::Sequence, 1, 2),
            gap(GapKind::Silence, 3, 103),
            gap(GapKind::CaptureRestart, 103, 200),
        ]
    );
    assert_eq!(book.gap_count, 3);
    assert_eq!(book.book_events, 12);
    assert_eq!(source.grade, Grade::Warnings);
}

#[test]
fn doubtful_times_and_books_are_counted() {
    let (_dir, store) = store();
    let crossed = [
        MdEvent::snapshot_begin(A, 1),
        MdEvent::snapshot_level(A, 1, Side::Bid, px("102"), qty("1")),
        MdEvent::snapshot_level(A, 1, Side::Ask, px("101"), qty("1")),
        MdEvent::snapshot_end(A, 1, 2).with_recv_ts(ns(9)),
    ];
    let mut events = vec![
        trade(A, 5, "1", "1"),
        // The venue's clock goes back; ours does not.
        trade(A, 4, "1", "1").with_recv_ts(ns(6)),
        // A delta before any snapshot of its book.
        MdEvent::delta(B, 7, Side::Bid, px("1"), qty("1")).with_recv_ts(ns(8)),
    ];
    events.extend(crossed);
    capture(&store, "feed", &events);
    let source = only(&store);
    let infy = &source.instruments[0].quality;
    assert_eq!(
        (infy.exchange_time_backwards, infy.receive_time_backwards),
        (1, 0)
    );
    assert_eq!((infy.crossed_books, infy.without_exchange_time), (1, 4));
    assert_eq!(source.instruments[1].quality.deltas_without_a_book, 1);
    assert_eq!(source.grade, Grade::Warnings);
}

fn bars_spec(size: u32, volume: bool) -> CsvSpec {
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
                size: BarSize::Seconds(size),
                stamp: Stamp::Open,
            },
            columns: BarColumns {
                open: "p".into(),
                high: "q".into(),
                low: "r".into(),
                close: "s".into(),
                volume: volume.then(|| "v".into()),
            },
        },
    )
}

fn import(dir: &TempDir, store: &Store, seconds: &[i64], size: u32, volume: Option<&str>) {
    let mut text = String::from("time,p,q,r,s,v\n");
    for second in seconds {
        let volume_text = volume.unwrap_or("");
        text.push_str(&format!(
            "{},1,1,1,1,{volume_text}\n",
            t(*second).to_rfc3339()
        ));
    }
    let path = dir.join(&format!("{}-{size}.csv", seconds[0]));
    std::fs::write(&path, text).unwrap();
    let parsed = read_csv(&path, &bars_spec(size, volume.is_some())).unwrap();
    let report = store
        .import("bars", parsed, &ImportOptions::default())
        .unwrap();
    assert!(report.refusals.is_empty(), "{report:?}");
}

#[test]
fn bars_are_listed_by_size_with_the_times_that_have_none() {
    let (dir, store) = store();
    // A later stretch imported first: the order of import is not a fault.
    import(&dir, &store, &[600, 660], 60, Some("5"));
    import(&dir, &store, &[0, 60, 180], 60, Some("0"));
    import(&dir, &store, &[0], 300, None);
    let source = only(&store);
    assert_eq!((source.segments, source.grade), (3, Grade::Ok));
    let [one, five] = &source.instruments[..] else {
        panic!("{source:?}");
    };
    assert_eq!(one.size, Some(BarSize::Seconds(60)));
    assert_eq!(
        (one.records, one.first, one.last),
        (5, Some(t(0)), Some(t(720)))
    );
    assert_eq!(
        one.gaps,
        [
            gap(GapKind::NoBars, 120, 180),
            gap(GapKind::NoBars, 240, 600)
        ]
    );
    assert_eq!(one.quality.zero_volume, 3);
    assert_eq!(five.size, Some(BarSize::Seconds(300)));
    assert_eq!(five.quality.without_volume, 1);
    let wide = CatalogOptions {
        bar_gap: Duration::from_secs(100),
        ..CatalogOptions::default()
    };
    let found = store.catalog(&wide).unwrap();
    assert_eq!(found.sources[0].instruments[0].gap_count, 1);
}

#[test]
fn damage_missing_segments_and_recovered_ends_are_said() {
    let (_dir, store) = store();
    for second in [1, 2, 3, 4] {
        capture(&store, "feed", &[trade(A, second, "1", "1")]);
    }
    // A writer that stopped, with a torn end.
    let mut open = writer(&store, "feed", CaptureOptions::default());
    open.append(&trade(A, 5, "1", "1")).unwrap();
    open.append(&trade(A, 6, "1", "1")).unwrap();
    drop(open);
    let path = segment(&store, "feed", 5);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();
    let source = only(&store);
    assert_eq!(source.grade, Grade::Warnings);
    assert!(source.problems[0].contains("segment 5 is not sealed"));

    writer(&store, "feed", CaptureOptions::default())
        .close()
        .unwrap();
    let source = only(&store);
    assert!(
        source.problems[0].starts_with("segment 5 had ")
            && source.problems[0].contains("quarantine"),
        "{:?}",
        source.problems
    );

    std::fs::remove_file(segment(&store, "feed", 2)).unwrap();
    let source = only(&store);
    assert!(source.problems.iter().any(|p| p == "segment 2 is missing"));

    let path = segment(&store, "feed", 3);
    let mut bytes = std::fs::read(&path).unwrap();
    let middle = frames(&bytes)[1].0;
    bytes[middle + 16] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    let source = only(&store);
    assert_eq!(source.grade, Grade::Damaged);
    assert!(source
        .problems
        .iter()
        .any(|p| p.starts_with("segment 3 is damaged")));
    // The segments that verify are still listed.
    assert_eq!(source.instruments[0].records, 3);
}
