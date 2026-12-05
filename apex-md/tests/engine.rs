//! The single-writer core, the conflated feed and the thread around them.

use apex_md::{
    ring, spawn, Core, CoreConfig, EventKind, Handler, Idle, L2Book, MdEvent, MonotonicClock,
    Quoted, ResyncReason, RunConfig, Side, UiQuote,
};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

const A: InstrumentId = InstrumentId(0);
const B: InstrumentId = InstrumentId(1);

fn px(value: i64) -> Px {
    Px::from_int(value)
}

fn qty(value: i64) -> Qty {
    Qty::from_int(value)
}

fn capacity(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

fn quoted(price: i64, quantity: i64) -> Option<Quoted> {
    Some(Quoted {
        price: px(price),
        qty: Some(qty(quantity)),
    })
}

fn snapshot(id: InstrumentId, seq: u64) -> [MdEvent; 4] {
    [
        MdEvent::snapshot_begin(id, seq),
        MdEvent::snapshot_level(id, seq, Side::Bid, px(100), qty(1)),
        MdEvent::snapshot_level(id, seq, Side::Ask, px(101), qty(1)),
        MdEvent::snapshot_end(id, seq, 2),
    ]
}

fn delta(id: InstrumentId, seq: u64, quantity: i64) -> MdEvent {
    MdEvent::delta(id, seq, Side::Bid, px(100), qty(quantity))
}

/// What the handler was told, in order.
#[derive(Debug, Default, PartialEq)]
struct Log {
    seen: Vec<(MdEvent, Option<Qty>)>,
    resyncs: Vec<(InstrumentId, ResyncReason)>,
}

impl Handler for Log {
    fn on_event(&mut self, event: &MdEvent, book: Option<&L2Book>) {
        let best = book.and_then(|book| book.best_bid()).map(|level| level.qty);
        self.seen.push((*event, best));
    }

    fn on_resync_needed(&mut self, instrument: InstrumentId, reason: ResyncReason) {
        self.resyncs.push((instrument, reason));
    }
}

fn core() -> Core<Log> {
    Core::new(
        CoreConfig {
            instruments: 4,
            resync_retry_ns: 1_000,
            ..CoreConfig::default()
        },
        Log::default(),
    )
}

fn feed(core: &mut Core<Log>, events: &[MdEvent]) {
    for event in events {
        core.apply(event);
    }
}

fn flush(core: &mut Core<Log>) -> Vec<UiQuote> {
    let (mut producer, mut consumer) = ring(capacity(16));
    core.flush_ui(&mut producer);
    std::iter::from_fn(|| consumer.try_pop()).collect()
}

#[test]
fn the_handler_sees_each_event_with_the_book_already_updated() {
    let mut core = core();
    feed(&mut core, &snapshot(A, 1));
    core.apply(&delta(A, 2, 7));
    let seen = &core.handler().seen;
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[3].1, Some(qty(1)));
    assert_eq!(seen[4], (delta(A, 2, 7), Some(qty(7))));
    assert_eq!(core.book(A).unwrap().last_seq(), Some(2));
    // An instrument without depth has no book.
    core.apply(&MdEvent::trade(B, 1, Side::Bid, px(5), qty(1)));
    assert_eq!(core.handler().seen[5].1, None);
    assert!(core.book(B).is_none());
}

#[test]
fn events_for_an_unknown_instrument_are_counted_and_dropped() {
    let mut core = core();
    core.apply(&delta(InstrumentId(4), 1, 1));
    core.apply(&delta(InstrumentId(u32::MAX), 1, 1));
    assert_eq!(core.stats().unknown_instrument, 2);
    assert!(core.handler().seen.is_empty());
}

#[test]
fn an_unanswered_snapshot_request_is_repeated_by_event_time() {
    let mut core = core();
    for (seq, at) in [(5, 10), (6, 500), (7, 1_009), (8, 1_010), (9, 1_500)] {
        core.apply(&delta(A, seq, 1).with_recv_ts(at));
    }
    assert_eq!(
        core.handler().resyncs,
        [(A, ResyncReason::NoSnapshot), (A, ResyncReason::Unanswered)]
    );
    assert_eq!(core.stats().snapshots_requested, 2);
    feed(&mut core, &snapshot(A, 9));
    core.apply(&delta(A, 10, 1).with_recv_ts(90_000));
    assert_eq!(core.handler().resyncs.len(), 2);
}

