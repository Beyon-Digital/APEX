//! The single-writer core. It owns every book and quote, has no locks and reads no clock: what it
//! does is a function of its state and the next event, so the same events in the same order give
//! the same results however they arrive.
//!
//! It has one input. Several feeds are merged before it (or each gets a core of its own), because
//! merging inside would make the order depend on thread timing.

use crate::book::{BookUpdate, L2Book, ResyncReason};
use crate::conflate::{Conflator, Quoted, UiQuote};
use crate::event::{EventKind, MdEvent};
use crate::ring::{Consumer, Producer};
use apex_refdata::InstrumentId;

#[derive(Debug, Clone, Copy)]
pub struct CoreConfig {
    /// Instrument ids below this are accepted.
    pub instruments: usize,
    /// Deltas each book holds while waiting for a snapshot.
    pub held_deltas: usize,
    /// Ask again for a snapshot not received after this long, by event receive time.
    pub resync_retry_ns: u64,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            instruments: 1_024,
            held_deltas: 1_024,
            resync_retry_ns: 5_000_000_000,
        }
    }
}

/// Runs on the core thread, so it must not block.
pub trait Handler {
    /// Called after `event` has been applied. `book` is the instrument's depth book, if it has one.
    fn on_event(&mut self, event: &MdEvent, book: Option<&L2Book>);

    /// The host should ask the venue for a snapshot of this book.
    fn on_resync_needed(&mut self, _instrument: InstrumentId, _reason: ResyncReason) {}
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoreStats {
    pub events: u64,
    pub unknown_instrument: u64,
    pub snapshots_requested: u64,
}

#[derive(Debug)]
struct Depth {
    book: L2Book,
    asked_at_ns: u64,
}

pub struct Core<H> {
    config: CoreConfig,
    /// Indexed by instrument id; a book exists once the instrument has had a book event.
    books: Vec<Option<Box<Depth>>>,
    quotes: Conflator,
    stats: CoreStats,
    handler: H,
}

fn is_book_event(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::BookDelta
            | EventKind::BookReset
            | EventKind::SnapshotBegin
            | EventKind::SnapshotLevel
            | EventKind::SnapshotEnd
    )
}

fn stamp(quote: &mut UiQuote, event: &MdEvent) {
    quote.exchange_ts_ns = event.exchange_ts_ns();
    quote.recv_ts_ns = event.recv_ts_ns();
}

impl<H: Handler> Core<H> {
    pub fn new(config: CoreConfig, handler: H) -> Self {
        Self {
            config,
            books: std::iter::repeat_with(|| None)
                .take(config.instruments)
                .collect(),
            quotes: Conflator::new(config.instruments),
            stats: CoreStats::default(),
            handler,
        }
    }

    pub fn apply(&mut self, event: &MdEvent) {
        let id = event.instrument();
        if id.index() >= self.config.instruments {
            self.stats.unknown_instrument += 1;
            return;
        }
        self.stats.events += 1;
        if is_book_event(event.kind()) {
            self.apply_to_book(event);
        } else {
            self.apply_to_quote(event);
        }
        if event.is_end_of_batch() {
            self.quotes.commit(id);
        }
        let book = self.books[id.index()].as_deref().map(|depth| &depth.book);
        self.handler.on_event(event, book);
    }

    fn apply_to_book(&mut self, event: &MdEvent) {
        let id = event.instrument();
        let held = self.config.held_deltas;
        let depth = self.books[id.index()].get_or_insert_with(|| {
            Box::new(Depth {
                book: L2Book::with_held_capacity(held),
                asked_at_ns: 0,
            })
        });
        let update = depth.book.apply(event);
        let resync = match update {
            BookUpdate::NeedsSnapshot(reason) => Some(reason),
            BookUpdate::Held => {
                let waited = event.recv_ts_ns().saturating_sub(depth.asked_at_ns);
                (waited >= self.config.resync_retry_ns).then_some(ResyncReason::Unanswered)
            }
            _ => None,
        };
        if matches!(
            update,
            BookUpdate::Applied | BookUpdate::Synced | BookUpdate::NeedsSnapshot(_)
        ) {
            let quote = self.quotes.edit(id);
            let side = |level: crate::book::Level| Quoted {
                price: level.price,
                qty: Some(level.qty),
            };
            quote.bid = depth.book.best_bid().map(side);
            quote.ask = depth.book.best_ask().map(side);
            quote.book_stale = !depth.book.is_live();
            stamp(quote, event);
        }
        if let Some(reason) = resync {
            depth.asked_at_ns = event.recv_ts_ns();
            // A book that can no longer be trusted is news at once, whole batch or not.
            self.quotes.commit(id);
            self.stats.snapshots_requested += 1;
            self.handler.on_resync_needed(id, reason);
        }
    }

    fn apply_to_quote(&mut self, event: &MdEvent) {
        let quote = self.quotes.edit(event.instrument());
        let top = || {
            event.price().map(|price| Quoted {
                price,
                qty: event.qty(),
            })
        };
        match event.kind() {
            EventKind::Trade => {
                quote.last = event.price();
                quote.last_qty = event.qty();
            }
            EventKind::BestBid => quote.bid = top(),
            EventKind::BestAsk => quote.ask = top(),
            EventKind::LastPrice => quote.last = event.price(),
            EventKind::DayVolume => quote.day_volume = event.qty(),
            EventKind::DayOpen => quote.day_open = event.price(),
            EventKind::ChangePct => quote.change_pct = event.price(),
            // Book events do not come here.
            EventKind::BookDelta
            | EventKind::BookReset
            | EventKind::SnapshotBegin
            | EventKind::SnapshotLevel
            | EventKind::SnapshotEnd => {}
        }
        stamp(quote, event);
    }

    /// Apply up to `max` waiting events and say how many there were.
    pub fn poll(&mut self, input: &mut Consumer<MdEvent>, max: usize) -> usize {
        let mut taken = 0;
        while taken < max {
            let Some(event) = input.try_pop() else { break };
            self.apply(&event);
            taken += 1;
        }
        taken
    }

    /// Send changed quotes to the interface, as many as its ring takes.
    pub fn flush_ui(&mut self, sink: &mut Producer<UiQuote>) -> usize {
        self.quotes.flush(sink)
    }

    /// Instruments with a change the interface has not been sent.
    pub fn ui_pending(&self) -> usize {
        self.quotes.pending()
    }

    pub fn book(&self, id: InstrumentId) -> Option<&L2Book> {
        self.books
            .get(id.index())?
            .as_deref()
            .map(|depth| &depth.book)
    }

    /// The instrument's quote as of its last whole batch.
    pub fn quote(&self, id: InstrumentId) -> Option<&UiQuote> {
        self.quotes.quote(id)
    }

    pub fn stats(&self) -> CoreStats {
        self.stats
    }

    pub fn handler(&self) -> &H {
        &self.handler
    }

    pub fn handler_mut(&mut self) -> &mut H {
        &mut self.handler
    }

    pub fn into_handler(self) -> H {
        self.handler
    }
}
