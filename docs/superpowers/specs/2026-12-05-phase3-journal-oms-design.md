> Status: design for Phase 3 of the [upgrade plan](2026-12-04-apex-studio-upgrade-design.md), written on 5 December 2026 under the owner's instruction to complete the phases without waiting for design approval. The first increment (`apex-model`, `apex-journal`) is built from this document. Nothing in `apex-core` or `apex-tauri` uses it yet.

# Phase 3: audit journal v2 and order core

## Problem

The current trail (`apex-tauri/src/ledger.rs`, `order_audit.rs`) is JSONL with one SHA-256 chain per stream. Its gaps, from the 4 December audit, and what answers each:

| Gap today | Answer | Where |
|---|---|---|
| Chains per stream, not cross-linked | One journal, one chain, one sequence | increment 1 |
| No signature; tail truncation undetectable | Signed checkpoints with a device key | increment 1 |
| A torn line breaks `verify` for good | Torn-tail recovery that keeps the removed bytes and records itself | increment 1 |
| Free-string actor, caller-supplied `ts`, no monotonic check | Structured actor; time and sequence assigned by the writer | increment 1 |
| About four fsyncs per live order, each under a process-wide mutex on a tokio worker | One writer thread with group commit; callers await durability | increment 1 |
| `f64` money, no client order id, no explicit order lifecycle | `apex-model` | increment 1 |
| Halts, P&L inputs, position changes, reconcile overwrites not recorded | Event catalogue and OMS | increments 2-4 |
| Fills inferred from polled cumulative quantity | Fills with venue trade ids | increments 1 (type), 4 (adapters) |
| No external anchor | RFC 3161 timestamps over checkpoints | increment 5 |

## `apex-model`

### Fixed-point numbers

`Px` (price), `Qty` (quantity) and `Notional` (price times quantity) are distinct types over an `i128` counting units of 10^-12. Twelve places cover 8-decimal crypto quantities and sub-satoshi style prices; the range is about ±1.7 × 10^26.

* All arithmetic is checked and returns `Option`. There are no `Add`/`Mul` operators that can wrap or panic.
* Multiplication and division use a 256-bit intermediate and take an explicit rounding mode.
* Parsing is exact: `-?digits(.digits)?`, no exponent, sign `+`, spaces or separators. More than 12 significant decimal places is an error, never a rounding.
* Formatting is canonical (no trailing zeros) and round-trips. Serde uses strings; a JSON number is refused, so an `f64` cannot slip in.
* One global scale, not a per-instrument one: mixing scales is a whole class of bug, and the instrument master (Phase 5) that would supply scales does not exist yet. The hot path in Phase 5 may use a narrower per-instrument form and convert at its edge.

### Identifiers

* `ClientOrderId`: 1 to 20 ASCII letters and digits, the most restrictive tag we send (Zerodha). Generated ids are `ax` plus 18 base-32 characters (90 random bits). It is assigned before anything is sent, so an order can always be searched for.
* `VenueOrderId`, `TradeId`: non-empty venue strings. They are unique only within a broker.

### Order state machine

States: `Created`, `Submitting`, `Unknown`, `Open`, `PartiallyFilled`, `PendingCancel`, `Filled`, `Cancelled`, `Rejected`, `Expired`.

`Submitting` means a submission has been made durable and is about to be, or has been, sent. `Unknown` means the outcome of that submission is not known: it may be working at the venue.

| Event | Legal from | To |
|---|---|---|
| `Submit` | Created | Submitting |
| `Ack` | Submitting, Unknown | Open |
| `Ack` (late: no venue id yet) | PartiallyFilled, PendingCancel, Filled, Cancelled*, Expired* | unchanged |
| `OutcomeUnknown` | Submitting | Unknown |
| `Fill` | Submitting, Unknown, Open, PartiallyFilled | PartiallyFilled or Filled |
| `Fill` | PendingCancel | PendingCancel or Filled |
| `Fill` (late) | Cancelled*, Expired* | unchanged, or Filled when complete |
| `RequestCancel` | Open, PartiallyFilled | PendingCancel |
| `CancelRejected` | PendingCancel | Open or PartiallyFilled |
| `Amended` (new total quantity) | Open, PartiallyFilled | unchanged |
| `Cancelled` | Created, Submitting, Unknown, Open, PartiallyFilled, PendingCancel | Cancelled |
| `Rejected` | Created, Submitting, Unknown, Open, PendingCancel (nothing filled) | Rejected |
| `Expired` | Submitting, Unknown, Open, PartiallyFilled, PendingCancel | Expired |

\* only for an order that was submitted. Everything not in the table is an error and leaves the order unchanged. In particular:

* `Unknown` never goes back to `Submitting`. There is no blind retry; an unknown order is resolved by asking the venue (`Ack`, `Fill`, `Cancelled`, `Expired`) or by a positive statement that it was refused (`Rejected`). "Not found" is not such a statement.
* After a restart every order found in `Submitting` must be moved to `Unknown` by whoever replays the journal.
* A repeated trade id, a fill beyond the order quantity, a second venue id or a repeated acknowledgement are errors. The reconciler (increment 3) turns those into breaks; they are never silently absorbed.
* A fill can legitimately arrive before the acknowledgement or after a cancel confirmation, so both are in the table.

