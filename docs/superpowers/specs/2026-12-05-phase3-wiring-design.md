> Status: design for the third Phase 3 increment, written on 5 December 2026 under the owner's instruction to complete the phases without waiting for design approval. It builds on the [journal and model design](2026-12-05-phase3-journal-oms-design.md) and the [order manager design](2026-12-05-phase3-oms-design.md).

# Phase 3, increment 3: the journal and order manager in shadow mode

## Aim

Run `apex-journal` and `apex-oms` inside the app next to the existing order path, on real events, without giving them any say. The JSONL ledger, `RiskEngine` and `OrderTradeManager` stay authoritative. **No order decision changes**: nothing the shadow does can refuse, delay, resend or cancel an order, and nothing it finds changes a position, a halt or a P&L figure.

This is narrower than "increment 2" in the journal design. There is no importer, no dual write with the journal authoritative, no fail-closed commit before a live order and no cut-over.

## Shape

```text
OrderTradeManager ──record──▶ ShadowSink ──┬──▶ LedgerOrderSink   (authoritative, result returned unchanged)
RiskEngine halt listener ───▶     │        │
reset_halt ─────────────────▶     │ try_send, never waits
                                  ▼
                       bounded queue (4096) ──▶ "apex-shadow" thread ──▶ apex-journal  (app.* records)
                                                        │            └──▶ apex-oms     (oms.* records)
                         app positions, every 30 s ─────┘ compare ──▶ breaks: log, activity, status
```

All of it lives in `apex-tauri/src/shadow/`. `apex-core` is not changed.

## Never in the order path's way

* `ShadowSink` first calls the existing sink, then offers a copy of the event to a bounded queue with `try_send`, and returns the existing sink's result. The only lock it takes is held for the `try_send`.
* One dedicated OS thread with its own single-threaded runtime does everything else: opening and verifying the journal, appending, waiting for commits, running the order manager. It shares no executor with the order path.
* **A full queue drops the event and says so.** The producer counts what it dropped and puts a gap marker into the queue at the place of the loss as soon as there is room. The thread writes it as a `shadow.gap` record, and notes it in the log and the activity record (activity entries at most once a minute).
* If the journal's own queue is full, the shadow thread waits for it. The pressure then reaches the bounded queue above, which drops with a gap.
* The journal is opened on the shadow thread, so a long verification does not delay the window. Events that arrive meanwhile queue.

The only writes the shadow makes to the old ledger are activity entries, on a change of condition (unavailable, failed, recovered, a gap, a break appearing or clearing). They take the ledger's process-wide lock like any activity entry, which is why they are tied to changes and never written per event.

## Where the journal and its key live

| What | Where |
|---|---|
| Journal | `<runtime data dir>/journal/` |
| Device key | `<runtime data dir>/keys/journal-device.key`, PKCS#8, file mode 0600, directory 0700 |

The runtime data directory is used, not `general.data_dir`, for the same reason the ledger uses it.

**Why a file and not the vault.** The vault is encrypted under the user's passphrase and is locked, or not yet created, when APEX starts. The journal has to record from the first moment: paper orders, kill switch use and risk halts all happen without the vault. Waiting for an unlock would leave a hole at the start of every run, and a key that is only sometimes available cannot sign checkpoints on close.

**Why not the OS keychain, yet.** It needs a new dependency, prompts the user on unsigned builds and is absent on headless Linux and in CI. It is the right home before the journal becomes authoritative, and moving the key does not change the journal: the key bytes stay the same.

**What this protects.** As the threat model of the journal says: an edit by anyone who cannot read the key file. Not an edit by the same OS user or an administrator. On Windows the file has no mode bits and relies on the permissions of the user's app folder.

**Generated once.** The key is created only when there is no journal yet. A journal without its key is reported as unavailable and no new key is made, because a new key could never append to that journal and would hide that the old one went missing.

## When the journal cannot be used

Missing key, another APEX holding the lock, a verification failure, an unreadable directory: the app starts and trades as today. The log gets an error, the activity record gets `journal.unavailable` with the reason, and the status command reports `state: "failed"`. Nothing is repaired, moved or restarted beyond the torn-tail recovery `apex-journal` itself performs. A write failure during a run (the journal poisons itself), or a panic on the shadow thread, is reported as `journal.failed` and recording stops until the next start. Events offered after any of these are counted in `dropped_events`.

If the journal opens but its `oms.*` history cannot be replayed, events are still recorded; only the shadow order manager is off (`journal.shadow_unavailable`).

## What is recorded

Every event the order audit sink receives is written as `app.<event>` (`app.submitted`, `app.risk_accepted`, `app.broker_ack`, `app.rejected`, `app.outcome_unknown`, `app.status`, `app.fill`, `app.cancel_requested`, `app.cancelled`, `app.modified`, `app.kill_switch`, `app.risk_halt`, `app.live_armed`, and so on) with the payload

```json
{"order_id": "", "broker_id": "paper", "event": "submitted", "actor": "user",
 "source": {"kind": "manual", "id": "", "version": null, "hash": null},
 "data": {}, "ledger_recorded": true, "observed_at_us": 0}
```

`ledger_recorded: false` says the old ledger refused the event, which for a live submission means the order was not sent. Two events the old trail does not carry are added: `app.risk_reset` (who, and the P&L and halt before the reset) and `app.risk_state` (the halt and day P&L the run started with). `shadow.session` starts each run.

The journal actor is built from the event's actor and source: the source id (automation rule, strategy path, copilot turn) becomes the actor id, with code version and hash and model where the source has them, and the run id as session.

**Credentials.** Events carry order fields and broker error texts, no credentials. Error and reason texts are passed through the settings redactor (`scrub_error`, which also clips them to 300 characters) before they are written.

