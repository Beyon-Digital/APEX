> Status: design for the first Phase 8 increment, written on 5 December 2026 under the owner's instruction to complete the phases without waiting for design approval. `apex-sim` is self-contained: nothing in `apex-core`, `apex-adapters`, `apex-tauri` or the UI uses it, and it reaches no broker or market. The backtester the app runs today is unchanged.
>
> Since 6 December 2026 the app's backtests run on it: `2026-12-06-phase8-wiring-design.md`.

# Phase 8, increment 1: `apex-sim`

## Problem

| Defect in today's backtester (`apex-core/src/application/backtest_engine.rs`) | Answer in `apex-sim` |
|---|---|
| Fills at the signal bar's close (look-ahead) | A bar is seen only once it has closed; an order can fill no earlier than the next bar that opens after the order reaches the venue |
| Annualises with √252 whatever the bar is | Periods per year come from the stated return interval and trading calendar |
| Equity marks only the current symbol | One ledger over every instrument, each at its own last price |
| Long only | Signed positions; shorting is a property of the instrument |
| One symbol, spot-like | Many instruments, with multipliers, margin, funding and liquidation |
| Its own order and cash logic | Orders go through `apex-oms`: the same risk gate, order state machine and position book as live |
| Walk-forward fits nothing | Parameters are chosen on one window and scored on the next |

## Shape

```text
events ──▶ engine (one thread, one queue ordered by time and phase)
              │  data, delayed by latency
              ▼
           Strategy ──submit/cancel──▶ Oms ──Venue trait──▶ SimVenue
              ▲                         ▲                     │ matching, margin, fees,
              └──────── on_order ───────┴──── reports ────────┘ venue ledger
                                        │
                                        ▼
                                     SimLog (EventLog): in-memory hash chain on simulated time
```

| Module | Holds |
|---|---|
| `calendar` | Trading calendar, return interval, periods per year, period boundaries |
| `data` | Bars, trades, quotes, `apex-md` book events, funding |
| `instrument` | Contract multiplier, tick, lot, margin, shorting, fee schedule, fill model |
| `fees` | Versioned fee schedules as data |
| `latency` | Delays and seeded jitter |
| `venue` | `SimVenue` (internal to the crate): the `apex_oms::Venue`, matching and the venue's own ledger |
| `engine`, `strategy` | The event loop and what a strategy may see and do |
| `log` | The deterministic `apex_oms::EventLog` |
| `metrics` | Returns, annualisation, drawdown |
| `research` | Parameter sweeps and walk-forward |

Dependencies: `apex-model`, `apex-oms`, `apex-journal` (record types only), `apex-md`, `apex-refdata` and workspace crates already in the lock file. No change to any other crate.

## No look-ahead

The strategy never receives the data set. It receives one event at a time, and a `Context` whose history, prices, books, positions and orders contain only what has been delivered up to now.

* A bar carries an open time and a close time and is delivered at its close (plus data latency).
* At one instant everything happens in a fixed order of phases:

| Phase | At time `t` |
|---|---|
| 0 | Market data reaches the venue: closing bars (resting limit and stop orders are matched against their range), trades, quotes, book events, funding. Prices are marked, margin is checked, equity is observed |
| 1 | Venue reports reach the order manager; the strategy is told |
| 2 | Market data reaches the strategy. Everything due at `t` is added to its view before the first callback, so instruments that close together are seen together |
| 3 | Orders and cancels reach the venue |
| 4 | Bars open: working orders are matched at the open price |
| 5 | Reports of what the opens did reach the order manager. They follow every open, so nobody reacts to one open in time to trade at another |

So with no latency, an order decided on the close of bar `k` fills at the open of bar `k+1`.

Tests prove it three ways: cutting the data off after any time leaves every earlier decision and fill unchanged; changing everything after a time does the same; and at every callback no visible data is later than now.

## Fill models

Chosen per instrument; data of the wrong kind for the model is refused. Orders rest until filled or cancelled.

**Next bar.** Only a bar that opens at or after an order's arrival can fill it.