## `apex-journal`

### One journal

One totally ordered, append-only log for everything auditable. A directory holds:

```text
journal.log        records, one per line
checkpoints.log    signed checkpoints, one per line
lock               held exclusively by the one writer
quarantine/        bytes removed by recovery, never deleted
```

### Record format

```text
<64 lowercase hex: hash> <space> <body: compact JSON> \n
hash = SHA-256("apex-journal-record-v2\n" || body bytes)
body = {"v":2,"seq":N,"batch":B,"prev":"<hex>","ts_us":T,"actor":{…},"kind":"…","payload":…}
```

* The hash covers the exact bytes on disk, so there is no canonicalisation step that writer and verifier could disagree about. The files stay readable with ordinary text tools.
* `seq` starts at 1 and rises by exactly 1. `prev` is the previous record's hash (64 zeros for the first).
* `batch` is the `seq` of the first record of the commit batch this record was written in. Recovery depends on it.
* `ts_us` is wall-clock microseconds assigned by the writer. Callers cannot supply it. Order is defined by `seq` only; a clock that steps backwards is reported by `verify` as a warning, not hidden by clamping. Venue timestamps belong in the payload.
* `kind` is `[a-z0-9._-]`, at most 64 characters; `journal.*` is reserved.
* A body is at most 1 MiB.
* Record 1 is `journal.genesis` with `journal_id` (random), `format` and the device `public_key`.

### Actor identity

```text
Actor { kind: user | strategy | automation | copilot | system | external | unattributed,
        id,                       // OS user, strategy path, rule id, turn id, component
        session?,                 // app run or strategy session
        code?:  { version, hash } // ledger version of the strategy or automation
        model?: { id, version } }
```

### Writer and group commit

`append` validates the event, puts it on a bounded queue and returns a `Pending`. It never touches the disk and never blocks; a full queue is an error. A single thread owns the file: it takes everything queued (up to `max_batch`), assigns sequence numbers, writes the batch with one write, calls one `fsync`, and only then resolves each `Pending` with `(seq, hash)`. While an fsync is running the next batch collects, so the batch size follows the load without a timer. `Pending` can be awaited or waited on from a blocking thread.

A caller that must fail closed (a live order) awaits the commit of its `submitted` record before sending anything.

On macOS the Rust standard library's sync calls use `F_FULLFSYNC`, so an acknowledgement means the drive was told to flush, at a cost of milliseconds.

**Fail-stop.** If a write, an fsync or a checkpoint fails, the journal is poisoned: the affected and all later appends return an error. The process must reopen it, which re-reads what is really on disk. A failed fsync is never retried.

### Checkpoints

```text
{"v":2,"journal_id":"…","seq":N,"head":"<hex>","ts_us":T,"public_key":"<hex>","signature":"<hex>"}
signature = Ed25519 over "apex-journal-checkpoint-v2\n" and those fields, one per line
```

A checkpoint is written only for records that are already durable, and is fsynced itself: after the genesis record, after `checkpoint_every` records, once uncheckpointed records are `checkpoint_idle` old, on request, on close, and on open when a verified tail has no checkpoint (the last run ended without signing it). Defaults: 256 records, 1 second.

A copy of any checkpoint kept elsewhere is an **anchor**: `verify` accepts it and proves the journal still contains exactly that history.

### Durability rules

1. An acknowledged commit is on stable storage, as far as the operating system and drive honour fsync, and survives any later process crash or reopen.
2. A batch is written only after the previous one was fsynced. Open fsyncs the file once before appending, so this also holds across a process that died between write and fsync. Therefore only the **last batch** of a file can be damaged by a crash.
3. A record that was never acknowledged may or may not survive a crash. A surviving `submitted` record whose caller never heard back is safe: it replays as an order to be looked up, not one to be resent.
4. Creating a file is followed by an fsync of its directory.

### Opening and recovery

1. Take the exclusive lock; a second writer is refused.
2. Read checkpoints, then verify the whole journal: every hash, link, sequence number and batch field, every checkpoint signature, and that each checkpointed record is present with the checkpointed hash.
3. At the first invalid line, it is a **torn tail** only if
   * the line is unterminated, or contains a NUL byte (an unwritten page reads as zeros), **and**
   * no intact record after it belongs to a later batch, **and**
   * no checkpoint covers it or anything after it.
4. A torn tail is copied to `quarantine/`, cut off, and recorded as a `journal.recovered` record (offset, length, SHA-256, file name, last good `seq`). Earlier records are untouched.
5. Anything else (a complete line that does not verify, a gap, damage below a checkpoint, a missing or short journal, missing checkpoints, a different device key) makes open fail. APEX does not append to a log it cannot vouch for. The operator's way forward is to keep the directory as evidence and start a new journal whose first user record names the old head.
6. In `checkpoints.log` only the final line may be torn; it is quarantined and cut. A journal holding more than its genesis record with no checkpoint is refused.

A crash between cutting a torn tail and writing `journal.recovered` loses the record of the recovery but not the quarantined bytes.

