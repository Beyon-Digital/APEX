//! Replaying a stream through a core thread and timing it.

use crate::stats::Summary;
use crate::synth::{Book, Stream};
use apex_md::{
    ring, spawn, Clock, Core, CoreConfig, EventKind, Handler, Idle, L2Book, MdEvent,
    MonotonicClock, Producer, RunConfig, UiQuote,
};
use apex_refdata::InstrumentId;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct ReplayConfig {
    /// Events offered per second; `None` sends them as fast as the ring takes them, which
    /// measures queueing rather than latency.
    pub rate_per_sec: Option<u64>,
    pub idle: Idle,
    pub ring_capacity: usize,
}

#[derive(Debug, Clone)]
pub struct Report {
    /// From just before the push into the ring to the handler on the core thread.
    pub event_to_handler: Summary,
    /// The same for book deltas, whose book is updated by the time the handler runs.
    pub book_update: Summary,
    /// Times the producer found the ring full and had to try again.
    pub ring_full: u64,
    pub snapshots_requested: u64,
    /// From the first paced event to the core having handled the last.
    pub elapsed: Duration,
    /// How every book ended up.
    pub books: Vec<Book>,
}

impl Report {
    pub fn meets_target(&self) -> bool {
        self.event_to_handler.meets_target() && self.book_update.meets_target()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    #[error("the core thread could not start: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("the core thread died")]
    CoreDied,
}

struct Recorder {
    clock: MonotonicClock,
    /// Events handled, for the producer to wait on.
    handled: Arc<AtomicU64>,
    count: u64,
    warmup: u64,
    all: Vec<u64>,
    deltas: Vec<u64>,
}

impl Handler for Recorder {
    fn on_event(&mut self, event: &MdEvent, book: Option<&L2Book>) {
        let waited = self.clock.now_ns().saturating_sub(event.recv_ts_ns());
        self.count += 1;
        if self.count > self.warmup {
            self.all.push(waited);
            if event.kind() == EventKind::BookDelta && book.is_some() {
                self.deltas.push(waited);
            }
        }
        self.handled.store(self.count, Ordering::Release);
    }
}

/// Room for `count` samples with its pages already touched, so recording does not fault.
fn samples(count: usize) -> Vec<u64> {
    let mut samples = vec![1; count];
    samples.clear();
    samples
}

fn send(
    producer: &mut Producer<MdEvent>,
    mut event: MdEvent,
    ring_full: &mut u64,
) -> Result<(), ReplayError> {
    while let Err(back) = producer.try_push(event) {
        if !producer.is_consumer_alive() {
            return Err(ReplayError::CoreDied);
        }
        event = back;
        *ring_full += 1;
        std::thread::yield_now();
    }
    Ok(())
}

pub fn replay(stream: &Stream, config: ReplayConfig) -> Result<Report, ReplayError> {
    let clock = MonotonicClock::new();
    let handled = Arc::new(AtomicU64::new(0));
    let recorder = Recorder {
        clock,
        handled: handled.clone(),
        count: 0,
        warmup: stream.warmup.len() as u64,
        all: samples(stream.events.len()),
        deltas: samples(stream.events.len()),
    };
    let core = Core::new(
        CoreConfig {
            instruments: stream.instruments as usize,
            ..CoreConfig::default()
        },
        recorder,
    );
    let capacity = NonZeroUsize::new(config.ring_capacity).unwrap_or(NonZeroUsize::MIN);
    let (mut producer, input) = ring(capacity);
    let (ui_producer, mut ui) = ring::<UiQuote>(NonZeroUsize::new(1_024).expect("not zero"));
    let run = RunConfig {
        idle: config.idle,
        ..RunConfig::default()
    };
    let thread = spawn(core, input, Some(ui_producer), run, clock)?;

    let mut ring_full = 0;
    for event in &stream.warmup {
        send(
            &mut producer,
            event.with_recv_ts(clock.now_ns()),
            &mut ring_full,
        )?;
    }
    while handled.load(Ordering::Acquire) < stream.warmup.len() as u64 {
        if !producer.is_consumer_alive() {
            return Err(ReplayError::CoreDied);
        }
        std::thread::yield_now();
    }

    ring_full = 0;
    let interval = config.rate_per_sec.map(|rate| 1_000_000_000 / rate.max(1));
    let started = Instant::now();
    let first = clock.now_ns();
    for (index, event) in stream.events.iter().enumerate() {
        if let Some(interval) = interval {
            let due = first + index as u64 * interval;
            while clock.now_ns() < due {
                // The interface reads its feed while nothing is due.
                if ui.try_pop().is_none() {
                    std::hint::spin_loop();
                }
            }
        }
        send(
            &mut producer,
            event.with_recv_ts(clock.now_ns()),
            &mut ring_full,
        )?;
    }
    drop(producer);
    let core = thread.join().map_err(|_| ReplayError::CoreDied)?;
    let elapsed = started.elapsed();

    let books = (0..stream.instruments)
        .map(|index| match core.book(InstrumentId(index)) {
            Some(book) => Book {
                bids: book.bids().collect(),
                asks: book.asks().collect(),
            },
            None => Book::default(),
        })
        .collect();
    let snapshots_requested = core.stats().snapshots_requested;
    let mut recorder = core.into_handler();
    Ok(Report {
        event_to_handler: Summary::of(&mut recorder.all).unwrap_or_default(),
        book_update: Summary::of(&mut recorder.deltas).unwrap_or_default(),
        ring_full,
        snapshots_requested,
        elapsed,
        books,
    })
}

struct Ignore;

impl Handler for Ignore {
    fn on_event(&mut self, event: &MdEvent, _book: Option<&L2Book>) {
        std::hint::black_box(event);
    }
}

/// The time the core takes to apply each book delta, on one thread with no ring. Each sample
/// includes reading the timer, whose steps may be coarser than the work: see
/// [`timer_resolution_ns`].
pub fn apply_cost(stream: &Stream) -> Summary {
    let mut core = Core::new(
        CoreConfig {
            instruments: stream.instruments as usize,
            ..CoreConfig::default()
        },
        Ignore,
    );
    for event in &stream.warmup {
        core.apply(event);
    }
    let mut taken = samples(stream.events.len());
    for event in &stream.events {
        if event.kind() == EventKind::BookDelta {
            let started = Instant::now();
            core.apply(event);
            taken.push(u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX));
        } else {
            core.apply(event);
        }
    }
    Summary::of(&mut taken).unwrap_or_default()
}

/// The smallest step the monotonic timer was seen to take.
pub fn timer_resolution_ns() -> u64 {
    (0..100_000)
        .filter_map(|_| {
            let started = Instant::now();
            let step = started.elapsed().as_nanos();
            (step > 0).then(|| u64::try_from(step).unwrap_or(u64::MAX))
        })
        .min()
        .unwrap_or(0)
}
