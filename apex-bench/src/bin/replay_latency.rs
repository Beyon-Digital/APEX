//! Measure event-to-handler and book update latency on this machine:
//! `cargo run --release -p apex-bench --bin replay-latency`.

use apex_bench::{
    apply_cost, generate, replay, timer_resolution_ns, ReplayConfig, ReplayError, SynthConfig,
};
use apex_md::{Idle, RunConfig};

const RUNS: usize = 3;

fn main() -> Result<(), ReplayError> {
    if cfg!(debug_assertions) {
        println!("warning: this is a debug build; measure with --release");
    }
    println!(
        "processors available: {}",
        std::thread::available_parallelism().map_or(0, usize::from)
    );
    println!("timer step: {} ns", timer_resolution_ns());
    let market = |events| SynthConfig {
        instruments: 8,
        depth: 100,
        events,
        seed: 1,
    };

    println!(
        "\napplying a book delta, one thread: {}",
        apply_cost(&generate(market(500_000)))
    );

    let backoff = RunConfig::default().idle;
    let scenarios = [
        ("100k events/s, spin", Some(100_000), Idle::Spin, 500_000),
        ("10k events/s, spin", Some(10_000), Idle::Spin, 100_000),
        ("100k events/s, backoff", Some(100_000), backoff, 500_000),
        ("1k events/s, backoff", Some(1_000), backoff, 10_000),
        (
            "as fast as possible, spin (queueing, not latency)",
            None,
            Idle::Spin,
            2_000_000,
        ),
    ];
    for (name, rate_per_sec, idle, events) in scenarios {
        let stream = generate(market(events));
        println!("\n{name}");
        for run in 1..=RUNS {
            let report = replay(
                &stream,
                ReplayConfig {
                    rate_per_sec,
                    idle,
                    ring_capacity: 65_536,
                },
            )?;
            assert_eq!(report.books, stream.books, "the books came out wrong");
            println!(
                "  run {run} event to handler      {}",
                report.event_to_handler
            );
            println!("  run {run} event to updated book {}", report.book_update);
            println!(
                "  run {run} {:.0} events/s, ring full {} times",
                events as f64 / report.elapsed.as_secs_f64(),
                report.ring_full
            );
            if rate_per_sec.is_some() {
                println!(
                    "  run {run} within p50 <= 20 us and p99 <= 100 us: {}",
                    if report.meets_target() { "yes" } else { "NO" }
                );
            }
        }
    }
    Ok(())
}
