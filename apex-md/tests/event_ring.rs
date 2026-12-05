use apex_md::{ring, EventKind, MdEvent, Side};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use std::num::NonZeroUsize;

const ID: InstrumentId = InstrumentId(7);

fn capacity(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

#[test]
fn an_event_is_exactly_one_cache_line() {
    assert_eq!(std::mem::size_of::<MdEvent>(), 64);
    assert_eq!(std::mem::align_of::<MdEvent>(), 64);
}

#[test]
fn an_event_keeps_exact_prices_and_says_what_is_absent() {
    let price: Px = "64500.12345678".parse().unwrap();
    let quantity: Qty = "0.00000001".parse().unwrap();
    let trade = MdEvent::trade(ID, 5, Side::Bid, price, quantity)
        .with_exchange_ts(1_000)
        .with_recv_ts(2_000);
    assert_eq!(trade.kind(), EventKind::Trade);
    assert_eq!(trade.instrument(), ID);
    assert_eq!(trade.seq(), 5);
    assert_eq!(trade.side(), Side::Bid);
    assert_eq!(trade.price(), Some(price));
    assert_eq!(trade.qty(), Some(quantity));
    assert_eq!(trade.exchange_ts_ns(), Some(1_000));
    assert_eq!(trade.recv_ts_ns(), 2_000);
    assert!(trade.is_end_of_batch());

    let unknown = MdEvent::new(EventKind::BestBid, ID, 1).more_follows();
    assert_eq!((unknown.price(), unknown.qty()), (None, None));
    assert_eq!(unknown.exchange_ts_ns(), None);
    assert_eq!(unknown.side(), Side::Unknown);
    assert!(!unknown.is_end_of_batch());

    // Zero and negative are values, not absence.
    let zero = MdEvent::new(EventKind::BookDelta, ID, 1)
        .with_price(Px::from_int(-3))
        .with_qty(Qty::ZERO);
    assert_eq!(
        (zero.price(), zero.qty()),
        (Some(Px::from_int(-3)), Some(Qty::ZERO))
    );
}

#[test]
fn a_snapshot_end_states_how_many_levels_it_had() {
    let end = MdEvent::snapshot_end(ID, 40, 12);
    assert_eq!(end.kind(), EventKind::SnapshotEnd);
    assert_eq!(end.qty(), Some(Qty::from_int(12)));
}

#[test]
fn a_ring_is_first_in_first_out_and_bounded() {
    let (mut producer, mut consumer) = ring::<u32>(capacity(4));
    assert_eq!(producer.capacity(), 4);
    for n in 0..4 {
        assert_eq!(producer.try_push(n), Ok(()));
    }
    assert_eq!(producer.try_push(4), Err(4));
    assert_eq!(consumer.len(), 4);
    assert_eq!(consumer.try_pop(), Some(0));
    assert_eq!(producer.try_push(4), Ok(()));
    let rest: Vec<u32> = std::iter::from_fn(|| consumer.try_pop()).collect();
    assert_eq!(rest, [1, 2, 3, 4]);
    assert!(consumer.is_empty());
}

#[test]
fn a_dropped_value_is_counted() {
    let (mut producer, mut consumer) = ring::<u32>(capacity(1));
    assert!(producer.push_or_drop(1));
    assert!(!producer.push_or_drop(2));
    assert!(!producer.push_or_drop(3));
    assert_eq!(producer.dropped(), 2);
    assert_eq!(consumer.try_pop(), Some(1));
}

#[test]
fn each_end_can_tell_when_the_other_is_gone() {
    let (mut producer, consumer) = ring::<u32>(capacity(2));
    assert!(producer.is_consumer_alive() && consumer.is_producer_alive());
    drop(consumer);
    assert!(!producer.is_consumer_alive());
    assert_eq!(producer.try_push(1), Ok(()));

    let (mut producer, mut consumer) = ring::<u32>(capacity(2));
    producer.try_push(9).unwrap();
    drop(producer);
    assert!(!consumer.is_producer_alive());
    // What was sent before it left is still there.
    assert_eq!(consumer.try_pop(), Some(9));
}

#[test]
fn every_value_crosses_threads_once_and_in_order() {
    const COUNT: u64 = 200_000;
    let (mut producer, mut consumer) = ring::<u64>(capacity(64));
    let sender = std::thread::spawn(move || {
        for n in 0..COUNT {
            let mut value = n;
            while let Err(back) = producer.try_push(value) {
                value = back;
                std::thread::yield_now();
            }
        }
    });
    let mut expected = 0;
    while expected < COUNT {
        match consumer.try_pop() {
            Some(value) => {
                assert_eq!(value, expected);
                expected += 1;
            }
            None => std::thread::yield_now(),
        }
    }
    sender.join().unwrap();
    assert_eq!(consumer.try_pop(), None);
}
