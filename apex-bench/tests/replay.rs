//! The replay latency measurement. It checks what must hold on any machine (nothing lost, books
//! right) and prints the latencies. It fails on them only with `APEX_BENCH_ENFORCE=1`, for a quiet
//! dedicated machine.

use apex_bench::{
    apply_cost, generate, replay, ReplayConfig, Summary, SynthConfig, TARGET_P50_NS, TARGET_P99_NS,
};
use apex_md::{EventKind, Idle};
use std::time::Duration;

fn small() -> SynthConfig {
    SynthConfig {
        instruments: 4,
        depth: 20,
        events: 20_000,
        seed: 7,
    }
}

#[test]
fn percentiles_are_nearest_rank() {
    let mut samples: Vec<u64> = (1..=1_000).rev().collect();
    let summary = Summary::of(&mut samples).unwrap();
    assert_eq!(
        (
            summary.count,
            summary.p50,
            summary.p99,
            summary.p999,
            summary.max
        ),
        (1_000, 500, 990, 999, 1_000)
    );
    let one = Summary::of(&mut [42]).unwrap();
    assert_eq!((one.p50, one.p99, one.max), (42, 42, 42));
    assert_eq!(Summary::of(&mut []), None);
}

#[test]
fn the_target_is_both_percentiles() {
    let summary = |p50, p99| Summary {
        count: 1,
        p50,
        p99,
        p999: p99,
        max: p99,
    };
    assert_eq!((TARGET_P50_NS, TARGET_P99_NS), (20_000, 100_000));
    assert!(summary(20_000, 100_000).meets_target());
    assert!(!summary(20_001, 100_000).meets_target());
    assert!(!summary(20_000, 100_001).meets_target());
}

#[test]
fn the_synthetic_stream_is_repeatable() {
    let a = generate(small());
    let b = generate(small());
    assert_eq!(a.warmup, b.warmup);
    assert_eq!(a.events, b.events);
    assert_eq!(a.events.len(), 20_000);
    assert_ne!(
        generate(SynthConfig { seed: 8, ..small() }).events,
        a.events
    );
    let kinds = |kind| a.events.iter().filter(|e| e.kind() == kind).count();
    assert!(kinds(EventKind::BookDelta) > 10_000);
    assert!(kinds(EventKind::Trade) > 1_000);
}

#[test]
fn a_replay_loses_nothing_and_leaves_the_books_right() {
    let stream = generate(small());
    let report = replay(
        &stream,
        ReplayConfig {
            rate_per_sec: Some(100_000),
            // Kind to a shared runner; the release binary also measures spinning.
            idle: Idle::Backoff {
                sleep: Duration::from_micros(20),
            },
            ring_capacity: 4_096,
        },
    )
    .unwrap();
    assert_eq!(report.event_to_handler.count, 20_000);
    let deltas = stream
        .events
        .iter()
        .filter(|e| e.kind() == EventKind::BookDelta)
        .count();
    assert_eq!(report.book_update.count, deltas);
    assert_eq!(report.snapshots_requested, 0);
    assert_eq!(report.books, stream.books);
    let cost = apply_cost(&stream);
    assert_eq!(cost.count, deltas);

    println!("event to handler: {}", report.event_to_handler);
    println!("event to updated book: {}", report.book_update);
    println!("applying a delta: {cost}");
    println!(
        "within target (p50 <= 20 us, p99 <= 100 us): {}",
        report.meets_target()
    );
    if std::env::var_os("APEX_BENCH_ENFORCE").is_some_and(|value| value == "1") {
        assert!(report.meets_target(), "latency target missed");
    }
}

#[test]
fn an_unpaced_replay_with_a_tiny_ring_still_loses_nothing() {
    let stream = generate(SynthConfig {
        events: 5_000,
        ..small()
    });
    let report = replay(
        &stream,
        ReplayConfig {
            rate_per_sec: None,
            idle: Idle::Backoff {
                sleep: Duration::from_micros(20),
            },
            ring_capacity: 2,
        },
    )
    .unwrap();
    assert_eq!(report.event_to_handler.count, 5_000);
    assert_eq!(report.books, stream.books);
}
