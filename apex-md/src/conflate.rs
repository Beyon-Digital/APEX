//! The conflated interface feed: the latest quote per instrument, handed over as fast as the
//! reader takes them. A slow reader sees fewer, newer quotes, never a backlog, and never misses a
//! final value.

use crate::ring::Producer;
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use std::collections::VecDeque;

/// One side of a top of book; feeds without depth may not give a size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quoted {
    pub price: Px,
    pub qty: Option<Qty>,
}

/// What the interface is told about one instrument. A value no event has given is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiQuote {
    pub instrument: InstrumentId,
    pub bid: Option<Quoted>,
    pub ask: Option<Quoted>,
    pub last: Option<Px>,
    /// Size of the last trade.
    pub last_qty: Option<Qty>,
    pub day_volume: Option<Qty>,
    pub day_open: Option<Px>,
    pub change_pct: Option<Px>,
    /// Times of the latest event in this quote.
    pub exchange_ts_ns: Option<u64>,
    pub recv_ts_ns: u64,
    /// How many batches this quote conflates since the previous one sent.
    pub batches: u32,
    /// The instrument has a depth book and it is not live, so there is no bid or ask.
    pub book_stale: bool,
}

impl UiQuote {
    fn empty(instrument: InstrumentId) -> Self {
        Self {
            instrument,
            bid: None,
            ask: None,
            last: None,
            last_qty: None,
            day_volume: None,
            day_open: None,
            change_pct: None,
            exchange_ts_ns: None,
            recv_ts_ns: 0,
            batches: 0,
            book_stale: false,
        }
    }
}

#[derive(Debug)]
struct Slot {
    /// Being built from the current batch.
    working: UiQuote,
    /// As of the last whole batch.
    published: Option<UiQuote>,
    edited: bool,
    /// Batches published and not yet sent; the slot is queued while this is not zero.
    unsent: u32,
}

#[derive(Debug)]
pub(crate) struct Conflator {
    slots: Vec<Option<Box<Slot>>>,
    /// Instruments with something unsent, oldest first; each appears once.
    queue: VecDeque<InstrumentId>,
}

impl Conflator {
    pub(crate) fn new(instruments: usize) -> Self {
        Self {
            slots: std::iter::repeat_with(|| None).take(instruments).collect(),
            queue: VecDeque::with_capacity(instruments),
        }
    }

    /// The quote to change. `id` is within the capacity given to [`new`](Self::new).
    pub(crate) fn edit(&mut self, id: InstrumentId) -> &mut UiQuote {
        let slot = self.slots[id.index()].get_or_insert_with(|| {
            Box::new(Slot {
                working: UiQuote::empty(id),
                published: None,
                edited: false,
                unsent: 0,
            })
        });
        slot.edited = true;
        &mut slot.working
    }

    /// Make the edits since the last commit visible, if there are any.
    pub(crate) fn commit(&mut self, id: InstrumentId) {
        let Some(slot) = self.slots[id.index()].as_deref_mut() else {
            return;
        };
        if !std::mem::take(&mut slot.edited) {
            return;
        }
        if slot.unsent == 0 {
            self.queue.push_back(id);
        }
        slot.unsent = slot.unsent.saturating_add(1);
        let mut published = slot.working;
        published.batches = slot.unsent;
        slot.published = Some(published);
    }

    pub(crate) fn quote(&self, id: InstrumentId) -> Option<&UiQuote> {
        self.slots.get(id.index())?.as_deref()?.published.as_ref()
    }

    /// Send as many queued quotes as the ring takes; the rest wait and keep absorbing updates.
    pub(crate) fn flush(&mut self, sink: &mut Producer<UiQuote>) -> usize {
        let mut sent = 0;
        while let Some(&id) = self.queue.front() {
            let Some(slot) = self.slots[id.index()].as_deref_mut() else {
                self.queue.pop_front();
                continue;
            };
            if let Some(quote) = slot.published {
                if sink.try_push(quote).is_err() {
                    break;
                }
                sent += 1;
            }
            slot.unsent = 0;
            self.queue.pop_front();
        }
        sent
    }

    pub(crate) fn pending(&self) -> usize {
        self.queue.len()
    }
}