#[test]
fn the_interface_gets_the_latest_quote_once_per_flush() {
    let mut core = core();
    feed(&mut core, &snapshot(A, 1));
    for seq in 2..=50 {
        core.apply(&delta(A, seq, seq as i64).with_recv_ts(seq));
    }
    core.apply(&MdEvent::trade(A, 1, Side::Ask, px(100), qty(3)).with_recv_ts(51));
    core.apply(
        &MdEvent::new(EventKind::BestBid, B, 1)
            .with_price(px(7))
            .with_exchange_ts(42),
    );

    let quotes = flush(&mut core);
    assert_eq!(quotes.len(), 2);
    let a = quotes[0];
    assert_eq!(a.instrument, A);
    assert_eq!((a.bid, a.ask), (quoted(100, 50), quoted(101, 1)));
    assert_eq!((a.last, a.last_qty), (Some(px(100)), Some(qty(3))));
    // One snapshot, 49 deltas and a trade.
    assert_eq!(a.batches, 51);
    assert_eq!(a.recv_ts_ns, 51);
    assert!(!a.book_stale);
    let b = quotes[1];
    assert_eq!(
        b.bid,
        Some(Quoted {
            price: px(7),
            qty: None
        })
    );
    assert_eq!((b.ask, b.last, b.day_volume), (None, None, None));
    assert_eq!(b.exchange_ts_ns, Some(42));
    assert!(flush(&mut core).is_empty());
}

#[test]
fn a_slow_interface_loses_intermediate_quotes_but_never_the_last_one() {
    let mut core = core();
    let (mut producer, mut consumer) = ring(capacity(1));
    let bid = |id, price| MdEvent::new(EventKind::BestBid, id, 1).with_price(px(price));
    core.apply(&bid(A, 1));
    core.apply(&bid(B, 1));
    assert_eq!(core.flush_ui(&mut producer), 1);
    assert_eq!(core.ui_pending(), 1);
    // B is still waiting and keeps absorbing updates; A queues behind it.
    for price in 2..=9 {
        core.apply(&bid(B, price));
    }
    core.apply(&bid(A, 5));
    assert_eq!(core.flush_ui(&mut producer), 0);

    let mut got = vec![consumer.try_pop().unwrap()];
    while core.ui_pending() > 0 {
        core.flush_ui(&mut producer);
        got.push(consumer.try_pop().unwrap());
    }
    let summary: Vec<(InstrumentId, Px, u32)> = got
        .iter()
        .map(|q| (q.instrument, q.bid.unwrap().price, q.batches))
        .collect();
    assert_eq!(summary, [(A, px(1), 1), (B, px(9), 9), (A, px(5), 1)]);
}

#[test]
fn the_interface_never_sees_half_a_batch() {
    let mut core = core();
    let bid = MdEvent::new(EventKind::BestBid, A, 1).with_price(px(10));
    let ask = MdEvent::new(EventKind::BestAsk, A, 2).with_price(px(11));
    core.apply(&bid.more_follows());
    assert!(flush(&mut core).is_empty());
    core.apply(&ask);
    assert_eq!(flush(&mut core).len(), 1);
    // Also when an earlier batch is still waiting to go out.
    core.apply(&bid);
    core.apply(
        &MdEvent::new(EventKind::BestBid, A, 3)
            .with_price(px(50))
            .more_follows(),
    );
    assert_eq!(flush(&mut core)[0].bid.unwrap().price, px(10));
}

#[test]
fn a_quote_event_without_a_price_clears_that_side() {
    let mut core = core();
    core.apply(&MdEvent::new(EventKind::BestBid, A, 1).with_price(px(10)));
    core.apply(&MdEvent::new(EventKind::BestBid, A, 2));
    assert_eq!(core.quote(A).unwrap().bid, None);
}

#[test]
fn a_gap_reaches_the_interface_as_a_stale_book() {
    let mut core = core();
    feed(&mut core, &snapshot(A, 1));
    flush(&mut core);
    // Stale at once, even in the middle of a batch.
    core.apply(&delta(A, 9, 1).more_follows());
    let quote = flush(&mut core)[0];
    assert!(quote.book_stale);
    assert_eq!((quote.bid, quote.ask), (None, None));
    // Held deltas and repeats are not news.
    core.apply(&delta(A, 10, 1));
    assert!(flush(&mut core).is_empty());
    feed(&mut core, &snapshot(A, 10));
    let quote = flush(&mut core)[0];
    assert!(!quote.book_stale);
    assert_eq!(quote.bid, quoted(100, 1));
}

