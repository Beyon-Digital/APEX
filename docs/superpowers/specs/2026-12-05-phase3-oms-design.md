> Status: design for the second Phase 3 increment, written on 5 December 2026 under the owner's instruction to complete the phases without waiting for design approval. It builds on the [journal and model design](2026-12-05-phase3-journal-oms-design.md). `apex-oms` is self-contained: nothing in `apex-core`, `apex-adapters` or `apex-tauri` uses it yet, and no order reaches a real venue through it.

# Phase 3, increment 2: `apex-oms`

## Order of increments

The journal design listed "wire the journal in" as increment 2 and `apex-oms` as increment 3. The order is swapped: the order manager is built first, because it touches no file that the running app uses. Wiring (increment 3), adapters and cut-over (increment 4) follow.

## Problem

| Defect today (4 December audit, `risk_engine.rs`, `order_trade_manager.rs`) | Answer in `apex-oms` |
|---|---|
| Orders live in memory and are upserted to SQLite after the fact; nothing is replayed | State is a pure function of the journal |
| Reservations are held in memory beside the order map | The order record is the reservation |
| Positions are whatever the broker last said; reconcile overwrites them | An independent book built from fills; reconcile reports breaks and changes nothing |
| Fills are inferred from polled cumulative quantity | Fills are identified by venue trade ids and counted once |
| Cost basis starts empty each session | Cost basis is rebuilt from every fill on record |
| The kill switch cancels but does not flatten | Three explicit levels: halt, cancel all, flatten |

## Shape

```text
host ──(NewOrder, mark, actor)──▶ Oms ──append──▶ EventLog (apex-journal)
                                   │  ▲
                                   │  └── replay on open
                                   └──place / cancel / lookup──▶ Venue (trait)
```

* One `Oms` per journal. It may serve several accounts; an account is named by its venue id.
* The venue is passed to each call that talks to it. `Venue` has `id`, `place`, `cancel` and `lookup` (by client order id).
* Only `paper` and `zerodha` may be sent orders (`ORDER_VENUES`), following the project rule.
* `EventLog` is a two-method trait (`append`, `replay`) implemented by `Journal`. It exists so that tests can hold or fail a commit.

## State and events

`state = fold(events)`. Every change is one `oms.*` journal record. Applying an event is split into *prepare* (check it and compute the change, touching nothing) and *install*. Live operation is prepare, append, install, all under one mutex, so the order of records in the journal is the order the changes were made. Replay is prepare and install. An `oms.*` record that cannot be read or applied stops the open: APEX does not trade on a history it does not understand. Records of other kinds are ignored.

| Kind | Meaning |
|---|---|
| `oms.opened` | A run started. Appended and awaited before replay, so every earlier append is durable and visible |
| `oms.submitted` | An order exists, is `Submitting`, and is about to be sent |
| `oms.risk_rejected` | An order was refused before being sent. Audit only |
| `oms.order` | A lifecycle event other than a fill (`apex-model::OrderEvent`) |
| `oms.fill` | One venue trade |
| `oms.anomaly` | A venue report that contradicts the order's state; nothing changed |
| `oms.loss_halt`, `oms.loss_halt_cleared` | The daily loss limit tripped, or a person lifted it |
| `oms.kill`, `oms.resumed` | Kill switch, and a person lifting it |
| `oms.position_adjusted`, `oms.cash_adjusted` | An explicit correction or opening balance, with a reason |
| `oms.reconciled` | The breaks a reconciliation found. Audit only |

The mutex is never held across an `await`. State changes become visible before their record is durable. That is safe for sending: every order waits for its own `oms.submitted` commit, the journal is first in, first out, and so everything the risk decision was based on is durable by then.

## Submitting an order (fail closed)

