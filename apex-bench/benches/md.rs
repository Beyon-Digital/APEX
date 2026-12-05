//! `cargo bench -p apex-bench`

use apex_bench::{generate, SynthConfig};
use apex_core::domain::models::{Symbol, Tick};
use apex_md::{
    ring, Core, CoreConfig, EventKind, Handler, L2Book, MdEvent, Side, TickEncoder, UiQuote,
};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use criterion::{criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion, Throughput};
use std::hint::black_box;
use std::num::NonZeroUsize;

const ID: InstrumentId = InstrumentId(0);

struct Ignore;

impl Handler for Ignore {
    fn on_event(&mut self, event: &MdEvent, _book: Option<&L2Book>) {
        black_box(event);
    }
}

fn capacity(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).expect("not zero")
}

/// A snapshot with `depth` levels a side; bids at 1..=depth, asks above them.
fn snapshot(depth: u32) -> Vec<MdEvent> {
    let mut events = vec![MdEvent::snapshot_begin(ID, 1)];
    for n in 1..=depth {
        for (side, price) in [(Side::Bid, n), (Side::Ask, 100_000 + n)] {
            events.push(MdEvent::snapshot_level(
                ID,
                1,
                side,
                Px::from_int(price.into()),
                Qty::from_int(1),
            ));
        }
    }
    events.push(MdEvent::snapshot_end(ID, 1, 2 * depth));
    events
}

fn book(depth: u32) -> L2Book {
    let mut book = L2Book::new();
    for event in snapshot(depth) {
        book.apply(&event);
    }
    assert!(book.is_live());
    book
}

fn rings(c: &mut Criterion) {
    let (mut producer, mut consumer) = ring(capacity(1_024));
    let event = MdEvent::new(EventKind::LastPrice, ID, 1).with_price(Px::from_int(1));
    c.bench_function("ring push and pop", |b| {
        b.iter(|| {
            producer.try_push(black_box(event)).expect("there is room");
            black_box(consumer.try_pop())
        })
    });
}

fn books(c: &mut Criterion) {
    let mut group = c.benchmark_group("book delta");
    for depth in [20u32, 200, 2_000] {
        let top = Px::from_int(depth.into());
        let mut changed = book(depth);
        let mut seq = 1;
        group.bench_function(BenchmarkId::new("change the best level", depth), |b| {
            b.iter(|| {
                seq += 1;
                let quantity = Qty::from_int((seq % 7 + 1) as i64);
                black_box(changed.apply(&MdEvent::delta(ID, seq, Side::Bid, top, quantity)))
            })
        });
        let better = Px::from_int(i64::from(depth) + 1);
        let mut grown = book(depth);
        let mut seq = 1;
        group.bench_function(BenchmarkId::new("add or remove a level", depth), |b| {
            b.iter(|| {
                seq += 1;
                let quantity = Qty::from_int((seq % 2) as i64);
                black_box(grown.apply(&MdEvent::delta(ID, seq, Side::Bid, better, quantity)))
            })
        });
        // The worst place to insert: every other level has to move.
        let worst = Px::ZERO;
        let mut deep = book(depth);
        let mut seq = 1;
        group.bench_function(BenchmarkId::new("add or remove the far end", depth), |b| {
            b.iter(|| {
                seq += 1;
                let quantity = Qty::from_int((seq % 2) as i64);
                black_box(deep.apply(&MdEvent::delta(ID, seq, Side::Bid, worst, quantity)))
            })
        });
    }
    group.finish();

    let mut group = c.benchmark_group("book snapshot");
    for depth in [20u32, 200] {
        let events = snapshot(depth);
        let mut target = L2Book::new();
        group.throughput(Throughput::Elements(2 * u64::from(depth)));
        group.bench_function(BenchmarkId::new("levels a side", depth), |b| {
            b.iter(|| {
                for event in &events {
                    black_box(target.apply(event));
                }
            })
        });
    }
    group.finish();
}

fn core(c: &mut Criterion) {
    let stream = generate(SynthConfig {
        instruments: 8,
        depth: 100,
        events: 10_000,
        seed: 1,
    });
    let config = CoreConfig {
        instruments: stream.instruments as usize,
        ..CoreConfig::default()
    };
    let warmed = || {
        let mut core = Core::new(config, Ignore);
        for event in &stream.warmup {
            core.apply(event);
        }
        core
    };
    let mut group = c.benchmark_group("core");
    group.throughput(Throughput::Elements(stream.events.len() as u64));
    group.bench_function("apply 10k mixed events", |b| {
        b.iter_batched(
            warmed,
            |mut core| {
                for event in &stream.events {
                    core.apply(event);
                }
                core
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();

    let (mut producer, mut consumer) = ring::<UiQuote>(capacity(16));
    let mut target = warmed();
    target.flush_ui(&mut producer);
    while consumer.try_pop().is_some() {}
    let change = MdEvent::new(EventKind::LastPrice, ID, 1).with_price(Px::from_int(1));
    c.bench_function("conflate one change and send it", |b| {
        b.iter(|| {
            target.apply(&change);
            target.flush_ui(&mut producer);
            black_box(consumer.try_pop())
        })
    });
}

fn bridge(c: &mut Criterion) {
    let tick = Tick {
        time: chrono::DateTime::from_timestamp_nanos(1_764_900_000_000_000_000),
        symbol: Symbol("RELIANCE.NS".into()),
        bid: 2500.05,
        ask: 2500.1,
        last: 2500.05,
        volume: 123_456,
        source: "zerodha".into(),
        open: Some(2481.35),
        change_pct: Some(0.753),
    };
    let mut encoder = TickEncoder::new();
    c.bench_function("tick to events", |b| {
        b.iter(|| encoder.encode(black_box(&tick), ID, 1))
    });
}

criterion_group!(benches, rings, books, core, bridge);
criterion_main!(benches);
