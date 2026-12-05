//! Capture segments: exact replay, rotation, torn ends and damage.

mod common;

use apex_data::{CaptureOptions, CaptureWriter, DataError, Store, Window};
use apex_md::{EventKind, MdEvent, Side};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use common::*;
use std::time::Duration;

/// Every kind of event, with and without each optional part.
fn varied() -> Vec<MdEvent> {
    let huge = Px::from_raw(i128::MAX);
    vec![
        trade(A, 1, "1500.05", "10"),
        MdEvent::new(EventKind::BestBid, A, 2).with_recv_ts(ns(2)),
        MdEvent::new(EventKind::BestAsk, B, 3)
            .with_price(px("-0.000000000001"))
            .with_exchange_ts(ns(3))
            .more_follows(),
        MdEvent::new(EventKind::LastPrice, B, u64::MAX).with_price(huge),
        MdEvent::new(EventKind::DayVolume, A, 5).with_qty(Qty::from_raw(i128::MIN)),
        MdEvent::new(EventKind::DayOpen, A, 6).with_price(Px::ZERO),
        MdEvent::new(EventKind::ChangePct, A, 7).with_price(px("-2.5")),
        MdEvent::delta(A, 8, Side::Ask, px("1501"), Qty::ZERO),
        MdEvent::book_reset(A),
        MdEvent::snapshot_begin(A, 9),
        MdEvent::snapshot_level(A, 9, Side::Bid, px("1499"), qty("0.00000001")),
        MdEvent::snapshot_end(A, 9, 1).with_recv_ts(u64::MAX),
    ]
}

#[test]
fn what_was_captured_is_replayed_exactly() {
    let (_dir, store) = store();
    capture(&store, "feed", &varied());
    let (events, report) = replay(&store, "feed");
    assert_eq!(events, varied());
    assert_eq!(report.records, 12);
    assert_eq!(report.left_out, 0);
    assert_eq!(report.unfinished, None);
}

#[test]
fn replay_names_instruments_by_key_and_can_leave_some_out() {
    let (_dir, store) = store();
    capture(
        &store,
        "feed",
        &[trade(A, 1, "10", "1"), trade(B, 2, "20", "1")],
    );
    let mut seen = Vec::new();
    let report = store
        .replay_events(
            "feed",
            &Window::all(),
            |key| (key == &equity("TCS")).then_some(InstrumentId(99)),
            |key, event| seen.push((key.clone(), event.instrument(), event.price())),
        )
        .unwrap();
    assert_eq!(
        seen,
        [(equity("TCS"), InstrumentId(99), Some(px("20")))]
    );
    assert_eq!((report.records, report.left_out), (1, 1));
}

#[test]
fn a_window_takes_from_its_start_up_to_but_not_its_end() {
    let (_dir, store) = store();
    let untimed = MdEvent::book_reset(A);
    let events = [
        trade(A, 1, "1", "1"),
        trade(A, 2, "2", "1"),
        // It has no time of its own and goes with the event before it.
        untimed,
        trade(A, 3, "3", "1"),
    ];
    capture(&store, "feed", &events);
    let mut seen = Vec::new();
    let window = Window {
        from: Some(t(2)),
        to: Some(t(3)),
    };
    store
        .replay_events("feed", &window, ids, |_, event| seen.push(*event))
        .unwrap();
    assert_eq!(seen, [events[1], untimed]);
}

#[test]
fn segments_rotate_by_size_and_by_time_and_replay_as_one() {
    for options in [
        CaptureOptions {
            max_segment_bytes: 700,
            ..CaptureOptions::default()
        },
        CaptureOptions {
            max_segment_span: Duration::from_secs(4),
            ..CaptureOptions::default()
        },
    ] {
        let (_dir, store) = store();
        let events: Vec<_> = (0..30).map(|i| trade(A, i, "100", "1")).collect();
        let mut writer = writer(&store, "feed", options);
        for event in &events {
            writer.append(event).unwrap();
        }
        writer.close().unwrap();
        assert!(segment(&store, "feed", 3).exists());
        assert_eq!(replay(&store, "feed").0, events);
    }
}

#[test]
fn a_writer_that_writes_nothing_leaves_no_segment() {
    let (_dir, store) = store();
    writer(&store, "feed", CaptureOptions::default())
        .close()
        .unwrap();
    assert!(!segment(&store, "feed", 1).exists());
}