1. Under the lock: refuse a venue that may not be sent orders, a repeated client order id, and anything the risk gate rejects. Otherwise record `oms.submitted`.
2. Await the commit. If it fails, nothing is sent and the manager stops accepting orders until it is reopened.
3. Look again. A kill or loss halt that arrived meanwhile cancels the order unsent. An order that is no longer `Submitting` (a person settled it by hand) is not sent. A flatten order is also withdrawn if the position has shrunk so that it could now flip it.
4. Call `Venue::place`.
5. Record `Ack`, `Rejected` (only on a positive refusal) or `OutcomeUnknown`.

**An `Err` from `submit` means nothing was sent.** An `Ok` means the venue was called; it carries the outcome and, separately, a journal error if the outcome could not be recorded (the order then replays as `Submitting` and is looked up). If the future is dropped, a guard records `Cancelled` when the order had not been sent and `OutcomeUnknown` when it may have been.

## Risk gate

Checked in order; the first failure wins.

1. Kill switch, then the account's daily loss halt.
2. Quantity is positive.
3. **A price is known.** A market order needs a mark from the host (which owns freshness); a price the caller supplies is never used for one. A limit order is valued at its limit, a sell at the higher of limit and mark. A stop order is valued at the higher of trigger and mark. No positive price means refusal.
4. Order value (`max_order_value`).
5. Position limits, using `worst = position + remaining quantity of every order on the same side that may be working + this order`. An order is *reducing* only if `worst` stays on the same side of zero as the position and is no larger; reducing orders are never blocked by position limits. Otherwise `|worst|` is held to `max_position_quantity`, `|worst| × price` to `max_position_value`, and an order in an instrument with no position and no working order to `max_open_positions`.

Orders that may be working are `Submitting`, `Unknown`, `Open`, `PartiallyFilled` and `PendingCancel`. The reservation *is* that set: there is no second structure to leak. An `Unknown` order keeps its room until the venue shows it or a person states positively that it was refused or cancelled. "Not found" releases nothing.

Limits are absolute values (each optional; `RiskLimits::unlimited()` has to be asked for). There is no percentage-of-portfolio limit, because the manager does not value the account.

## Daily loss halt

* Realized P&L, net of fees, is kept per account and trading day. The trading day comes from a clock the host injects. A fill may name an earlier day (one fetched late); a day after today is counted as today, so a venue's calendar cannot move a loss out of sight.
* When a day's loss reaches `max_daily_loss`, `oms.loss_halt` is recorded and orders for that account are refused. The gate also computes the breach itself, and replay re-evaluates it, so a crash between the fill and the halt record loses nothing.
* The halt survives restart and lifts when the trading day advances. A clock that steps back does not lift it. **This differs from today's `RiskEngine`, where a halt stays until a person resets it**; the manual kill switch here does behave that way.
* A person may lift it early (`clear_loss_halt`). The P&L is not erased: the loss at that moment becomes the baseline, and a further `max_daily_loss` beyond it trips again.

Unrealized P&L is not counted, and P&L is summed per account in one currency.

## Position and cash book

* Built only from fills and explicit adjustments. Per account and instrument: signed quantity and the signed cost of that open quantity. Reducing releases cost in proportion (one 256-bit multiply-divide, exact when closing), which gives average-cost realized P&L; crossing zero opens the rest at the fill price.
* Cash is the net flow of fills and fees plus recorded cash adjustments (an opening balance is one).
* A trade is identified by `(venue, trade id)`:
  * an identical repeat is reported to the caller as a duplicate and not recorded (venues repeat their trade lists on every poll);
  * the same id with another instrument, side, quantity, price or order is a conflict: recorded as an anomaly, not counted;
  * a fill that arrived without a usable order reference is booked, and attached to the order later, when a repeat names the order or the acknowledgement reveals the venue order id. It is never counted twice.
