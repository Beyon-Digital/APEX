# Phase 7, first increment: capture, replay, catalog, import, retention

> Parent: [APEX Studio upgrade](2026-12-04-apex-studio-upgrade-design.md), Phase 7. The owner asked for the phases to be completed autonomously, so this design was written and implemented without a separate approval step.

## Goal and limits

A new crate, `apex-data`, with tests and a command-line tool. **Nothing in the app uses it yet**: `apex-adapters`, `apex-tauri` and `apex-ui` are unchanged, the SQLite tick table and the other storage adapters stay, and `migrations/` is not touched.

It answers the audit's data findings: ticks are written and never read, there is no retention, no replay, no CSV or Parquet import and no catalog.

Not in this increment (see "Deferred" below): wiring into the app or a live feed, a DuckDB query service, deleting `redis_state.rs`, `duckdb_analytics.rs` and `migrations/`, the Timescale sink plugin.

| Part | What it does |
|---|---|
| Store | A folder holding data by source, in append-only checksummed segments |
| Capture | Writes `apex-md` events as they come; recovers a torn end after a crash |
| Replay | Gives back exactly what was captured, in order; feeds `apex-sim` |
| Catalog | What is held per source, instrument and time range, with gaps and quality |
| Import | CSV bars, trades and quotes with a stated time zone and column mapping; a report |
| Parquet | Export for research and import of APEX's own files |
| Corporate actions | Splits, bonuses and cash dividends applied when data is read |
| Retention | Per source, by age or size; a dry run unless told to apply |
| `apex-data` | `import`, `export`, `catalog`, `replay`, `retain` |

## Rules the whole crate follows

1. **Stored data is never rewritten.** The one exception to "only append" is cutting the torn end of a segment after a crash, and the cut bytes are kept in quarantine first. Retention deletes whole segments and records that it did.
2. **Nothing is guessed.** A time zone, a column, a bar's stamp and a session are stated or the import fails. Absent values stay absent.
3. **Damage is reported, not repaired.** Only the unfinished end of an unsealed segment is treated as an interrupted write.
4. **Instruments are stored by key.** `InstrumentId` is not stable across processes.

## The store

```
<store>/
  APEX-DATA-STORE          marker and format version
  retention.log            one line per segment deleted
  retention.lock
  streams/<source>/
    lock                   held by the one writer of this source
    00000001.seg ...
    quarantine/            torn ends that opening removed
```

A folder is a store only if it has the marker. One is created only in a missing or empty folder, so no command, retention above all, can act on a folder that was not made for this.

A **source** is a name (`[a-z0-9][a-z0-9._-]{0,63}`) such as `zerodha-ws` or `nse-eod`. All segments of a source share an **origin** (`capture` or `import`) and a **content** (`events` or `bars`); anything that would mix them is refused.

## Segment format

An 8-byte magic `APXDSEG1`, then frames:

| Field | Bytes | |
|---|---|---|
| marker | 2 | `A9 5D` |
| kind | 1 | header, instrument, event, bar, seal |
| index | 8 | 0, 1, 2, ... within the segment |
| length | 4 | of the payload |
| payload | length | |
| CRC-32 | 4 | over everything above |

All integers are little endian.

- **Header** (frame 0, JSON): format version, source, segment number, origin, content, writer session, and for imports the file name, its SHA-256 and the import settings.
- **Instrument**: a segment-local number and the instrument key, before its first use. Each segment stands alone.
- **Event** (63 bytes): local number, kind, side, flags (end of batch, price present, quantity present), price and quantity as `i128` units of 10^-12, exchange time, receive time, sequence. Kinds and sides have their own codes here, so reordering the enums in `apex-md` cannot change what a file means.
- **Bar**: local number, size, open and close time in ns since 1970, open, high, low, close, and volume if there is one.
- **Seal** (last frame): number of frames before it, bytes removed by recovery, and the SHA-256 of every byte before the seal.

A segment is created complete up to its header (written aside, synced, renamed into place), appended to, and sealed. A new segment is started when the size limit (64 MiB) or the time span limit (1 hour of event time) is reached, so retention has pieces it can remove.

### Reading a segment

| What is found | Meaning |
|---|---|
| every frame verifies and the seal matches | sealed |
| every frame verifies, no seal | open: being written, or the writer stopped without closing |
| a bad or short frame with **no** valid later frame after it, no seal | torn end |
| a bad frame with a valid later frame after it; bytes after a seal; a bad header; a seal that does not match | corrupt |
| open or torn, but not the last segment of its source | corrupt |

"A valid later frame" is found by searching the rest of the file for the marker followed by a frame whose CRC holds and whose index is higher. A torn write therefore looks torn however the length field was damaged, and damage in the middle is never cut away.

### Recovery

