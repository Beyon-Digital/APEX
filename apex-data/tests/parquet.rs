//! Parquet for research: exact out, exact back, and adjusted data never mistaken for raw.

mod common;

use apex_data::{
    read_csv, read_parquet, Adjustment, AmbiguousTime, BarColumns, BarSize, BarTiming,
    CorporateActions, CsvSpec, DataError, ExportQuery, ImportOptions, InstrumentFrom, Layout,
    Stamp, Store, TimeFormat, TimeSpec, Window,
};
use apex_md::{EventKind, MdEvent, Side};
use apex_model::{Px, Qty};
use common::*;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::record::Field;
use std::path::Path;

fn bars_store() -> (TempDir, Store) {
    let (dir, store) = store();
    for (name, volume, text) in [
        (
            "with",
            true,
            "t,o,h,l,c,v\n\
             2026-12-07T10:00:00Z,100.000000000001,101,99,100,0.00000001\n\
             2026-12-07T10:01:00Z,100,101,99,100,12\n",
        ),
        (
            "without",
            false,
            "t,o,h,l,c,v\n2026-12-07T10:02:00Z,5,5,5,5,\n",
        ),
    ] {
        let path = dir.join(&format!("{name}.csv"));
        std::fs::write(&path, text).unwrap();
        let spec = CsvSpec::new(
            InstrumentFrom::Key(equity("INFY")),
            TimeSpec {
                columns: vec!["t".into()],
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
        );
        let report = store
            .import(
                "bars",
                read_csv(&path, &spec).unwrap(),
                &ImportOptions::default(),
            )
            .unwrap();
        assert!(report.refusals.is_empty(), "{report:?}");
    }
    (dir, store)
}

fn import(store: &Store, source: &str, path: &Path) -> apex_data::ImportReport {
    store
        .import(
            source,
            read_parquet(path).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap()
}

#[test]
fn bars_go_out_and_come_back_exactly() {
    let (dir, store) = bars_store();
    let file = dir.join("bars.parquet");
    let report = store
        .export_parquet("bars", &ExportQuery::default(), &file)
        .unwrap();
    assert_eq!(report.rows, 3);
    let report = import(&store, "again", &file);
    assert!(report.refusals.is_empty(), "{report:?}");
    assert_eq!((report.rows, report.accepted), (3, 3));
    let read = |source| store.read_bars(source, None, None, &Window::all()).unwrap();
    assert_eq!(read("again"), read("bars"));
    assert_eq!(read("again")[2].bar.volume, None);
    // The same file is not taken twice.
    assert!(!import(&store, "again", &file).refusals.is_empty());
}

fn events() -> Vec<MdEvent> {
    vec![
        MdEvent::snapshot_begin(A, 1).with_recv_ts(ns(1)),
        MdEvent::snapshot_level(A, 1, Side::Bid, px("99.5"), qty("0.00000001")),
        MdEvent::snapshot_end(A, 1, 1),
        trade(B, 2, "-3.25", "10"),
        // The venue's clock goes back; the order of capture is what is kept.
        trade(B, 1, "1", "1"),
        MdEvent::new(EventKind::BestAsk, A, u64::MAX).with_exchange_ts(ns(3)),
        MdEvent::new(EventKind::DayVolume, A, 0)
            .with_qty(Qty::from_raw(-10_i128.pow(37)))
            .more_follows(),
        MdEvent::book_reset(A),
    ]
}

#[test]
fn captured_events_go_out_and_come_back_in_the_same_order() {
    let (dir, store) = store();
    capture(&store, "feed", &events());
    let file = dir.join("events.parquet");
    store
        .export_parquet("feed", &ExportQuery::default(), &file)
        .unwrap();
    let report = import(&store, "copy", &file);
    assert!(report.refusals.is_empty(), "{report:?}");
    assert_eq!(replay(&store, "copy").0, events());
    let query = ExportQuery {
        instrument: Some(equity("TCS")),
        ..ExportQuery::default()
    };
    let one = dir.join("tcs.parquet");
    assert_eq!(store.export_parquet("feed", &query, &one).unwrap().rows, 2);
}

#[test]
fn what_parquet_cannot_hold_exactly_is_not_exported() {
    for event in [
        trade(A, 1, "1", "1").with_price(Px::from_raw(10_i128.pow(38))),
        trade(A, 1, "1", "1").with_recv_ts(u64::MAX),
    ] {
        let (dir, store) = store();
        capture(&store, "feed", &[event]);
        let file = dir.join("out.parquet");
        let error = store
            .export_parquet("feed", &ExportQuery::default(), &file)
            .unwrap_err();
        assert!(matches!(error, DataError::Invalid(_)), "{error}");
        assert!(!file.exists());
    }
}

#[test]
fn an_export_never_replaces_a_file() {
    let (dir, store) = bars_store();
    let file = dir.join("mine.parquet");
    std::fs::write(&file, "mine").unwrap();
    assert!(store
        .export_parquet("bars", &ExportQuery::default(), &file)
        .is_err());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "mine");
}

/// The named column of every row.
fn column(path: &Path, name: &str) -> Vec<Field> {
    let reader = SerializedFileReader::new(std::fs::File::open(path).unwrap()).unwrap();
    reader
        .get_row_iter(None)
        .unwrap()
        .map(|row| {
            let row = row.unwrap();
            let found = row
                .get_column_iter()
                .find(|(column, _)| *column == name)
                .unwrap()
                .1
                .clone();
            found
        })
        .collect()
}

#[test]
fn adjusted_data_is_marked_and_cannot_come_back_as_raw() {
    let (dir, store) = bars_store();
    let actions = dir.join("actions.csv");
    std::fs::write(
        &actions,
        "instrument,ex_from,kind,new,old,amount,reference_close\n\
         EQ:XNSE:INFY,2026-12-07T10:02:00Z,split,2,1,,\n",
    )
    .unwrap();
    let query = ExportQuery {
        adjustment: Some(Adjustment::new(
            CorporateActions::read(&actions).unwrap(),
            None,
        )),
        ..ExportQuery::default()
    };
    let file = dir.join("adjusted.parquet");
    store.export_parquet("bars", &query, &file).unwrap();
    let closes: Vec<i128> = column(&file, "close")
        .into_iter()
        .map(|field| match field {
            Field::Decimal(decimal) => i128::from_be_bytes(decimal.data().try_into().unwrap()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(closes, [px("50").raw(), px("50").raw(), px("5").raw()]);
    let error = read_parquet(&file).unwrap_err();
    assert!(error.to_string().contains("adjusted"), "{error}");
}

#[test]
fn only_apex_files_are_read() {
    use parquet::file::properties::WriterProperties;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::parser::parse_message_type;
    let dir = TempDir::new();
    let path = dir.join("other.parquet");
    let schema = parse_message_type("message other { required int64 close; }").unwrap();
    let file = std::fs::File::create(&path).unwrap();
    SerializedFileWriter::new(file, schema.into(), WriterProperties::default().into())
        .unwrap()
        .close()
        .unwrap();
    let error = read_parquet(&path).unwrap_err();
    assert!(error.to_string().contains("apex.schema"), "{error}");
    std::fs::write(&path, "not parquet at all").unwrap();
    assert!(read_parquet(&path).is_err());
}