* At the open: a market order fills at the open plus slippage; a limit order at or through its price fills at the open; a stop whose trigger the open has passed fills at the open plus slippage.
* Over the range (judged at the close): a limit order fills at its limit when the price trades strictly through it (optionally when it only touches); a stop fills at its trigger plus slippage when the range reaches it; a stop-limit triggered inside a bar rests from the next bar on, because the path inside the bar is not known. An order that arrived in answer to the open takes part in the range, never in the open price, so it gets its limit and no improvement.
* Optionally no more than a stated share of a bar's volume fills; the rest waits.
* A market order never fills at a close.
* A cancel of a limit or stop that arrives while a bar the order takes part in is forming is answered when the bar is judged: what the bar did may already have happened. A fill then wins over the cancel.
* Strictness has a cost: with contiguous bars, any order latency at all misses the next open and fills at the one after.
* Orders of one bar are matched in arrival order. A bar that would trigger both a stop and a target fills both; there is no one-cancels-other.

**Tick.** Trades and top-of-book quotes. An order is matched only against events after its arrival. Market orders take the quote (trades if the instrument has no quotes). A limit order marketable on the first quote it meets takes that quote; afterwards it rests and fills at its limit, from quotes that reach it or trades through it. Size is bounded by the event's size, shared in arrival order. Stops trigger on trades (quotes if there are none) and execute from the next event.

**Level 2 queue position.** `apex_md::L2Book` per instrument, fed by `MdEvent`s.

* A market or marketable limit order walks the opposite side as it stands, level by level, and does not take the same liquidity twice before the level changes. The recorded book is not altered, so our orders have no market impact.
* A resting limit order joins behind the quantity shown at its price. Trades at that price by the opposite aggressor consume the quantity ahead, then fill it. A trade strictly through its price fills it up to the trade's size. An opposite side that comes strictly through its price fills it, up to the size offered there.
* Cancellations are assumed to be behind us: the quantity ahead falls only through trades, or when the level becomes smaller than it. This is the pessimistic bound.
* A feed must give a print before the book change it causes. The other order would count the same volume twice and bring our turn nearer than it was.
* While a book has a sequence gap nothing takes from it, and quantity ahead is capped again when it resynchronises; prints that still arrive count for orders already waiting. Trades with no known aggressor at our price do not advance the queue.
* A stop triggered by a print goes to the book from the next event.

## Latency

Separate fixed delays for data (venue to strategy), orders (strategy to venue) and reports (venue to order manager), plus uniform jitter from a seeded generator (SplitMix64, in the crate, so a dependency upgrade cannot change results). Each channel keeps its order. The order manager's `Ack` is immediate; refusals the venue can only make on arrival (margin, shorting) come back as `Rejected` reports.

## Quantities, multipliers and the order manager

Strategies, data and instrument lot sizes are in **contracts**. The order manager is given **units** (contracts × multiplier), so its unchanged book computes cost, cash and P&L correctly and its money limits mean money. `max_position_quantity` therefore counts units. For equities, spot, and Indian F&O (quantity in units) the multiplier is 1 and the two are the same.

The venue is `paper`, one of the two names `apex-oms` lets orders go to. Client order ids are numbered, not random.

## Margin, shorts, futures and perpetuals

The venue keeps its own ledger: cash moved by fills, fees and funding, and signed contracts per instrument. Equity is cash plus every position at its last price, which holds for fully paid and margined instruments alike.

* Each side of each instrument has a charge: a fraction of notional, or an amount per contract, each with an initial and a maintenance figure. Fully paid longs have an initial charge of 1 and no maintenance.
* An order that could increase exposure is refused on arrival when the initial charge of every position, counting working orders at their worst, would exceed equity. Orders that only reduce are never refused.
* An instrument that cannot be shorted refuses a sale of more than is held.
* After marks, if equity is below the total maintenance charge, the venue cancels every working order and closes every position that carries maintenance at the last price plus slippage. The order manager learns of these as trades it did not send, as it would from a broker.
* Perpetual funding is a data event, which may fall inside a bar: longs pay `units × mark × rate` at the last price then known. It reaches the order manager as a cash adjustment, so it does not count towards the daily loss limit.
* One base currency per run; instruments in another are refused. Futures are not settled at expiry: data after expiry is refused and orders then are too.