Opening a writer on a source examines its last segment. If it is open or torn, the torn bytes (if any) are copied to `quarantine/` and synced, the file is cut back to its last good frame, and it is sealed with the number of bytes removed. A corrupt last segment makes opening fail and nothing is changed; damage in earlier segments is found by replay and the catalog. A seal that was itself only half written, or damaged in the last segment, counts as a torn end: every record before it still verifies. Readers never modify anything.

## Capture

`CaptureWriter` is given the key of each `InstrumentId` it will see and appends events in the order it receives them. `append` buffers; `sync` makes what was appended durable; `close` seals. A writer dropped without `close` leaves an open segment, which is what a crash leaves. After a failed write the writer refuses further events. It does file I/O, so it belongs on its own thread fed by an `apex-md` ring, not on the core thread.

What is lost in a crash is what was appended after the last `sync`.

## Replay

Replay verifies every segment of the source first and fails on corruption before handing over anything. A torn or open last segment is read up to its last good frame and reported.

- A **captured** source is replayed in stored order: segment by segment, frame by frame. The events are equal, field for field, to the ones appended, apart from the instrument id, which the caller maps from the key (returning nothing leaves the instrument out).
- An **imported** source is merged across segments by event time, a whole batch at a time, keeping each segment's own order.
- An event's **time** is its exchange time, failing that its receive time, failing that the time of the event before it. A time window (from a time up to, not at, another) filters on this; for bars it filters on the opening time. A window that starts in the middle of a book stream may start without a snapshot, and the book then waits for one.

One source is replayed at a time: the order in which two separately captured sources interleaved was never recorded.

### Into `apex-sim`

The adapter builds the simulator's events for the instruments of a run, by key:

| Fill model | From | Given to the simulator |
|---|---|---|
| next bar | a bar source | bars; a bar without volume is an error |
| tick | an event source | trades; a quote per batch that changed the best bid or ask. A side with a price but no size is left empty and counted |
| queue position | an event source | book events and trades, unchanged |

The caller states the **time basis**: `Received` (when this machine knew it: the honest basis for captured data) or `Exchange`. `Received` is an error for data with no receive time, such as CSV imports. An instrument with bars of more than one size needs the size stated. Corporate actions can be applied on the way (see below). Events of other kinds are left out and counted. The simulator's own rules then apply, including that an instrument's events are in time order; nothing is reordered to satisfy them.

## Catalog

The catalog is computed from the segments each time, so it cannot drift from them. For every source: origin, content, segments, bytes and problems. For every instrument in it (and bar size): first and last time, counts, gaps and quality counts.

| Gap | Found when |
|---|---|
| silence | an instrument's events are further apart than a threshold (default 60 s) |
| no bars | a bar opens after the one before it closed, by more than a threshold (default 0) |
| sequence | the instrument's book, rebuilt with `apex-md`, finds a number missing |
| capture restart | one writer session ends and another begins |

No trading calendar is applied: nights, weekends and holidays appear as silence or as missing bars. Those two are information; they do not lower the quality grade.

Quality counts: sequence gaps, capture restarts, exchange times that go backwards, receive times that go backwards, events without an exchange time, crossed books, book updates that arrived with no whole book to apply them to, bars without volume or with zero volume, bar times that repeat or overlap.

Grades: **damaged** (a corrupt or misplaced segment), **warnings** (torn or open end, recovered bytes, missing segment numbers that retention does not explain, sequence gaps, capture restarts, times going backwards, book updates without a book, repeated or overlapping bars), otherwise **ok**.

## Import

### CSV

The file needs a header row. Everything about its meaning is stated:

- the instrument: one key for the whole file, or a column holding keys;
- the time: one or more columns (joined with a space), a format (`epoch-s`, `epoch-ms`, `epoch-us`, `epoch-ns`, `rfc3339` or a `chrono` pattern) and a **time zone** (`UTC`, `+05:30`, or an IANA name such as `Asia/Kolkata`). A format that carries its own offset, or an epoch, must not be given a zone;
- for local times that happen twice or never (daylight saving): refused, unless `earliest` or `latest` is chosen. A time that never happens is always refused;
- the columns for every value. `side` values for trades are mapped explicitly;
- for intraday bars: the bar size and whether the time is the bar's open or close;
- for daily bars: the session (`09:15-15:30`), with a time format that names a date only;
- the delimiter (default `,`).

Numbers are plain decimals read exactly; more than 12 places, exponents and thousands separators are rejected.

Rows are rejected with a line number and reason: unreadable or missing values, times before 1970, prices that are not positive, a high or low that does not contain the open and close, negative quantities, a repeated or overlapping bar. By default **one rejected row means nothing is imported**; `skip rejected` imports the rest and the report lists what was left out. Rows out of time order (per instrument) refuse the file unless `sort` is chosen.

The report also lists columns that were not used, rows with no bid or ask, identical repeated trade rows (kept: two equal prints are possible) and crossed quotes.

An import is refused if the same file (by SHA-256) is already in the source, if a bar's time is already held for that instrument and size, or if a tick file's time range for an instrument overlaps what the source holds. Import under another source name to keep two versions.

