//! Retention: whole segments, only where a rule says, planned before anything is removed.

mod common;

use apex_data::{CaptureOptions, CatalogOptions, DataError, Grade, RetentionRule, Store};
use apex_md::MdEvent;
use common::*;
use std::time::Duration;

const DAY: i64 = 86_400;

fn age(source: &str, seconds: u64) -> RetentionRule {
    RetentionRule {
        source: source.into(),
        keep_for: Some(Duration::from_secs(seconds)),
        max_bytes: None,
    }
}

fn size(source: &str, bytes: u64) -> RetentionRule {
    RetentionRule {
        source: source.into(),
        keep_for: None,
        max_bytes: Some(bytes),
    }
}

/// One segment for each list of days.
fn days(store: &Store, source: &str, segments: &[&[i64]]) {
    let long = CaptureOptions {
        max_segment_span: Duration::from_secs(1_000 * DAY as u64),
        ..CaptureOptions::default()
    };
    for days in segments {
        let mut writer = writer(store, source, long);
        for day in *days {
            writer.append(&trade(A, day * DAY, "1", "1")).unwrap();
        }
        writer.close().unwrap();
    }
}

fn present(store: &Store, source: &str) -> Vec<u64> {
    (1..20)
        .filter(|number| segment(store, source, *number).exists())
        .collect()
}

fn listing(store: &Store) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut folders = vec![store.path().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                found.push((path, bytes));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn a_plan_names_what_is_wholly_old_and_changes_nothing() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0, 1], &[2, 9], &[3], &[10]]);
    days(&store, "other", &[&[0]]);
    let before = listing(&store);
    // Ten days after the first, keeping five.
    let plan = store
        .plan_retention(&[age("feed", 5 * DAY as u64)], t(10 * DAY))
        .unwrap();
    assert_eq!(listing(&store), before);
    let removed: Vec<_> = plan
        .remove
        .iter()
        .map(|one| (one.source.as_str(), one.segment, one.newest))
        .collect();
    // The second also holds the ninth day, so it stays whole.
    assert_eq!(
        removed,
        [
            ("feed", 1, t(DAY) + millisecond()),
            ("feed", 3, t(3 * DAY) + millisecond())
        ]
    );
    assert_eq!(plan.keep.len(), 2);
    assert!(plan.keep.iter().all(|one| one.source == "feed"));
}

fn millisecond() -> chrono::TimeDelta {
    chrono::TimeDelta::milliseconds(1)
}

#[test]
fn applying_removes_what_was_planned_and_remembers_it() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0], &[1], &[9]]);
    days(&store, "other", &[&[0]]);
    let plan = store
        .plan_retention(&[age("feed", 5 * DAY as u64)], t(10 * DAY))
        .unwrap();
    let removed = store.apply_retention(&plan).unwrap();
    assert_eq!(removed, plan.remove);
    assert_eq!(present(&store, "feed"), [3]);
    assert_eq!(present(&store, "other"), [1]);
    let log = std::fs::read_to_string(store.path().join("retention.log")).unwrap();
    assert_eq!(log.lines().count(), 2);
    let catalog = store.catalog(&CatalogOptions::default()).unwrap();
    let feed = &catalog.sources[0];
    assert_eq!(feed.removed_by_retention, 2);
    assert!(!feed.problems.iter().any(|p| p.contains("missing")));
    assert_eq!(replay(&store, "feed").0, [trade(A, 9 * DAY, "1", "1")]);
}

#[test]
fn a_removed_number_is_never_used_again() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0], &[1]]);
    let plan = store
        .plan_retention(&[age("feed", 1)], t(10 * DAY))
        .unwrap();
    store.apply_retention(&plan).unwrap();
    assert_eq!(present(&store, "feed"), Vec::<u64>::new());
    let source = &store.catalog(&CatalogOptions::default()).unwrap().sources[0];
    assert_eq!((source.segments, source.grade), (0, Grade::Ok));
    days(&store, "feed", &[&[10]]);
    assert_eq!(present(&store, "feed"), [3]);
}