### Verification and the CLI

`verify` is read-only and shares its code with open. `apex-audit verify <journal-dir> [--public-key <hex>] [--checkpoint <file>]... [--json]` exits 0 when intact, 1 when verification fails, 2 on usage or I/O errors and 3 when intact up to a torn tail. Replay yields records only after verification passes.

## Threat model

Assets: the order and automation history, and the ability to show it has not been altered.

| Adversary or fault | Detected? | How, or why not |
|---|---|---|
| Crash or power loss mid-write | Recovered | Rules above |
| Bit rot, or an edit, deletion or reorder of records without recomputing hashes | Yes | Hash chain and sequence |
| Rewrite with all hashes recomputed, without the device key | Yes, up to the last checkpoint | Checkpoint hashes stop matching |
| Tail cut off, checkpoints untouched | Yes | Journal shorter than a signed checkpoint |
| Tail cut off after the last checkpoint | **No** (locally) | At most `checkpoint_every` records or `checkpoint_idle` of activity. An external anchor narrows it |
| Well-formed records appended, or an unsigned tail rewritten, while APEX is not running | **No** | The chain is unkeyed, so records after the last checkpoint cannot be told from a crash leftover, and the next checkpoint signs them. Only a clean close leaves no such tail |
| Journal and checkpoints both cut back to an earlier consistent point | Only with an anchor or RFC 3161 token newer than that point | Local files alone cannot prove what used to exist |
| Journal and checkpoints deleted together | Only with an anchor | The next open starts a new journal with a new `journal_id` |
| Rewrite and re-sign with the attacker's own key | Yes when `verify` is given the expected public key or an anchor | Without a pinned key the report says so |
| Attacker who can read the device key (malware as the same user, an administrator) | **No** after the last external anchor | Signing keys on the same disk protect against file edits by others, not against that user |
| Dishonest drive or filesystem that ignores flushes | No | Outside what software can promise |
| Reading the journal | Not addressed | The journal is not encrypted. Payloads must never contain credentials; increment 2 owns that rule at the call sites |

So the honest claim is *tamper-evident against anyone without the device key, up to the last checkpoint, and against anyone at all up to the last external anchor*. It is not tamper-proof.

Key handling in this increment: `DeviceKey` generates, serialises (PKCS#8) and loads an Ed25519 key, with a helper that keeps it in a file with mode 0600. Increment 2 moves it into the vault or the OS keychain. Rotation (a record signed by the old key naming the new one) comes with it; until then opening with another key is refused.

## Migration from the JSONL ledger

The old ledger stays the source of truth until cut-over, and its files are never rewritten.

1. **Import** (`apex-audit import-ledger`, increment 2). Run the old `Ledger::verify` first. For each event of the `orders` and `activity` streams and each version record, in timestamp order (ties broken by stream name, then old `seq`), append a `legacy.order`, `legacy.activity` or `legacy.version` record whose payload carries the original line verbatim, its stream, old `seq` and old `hash`. The old free-string actor maps onto `Actor.kind`; anything unrecognised becomes `unattributed` with the original string as `id`. The original timestamp stays in the payload; `ts_us` is the import time.
2. **Seal.** A final `migration.sealed` record holds the head hash and count of every old chain and the verification result, including any problems found, followed by a checkpoint. A damaged old ledger is imported as damaged and said to be so.
3. **Dual write** (increment 2). Order events go to both. The journal is authoritative for fail-closed behaviour; the old sink stays best effort so the UI keeps working.
4. **Cut-over** (increment 4). The UI reads order timelines and activity from journal projections; old streams become read-only archives.
5. Version records and blobs: the content-addressed blob store stays. New versions are announced in the journal with their content hash, so blobs are covered by the single chain.

Import is idempotent: it refuses to run on a journal that already has `migration.sealed`.

## Later increments

Each is its own pull request.

2. **Wire the journal in.** `JournalOrderSink` implementing `OrderAuditSink` (an async variant so a live order awaits exactly one commit before it is sent), application-wide journal handle, device key in the vault or keychain, importer, dual write, anchors exported alongside the existing head hashes. Record what is missing today: risk halt and reset, P&L inputs, position changes, reconcile overwrites, watchlist and feed pinning. Measure commit latency on Linux and Windows too.
3. **`apex-oms`.** Risk gate with reservations, order store driven only by `apex-model` transitions, independent position book from fills, reconciler with break detection, restart recovery from the journal (`Submitting` becomes `Unknown`, looked up by client order id), kill-switch levels halt, cancel all, flatten.
4. **Adapters and cut-over.** Client order id passed as the venue tag (Zerodha), fills with venue trade ids and exchange timestamps, legacy `f64` converted at the adapter edge with a recorded rounding rule (spike on recorded data first), UI reads from projections. Only Zerodha and paper place orders.
5. **Anchors and operations.** RFC 3161 timestamps over checkpoints, key rotation, segment rolling and archive (a segment boundary is a checkpoint), `apex-audit export`.

## Not in the first increment

Segment rolling, so open reads the whole journal (linear in its size); encryption at rest; a repair command for non-torn damage; Windows directory-sync equivalents; any change to existing behaviour.
