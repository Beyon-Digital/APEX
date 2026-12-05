# Phase 5, first increment: instrument master, market data core and measurement

> Parent: [APEX Studio upgrade](2026-12-04-apex-studio-upgrade-design.md), Phase 5. The owner asked for the phases to be completed autonomously, so this design was written and implemented without a separate approval step.

## Goal and limits

Build the pieces of market data v2 as self-contained crates, with tests and measured latency. **Nothing in the app uses them yet**: `apex-core`, `apex-adapters`, `apex-tauri` and `apex-ui` are unchanged, and today's `Tick` pipeline keeps running as it is.

Not in this increment: venue feed handlers on the new events, native strategies, order encoding, wiring into the aggregator or UI, tick capture and replay from disk (Phase 7), thread pinning or scheduling priority, a CI latency gate (`.github` is not edited here).

| Crate | Holds |
|---|---|
| `apex-refdata` | Instrument master: venue-independent keys, reference fields, mapping to and from today's symbols and Zerodha trading symbols |
| `apex-md` | 64-byte market data event, bounded rings, L2 books, conflated interface feed, single-writer core loop, bridge to and from `Tick` |
| `apex-bench` | criterion benchmarks and a replay latency measurement |

All three crates are `#![forbid(unsafe_code)]`.

## `apex-refdata`

### Instrument keys

A key says what an instrument is, independent of who quotes it. Text form, which is also its serialised form:

| Kind | Form | Example |
|---|---|---|
| Equity | `EQ:venue:symbol` | `EQ:XNSE:RELIANCE` |
| Future | `FUT:venue:underlying:expiry` | `FUT:XNSE:NIFTY:2026-12-31` |
| Option | `OPT:venue:underlying:expiry:strike:right` | `OPT:XNSE:NIFTY:2026-12-31:24000:CE` |
| Perpetual | `PERP:venue:base/quote` | `PERP:BINANCE:BTC/USDT` |
| Spot | `SPOT:venue:base/quote` | `SPOT:COINBASE:BTC/USD` |

Venues are ISO market identifier codes where one exists (`XNSE`, `XBOM`, `XMCX`, `XNAS`) and a short name otherwise. A venue's derivative segment is not a separate venue: NFO and CDS contracts are `XNSE`, BFO and BCD are `XBOM`; the kind says they are derivatives. Parts are validated and upper-cased on construction, a strike is a positive exact `Px`, and parsing a key and printing it gives the canonical form.

### Reference fields

`Instrument` holds the key and, each only when a source states it: name, tick size, lot size, multiplier, currency. Expiry, strike and right are part of the key, so they exist exactly for the kinds that have them. Nothing is defaulted. The Kite instrument list states neither currency nor multiplier, so instruments loaded from it have neither.

### Mapping

Today's symbols do not always say enough to build a key, and the mapping never fills the gap with a guess:

| Input | Result |
|---|---|
| `RELIANCE.NS`, `TCS.BO`, `NSE:RELIANCE`, `BSE:TCS` | equity key |
| `BTC/USDT` with the quoting venue given | spot key |
| `BTC-USD` with the quoting venue given | spot key. Without a venue a hyphen is not read as a pair (`BRK-B` is a stock) |
| `BTC/USDT` with no venue | error: venue not stated |
| `AAPL`, `BTCUSDT` | error: venue not stated. They resolve only through a symbol registered in the master |
| `NFO:NIFTY2610624000CE` (weekly form) | option key: the symbol states the full date |
| `NFO:NIFTY26DEC24000CE` (monthly form) | error: expiry day not stated. It resolves through the master |

The reverse direction gives `X.NS`, `X.BO`, a plain ticker for US equities and `BASE/QUOTE` for spot. A derivative's trading symbol cannot be derived from its date (monthly or weekly depends on the exchange calendar), so it comes from the master only. Perpetuals have no representation today.

The authoritative path for Zerodha is loading the instrument list: underlying (`name`), expiry, strike, tick and lot come from its columns, and the master records the trading symbol and today's APEX symbol (`RELIANCE.NS`, `NFO:NIFTY26DECFUT`) as aliases. Rows that are none of the five kinds (indices, unknown types) or that are incomplete are skipped and reported with a reason.

A parser for the trading symbol alone is provided for the cases without a master. Its one known ambiguity: in the weekly form with a numeric month, an underlying that ends in a digit cannot be told apart from the year. Loading from the list is not affected.

### Instrument ids

