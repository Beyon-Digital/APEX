//! L2 books with sequence gap detection and resynchronisation.
//!
//! Per instrument the sequence rises by exactly one per book delta. A snapshot as of sequence `S`
//! is `SnapshotBegin(S)`, a `SnapshotLevel(S)` per level and `SnapshotEnd(S)` with the level
//! count; the next delta is `S + 1`. An adapter over a venue whose ids come in ranges checks the
//! venue's own continuity and skips a number when it finds a loss.
//!
//! Deltas that cannot be applied yet are held (a bounded number) and replayed on top of the next
//! snapshot. A book that is not live shows no levels at all.

use crate::event::{EventKind, MdEvent, Side};
use apex_model::{Px, Qty};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub price: Px,
    pub qty: Qty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookStatus {
    /// No snapshot since the start or the last reset.
    AwaitingSnapshot,
    Live,
    /// Something was lost; waiting for a snapshot.
    Stale,
}

/// Why a snapshot is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResyncReason {
    NoSnapshot,
    Gap {
        expected: u64,
        got: u64,
    },
    /// A delta without a price, quantity or side, or with a negative quantity.
    BadEvent,
    /// A snapshot lost or damaged on the way.
    BrokenSnapshot,
    Reset,
    /// An earlier request has gone unanswered.
    Unanswered,
}

/// What one event did to a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookUpdate {
    /// Not a book event.
    NotBook,
    Applied,
    /// Part of a snapshot still arriving.
    Staged,
    /// A snapshot, and every held delta after it, is now in the book.
    Synced,
    /// Kept to be replayed after a snapshot.
    Held,
    /// A delta already applied.
    Repeat,
    /// Dropped without harm: an old or damaged snapshot of a good book, or noise while waiting.
    Discarded,
    /// The caller should ask the venue for a snapshot.
    NeedsSnapshot(ResyncReason),
}

const DEFAULT_HELD: usize = 1_024;

#[derive(Debug)]
pub struct L2Book {
    /// Ascending, so the best bid is last: most changes happen near the end.
    bids: Vec<Level>,
    /// Descending, so the best ask is last.
    asks: Vec<Level>,
    status: BookStatus,
    last_seq: u64,
    held: VecDeque<MdEvent>,
    held_capacity: usize,
    /// A snapshot has been asked for in this episode.
    asked: bool,
    /// The sequence of the snapshot being assembled in `staged_*`.
    staging: Option<u64>,
    staged_bids: Vec<Level>,
    staged_asks: Vec<Level>,
}

impl Default for L2Book {
    fn default() -> Self {
        Self::new()
    }
}

/// Where `price` is, or belongs, in a side stored with its best level last.
fn position(levels: &[Level], side: Side, price: Px) -> Result<usize, usize> {
    levels.binary_search_by(|level| match side {
        Side::Ask => price.cmp(&level.price),
        _ => level.price.cmp(&price),
    })
}

fn sort_and_check(levels: &mut [Level], side: Side) -> bool {
    match side {
        Side::Ask => levels.sort_unstable_by_key(|level| std::cmp::Reverse(level.price)),
        _ => levels.sort_unstable_by_key(|level| level.price),
    }
    levels.windows(2).all(|pair| pair[0].price != pair[1].price)
}

impl L2Book {
    pub fn new() -> Self {
        Self::with_held_capacity(DEFAULT_HELD)
    }

    /// A book that holds at most `capacity` deltas while waiting for a snapshot.
    pub fn with_held_capacity(capacity: usize) -> Self {
        Self {
            bids: Vec::new(),
            asks: Vec::new(),
            status: BookStatus::AwaitingSnapshot,
            last_seq: 0,
            held: VecDeque::new(),
            held_capacity: capacity,
            asked: false,
            staging: None,
            staged_bids: Vec::new(),
            staged_asks: Vec::new(),
        }
    }

    pub fn apply(&mut self, event: &MdEvent) -> BookUpdate {
        match event.kind() {
            EventKind::BookDelta => self.delta(event),
            EventKind::BookReset => self.reset(),
            EventKind::SnapshotBegin => {
                self.staging = Some(event.seq());
                self.staged_bids.clear();
                self.staged_asks.clear();
                BookUpdate::Staged
            }
            EventKind::SnapshotLevel => self.stage(event),
            EventKind::SnapshotEnd => self.finish_snapshot(event),
            _ => BookUpdate::NotBook,
        }
    }

    pub fn status(&self) -> BookStatus {
        self.status
    }

    pub fn is_live(&self) -> bool {
        self.status == BookStatus::Live
    }

    /// The sequence the book is as of, while it is live.
    pub fn last_seq(&self) -> Option<u64> {
        self.is_live().then_some(self.last_seq)
    }

    pub fn best_bid(&self) -> Option<Level> {
        self.side(Side::Bid).last().copied()
    }

    pub fn best_ask(&self) -> Option<Level> {
        self.side(Side::Ask).last().copied()
    }