An import writes one segment, written aside and renamed into place: it is there whole or not at all. A dry run does everything but write.

Trades become trade events; a quote row becomes a best bid and a best ask in one batch. Imported events have an exchange time and no receive time or sequence. A multi-instrument tick file is stored in time order.

### Parquet

Parquet comes from the `parquet` crate without Arrow and with only Snappy compression, all Rust.

| Bars (`apex.bars.v1`) | Events (`apex.events.v1`) |
|---|---|
| instrument, interval (strings) | instrument, kind, side (strings) |
| open_time, close_time (timestamp ns UTC) | price, qty (optional) |
| open, high, low, close (decimal 38,12) | exchange_ts, recv_ts (optional timestamp ns UTC) |
| volume (optional decimal 38,12) | seq (unsigned 64), end_of_batch (boolean) |

Values are exact: no floating point. A value that does not fit decimal(38) or a time past 2262 refuses the export. The file's metadata names the schema, the source and any adjustment.

Import reads these two schemas only, checks every column's name and type, and **refuses a file marked as adjusted**, so adjusted prices can never be stored as raw ones. Bar rows are held to the CSV bar rules and an intraday bar must last as long as its size says. Event rows only have to be readable, so that exporting captured events and importing them gives the same events in the same order. The same duplicate and overlap refusals apply as for CSV.

## Corporate actions

Given as a CSV file with exactly these columns: `instrument,ex_from,kind,new,old,amount,reference_close`.

- `ex_from` is an instant with its offset (`2026-06-01T00:00:00+05:30`): data before it is adjusted.
- `split` (also bonus issues): `new` shares for `old`. Prices are multiplied by `old/new`, quantities by `new/old`. A 1:1 bonus is `new=2, old=1`.
- `dividend`: `amount` per share and the `reference_close` before the ex date, both stated, so that the factor `(reference_close - amount) / reference_close` does not depend on which data happens to be loaded. Quantities are unchanged.

Adjustment is backward, rounding half to even at the twelfth place, applied to bars and to events with prices, when read, exported or fed to the simulator. An optional "as known at" instant leaves out later actions, so a study can avoid knowing them. Nothing stored changes.

## Retention

A rule names a source and keeps data for an age, a total size, or both. A source without a rule is never touched, and there is no default rule.

- Only sealed segments are removed, whole. A segment is old only if **all** of its data is: age is measured by the newest time in it (market time, so imported history is as old as its data).
- Size: the total counts every segment of the source; those that may be removed go, oldest first, until it fits.
- Open, torn or corrupt segments and segments with no times are kept, with the reason.
- Planning changes nothing and lists what would be deleted and kept. Applying re-checks that each file still has the planned hash, writes and syncs a line in `retention.log`, then deletes.
- The command is a dry run unless given `--apply`.

Removing the start of a book capture can leave the rest without its first snapshot.

## Command line

```
apex-data import csv <file> --store <dir> --source <name> --kind bars|trades|quotes ...
apex-data import parquet <file> --store <dir> --source <name> [--dry-run]
apex-data export <store> --source <name> --out <file.parquet> [...]
apex-data catalog <store> [--min-gap 60s] [--json]
apex-data replay <store> --source <name> [--instrument <key>]... [--from] [--to] [--print]
apex-data retain <store> --source <name> [--keep 30d] [--max-bytes <n>] [--apply] [--json]
```

The store is always named; there is no default one. Unknown or repeated options, and options that do not apply, are errors. An import makes a store only when it is going to write into it. `--min-gap` sets both gap thresholds. Exit status: 0 done, 1 refused or damaged, 2 usage or I/O error. `replay` prints a count and a SHA-256 over what it replayed, which is the same every time.

## Threats and limits

- CRC-32 and the seal's SHA-256 catch accidents, not an attacker: anyone who can write the folder can rewrite it. This is market data, not the audit journal; nothing is signed.
- Removing whole frames from the end of the **last** segment, or the whole last segment, is not detectable.
- The catalog and the import checks read every segment of a source; CSV and Parquet imports, Parquet exports, bar reads, simulator feeds and the merge of imported ticks are held in memory. That is fine for research sizes and needs an index and streaming before years of full depth.
- A corrupt segment has no repair tool: it can be moved aside by hand, after which the catalog reports the missing number.
- Not tested against a real crash or power loss: torn ends are made by cutting and damaging files.

## Deferred

- **DuckDB query service**: it compiles a large C++ library. Parquet files can be queried by any external tool meanwhile.
- Importing Parquet files with other schemas (needs the same explicit mapping as CSV).
- A trading calendar in the catalog's gap detection.
- Capture wired to the app's feeds; deleting `redis_state.rs`, `duckdb_analytics.rs`, `migrations/` and the SQLite tick table; the Timescale sink plugin.
- Compression of segments.