#[test]
fn synced_events_can_be_read_while_the_segment_is_open() {
    let (_dir, store) = store();
    let mut writer = writer(&store, "feed", CaptureOptions::default());
    writer.append(&trade(A, 1, "1", "1")).unwrap();
    writer.sync().unwrap();
    let (events, report) = replay(&store, "feed");
    assert_eq!(events, [trade(A, 1, "1", "1")]);
    let unfinished = report.unfinished.unwrap();
    assert_eq!((unfinished.segment, unfinished.bytes), (1, 0));
}

fn three() -> [MdEvent; 3] {
    [
        trade(A, 1, "1", "1"),
        trade(A, 2, "2", "1"),
        trade(A, 3, "3", "1"),
    ]
}

/// A segment left open by a writer that stopped without closing.
fn crashed() -> (TempDir, Store, Vec<u8>) {
    let (dir, store) = store();
    let mut writer = writer(&store, "feed", CaptureOptions::default());
    for event in three() {
        writer.append(&event).unwrap();
    }
    drop(writer);
    let bytes = std::fs::read(segment(&store, "feed", 1)).unwrap();
    (dir, store, bytes)
}

#[test]
fn a_torn_end_is_read_up_to_the_last_whole_frame_then_cut_and_kept() {
    let (_dir, _store, whole) = crashed();
    let (start, length) = *frames(&whole).last().unwrap();
    assert_eq!(start + length, whole.len());
    // Cut anywhere inside the last frame.
    for kept in 1..length {
        let (_dir, store, mut bytes) = crashed();
        let path = segment(&store, "feed", 1);
        let last = frames(&bytes).last().unwrap().0;
        bytes.truncate(last + kept);
        std::fs::write(&path, &bytes).unwrap();

        let (events, report) = replay(&store, "feed");
        assert_eq!(events, three()[..2], "cut after {kept}");
        assert_eq!(report.unfinished.unwrap().bytes, kept as u64);
        // Reading changes nothing.
        assert_eq!(std::fs::read(&path).unwrap(), bytes);

        let mut writer = writer(&store, "feed", CaptureOptions::default());
        let recovery = writer.recoveries()[0].clone();
        assert_eq!((recovery.segment, recovery.bytes), (1, kept as u64));
        let aside = std::fs::read(recovery.quarantine.unwrap()).unwrap();
        assert_eq!(aside, bytes[last..]);
        writer.append(&trade(A, 9, "9", "1")).unwrap();
        writer.close().unwrap();
        let (events, report) = replay(&store, "feed");
        assert_eq!(events, [three()[0], three()[1], trade(A, 9, "9", "1")]);
        assert_eq!(report.unfinished, None);
    }
}

#[test]
fn zeros_or_a_wild_length_at_the_end_are_a_torn_end() {
    let (_dir, _store, whole) = crashed();
    let (last, _) = *frames(&whole).last().unwrap();
    let padded = [whole.clone(), vec![0; 4096]].concat();
    let mut wild = whole.clone();
    wild[last + 11..last + 15].copy_from_slice(&u32::MAX.to_le_bytes());
    for (bytes, events) in [(padded, 3), (wild, 2)] {
        let (_dir, store, _) = crashed();
        std::fs::write(segment(&store, "feed", 1), bytes).unwrap();
        let (read, report) = replay(&store, "feed");
        assert_eq!(read, three()[..events]);
        assert!(report.unfinished.unwrap().bytes > 0);
        writer(&store, "feed", CaptureOptions::default())
            .close()
            .unwrap();
        assert_eq!(replay(&store, "feed").1.unfinished, None);
    }
}

