//! A repeatable synthetic market: a snapshot per instrument, then book deltas and trades. It also
//! keeps its own model of every book, to check the replayed ones against.

use apex_md::{Level, MdEvent, Side};
use apex_model::{Px, Qty, SCALE};
use apex_refdata::InstrumentId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy)]
pub struct SynthConfig {
    pub instruments: u32,
    /// Price levels each side can use.
    pub depth: u32,
    /// Events after the opening snapshots.
    pub events: usize,
    pub seed: u64,
}

/// Levels of one book, best first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Book {
    pub bids: Vec<Level>,
    pub asks: Vec<Level>,
}

#[derive(Debug, Clone)]
pub struct Stream {
    pub instruments: u32,
    /// The opening snapshots.
    pub warmup: Vec<MdEvent>,
    pub events: Vec<MdEvent>,
    /// How every book should end up.
    pub books: Vec<Book>,
}

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        // xorshift cannot leave zero.
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound.max(1)
    }
}

/// A price step of 0.05.
const TICK: i128 = SCALE / 20;

struct Market {
    mid: i64,
    seq: u64,
    trades: u64,
    /// Quantity by distance from the middle, in ticks.
    bids: BTreeMap<i64, i64>,
    asks: BTreeMap<i64, i64>,
}

impl Market {
    fn price(&self, side: Side, distance: i64) -> Px {
        let ticks = match side {
            Side::Ask => self.mid + distance,
            _ => self.mid - distance,
        };
        Px::from_raw(i128::from(ticks) * TICK)
    }

    fn levels(&self, side: Side) -> Vec<Level> {
        let levels = match side {
            Side::Ask => &self.asks,
            _ => &self.bids,
        };
        levels
            .iter()
            .map(|(&distance, &qty)| Level {
                price: self.price(side, distance),
                qty: Qty::from_int(qty),
            })
            .collect()
    }
}

pub fn generate(config: SynthConfig) -> Stream {
    let mut random = Random::new(config.seed);
    let depth = u64::from(config.depth.max(1));
    let mut warmup = Vec::new();
    let mut markets: Vec<Market> = (0..config.instruments.max(1))
        .map(|index| {
            let mut market = Market {
                mid: 20_000 + 1_000 * i64::from(index),
                seq: 1,
                trades: 0,
                bids: BTreeMap::new(),
                asks: BTreeMap::new(),
            };
            for distance in 1..=depth as i64 {
                market.bids.insert(distance, 1 + random.below(1_000) as i64);
                market.asks.insert(distance, 1 + random.below(1_000) as i64);
            }
            let id = InstrumentId(index);
            warmup.push(MdEvent::snapshot_begin(id, 1));
            let mut count = 0;
            for side in [Side::Bid, Side::Ask] {
                for level in market.levels(side) {
                    warmup.push(MdEvent::snapshot_level(id, 1, side, level.price, level.qty));
                    count += 1;
                }
            }
            warmup.push(MdEvent::snapshot_end(id, 1, count));
            market
        })
        .collect();

    let events = (0..config.events)
        .map(|_| {
            let index = random.below(markets.len() as u64) as usize;
            let id = InstrumentId(index as u32);
            let market = &mut markets[index];
            let side = if random.below(2) == 0 {
                Side::Bid
            } else {
                Side::Ask
            };
            if random.below(5) == 0 {
                market.trades += 1;
                let quantity = Qty::from_int(1 + random.below(100) as i64);
                return MdEvent::trade(id, market.trades, side, market.price(side, 1), quantity);
            }
            // Most changes are near the top of a real book.
            let distance = 1 + random.below(depth).min(random.below(depth)) as i64;
            let quantity = if random.below(8) == 0 {
                0
            } else {
                1 + random.below(1_000) as i64
            };
            let price = market.price(side, distance);
            let levels = match side {
                Side::Ask => &mut market.asks,
                _ => &mut market.bids,
            };
            if quantity == 0 {
                levels.remove(&distance);
            } else {
                levels.insert(distance, quantity);
            }
            market.seq += 1;
            MdEvent::delta(id, market.seq, side, price, Qty::from_int(quantity))
        })
        .collect();

    Stream {
        instruments: markets.len() as u32,
        warmup,
        events,
        books: markets
            .iter()
            .map(|market| Book {
                bids: market.levels(Side::Bid),
                asks: market.levels(Side::Ask),
            })
            .collect(),
    }
}