fn mixed_stream() -> Vec<MdEvent> {
    let mut events = Vec::new();
    events.extend(snapshot(A, 1));
    for n in 2..400u64 {
        // Leave holes so that resyncs happen too.
        if n % 97 == 0 {
            events.extend(snapshot(A, n));
            continue;
        }
        if n % 53 != 0 {
            events.push(delta(A, n, (n % 11) as i64).with_recv_ts(n * 100));
        }
        events
            .push(MdEvent::trade(B, n, Side::Bid, px(n as i64), qty(1)).with_recv_ts(n * 100 + 1));
    }
    events
}

#[test]
fn the_same_events_give_the_same_result_however_they_are_batched() {
    let events = mixed_stream();
    let run = |batch: usize| {
        let mut core = core();
        let (mut producer, mut consumer) = ring(capacity(events.len()));
        for event in &events {
            producer.try_push(*event).unwrap();
        }
        while core.poll(&mut consumer, batch) > 0 {}
        let levels: Vec<_> = core.book(A).unwrap().bids().collect();
        let quotes = flush(&mut core);
        (levels, quotes, core.stats(), core.into_handler())
    };
    let one = run(1);
    assert!(!one.3.resyncs.is_empty());
    assert_eq!(run(7), one);
    assert_eq!(run(10_000), one);
}

#[test]
fn a_poll_takes_no_more_than_asked() {
    let mut core = core();
    let (mut producer, mut consumer) = ring(capacity(8));
    for event in snapshot(A, 1) {
        producer.try_push(event).unwrap();
    }
    assert_eq!(core.poll(&mut consumer, 3), 3);
    assert_eq!(core.poll(&mut consumer, 3), 1);
    assert_eq!(core.poll(&mut consumer, 3), 0);
}

fn run_config() -> RunConfig {
    RunConfig {
        idle: Idle::Backoff {
            sleep: Duration::from_micros(50),
        },
        batch: 32,
        ui_interval: Duration::from_millis(1),
    }
}

#[test]
fn the_core_thread_finishes_the_ring_when_its_producer_leaves() {
    let (mut producer, consumer) = ring(capacity(64));
    let (ui_producer, mut ui) = ring::<UiQuote>(capacity(64));
    let thread = spawn(
        core(),
        consumer,
        Some(ui_producer),
        run_config(),
        MonotonicClock::new(),
    )
    .unwrap();
    let events = mixed_stream();
    let mut last = std::collections::BTreeMap::new();
    for event in &events {
        let mut next = *event;
        while let Err(back) = producer.try_push(next) {
            next = back;
            std::thread::yield_now();
        }
        while let Some(quote) = ui.try_pop() {
            last.insert(quote.instrument, quote);
        }
    }
    drop(producer);
    let mut core = thread.join().unwrap();
    assert_eq!(core.stats().events, events.len() as u64);

    let mut direct = self::core();
    feed(&mut direct, &events);
    assert_eq!(core.handler(), direct.handler());
    // The last thing the interface hears about each instrument is its final state, including
    // anything still queued when the thread ended.
    while let Some(quote) = ui.try_pop() {
        last.insert(quote.instrument, quote);
    }
    for quote in flush(&mut core) {
        last.insert(quote.instrument, quote);
    }
    assert_eq!(last[&A].bid, core.quote(A).unwrap().bid);
    assert_eq!(last[&B].last, Some(px(399)));
}

#[test]
fn the_clock_never_goes_back_and_starts_at_wall_time() {
    use apex_md::Clock;
    let clock = MonotonicClock::new();
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    assert!(clock.now_ns().abs_diff(wall) < 1_000_000_000);
    let mut previous = clock.now_ns();
    for _ in 0..1_000 {
        let now = clock.now_ns();
        assert!(now >= previous);
        previous = now;
    }
}

#[test]
fn the_core_thread_publishes_while_it_runs_and_stops_when_told() {
    let (mut producer, consumer) = ring(capacity(8));
    let (ui_producer, mut ui) = ring::<UiQuote>(capacity(8));
    let thread = spawn(
        core(),
        consumer,
        Some(ui_producer),
        run_config(),
        MonotonicClock::new(),
    )
    .unwrap();
    producer
        .try_push(MdEvent::new(EventKind::LastPrice, A, 1).with_price(px(3)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let quote = loop {
        if let Some(quote) = ui.try_pop() {
            break quote;
        }
        assert!(Instant::now() < deadline, "no quote arrived");
        std::thread::yield_now();
    };
    assert_eq!(quote.last, Some(px(3)));
    // The producer is still there.
    let core = thread.stop().unwrap();
    assert_eq!(core.stats().events, 1);
    assert!(!producer.is_consumer_alive());
}