At the end of a run every report is delivered and the order manager's book is compared with the venue's ledger by `apex_oms::Oms::compare`. The result lists any breaks; a correct run has none.

## Fees

A schedule has an id, a version, the date it takes effect, a source, a `verified` flag, a currency and a list of named charges: a rate on turnover, an amount per unit, per contract or per order, or a rate on other charges; each optionally for one side or one liquidity (maker, taker) and capped per order. Charges are computed on an order's cumulative fills, so caps and per-order amounts apply once however it fills. The version in force on the trade's day is used; a run whose data predates every version is refused.

`apex-sim/fees/india.json` carries Zerodha-style NSE equity delivery, equity intraday, equity futures and equity options charges, in versions effective 1 October 2024 and (futures and options, for the change in securities transaction tax) 1 April 2026. **Every one is marked unverified.** The figures were written from recollection and have not been checked against Zerodha, the exchange or any circular; a run that uses them says so in its warnings. Not modelled: depository charges, rounding of statutory charges to whole rupees, tax on option exercise, investor protection fund contributions, other exchanges.

## Returns, annualisation and drawdown

The caller states the return interval (`n` minutes or similar intraday, trading days, weeks or months) and a calendar: UTC offset, sessions, weekdays, holidays and trading days per year.

* Periods per year: intraday, the sum over sessions of `ceil(session / interval)`, times days per year; days, `days per year / n`; weeks, `365.25 / 7 / n`; months, `12 / n`.
* Equity is observed after every instant with market data. The last observation of each period makes the return series. An intraday interval shorter than the bars is refused.
* A day the data has but the calendar does not trade is named in the warnings; the calendar is not checked against the data in any other way.
* Sharpe and Sortino use a zero risk-free rate and the sample standard deviation; both are absent, not zero, when undefined. Maximum drawdown is measured over every observation, from the initial capital.
* The calendar has a fixed UTC offset. Daylight saving is not handled.

## Determinism

`SimLog` stamps records with simulated time and chains SHA-256 over a canonical encoding of each. The first record states the configuration, seed and a digest of the data; the last, the final cash and positions. Nothing random or from the wall clock enters, and no iteration is over a hash map. The same inputs, seed and strategy give the same **journal hash**. The chain is not an `apex-journal` file: it has no signature or disk, and its purpose is comparison.

## Sweeps and walk-forward

* `grid` makes parameter combinations in a fixed order; `sweep` runs each and scores it with a caller's objective.
* `walk_forward` splits the trading days present in the data into a training window and the test window after it, rolling or anchored. It sweeps on training data only, then runs the chosen parameters once over the test window. The training window is replayed first as warm-up, with trading off until its last event, so indicators are primed and a decision on that last close can fill at the first test open. Each window starts flat with the initial capital; positions left open are marked, not closed. Test returns are chained into one out-of-sample record. Days that do not fill a last test window are reported as unused.
* Choosing the best of many in-sample trials overstates in-sample results. Only the out-of-sample figures are evidence, and repeating walk-forward with new ideas wears them out too.

## Where it is kinder or cruder than a real venue

* Margin is checked when an order arrives, at the last price: a market order that then fills through a gap can leave cash negative. Maintenance is judged only when data completes, so a breach inside a bar that recovers by its close is missed.
* Lot sizes are only enforced where stated. Without one, a share of volume can fill a fraction of a contract.
* A limit that a bar's range trades through fills at once and in full unless a volume share is set.
* The order manager's acknowledgement takes no time.
* A run that answers itself without end (an order for every refusal, with no latency) is stopped after 20 000 orders, cancels and reports at one instant.

## Not in this increment

Wiring into the app, the UI or `apex-python`; moving paper trading onto `SimVenue`; Python strategies and tick access for them; reading data files (events are passed in memory); order amendment, time in force, one-cancels-other; expiry settlement and option exercise; several currencies; daylight saving; market impact; parallel sweeps; persisting a run's journal; removing the old backtester.