The master hands out dense `InstrumentId(u32)` values, used as the instrument field of events and as array indices in the core. They are stable for the life of the master, including across reloads, and are **not** stable across processes. Anything persisted must store the key.

## `apex-md`

### Event

`MdEvent` is `#[repr(C, align(64))]`, `Copy`, exactly 64 bytes (checked at compile time):

| Field | Bytes | Meaning |
|---|---|---|
| price | 16 | `Px` units (10^-12), exact |
| quantity | 16 | `Qty` units |
| exchange time | 8 | ns since the Unix epoch; 0 means the venue gave none |
| receive time | 8 | ns since the Unix epoch, stamped by the producer from a monotonic clock anchored once to wall time |
| sequence | 8 | see below |
| instrument | 4 | `InstrumentId` |
| kind, side, flags, reserved | 4 | flags: price present, quantity present, end of batch |

An event carries one price and one quantity at full precision. A two-sided quote is therefore two events, and the end-of-batch flag marks the last event of one venue message. An absent price or quantity is a flag, never a zero. A quote event without a price means "this side is now unknown".

Kinds: trade, best bid, best ask, last price, day volume, day open, change percent, book delta, book reset, snapshot begin, snapshot level, snapshot end.

### Rings

`ring(capacity)` returns a `Producer` and a `Consumer`. Neither can be cloned and both need `&mut self`, so single producer and single consumer is enforced by the type system. The storage is `crossbeam::queue::ArrayQueue`: bounded, lock-free, already in the lock file, and it keeps this crate free of `unsafe`. It is a multi-producer queue used by one producer, so it pays a compare-and-swap a dedicated SPSC ring would not; the measurements below decide whether that matters (a swap would stay behind these two types).

A full ring never blocks and never grows. The producer gets the value back, or drops it and counts it. Dropping a book event is safe because the sequence then has a hole and the book resynchronises.

### L2 books and sequences

The contract for book events: per instrument, the sequence rises by exactly 1 per book delta. A snapshot as of sequence `S` is `SnapshotBegin(S)`, one `SnapshotLevel(S)` per level, `SnapshotEnd(S)` carrying the number of levels; the next delta is `S+1`. An adapter over a venue whose ids come in ranges checks the venue's own continuity and skips a number when it detects a loss.

| State | Delta | Result |
|---|---|---|
| waiting for a snapshot | any | held in a bounded buffer; a snapshot is requested once |
| live | `seq = last + 1` | applied |
| live | `seq <= last` | ignored as a repeat |
| live | `seq > last + 1` | gap: book goes stale, delta is held, snapshot requested |
| stale | any | held |

A completed snapshot installs the levels, then replays held deltas newer than it. If they do not join on, the book stays stale and asks again. A snapshot is assembled aside and installed in one step; a level count that does not match, a bad level or a repeated price discards it. An old snapshot arriving at a live book is ignored. A negative quantity or a delta without price or side makes a live book stale. `BookReset` empties the book and forgets the sequence: a feed must send it after a reconnect, a change of source or a venue sequence reset, since otherwise the new, lower numbers look like repeats.

A book that is not live reports no best bid, no best ask and no levels. Stale depth is never presented as depth. The core repeats an unanswered snapshot request after a configurable interval, measured in event receive time and checked as further deltas arrive: a core that reads no clock cannot notice silence, so a host with a quiet instrument must time out its own requests.

### Single-writer core

`Core` owns every book and every quote. It has one input ring, no locks and no clock: `apply` is a function of the state and the event. The same events in the same order therefore give the same books, the same handler calls and the same resync requests, however they are batched. A `Handler` is called on the core thread after each event has been applied, with the instrument's book. Events for an instrument id beyond the configured capacity are counted and dropped.

Several feeds are merged before the ring (or get a core each). Merging inside the core would make the order, and so the result, depend on thread timing.

A separate thread shell (`run` / `spawn`) drains the ring, flushes the interface feed on a timer and idles. Two idle strategies: spin (lowest latency, one core busy) and backoff (spin, then yield, then sleep), for laptops.

### Conflated feed

The interface does not need every event. The core keeps the latest quote per instrument and a first-in, first-out set of the ones that changed. A quote changes only at the end of a batch (a book turning stale is shown at once). A flush moves as many as fit into a ring of `UiQuote`; the rest stay queued and keep absorbing updates. A slow reader therefore sees fewer, newer quotes, never a backlog and never a permanently missed final value. Each `UiQuote` says how many batches it conflates and whether its book is stale.

### Bridge to `Tick`

