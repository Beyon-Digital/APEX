//! The market data event: one price and one quantity, exact, in one 64-byte cache line.

use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EventKind {
    /// A print. The side, if known, is the aggressor's: `Bid` for a buyer.
    Trade,
    /// Top of book from a feed without depth. No price means the side is now unknown.
    BestBid,
    BestAsk,
    /// Last traded price from a feed that reports state, not prints.
    LastPrice,
    /// Volume traded so far today (quantity).
    DayVolume,
    /// Today's opening price.
    DayOpen,
    /// Change against the previous close, in percent (price field).
    ChangePct,
    /// The new total quantity at one price level; zero removes the level.
    BookDelta,
    /// Forget the book and its sequence: after a reconnect, a change of source or a venue reset.
    BookReset,
    SnapshotBegin,
    SnapshotLevel,
    /// Closes a snapshot; the quantity is the number of levels sent.
    SnapshotEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Side {
    #[default]
    Unknown,
    Bid,
    Ask,
}

const END_OF_BATCH: u8 = 1;
const HAS_PRICE: u8 = 1 << 1;
const HAS_QTY: u8 = 1 << 2;

/// One market data event. Absent values are flagged, never written as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(64))]
pub struct MdEvent {
    // The 16-byte fields come first so nothing is lost to padding.
    price: i128,
    qty: i128,
    exchange_ts_ns: u64,
    recv_ts_ns: u64,
    seq: u64,
    instrument: u32,
    kind: EventKind,
    side: Side,
    flags: u8,
    reserved: u8,
}

const _: () = assert!(std::mem::size_of::<MdEvent>() == 64);

impl MdEvent {
    /// An event with no side, price, quantity or time, which ends its batch.
    pub fn new(kind: EventKind, instrument: InstrumentId, seq: u64) -> Self {
        Self {
            price: 0,
            qty: 0,
            exchange_ts_ns: 0,
            recv_ts_ns: 0,
            seq,
            instrument: instrument.0,
            kind,
            side: Side::Unknown,
            flags: END_OF_BATCH,
            reserved: 0,
        }
    }

    pub fn trade(instrument: InstrumentId, seq: u64, side: Side, price: Px, qty: Qty) -> Self {
        Self::new(EventKind::Trade, instrument, seq)
            .with_side(side)
            .with_price(price)
            .with_qty(qty)
    }

    pub fn delta(instrument: InstrumentId, seq: u64, side: Side, price: Px, qty: Qty) -> Self {
        Self::new(EventKind::BookDelta, instrument, seq)
            .with_side(side)
            .with_price(price)
            .with_qty(qty)
    }

    pub fn book_reset(instrument: InstrumentId) -> Self {
        Self::new(EventKind::BookReset, instrument, 0)
    }

    /// Starts a snapshot of the book as of `seq`.
    pub fn snapshot_begin(instrument: InstrumentId, seq: u64) -> Self {
        Self::new(EventKind::SnapshotBegin, instrument, seq).more_follows()
    }

    pub fn snapshot_level(
        instrument: InstrumentId,
        seq: u64,
        side: Side,
        price: Px,
        qty: Qty,
    ) -> Self {
        Self::new(EventKind::SnapshotLevel, instrument, seq)
            .with_side(side)
            .with_price(price)
            .with_qty(qty)
            .more_follows()
    }

    pub fn snapshot_end(instrument: InstrumentId, seq: u64, levels: u32) -> Self {
        Self::new(EventKind::SnapshotEnd, instrument, seq).with_qty(Qty::from_int(levels.into()))
    }

    pub fn with_side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    pub fn with_price(mut self, price: Px) -> Self {
        self.price = price.raw();
        self.flags |= HAS_PRICE;
        self
    }

    pub fn with_qty(mut self, qty: Qty) -> Self {
        self.qty = qty.raw();
        self.flags |= HAS_QTY;
        self
    }

    /// The venue's time in nanoseconds since the Unix epoch; 0 means it gave none.
    pub fn with_exchange_ts(mut self, ns: u64) -> Self {
        self.exchange_ts_ns = ns;
        self
    }

    /// When this process received it, in nanoseconds since the Unix epoch.
    pub fn with_recv_ts(mut self, ns: u64) -> Self {
        self.recv_ts_ns = ns;
        self
    }

    /// Another event of the same venue message comes after this one.
    pub fn more_follows(mut self) -> Self {
        self.flags &= !END_OF_BATCH;
        self
    }

    pub fn kind(&self) -> EventKind {
        self.kind
    }

    pub fn instrument(&self) -> InstrumentId {
        InstrumentId(self.instrument)
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn side(&self) -> Side {
        self.side
    }

    pub fn price(&self) -> Option<Px> {
        (self.flags & HAS_PRICE != 0).then(|| Px::from_raw(self.price))
    }

    pub fn qty(&self) -> Option<Qty> {
        (self.flags & HAS_QTY != 0).then(|| Qty::from_raw(self.qty))
    }

    pub fn exchange_ts_ns(&self) -> Option<u64> {
        (self.exchange_ts_ns != 0).then_some(self.exchange_ts_ns)
    }

    pub fn recv_ts_ns(&self) -> u64 {
        self.recv_ts_ns
    }

    pub fn is_end_of_batch(&self) -> bool {
        self.flags & END_OF_BATCH != 0
    }
}
