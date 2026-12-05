use apex_md::{BookStatus, BookUpdate, EventKind, L2Book, Level, MdEvent, ResyncReason, Side};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use std::collections::BTreeMap;

const ID: InstrumentId = InstrumentId(0);

fn px(value: i64) -> Px {
    Px::from_int(value)
}

fn qty(value: i64) -> Qty {
    Qty::from_int(value)
}

fn level(price: i64, quantity: i64) -> Level {
    Level {
        price: px(price),
        qty: qty(quantity),
    }
}

fn delta(seq: u64, side: Side, price: i64, quantity: i64) -> MdEvent {
    MdEvent::delta(ID, seq, side, px(price), qty(quantity))
}

fn snapshot(seq: u64, bids: &[(i64, i64)], asks: &[(i64, i64)]) -> Vec<MdEvent> {
    let mut events = vec![MdEvent::snapshot_begin(ID, seq)];
    for (side, levels) in [(Side::Bid, bids), (Side::Ask, asks)] {
        for &(price, quantity) in levels {
            events.push(MdEvent::snapshot_level(
                ID,
                seq,
                side,
                px(price),
                qty(quantity),
            ));
        }
    }
    let count = (bids.len() + asks.len()) as u32;
    events.push(MdEvent::snapshot_end(ID, seq, count));
    events
}

/// Applies them all and returns what the last one did.
fn feed(book: &mut L2Book, events: &[MdEvent]) -> BookUpdate {
    events.iter().map(|event| book.apply(event)).last().unwrap()
}

fn live(seq: u64, bids: &[(i64, i64)], asks: &[(i64, i64)]) -> L2Book {
    let mut book = L2Book::new();
    assert_eq!(
        feed(&mut book, &snapshot(seq, bids, asks)),
        BookUpdate::Synced
    );
    book
}

fn gap(expected: u64, got: u64) -> BookUpdate {
    BookUpdate::NeedsSnapshot(ResyncReason::Gap { expected, got })
}

#[test]
fn a_snapshot_makes_the_book_live_with_best_levels_first() {
    let book = live(10, &[(99, 5), (100, 2), (98, 1)], &[(103, 4), (101, 3)]);
    assert_eq!(book.status(), BookStatus::Live);
    assert_eq!(book.last_seq(), Some(10));
    assert_eq!(book.best_bid(), Some(level(100, 2)));
    assert_eq!(book.best_ask(), Some(level(101, 3)));
    assert_eq!(
        book.bids().collect::<Vec<_>>(),
        [level(100, 2), level(99, 5), level(98, 1)]
    );
    assert_eq!(
        book.asks().collect::<Vec<_>>(),
        [level(101, 3), level(103, 4)]
    );
    assert!(!book.is_crossed());
}

#[test]
fn deltas_set_replace_and_remove_levels() {
    let mut book = live(10, &[(100, 2)], &[(101, 3)]);
    assert_eq!(
        book.apply(&delta(11, Side::Bid, 100, 7)),
        BookUpdate::Applied
    );
    assert_eq!(
        book.apply(&delta(12, Side::Ask, 102, 1)),
        BookUpdate::Applied
    );
    assert_eq!(
        book.apply(&delta(13, Side::Ask, 101, 0)),
        BookUpdate::Applied
    );
    // Removing a level that is not there changes nothing but the sequence.
    assert_eq!(
        book.apply(&delta(14, Side::Bid, 50, 0)),
        BookUpdate::Applied
    );
    assert_eq!(book.best_bid(), Some(level(100, 7)));
    assert_eq!(book.best_ask(), Some(level(102, 1)));
    assert_eq!((book.depth(Side::Bid), book.depth(Side::Ask)), (1, 1));
    assert_eq!(book.last_seq(), Some(14));
}

#[test]
fn a_repeat_is_ignored() {
    let mut book = live(10, &[(100, 2)], &[]);
    book.apply(&delta(11, Side::Bid, 100, 5));
    for seq in [11, 10, 3] {
        assert_eq!(
            book.apply(&delta(seq, Side::Bid, 100, 9)),
            BookUpdate::Repeat
        );
    }
    assert_eq!(book.best_bid(), Some(level(100, 5)));
}