fn assert_corrupt(store: &Store, segment_number: u64) {
    let path = segment(store, "feed", segment_number);
    let before = std::fs::read(&path).unwrap();
    let mut seen = 0;
    let error = store
        .replay_events("feed", &Window::all(), ids, |_, _| seen += 1)
        .unwrap_err();
    assert!(
        matches!(error, DataError::Corrupt { segment, .. } if segment == segment_number),
        "{error}"
    );
    assert_eq!(seen, 0, "nothing is handed over from a damaged source");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

fn assert_writer_refuses(store: &Store) {
    let error = CaptureWriter::open(store, "feed", CaptureOptions::default())
        .err()
        .expect("opening must fail");
    assert!(matches!(error, DataError::Corrupt { .. }), "{error}");
}

#[test]
fn damage_with_good_frames_after_it_is_corruption_and_nothing_is_cut() {
    let (_dir, _store, whole) = crashed();
    let middle = frames(&whole)[3];
    // The marker, the kind, the index, the length, the payload and the checksum.
    for offset in [0, 2, 3, 11, 20, middle.1 - 1] {
        let (_dir, store, mut bytes) = crashed();
        bytes[middle.0 + offset] ^= 0x40;
        std::fs::write(segment(&store, "feed", 1), &bytes).unwrap();
        assert_corrupt(&store, 1);
        assert_writer_refuses(&store);
        assert_eq!(std::fs::read(segment(&store, "feed", 1)).unwrap(), bytes);
    }
}

#[test]
fn a_frame_removed_from_the_middle_is_corruption() {
    let (_dir, store, bytes) = crashed();
    let (start, length) = frames(&bytes)[3];
    let without = [&bytes[..start], &bytes[start + length..]].concat();
    std::fs::write(segment(&store, "feed", 1), without).unwrap();
    assert_corrupt(&store, 1);
}

#[test]
fn a_sealed_segment_takes_nothing_after_its_seal() {
    let (_dir, store) = store();
    capture(&store, "feed", &three());
    let path = segment(&store, "feed", 1);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.push(0);
    std::fs::write(&path, bytes).unwrap();
    assert_corrupt(&store, 1);
    assert_writer_refuses(&store);
}

#[test]
fn only_the_last_segment_may_be_unfinished() {
    let (_dir, store) = store();
    capture(&store, "feed", &three());
    capture(&store, "feed", &three());
    let path = segment(&store, "feed", 1);
    let bytes = std::fs::read(&path).unwrap();
    // Without its seal, and cut inside its last event.
    let seal = frames(&bytes).last().unwrap().0;
    for length in [seal, seal - 5] {
        std::fs::write(&path, &bytes[..length]).unwrap();
        assert_corrupt(&store, 1);
    }
}

#[test]
fn an_instrument_must_be_named_before_it_is_captured() {
    let (_dir, store) = store();
    let mut writer = writer(&store, "feed", CaptureOptions::default());
    let unknown = trade(InstrumentId(50), 1, "1", "1");
    assert!(matches!(
        writer.append(&unknown),
        Err(DataError::UnknownInstrument(50))
    ));
    // One id, one key.
    assert!(writer.register(A, equity("WIPRO")).is_err());
    assert!(writer.register(InstrumentId(50), equity("INFY")).is_err());
    writer.register(A, equity("INFY")).unwrap();
    writer.append(&trade(A, 1, "1", "1")).unwrap();
}

#[test]
fn a_source_has_one_writer() {
    let (_dir, store) = store();
    let first = writer(&store, "feed", CaptureOptions::default());
    assert!(matches!(
        CaptureWriter::open(&store, "feed", CaptureOptions::default()),
        Err(DataError::Locked(_))
    ));
    drop(first);
    writer(&store, "feed", CaptureOptions::default());
}

#[test]
fn only_a_folder_made_for_it_is_a_store() {
    let dir = TempDir::new();
    assert!(matches!(
        Store::open(&dir.join("absent")),
        Err(DataError::NotAStore(_))
    ));
    std::fs::write(dir.join("notes.txt"), "mine").unwrap();
    assert!(matches!(
        Store::create(dir.path()),
        Err(DataError::NotAStore(_))
    ));
    assert!(Store::open(dir.path()).is_err());
    let made = Store::create(&dir.join("fresh")).unwrap();
    Store::open(made.path()).unwrap();
    // Creating it again just opens it.
    Store::create(made.path()).unwrap();
}

#[test]
fn a_source_name_cannot_leave_the_store() {
    let (_dir, store) = store();
    for name in ["", "..", "../x", "a/b", "A", ".hidden", &"x".repeat(65)] {
        assert!(
            matches!(
                CaptureWriter::open(&store, name, CaptureOptions::default()),
                Err(DataError::SourceName(_))
            ),
            "{name:?}"
        );
    }
}

#[test]
fn a_source_that_is_not_there_is_an_error() {
    let (_dir, store) = store();
    assert!(matches!(
        store.replay_events("nothing", &Window::all(), ids, |_, _| {}),
        Err(DataError::NoSource(_))
    ));
}