`TickEncoder` turns a `Tick` into six events ending a batch (bid, ask, last, volume, open, change percent). `TickAssembler` turns batches back into `Tick`s for instruments it has been told the symbol and source of.

Where the two models differ:

- `Tick` holds `f64`. Values are converted through their shortest decimal form and rounded to 12 places, so any value with at most 12 decimals survives a round trip unchanged.
- A bid, ask or last that is zero, negative or not finite becomes absent. `Tick` cannot express an absent bid or ask, so the way back repeats the last price, which is what the Binance and Kite adapters do today. Without a last price there is no `Tick`.
- `Tick.volume` is a `u64`: fractional volume is truncated on the way back.
- The exchange time is whatever `Tick.time` holds; some adapters stamp local time there.
- Ticks are rebuilt from quote and trade events. An instrument that only has a depth book produces none.

The bridge makes `apex-md` depend on `apex-core`. `apex-core` therefore cannot depend on `apex-md` while the bridge lives here; when the aggregator moves onto `apex-md`, the bridge moves to `apex-core` or a crate of its own.

## `apex-bench`

- criterion benchmarks: ring hand-off, book delta at several depths, snapshot load, core apply, tick encoding, conflated flush.
- A replay measurement over a deterministic synthetic stream (snapshots, then book deltas and trades over several instruments). A producer thread paces events, stamps the receive time just before the push, and the handler on the core thread reads the clock. Reported: event-to-handler (all events), event-to-updated-book (book deltas), and the cost of applying a delta on one thread; p50, p99, p99.9 and maximum, with the timer's measured resolution.
- `cargo test` runs a short replay, checks that nothing is lost and that the final books match an independent model, and prints the latencies. It does not fail on them, because shared and laptop machines are noisy. `APEX_BENCH_ENFORCE=1` makes it fail when the target is missed, for a quiet dedicated runner later.

The plan's target is tick-to-wire with a native strategy, p50 at most 20 µs and p99 at most 100 µs, excluding the durable commit and the venue round trip. This increment can only measure the first part of that path: ring, core, book and handler. Strategy, risk, order encoding and the socket write do not exist yet, so meeting the numbers here shows headroom, not that the target is met.

## Measured (5 December 2026)

Development machine: Apple silicon (arm64), 12 processors, macOS 27.3, timer step 41 ns, shared with other builds (load average 4 to 19 during the runs), release build, no thread pinning or priority. Synthetic stream over 8 instruments with up to 100 levels a side. `replay-latency`, three runs of each, two passes (the first at the higher load):

| Offered load and idle strategy | p50 | p99 | Runs within target |
|---|---|---|---|
| 100k events/s, spin | 0.17 to 0.21 µs | 2.6 µs to 33 ms | 5 of 6 |
| 10k events/s, spin | 0.17 to 0.21 µs | 0.7 to 13.6 µs | 6 of 6 |
| 100k events/s, backoff (50 µs sleep) | 11 to 91 µs | 67 µs to 26 ms | 1 of 6 |
| 1k events/s, backoff | 33 to 250 µs | 70 µs to 10 ms | 0 of 6 |

Event-to-updated-book was within a few percent of event-to-handler in every run. p99.9 and the maximum reach milliseconds in most runs, which is the operating system taking the thread away.

criterion: ring push and pop 5.3 ns; a delta at the best level 4.6 to 8.3 ns for 20 to 2,000 levels; a delta at the far end 16 ns, 70 ns and 526 ns for 20, 200 and 2,000 levels; the core over a mixed stream 18.8 ns an event (53 million a second); one conflated change sent 21 ns; one `Tick` to events 270 ns.

What this means:

- **With a spinning core thread** the measured part of the path is far inside p50 ≤ 20 µs and p99 ≤ 100 µs, except when the machine is heavily loaded.
- **With backoff, the default for laptops, it does not meet the target.** An event that arrives while the thread sleeps waits for the operating system to wake it, which takes longer than the sleep asked for. A wake-up from the producer, or a longer spin window, is needed before backoff can be used where latency matters.
- This is event-to-handler and book update only, not tick-to-wire.

## Verification

Test-first. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace --locked`. Benchmarks and the replay measurement run in release on the development machine.

## Later increments

Feed handlers that emit `MdEvent` (Kite binary frames, Binance depth), recorded-data tests of the `f64` bridge, a native strategy and order path measured to the socket, the latency gate in CI, moving the aggregator and the interface feed over, core-thread scheduling on each OS.
