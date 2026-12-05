//! The same inputs and seed give the same journal hash; anything else gives another.

mod common;

use apex_sim::{Context, Event, LatencyModel, OrderKind, Side, SimConfig, SimResult};
use chrono::TimeDelta;
use common::*;

fn data() -> Vec<Event> {
    let mut data = Vec::new();
    for instrument in 0..2 {
        for i in 0..60i64 {
            let price = (1_000 + (i * (7 + instrument as i64 * 4)) % 23).to_string();
            data.push(flat(instrument, i, &price));
        }
    }
    data
}

fn jittery(seed: u64) -> SimConfig {
    let mut config = config(
        vec![stock("INFY"), future("NIFTY", "1", "0.1", "0.05")],
        "1000000",
    );
    let part = TimeDelta::seconds(40);
    config.latency = LatencyModel {
        data: TimeDelta::seconds(1),
        order: TimeDelta::seconds(30),
        report: TimeDelta::seconds(1),
        jitter: part,
    };
    config.seed = seed;
    config
}

fn alternate(quantity: &'static str) -> impl FnMut(&mut Context<'_>, &Event) {
    move |ctx, event| {
        let side = if ctx.bars(event.instrument).len() % 2 == 0 {
            Side::Sell
        } else {
            Side::Buy
        };
        let _ = ctx.submit(event.instrument, side, qty(quantity), OrderKind::Market);
    }
}

fn simulated(seed: u64) -> SimResult {
    run(&jittery(seed), &data(), &mut alternate("1"))
}

#[test]
fn the_same_inputs_and_seed_give_the_same_journal_hash() {
    let (a, b) = (simulated(42), simulated(42));
    assert!(a.fills.len() > 50);
    assert_eq!(a.journal_hash, b.journal_hash);
    assert_eq!(a.journal, b.journal);
    assert_eq!(a.fills, b.fills);
    assert_eq!(a.equity, b.equity);
    assert_eq!(a.journal_hash, a.journal.last().unwrap().hash);
}

#[test]
fn the_seed_moves_the_jitter() {
    let (a, b) = (simulated(42), simulated(43));
    assert_ne!(a.journal_hash, b.journal_hash);
    let times = |r: &SimResult| -> Vec<_> { r.fills.iter().map(|f| f.time).collect() };
    assert_ne!(times(&a), times(&b));
}

#[test]
fn other_data_or_another_strategy_gives_another_hash() {
    let base = simulated(1).journal_hash;
    let bigger = run(&jittery(1), &data(), &mut alternate("2"));
    assert_ne!(base, bigger.journal_hash);

    // Even a difference no order ever depends on is in the record of the run.
    let idle = |data: &[Event]| run(&jittery(1), data, &mut Script::new()).journal_hash;
    let mut changed = data();
    changed.push(flat(0, 200, "1"));
    assert_ne!(idle(&data()), idle(&changed));
}

#[test]
fn how_the_instruments_were_interleaved_in_the_input_does_not_matter() {
    let mut other = data();
    other.sort_by_key(|event| (std::cmp::Reverse(event.instrument), event.time));
    let result = run(&jittery(42), &other, &mut alternate("1"));
    assert_eq!(result.journal_hash, simulated(42).journal_hash);
}

#[test]
fn the_record_opens_with_the_run_and_closes_with_its_result() {
    let result = simulated(9);
    let first = result.journal.iter().find(|r| r.kind == "sim.run").unwrap();
    assert_eq!(first.seq, 1);
    assert_eq!(first.payload["seed"], 9);
    assert_eq!(first.payload["data_sha256"].as_str().unwrap().len(), 64);
    let last = result.journal.last().unwrap();
    assert_eq!(last.kind, "sim.end");
    assert_eq!(
        last.payload["final_equity"],
        result.final_equity.to_string()
    );
}