#[test]
fn a_size_limit_takes_the_oldest_first() {
    let (_dir, store) = store();
    // The second segment holds the oldest data.
    days(&store, "feed", &[&[5], &[1], &[7]]);
    let one = std::fs::metadata(segment(&store, "feed", 1)).unwrap().len();
    let plan = store
        .plan_retention(&[size("feed", 2 * one + one / 2)], t(10 * DAY))
        .unwrap();
    assert_eq!(
        plan.remove.iter().map(|r| r.segment).collect::<Vec<_>>(),
        [2]
    );
    let plan = store
        .plan_retention(&[size("feed", 0)], t(10 * DAY))
        .unwrap();
    assert_eq!(
        plan.remove.iter().map(|r| r.segment).collect::<Vec<_>>(),
        [2, 1, 3]
    );
}

#[test]
fn unfinished_damaged_and_timeless_segments_are_kept() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0]]);
    capture(&store, "feed", &[MdEvent::book_reset(A)]);
    days(&store, "feed", &[&[0]]);
    let mut open = writer(&store, "feed", CaptureOptions::default());
    open.append(&trade(A, 0, "1", "1")).unwrap();
    open.sync().unwrap();
    let path = segment(&store, "feed", 3);
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    bytes.push(0);
    std::fs::write(&path, bytes).unwrap();
    // While the writer is still at work.
    let plan = store
        .plan_retention(&[size("feed", 0)], t(10 * DAY))
        .unwrap();
    assert_eq!(
        plan.remove.iter().map(|r| r.segment).collect::<Vec<_>>(),
        [1]
    );
    let reasons: Vec<_> = plan.keep.iter().map(|k| (k.segment, &k.reason)).collect();
    assert!(reasons[0].1.contains("no time"), "{reasons:?}");
    assert!(reasons[1].1.contains("damaged"), "{reasons:?}");
    assert!(reasons[2].1.contains("not sealed"), "{reasons:?}");
    store.apply_retention(&plan).unwrap();
    assert_eq!(present(&store, "feed"), [2, 3, 4]);
    open.close().unwrap();
}

#[test]
fn a_plan_that_no_longer_fits_removes_nothing() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0], &[1]]);
    let plan = store
        .plan_retention(&[age("feed", 1)], t(10 * DAY))
        .unwrap();
    // Another segment has taken the second one's place.
    let first = std::fs::read(segment(&store, "feed", 1)).unwrap();
    std::fs::write(segment(&store, "feed", 2), first).unwrap();
    assert!(store.apply_retention(&plan).is_err());
    assert_eq!(present(&store, "feed"), [1, 2]);
    assert!(!store.path().join("retention.log").exists());
}

#[test]
fn a_half_written_log_line_is_written_over() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0]]);
    let log = store.path().join("retention.log");
    std::fs::write(&log, "{\"source\":\"fee").unwrap();
    let plan = store
        .plan_retention(&[age("feed", 1)], t(10 * DAY))
        .unwrap();
    store.apply_retention(&plan).unwrap();
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 1);
    let catalog = store.catalog(&CatalogOptions::default()).unwrap();
    assert_eq!(catalog.sources[0].removed_by_retention, 1);
}

#[test]
fn a_rule_must_mean_something() {
    let (_dir, store) = store();
    days(&store, "feed", &[&[0]]);
    let refused = |rules: &[RetentionRule]| store.plan_retention(rules, t(0)).unwrap_err();
    assert!(matches!(refused(&[age("fed", 1)]), DataError::NoSource(_)));
    let empty = RetentionRule {
        source: "feed".into(),
        keep_for: None,
        max_bytes: None,
    };
    assert!(matches!(refused(&[empty]), DataError::Invalid(_)));
    assert!(matches!(
        refused(&[age("feed", 1), size("feed", 1)]),
        DataError::Invalid(_)
    ));
    assert!(store.plan_retention(&[], t(0)).unwrap().remove.is_empty());
}