    /// Bids, best first.
    pub fn bids(&self) -> impl Iterator<Item = Level> + '_ {
        self.side(Side::Bid).iter().rev().copied()
    }

    /// Asks, best first.
    pub fn asks(&self) -> impl Iterator<Item = Level> + '_ {
        self.side(Side::Ask).iter().rev().copied()
    }

    /// Number of levels on one side.
    pub fn depth(&self, side: Side) -> usize {
        self.side(side).len()
    }

    /// The best bid is at or above the best ask, as venues allow in some auctions.
    pub fn is_crossed(&self) -> bool {
        matches!(
            (self.best_bid(), self.best_ask()),
            (Some(bid), Some(ask)) if bid.price >= ask.price
        )
    }

    fn side(&self, side: Side) -> &[Level] {
        match side {
            _ if !self.is_live() => &[],
            Side::Bid => &self.bids,
            Side::Ask => &self.asks,
            Side::Unknown => &[],
        }
    }

    fn delta(&mut self, event: &MdEvent) -> BookUpdate {
        let Some((side, level)) = level_of(event).filter(|(_, level)| !level.qty.is_negative())
        else {
            if !self.is_live() {
                return BookUpdate::Discarded;
            }
            self.status = BookStatus::Stale;
            self.held.clear();
            return self.ask(ResyncReason::BadEvent);
        };
        if self.is_live() {
            let expected = self.last_seq.saturating_add(1);
            if event.seq() <= self.last_seq {
                return BookUpdate::Repeat;
            }
            if event.seq() == expected {
                self.set(side, level);
                self.last_seq = expected;
                return BookUpdate::Applied;
            }
            self.status = BookStatus::Stale;
            self.held.clear();
            self.hold(*event);
            return self.ask(ResyncReason::Gap {
                expected,
                got: event.seq(),
            });
        }
        self.hold(*event);
        if self.asked {
            BookUpdate::Held
        } else {
            self.ask(ResyncReason::NoSnapshot)
        }
    }

    fn set(&mut self, side: Side, level: Level) {
        let levels = match side {
            Side::Ask => &mut self.asks,
            _ => &mut self.bids,
        };
        match (position(levels, side, level.price), level.qty.is_zero()) {
            (Ok(at), true) => {
                levels.remove(at);
            }
            (Ok(at), false) => levels[at] = level,
            (Err(at), false) => levels.insert(at, level),
            (Err(_), true) => {}
        }
    }

    fn hold(&mut self, event: MdEvent) {
        if self.held_capacity == 0 {
            return;
        }
        if self.held.len() == self.held_capacity {
            self.held.pop_front();
        }
        self.held.push_back(event);
    }

    fn ask(&mut self, reason: ResyncReason) -> BookUpdate {
        self.asked = true;
        BookUpdate::NeedsSnapshot(reason)
    }

    fn reset(&mut self) -> BookUpdate {
        self.bids.clear();
        self.asks.clear();
        self.held.clear();
        self.staging = None;
        self.last_seq = 0;
        self.status = BookStatus::AwaitingSnapshot;
        self.ask(ResyncReason::Reset)
    }

    fn stage(&mut self, event: &MdEvent) -> BookUpdate {
        if self.staging != Some(event.seq()) {
            return BookUpdate::Discarded;
        }
        match level_of(event).filter(|(_, level)| level.qty.is_positive()) {
            Some((Side::Ask, level)) => self.staged_asks.push(level),
            Some((_, level)) => self.staged_bids.push(level),
            None => return self.broken_snapshot(),
        }
        BookUpdate::Staged
    }

    fn broken_snapshot(&mut self) -> BookUpdate {
        self.staging = None;
        if self.is_live() {
            BookUpdate::Discarded
        } else {
            self.ask(ResyncReason::BrokenSnapshot)
        }
    }

    fn finish_snapshot(&mut self, end: &MdEvent) -> BookUpdate {
        let levels = self.staged_bids.len() + self.staged_asks.len();
        let whole = self.staging == Some(end.seq())
            && end.qty() == Some(Qty::from_int(levels as i64))
            && sort_and_check(&mut self.staged_bids, Side::Bid)
            && sort_and_check(&mut self.staged_asks, Side::Ask);
        if !whole {
            return self.broken_snapshot();
        }
        self.staging = None;
        if self.is_live() && end.seq() < self.last_seq {
            return BookUpdate::Discarded;
        }
        // Swapping keeps both buffers' capacity for the next snapshot.
        std::mem::swap(&mut self.bids, &mut self.staged_bids);
        std::mem::swap(&mut self.asks, &mut self.staged_asks);
        self.last_seq = end.seq();
        self.status = BookStatus::Live;
        self.asked = false;
        self.replay()
    }

    /// Apply the held deltas that follow the snapshot just installed.
    fn replay(&mut self) -> BookUpdate {
        while let Some(event) = self.held.front().copied() {
            let expected = self.last_seq.saturating_add(1);
            if event.seq() > expected {
                self.status = BookStatus::Stale;
                return self.ask(ResyncReason::Gap {
                    expected,
                    got: event.seq(),
                });
            }
            self.held.pop_front();
            if event.seq() == expected {
                if let Some((side, level)) = level_of(&event) {
                    self.set(side, level);
                    self.last_seq = expected;
                }
            }
        }
        BookUpdate::Synced
    }
}

/// The side and level an event describes, if it has all three parts.
fn level_of(event: &MdEvent) -> Option<(Side, Level)> {
    let side = match event.side() {
        Side::Unknown => return None,
        side => side,
    };
    let level = Level {
        price: event.price()?,
        qty: event.qty()?,
    };
    Some((side, level))
}
