//! Corporate actions are applied when data is read; what is stored stays as it was.

mod common;

use apex_data::{
    read_csv, Adjustment, AmbiguousTime, BarColumns, BarSize, BarTiming, CorporateActions, CsvSpec,
    ImportOptions, InstrumentFrom, Layout, SimQuery, SimTime, Stamp, Store, StoredBar, TimeFormat,
    TimeSpec, Window,
};
use apex_md::{EventKind, MdEvent};
use apex_sim::{Data, InstrumentSpec};
use common::*;

const HEADER: &str = "instrument,ex_from,kind,new,old,amount,reference_close\n";

fn actions(dir: &TempDir, rows: &str) -> Result<CorporateActions, String> {
    let path = dir.join("actions.csv");
    std::fs::write(&path, format!("{HEADER}{rows}")).unwrap();
    CorporateActions::read(&path).map_err(|e| e.to_string())
}

/// A 1:1 bonus on INFY from 10:02, then a dividend of 5 on a close of 100 from 10:03.
const BOTH: &str = "EQ:XNSE:INFY,2026-12-07T15:32:00+05:30,split,2,1,,\n\
                    EQ:XNSE:INFY,2026-12-07T10:03:00Z,dividend,,,5,100\n";

fn imported() -> (TempDir, Store) {
    let (dir, store) = store();
    let mut text = String::from("key,time,o,h,l,c,v\n");
    for symbol in ["INFY", "TCS"] {
        for minute in 0..4 {
            text.push_str(&format!(
                "EQ:XNSE:{symbol},{},200,220,180,210,100\n",
                t(60 * minute).to_rfc3339()
            ));
        }
    }
    let path = dir.join("bars.csv");
    std::fs::write(&path, text).unwrap();
    let spec = CsvSpec::new(
        InstrumentFrom::Column("key".into()),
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
                volume: Some("v".into()),
            },
        },
    );
    store
        .import(
            "bars",
            read_csv(&path, &spec).unwrap(),
            &ImportOptions::default(),
        )
        .unwrap();
    (dir, store)
}

fn closes_and_volumes(bars: &[StoredBar], symbol: &str) -> Vec<(String, String)> {
    bars.iter()
        .filter(|row| row.instrument == equity(symbol))
        .map(|row| {
            (
                row.bar.close.to_string(),
                row.bar.volume.unwrap().to_string(),
            )
        })
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn earlier_bars_are_adjusted_on_the_way_out_and_nothing_stored_changes() {
    let (dir, store) = imported();
    let before = std::fs::read(segment(&store, "bars", 1)).unwrap();
    let adjustment = Adjustment::new(actions(&dir, BOTH).unwrap(), None);
    let mut bars = store.read_bars("bars", None, None, &Window::all()).unwrap();
    let raw = bars.clone();
    adjustment.bars(&mut bars).unwrap();
    // 210 halved for the bonus and then 95/100 for the dividend; the volume only for the bonus.
    assert_eq!(
        closes_and_volumes(&bars, "INFY"),
        pairs(&[
            ("99.75", "200"),
            ("99.75", "200"),
            ("199.5", "100"),
            ("210", "100")
        ])
    );
    assert_eq!(
        closes_and_volumes(&bars, "TCS"),
        closes_and_volumes(&raw, "TCS")
    );
    assert_eq!(bars[0].bar.high.to_string(), "104.5");
    assert_eq!(std::fs::read(segment(&store, "bars", 1)).unwrap(), before);
    assert_eq!(
        store.read_bars("bars", None, None, &Window::all()).unwrap(),
        raw
    );
}

#[test]
fn a_study_can_be_kept_from_knowing_later_actions() {
    let (dir, store) = imported();
    let actions = actions(&dir, BOTH).unwrap();
    let mut bars = store
        .read_bars("bars", Some(&equity("INFY")), None, &Window::all())
        .unwrap();
    // As known at 10:02:30, when only the bonus had happened.
    Adjustment::new(actions, Some(t(150)))
        .bars(&mut bars)
        .unwrap();
    assert_eq!(
        closes_and_volumes(&bars, "INFY"),
        pairs(&[
            ("105", "200"),
            ("105", "200"),
            ("210", "100"),
            ("210", "100")
        ])
    );
}

#[test]
fn the_simulator_can_be_fed_adjusted_bars() {
    let (dir, store) = imported();
    let mut query = SimQuery::new(SimTime::Exchange);
    query.adjustment = Some(Adjustment::new(actions(&dir, BOTH).unwrap(), None));
    let specs = [InstrumentSpec::equity(equity("INFY"), "INR", "free")];
    let feed = store.sim_feed("bars", &specs, &query).unwrap();
    let Data::Bar(first) = &feed.events[0].data else {
        panic!("{feed:?}");
    };
    assert_eq!(first.close, px("99.75"));
}

#[test]
fn prices_and_quantities_of_events_adjust_but_counts_do_not() {
    let dir = TempDir::new();
    let adjustment = Adjustment::new(
        actions(&dir, "EQ:XNSE:INFY,2026-12-07T11:00:00Z,split,5,1,,\n").unwrap(),
        None,
    );
    let infy = equity("INFY");
    let adjust = |event: MdEvent| adjustment.event(&infy, &event).unwrap();
    assert_eq!(adjust(trade(A, 1, "100", "3")), trade(A, 1, "20", "15"));
    // The quantity that closes a snapshot is a number of levels.
    let end = MdEvent::snapshot_end(A, 1, 4).with_recv_ts(ns(1));
    assert_eq!(adjust(end), end);
    let change = MdEvent::new(EventKind::ChangePct, A, 1)
        .with_price(px("2"))
        .with_recv_ts(ns(1));
    assert_eq!(adjust(change), change);
    let later = trade(A, 7_200, "100", "3");
    assert_eq!(adjust(later), later);
    // Without a time there is no telling which side of the action it is on.
    assert!(adjustment
        .event(
            &infy,
            &MdEvent::new(EventKind::LastPrice, A, 1).with_price(px("1"))
        )
        .is_err());
}

#[test]
fn an_actions_file_says_exactly_what_happened() {
    let dir = TempDir::new();
    for (rows, wanted) in [
        ("EQ:XNSE:INFY,2026-12-07,split,2,1,,\n", "offset"),
        ("INFY,2026-12-07T00:00:00Z,split,2,1,,\n", "key"),
        (
            "EQ:XNSE:INFY,2026-12-07T00:00:00Z,merger,2,1,,\n",
            "split or dividend",
        ),
        (
            "EQ:XNSE:INFY,2026-12-07T00:00:00Z,split,2,0,,\n",
            "positive",
        ),
        ("EQ:XNSE:INFY,2026-12-07T00:00:00Z,split,2,1,3,\n", "empty"),
        (
            "EQ:XNSE:INFY,2026-12-07T00:00:00Z,dividend,,,5,\n",
            "reference_close",
        ),
        (
            "EQ:XNSE:INFY,2026-12-07T00:00:00Z,dividend,,,100,100\n",
            "less than",
        ),
        (
            "EQ:XNSE:INFY,2026-12-07T00:00:00Z,split,2,1,,\n\
             EQ:XNSE:INFY,2026-12-07T05:30:00+05:30,split,2,1,,\n",
            "twice",
        ),
    ] {
        let error = actions(&dir, rows).unwrap_err();
        assert!(error.contains(wanted), "{rows}: {error}");
    }
    let path = dir.join("short.csv");
    std::fs::write(&path, "instrument,ex_from,kind,new,old\n").unwrap();
    assert!(CorporateActions::read(&path)
        .unwrap_err()
        .to_string()
        .contains("columns"));
}
