//! Commit latency and events per fsync on this machine. Run to see the numbers:
//!
//! `cargo test -p apex-journal --test latency -- --nocapture`
//!
//! Timings depend on the disk, so only loose grouping is asserted here; the writer's unit tests
//! pin group commit down exactly.

mod common;

use apex_journal::{Journal, Options};
use common::*;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn percentile(sorted: &[Duration], percent: usize) -> f64 {
    let index = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
    sorted[index].as_secs_f64() * 1000.0
}

/// The cost of the disk itself: one small append and one fsync.
fn bare_fsync() -> Vec<Duration> {
    let dir = TempDir::new();
    let mut file = std::fs::File::create(dir.path().join("probe")).unwrap();
    let mut times: Vec<Duration> = (0..100)
        .map(|_| {
            let start = Instant::now();
            file.write_all(&[b'x'; 400]).unwrap();
            file.sync_data().unwrap();
            start.elapsed()
        })
        .collect();
    times.sort();
    times
}

/// `callers` threads, each appending `each` events one at a time and waiting for every one.
fn run(callers: u64, each: u64) -> f64 {
    let dir = TempDir::new();
    let journal = Arc::new(Journal::open(dir.path(), &key(), Options::default()).unwrap());
    let started = Instant::now();
    let workers: Vec<_> = (0..callers)
        .map(|caller| {
            let journal = journal.clone();
            std::thread::spawn(move || {
                (0..each)
                    .map(|n| {
                        let start = Instant::now();
                        journal
                            .append(event(caller * 10_000 + n))
                            .unwrap()
                            .wait()
                            .unwrap();
                        start.elapsed()
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut times: Vec<Duration> = workers
        .into_iter()
        .flat_map(|worker| worker.join().unwrap())
        .collect();
    let elapsed = started.elapsed().as_secs_f64();
    times.sort();
    let stats = journal.stats();
    let per_fsync = stats.records as f64 / stats.batches as f64;
    println!(
        "{callers:>3} callers: {:>5} events, {:>4} commit fsyncs, {per_fsync:>6.1} events/fsync, \
         latency ms p50 {:>6.2} p95 {:>6.2} p99 {:>6.2} max {:>6.2}, {:>6.0} events/s",
        stats.records,
        stats.batches,
        percentile(&times, 50),
        percentile(&times, 95),
        percentile(&times, 99),
        percentile(&times, 100),
        stats.records as f64 / elapsed,
    );
    per_fsync
}

#[test]
fn commit_latency_and_events_per_fsync() {
    let disk = bare_fsync();
    println!(
        "bare write + fsync ms: p50 {:.2} p99 {:.2}",
        percentile(&disk, 50),
        percentile(&disk, 99)
    );
    assert_eq!(run(1, 200), 1.0);
    run(8, 100);
    let crowded = run(64, 50);
    assert!(crowded > 1.0, "{crowded} events per fsync with 64 callers");

    // One caller that queues without waiting.
    let dir = TempDir::new();
    let journal = Journal::open(dir.path(), &key(), Options::default()).unwrap();
    let started = Instant::now();
    let pending: Vec<_> = (0..5_000)
        .map(|n| journal.append(event(n)).unwrap())
        .collect();
    let queued = started.elapsed();
    for commit in pending {
        commit.wait().unwrap();
    }
    let elapsed = started.elapsed();
    let stats = journal.stats();
    println!(
        "burst of 5000: queued in {:.1} ms ({:.1} us each), durable in {:.1} ms, \
         {} commit fsyncs, {:.0} events/fsync, {:.0} events/s",
        queued.as_secs_f64() * 1e3,
        queued.as_secs_f64() * 1e6 / 5000.0,
        elapsed.as_secs_f64() * 1e3,
        stats.batches,
        stats.records as f64 / stats.batches as f64,
        5000.0 / elapsed.as_secs_f64(),
    );
    assert_eq!(stats.records, 5_000);
}