#[test]
fn deltas_before_the_first_snapshot_are_held_and_it_is_asked_for_once() {
    let mut book = L2Book::new();
    assert_eq!(book.status(), BookStatus::AwaitingSnapshot);
    assert_eq!(
        book.apply(&delta(11, Side::Bid, 100, 5)),
        BookUpdate::NeedsSnapshot(ResyncReason::NoSnapshot)
    );
    assert_eq!(book.apply(&delta(12, Side::Ask, 101, 2)), BookUpdate::Held);
    assert_eq!(book.best_bid(), None);
    // The snapshot is as of 11: delta 11 is already in it, delta 12 is replayed.
    assert_eq!(
        feed(&mut book, &snapshot(11, &[(100, 5)], &[(101, 9)])),
        BookUpdate::Synced
    );
    assert_eq!(book.last_seq(), Some(12));
    assert_eq!(book.best_ask(), Some(level(101, 2)));
}

#[test]
fn a_gap_makes_the_book_stale_until_a_snapshot_joins_on() {
    let mut book = live(10, &[(100, 2)], &[(101, 3)]);
    assert_eq!(book.apply(&delta(13, Side::Bid, 99, 4)), gap(11, 13));
    assert_eq!(book.status(), BookStatus::Stale);
    // Stale depth is not shown as depth.
    assert_eq!((book.best_bid(), book.best_ask()), (None, None));
    assert_eq!(book.bids().count() + book.asks().count(), 0);
    assert_eq!((book.depth(Side::Bid), book.last_seq()), (0, None));
    assert_eq!(book.apply(&delta(14, Side::Bid, 98, 1)), BookUpdate::Held);

    assert_eq!(
        feed(&mut book, &snapshot(12, &[(100, 2)], &[(101, 3)])),
        BookUpdate::Synced
    );
    assert_eq!(book.last_seq(), Some(14));
    assert_eq!(
        book.bids().collect::<Vec<_>>(),
        [level(100, 2), level(99, 4), level(98, 1)]
    );
}

#[test]
fn a_snapshot_too_old_to_join_on_is_asked_for_again() {
    let mut book = live(10, &[(100, 2)], &[]);
    book.apply(&delta(20, Side::Bid, 99, 4));
    assert_eq!(
        feed(&mut book, &snapshot(15, &[(100, 2)], &[])),
        gap(16, 20)
    );
    assert_eq!(book.status(), BookStatus::Stale);
    assert_eq!(
        feed(&mut book, &snapshot(19, &[(100, 2)], &[])),
        BookUpdate::Synced
    );
    assert_eq!(book.best_bid(), Some(level(100, 2)));
    assert_eq!(book.depth(Side::Bid), 2);
}

#[test]
fn only_a_bounded_number_of_deltas_is_held() {
    let mut book = L2Book::with_held_capacity(2);
    for seq in 11..=15 {
        book.apply(&delta(seq, Side::Bid, seq as i64, 1));
    }
    // 11 to 13 were pushed out, so a snapshot at 10 cannot reach 14.
    assert_eq!(feed(&mut book, &snapshot(10, &[], &[])), gap(11, 14));
    assert_eq!(feed(&mut book, &snapshot(13, &[], &[])), BookUpdate::Synced);
    assert_eq!(book.last_seq(), Some(15));
}

#[test]
fn a_damaged_snapshot_is_not_installed() {
    let broken = BookUpdate::NeedsSnapshot(ResyncReason::BrokenSnapshot);
    // A level lost on the way.
    let mut short = snapshot(5, &[(100, 1), (99, 1)], &[]);
    short.remove(1);
    // The same price twice.
    let twice = snapshot(5, &[(100, 1), (100, 2)], &[]);
    // A level with nothing in it.
    let empty_level = snapshot(5, &[(100, 0)], &[]);
    // The start lost on the way.
    let mut headless = snapshot(5, &[(100, 1)], &[]);
    headless.remove(0);

    for events in [short, twice, empty_level, headless] {
        let mut book = L2Book::new();
        let updates: Vec<BookUpdate> = events.iter().map(|e| book.apply(e)).collect();
        assert!(updates.contains(&broken), "{updates:?}");
        assert_eq!(book.status(), BookStatus::AwaitingSnapshot);
    }
}

#[test]
fn a_live_book_is_untouched_by_a_snapshot_until_it_is_whole() {
    let mut book = live(10, &[(100, 2)], &[(101, 3)]);
    let refresh = snapshot(12, &[(90, 1)], &[(91, 1)]);
    book.apply(&refresh[0]);
    assert_eq!(book.apply(&refresh[1]), BookUpdate::Staged);
    assert_eq!(
        book.apply(&delta(11, Side::Bid, 100, 8)),
        BookUpdate::Applied
    );
    assert_eq!(book.best_bid(), Some(level(100, 8)));
    assert_eq!(feed(&mut book, &refresh[2..]), BookUpdate::Synced);
    assert_eq!(book.best_bid(), Some(level(90, 1)));

    // An old one changes nothing, and a damaged one is no reason to give up a good book.
    assert_eq!(
        feed(&mut book, &snapshot(4, &[(1, 1)], &[])),
        BookUpdate::Discarded
    );
    let mut short = snapshot(30, &[(1, 1)], &[]);
    short.remove(1);
    assert_eq!(feed(&mut book, &short), BookUpdate::Discarded);
    assert_eq!(book.best_bid(), Some(level(90, 1)));
    assert!(book.is_live());
}