* A real trade the order cannot take (overfill, fill of a refused order, wrong instrument or side) is still counted in the book, because the position moved, and listed as an anomaly. A fill for an order APEX does not know is counted the same way.
* A fill with a quantity or price that is not positive is refused. Negative-priced instruments are not supported yet.
* Average cost is applied in the order trades are recorded. Trades that arrive out of time order reach the same position and cash, but intermediate P&L, and the day it falls on, can differ from the venue's.
* The first report of a trade fixes its fee and day; a later repeat does not change them. A charge learned late is a cash adjustment, which does not count as P&L.

## What an adapter must guarantee

* Trade ids unique per account for all time. A venue that restarts its numbering daily needs the date or exchange made part of the id; otherwise a new trade looks like a conflicting repeat and is not counted.
* An order's trades delivered before its final state when they are pushed. `resolve` enforces this from the venue's filled quantity; `report` cannot.
* `VenueError::Refused` only for a positive refusal. Anything doubtful is `Unknown`.
* A mark passed to `submit` only while it is fresh.

## Reconciliation

`reconcile(venue, BrokerSnapshot)` compares and records; it never writes to the book or to an order. Breaks: position quantity (rows for one instrument are summed), cash beyond a tolerance, an order working at the broker that APEX does not think is working, an unresolved order that is in fact working, and a working order missing at the broker. Orders still being submitted are not called missing. Position breaks say whether orders were working in the instrument, as the snapshot may simply be ahead or behind. A person resolves a real break with an explicit adjustment, which carries a reason and realizes no P&L.

## Restart

Open replays the journal, moves every `Submitting` order to `Unknown`, re-evaluates the loss limit, and waits for those records to be durable. `pending_lookups()` lists every order that may be working. `resolve(venue, id)` asks the venue by client order id and applies what it reports: acknowledgement, quantity (only while the order can be amended), trades (deduplicated), then the final state. If the venue says more filled than the trades it listed, the final state is not applied, so the order keeps its reservation. A lookup that finds nothing changes nothing. **Nothing is ever resubmitted.**

## Kill switch

| Level | Effect | Commands in the plan |
|---|---|---|
| `Halt` | No new orders | none |
| `CancelAll` | Halt | `Cancel` for each acknowledged working order, `Lookup` for each `Submitting` or `Unknown` one |
| `Flatten` | Halt and cancel | the above, and `Flatten` for each position not already covered by working reducing orders |

`kill` is synchronous and never waits for the disk; it halts even when the journal is broken, and returns the plan with a receipt for the record. The host carries the commands out (`cancel`, `resolve`, `flatten`) and takes a fresh plan until it is empty. A cancel not yet confirmed stays listed. Under `Flatten`, the flatten orders themselves are not listed for cancelling. A position booked for an account that may not be sent orders is still listed, but `flatten` refuses it: it has to be closed at that venue. Levels only rise until `resume`, which only a person calls.

`flatten` is the only way past the halt, and only while a `Flatten` kill is in force: a market order, strictly reducing, no larger than the uncovered position, so that concurrent or repeated commands cannot flip it. It needs no price (getting out must not depend on a quote) and skips value limits. It is still recorded and durable before it is sent.

Cancels reduce risk, so they are sent whether or not they can be recorded.

## Failure summary

| Failure | Result |
|---|---|
| Commit of `oms.submitted` fails | Nothing sent; manager unavailable until reopened |
| Commit of an outcome fails | Caller is told the outcome and that it is not on record; replays as unknown |
| Crash between commit and send, or during send | `Unknown` after restart; looked up, never resent |
| Journal queue full | The operation is refused and changes nothing. A kill still halts, and its record is written ahead of the next one |
| Journal broken | No new or flatten orders; cancels and kill still work; use the broker's own tools to close positions. Reports and trades are refused, and are asked for again after reopening |

## Not in this increment

Wiring into the app; real venue adapters; amend requests (a venue-side amendment can be reported); duplicate-submission time windows, market hours and per-day order caps (the live guard keeps those); instrument master, multipliers, currencies and settlement; snapshots to shorten replay; pruning finished orders from memory.
