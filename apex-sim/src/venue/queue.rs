//! The level 2 model. The book is the recorded one and our orders do not change it: what they
//! take is noted beside it, so that nothing is taken twice before the venue states the level
//! again.
//!
//! A resting order waits behind what its level showed when it joined. Only trades bring its turn
//! nearer, or a level that has become smaller than what was ahead. A print is assumed to come
//! before the book change it causes.

use super::{acceptable, middle, reached, Exchange};
use crate::{Liquidity, SimError};
use apex_md::{BookUpdate, EventKind, L2Book, Level, MdEvent, Side as Depth};
use apex_model::{Px, Qty};
use apex_oms::Side;

/// The side of the book an order of `side` rests on.
fn own(side: Side) -> Depth {
    match side {
        Side::Buy => Depth::Bid,
        Side::Sell => Depth::Ask,
    }
}

fn shown(book: &L2Book, depth: Depth, price: Px) -> Qty {
    let at = |level: &Level| level.price == price;
    let found = match depth {
        Depth::Bid => book.bids().find(at),
        _ => book.asks().find(at),
    };
    found.map_or(Qty::ZERO, |level| level.qty)
}

fn less(a: Qty, b: Qty) -> Qty {
    a.checked_sub(b).unwrap_or(Qty::ZERO).max(Qty::ZERO)
}

impl Exchange {
    pub fn depth(&mut self, instrument: usize, event: &MdEvent) -> Result<(), SimError> {
        if event.kind() == EventKind::Trade {
            return match (event.price(), event.qty()) {
                (Some(price), Some(size)) => self.print_in_book(instrument, event, price, size),
                _ => Ok(()),
            };
        }
        let market = &mut self.markets[instrument];
        match market.book.apply(event) {
            BookUpdate::Applied => {
                if let Some(price) = event.price() {
                    market.taken.remove(&(event.side() == Depth::Bid, price));
                    self.restate(instrument, Some((event.side(), price)));
                }
            }
            BookUpdate::Synced => {
                market.taken.clear();
                self.restate(instrument, None);
            }
            _ => return Ok(()),
        }
        let market = &mut self.markets[instrument];
        if !market.traded {
            market.mark = middle(market.book.best_bid(), market.book.best_ask()).or(market.mark);
        }
        for index in self.open_in(instrument) {
            if self.orders[index].resting {
                self.crossed(instrument, index)?;
            } else {
                self.work(index)?;
            }
        }
        Ok(())
    }

    /// The venue has stated a level again, or the whole book: no more can be ahead of an order
    /// than its level now holds.
    fn restate(&mut self, instrument: usize, level: Option<(Depth, Px)>) {
        for index in self.open_in(instrument) {
            let order = &self.orders[index];
            let (true, Some(price)) = (order.resting, order.limit()) else {
                continue;
            };
            let depth = own(order.side());
            if level.is_some_and(|level| level != (depth, price)) {
                continue;
            }
            let size = shown(&self.markets[instrument].book, depth, price);
            let ahead = &mut self.orders[index].ahead;
            *ahead = Some(ahead.map_or(size, |ahead| ahead.min(size)));
        }
    }

    /// Execute an order that is not yet waiting in a queue against the book as it stands, and
    /// queue what is left of a limit.
    pub fn work(&mut self, index: usize) -> Result<(), SimError> {
        let order = &self.orders[index];
        let (instrument, side, limit) = (order.instrument, order.side(), order.limit());
        if order.trigger().is_some() || order.resting || !self.markets[instrument].book.is_live() {
            return Ok(());
        }
        let within = |price: Px| limit.is_none_or(|limit| acceptable(side, limit, price));
        self.sweep(instrument, index, side, within, None)?;
        let order = &self.orders[index];
        if let (Some(price), true) = (limit, order.remaining.is_positive()) {
            let size = shown(&self.markets[instrument].book, own(side), price);
            let order = &mut self.orders[index];
            order.resting = true;
            order.ahead = Some(size);
        }
        Ok(())
    }

    /// The other side has come through a resting order's price: it fills there, as far as is
    /// offered.
    fn crossed(&mut self, instrument: usize, index: usize) -> Result<(), SimError> {
        let order = &self.orders[index];
        let (side, Some(limit)) = (order.side(), order.limit()) else {
            return Ok(());
        };
        let within = |price: Px| price != limit && acceptable(side, limit, price);
        self.sweep(instrument, index, side, within, Some(limit))
    }

    /// Take the other side level by level while `within` allows, at each level's price or `at`.
    fn sweep(
        &mut self,
        instrument: usize,
        index: usize,
        side: Side,
        within: impl Fn(Px) -> bool,
        at: Option<Px>,
    ) -> Result<(), SimError> {
        let book = &self.markets[instrument].book;
        let levels: Vec<Level> = match side {
            Side::Buy => book.asks().take_while(|l| within(l.price)).collect(),
            Side::Sell => book.bids().take_while(|l| within(l.price)).collect(),
        };
        // The side taken is the bids when selling.
        let bids = side == Side::Sell;
        for level in levels {
            if !self.orders[index].remaining.is_positive() {
                break;
            }
            let key = (bids, level.price);
            let gone = self.markets[instrument]
                .taken
                .get(&key)
                .copied()
                .unwrap_or_default();
            let mut left = less(level.qty, gone);
            let before = left;
            let liquidity = if at.is_some() {
                Liquidity::Maker
            } else {
                Liquidity::Taker
            };
            self.fill_from(index, &mut left, at.unwrap_or(level.price), liquidity)?;
            let used = less(before, left);
            if used.is_positive() {
                let total = gone.checked_add(used).ok_or(SimError::Arithmetic)?;
                self.markets[instrument].taken.insert(key, total);
            }
        }
        Ok(())
    }

    fn print_in_book(
        &mut self,
        instrument: usize,
        event: &MdEvent,
        price: Px,
        size: Qty,
    ) -> Result<(), SimError> {
        // What was due before this print happens first.
        for index in self.open_in(instrument) {
            self.work(index)?;
        }
        let market = &mut self.markets[instrument];
        market.traded = true;
        market.mark = Some(price);
        // What our orders have had of this print.
        let mut had = Qty::ZERO;
        for index in self.open_in(instrument) {
            let order = &self.orders[index];
            let side = order.side();
            if let Some(trigger) = order.trigger() {
                // It goes to the book from the next event.
                if reached(side, trigger, price) {
                    self.orders[index].triggered = true;
                }
                continue;
            }
            let (true, Some(limit)) = (order.resting, order.limit()) else {
                continue;
            };
            let mut left = if price != limit && acceptable(side, limit, price) {
                less(size, had)
            } else if price == limit && event.side() == own(side.opposite()) {
                // A print's side is the aggressor's: a seller's, `Ask`, is against bids.
                let Some(ahead) = order.ahead else {
                    continue;
                };
                self.orders[index].ahead = Some(less(ahead, size));
                less(less(size, ahead), had)
            } else {
                continue;
            };
            let before = left;
            self.fill_from(index, &mut left, limit, Liquidity::Maker)?;
            had = had
                .checked_add(less(before, left))
                .ok_or(SimError::Arithmetic)?;
        }
        Ok(())
    }
}