#[test]
fn a_delta_that_makes_no_sense_makes_the_book_stale() {
    let bad = [
        delta(11, Side::Bid, 100, -1),
        delta(11, Side::Unknown, 100, 1),
        MdEvent::new(EventKind::BookDelta, ID, 11)
            .with_side(Side::Bid)
            .with_qty(qty(1)),
    ];
    for event in bad {
        let mut book = live(10, &[(100, 2)], &[]);
        assert_eq!(
            book.apply(&event),
            BookUpdate::NeedsSnapshot(ResyncReason::BadEvent)
        );
        assert_eq!(book.status(), BookStatus::Stale);
    }
}

#[test]
fn a_reset_forgets_the_book_and_its_sequence() {
    let mut book = live(1_000, &[(100, 2)], &[(101, 3)]);
    assert_eq!(
        book.apply(&MdEvent::book_reset(ID)),
        BookUpdate::NeedsSnapshot(ResyncReason::Reset)
    );
    assert_eq!(book.status(), BookStatus::AwaitingSnapshot);
    assert_eq!(book.apply(&delta(2, Side::Bid, 7, 1)), BookUpdate::Held);
    assert_eq!(feed(&mut book, &snapshot(1, &[], &[])), BookUpdate::Synced);
    assert_eq!(book.best_bid(), Some(level(7, 1)));
}

#[test]
fn other_events_are_not_the_books_business() {
    let mut book = live(10, &[(100, 2)], &[]);
    let trade = MdEvent::trade(ID, 99, Side::Bid, px(100), qty(1));
    assert_eq!(book.apply(&trade), BookUpdate::NotBook);
    assert_eq!(book.last_seq(), Some(10));
}

struct Random(u64);

impl Random {
    fn below(&mut self, bound: u64) -> u64 {
        // xorshift64
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

type Side_ = BTreeMap<i64, i64>;

fn model_snapshot(seq: u64, bids: &Side_, asks: &Side_) -> Vec<MdEvent> {
    let pairs = |side: &Side_| side.iter().map(|(&p, &q)| (p, q)).collect::<Vec<_>>();
    snapshot(seq, &pairs(bids), &pairs(asks))
}

#[test]
fn a_live_book_always_matches_the_venue_whatever_gets_lost() {
    for seed in 1..=20u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (mut bids, mut asks) = (Side_::new(), Side_::new());
        let mut book = L2Book::with_held_capacity(8);
        let mut wanted = true;
        let mut synced = 0;
        for seq in 1..=3_000u64 {
            let side = if random.below(2) == 0 {
                Side::Bid
            } else {
                Side::Ask
            };
            let price = random.below(30) as i64 + if side == Side::Bid { 70 } else { 101 };
            let quantity = random.below(4) as i64;
            let venue = if side == Side::Bid {
                &mut bids
            } else {
                &mut asks
            };
            if quantity == 0 {
                venue.remove(&price);
            } else {
                venue.insert(price, quantity);
            }
            // One delta in twenty is lost.
            if random.below(20) != 0 {
                let update = book.apply(&delta(seq, side, price, quantity));
                wanted |= matches!(update, BookUpdate::NeedsSnapshot(_));
            }
            if wanted && random.below(4) == 0 {
                let mut events = model_snapshot(seq, &bids, &asks);
                if events.len() > 2 && random.below(10) == 0 {
                    events.remove(1);
                }
                wanted = false;
                for event in &events {
                    match book.apply(event) {
                        BookUpdate::NeedsSnapshot(_) => wanted = true,
                        BookUpdate::Synced => synced += 1,
                        _ => {}
                    }
                }
            }
            if book.is_live() && book.last_seq() == Some(seq) {
                let expected_bids: Vec<Level> =
                    bids.iter().rev().map(|(&p, &q)| level(p, q)).collect();
                let expected_asks: Vec<Level> = asks.iter().map(|(&p, &q)| level(p, q)).collect();
                assert_eq!(
                    book.bids().collect::<Vec<_>>(),
                    expected_bids,
                    "seed {seed}"
                );
                assert_eq!(
                    book.asks().collect::<Vec<_>>(),
                    expected_asks,
                    "seed {seed}"
                );
            }
        }
        assert!(synced > 10, "seed {seed} synced only {synced} times");
    }
}