## The shadow order manager

One `Oms` over the same journal, with `RiskLimits::unlimited()`. It is never given a real venue. It is driven through its public API with a `ReplayVenue` that only repeats an answer the real venue already gave; nothing in the shadow can reach a broker. Only `paper` and `zerodha` events feed it.

| App events | Shadow order manager |
|---|---|
| `submitted`, `risk_accepted` | Held as an intent (with the price the risk engine valued it at) |
| `risk_rejected`, `rejected` before the broker | Intent dropped |
| `broker_ack`, `rejected` at the broker, `outcome_unknown` | `submit`, answered with accepted, refused or unknown |
| `outcome_resolved` | `report` acknowledgement |
| `status`, `fill`, `cancelled`, `modified` | Amendment if the quantity changed; the fill delta as one trade; then cancelled or rejected |
| `cancel_requested`, `cancel_failed`, kill switch, halts | Journal only. The shadow never halts or kills itself, so it can never refuse what the app sent |

The client order id is derived from the app's request id (`sh` and 18 hex characters of its SHA-256), so a later event, even after a restart, names the same order without a table.

**Fills.** The app reports cumulative filled quantity and average price, not trades. The shadow books the difference as one trade with the id `app:<order id>:<cumulative quantity>`, priced from the change in cumulative value (the average price when that is not positive). What it has already counted is rebuilt on start from its own `oms.fill` records, so a repeat after a restart is not counted twice. Figures cross from `f64` by rounding to 12 decimal places, ties to even. Fees are not reported and are booked as zero, so cash and P&L are not compared.

**Paper restarts.** The paper account is in memory and starts empty with each run. At start the shadow cancels its leftover paper orders and zeroes its paper positions with explicit, reasoned adjustments.

**Instruments.** Zerodha symbols are brought to the adapter's own form (`RELIANCE` and `NSE:RELIANCE` become `RELIANCE.NS`), honouring an exchange override. Other symbols are used as they are.

`apex-oms` gains three read-only methods for this: `positions`, `order_by_venue_id` and `compare` (reconciliation without writing a record).

## Breaks

Every 30 seconds, for `paper` and for `zerodha` while it is authenticated, the thread takes the app's positions, works off what is queued and compares. Differences below 10^-8 units are ignored (the app sums `f64`). A break is **confirmed** when two comparisons in a row find the same figures, which rides out a fill that has reached one side only. A confirmed break is logged, written to the activity record (`journal.break`) and put on the journal with `reconcile` (`oms.reconciled`). When it goes away, `journal.break_cleared`. Nothing is changed on either side.

Some breaks are expected and are information, not faults: Zerodha positions that predate the journal, trades made while APEX was closed or in other apps without a push update, delivery positions moving to holdings, and anything after a recorded gap.

## Status command

`get_journal_status` takes nothing and changes nothing.

```json
{
  "state": "open",                  // "opening" | "open" | "failed" | "closed"
  "open": true,
  "verified": true,                 // the journal passed verification when it was opened
  "error": null,                    // why it is not open
  "directory": "/…/data/journal",
  "journal_id": "9f…",              // null until open
  "public_key": "3a…",              // null until open
  "last_seq": 128,                  // newest durable record; null until open
  "last_checkpoint": {"seq": 128, "head": "5c…", "ts_us": 1764928800000000},
  "recovered": 0,                   // torn ends removed (and kept in quarantine/) by this open
  "dropped_events": 0,              // not recorded: queue full, or journal unavailable
  "failed_events": 0,               // recorded or not, but the shadow could not apply them
  "shadow": {"running": true, "error": null, "anomalies": 0,
             "last_compared_at": "2026-12-05T10:00:00+00:00"},
  "breaks": [{"broker_id": "paper", "instrument": "AAPL", "book": "2", "app": "0",
              "orders_working": false, "since": "2026-12-05T10:00:00+00:00"}]
}
```

`book` is the shadow's signed quantity and `app` the app's, both decimal strings. Only confirmed breaks are listed. `last_checkpoint` is the last complete line of `checkpoints.log` whose signature verifies.

## Shutdown

On exit the app asks the shadow to finish what is queued and close the journal, which signs a final checkpoint, and waits at most two seconds. A crash or kill loses what was still queued; the journal itself recovers as designed.

## What the shadow cannot see

* Venue trade ids, exchange timestamps, individual partial fills between two polls, fees and charges.
* A venue correcting an average price without a new quantity: the order manager reports no change.
* Anything from before the journal existed: nothing is imported.
* Positions and holdings that predate the journal; trades made elsewhere unless the broker pushes them.
* Zerodha orders still working from a previous run: the app does not poll them, so the shadow keeps them as working until a push names them.
* Refusals that return before the order manager writes an event: input validation, a refused modification (experimental adapter or live guard), an unknown broker, live order previews and confirmations.
* The risk engine's day rollover, its P&L inputs and its duplicate-order window.
* Events still queued when the process dies, and events dropped into a recorded gap.
* Cash, P&L and working orders are not compared; only positions are.

## Tests

Shadow behaviour is tested against a real journal in temporary folders, with synthetic Zerodha events (no broker is contacted) and the paper adapter: key handling, unavailable and tampered journals, record contents and redaction, the unchanged sink result (including a failing ledger), a stalled shadow with a full queue, fills across a restart, unknown outcomes, paper restarts, break confirmation and clearing, the status shape, and the app itself starting and trading with a broken journal.

## Not in this increment

The legacy importer; the journal as the authoritative sink and a durable commit before a live order; moving the key to the keychain, rotation and exported anchors; client order ids sent to Zerodha and venue trade ids from adapters; the UI; mirroring halts and the kill switch into the order manager; P&L and cash comparison.
