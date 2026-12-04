# APEX audit, 4 December 2026

Audited: branch `feat/algo-copilot-chatgpt-ux` at `4d2e5f2` (pull request 13). Method: reading the code. The app, its tests and its benchmarks were not run during the audit itself, so timing figures are inferred from the code. Rows marked ✓ were re-checked a second time.

The upgrade design that responds to this audit is [docs/superpowers/specs/2026-12-04-apex-studio-upgrade-design.md](../../superpowers/specs/2026-12-04-apex-studio-upgrade-design.md).

Abbreviations: OTM `apex-core/src/application/order_trade_manager.rs`, RISK `apex-core/src/application/risk_engine.rs`, MDA `apex-core/src/application/market_data_aggregator.rs`, BUS `apex-core/src/bus/message_bus.rs`, BT `apex-core/src/application/backtest_engine.rs`, STATE `apex-tauri/src/state.rs`, LEDGER `apex-tauri/src/ledger.rs`, WORKER `apex-tauri/src/commands/strategy_worker.rs`.

## 1. Summary

- APEX is a working paper/live trading terminal. It is not a low-latency engine: strategies sample quotes once a second and talk to Python over JSON lines.
- Only Zerodha and the paper adapter are fit for live use.
- There is no plugin mechanism. Adding one adapter means editing about 15 files.
- The audit ledger is a real strength but has gaps in coverage, tamper evidence and performance.
- The desktop UI uses real data, but has no component system, does not follow the shared design spec, and hides important state.
- Installed builds cannot run Python features on a clean machine.

## 2. Claims in the documentation that the code does not support

| Claim | Reality |
|---|---|
| Sub-millisecond tick-to-signal | Strategies never see ticks. A session polls the quote cache every 1 s and builds 1m/5m/15m bars (WORKER:534-539, 640-664) ✓ |
| Lock-free hot paths with crossbeam | `crossbeam` is declared and never imported. The bus is `tokio::sync::broadcast`; the tick path takes a `tokio::Mutex` (MDA:460) ✓ |
| Circuit breaker on every adapter | `CircuitBreaker` (`circuit_breaker.rs:64`) is never instantiated ✓ |
| SQLite journal replayed on restart | Orders are upserted after the fact (STATE:364-381). Positions are never written. Nothing is replayed |
| IBKR, Alpaca, Alpha Vantage, FIX, `AdapterRegistry` | None exist (`README.md`, `docs/ARCHITECTURE.md`, `docs/INTERFACES.md`) |
| Redis and DuckDB in the data path | Both adapters are never instantiated |
| Strategy API with `on_tick`, shorts, EMA/MACD/BBands, msgpack over a socket | Bars only, long/flat only, SMA and RSI only (others silently NaN), JSON over stdio |
| `docs/adapter-guide.md` sample | Does not compile against `apex-core/src/domain/models.rs` |

Dead code: `strategy_orchestrator`, `circuit_breaker`, the Prometheus counters in `metrics.rs`, `OTM::handle_fill`/`FillEvent`, `HistoricalDownloader`, `DuckDBAdapter`, `RedisStateAdapter`, `apex-python/runtime/{sidecar,sandbox,strategy_runner}.py`, `migrations/*.sql`.

## 3. Engine, orders and risk

| # | Severity | Location | Defect |
|---|---|---|---|
| E1 ✓ | Critical | RISK:98-113 | Halt flag and session P&L are in memory; a restart clears a daily-loss halt. No day-boundary reset; `reset_halt` also zeroes P&L (RISK:240-249) |
| E2 ✓ | Critical | RISK:175-185 | Position limit checks only this order's notional, not existing position plus working orders. No exposure reservation; side, cash and margin unchecked |
| E3 ✓ | Critical | RISK:165-167 | A missing price skips both value checks |
| E4 ✓ | Critical | OTM:480-486, STATE:690-693 | A place-order timeout is recorded as rejected and the daily budget refunded, although the order may be live |
| E5 ✓ | High | OTM:702-726, STATE:372 | Cancelling an untracked order publishes a dummy order that `INSERT OR REPLACE` writes over the real row; the kill switch triggers it |
| E6 ✓ | High | OTM:521,535,1093; `sqlite_storage.rs:272` | Orders are keyed by id only, so ids can collide across brokers |
| E7 | High | OTM:1032-1051 | Fill-derived cost basis starts empty each session, so closing an older position reports zero realised loss to risk |
| E8 ✓ | High | STATE:988, STATE:377 | Broadcast lag silently drops quotes from the paper matcher and orders from the journal |
| E9 ✓ | High | STATE:1001-1069 | Order, position, news, alert, signal and health forwarders end permanently on the first lag |
| E10 | High | OTM:1192-1226 | Reconciliation overwrites local positions with the broker's; no independent book, no break detection. Open live orders are not rehydrated after restart |
| E11 | High | STATE:771-825 | Kill switch does not flatten positions |
| E12 | Medium | `apex-tauri/src/config.rs:85-92` | `max_open_positions`, `max_position_size`, `halt_cooldown`, `[risk.circuit_breaker]` are silently ignored |
| E13 | Medium | `apex-python/runtime/event_bridge.py:100` | A NaN signal kills the strategy worker |
| E14 | Medium | `automation.rs:150-409`, `live_guard.rs:42-179` | One poisoned lock panics every later caller |
| E15 | Medium | MDA:421-446 | `vwap` is set to `last`; day high/low never reset; older ticks can overwrite newer quotes |
| E16 | Medium | `domain/models.rs:17` | `volume: u64` truncates fractional crypto size |
| E17 | Medium | `indicators.rs:93,104` | RSI returns 99.01 rather than 100 with no losses; Python bridge uses a different formula |
| E18 | Medium | `quant.rs:124,277,283` | Sortino is not downside deviation; min/max of empty input are infinite |
| E19 | Low | OTM:1113-1127 | An in-flight submit delays every unknown-order update by up to 1 s |

Domain model gaps: all prices and quantities are `f64`; `Symbol` is a bare `String`; no instrument master, order book, trade print, client order id, time-in-force, exchange or receive timestamps, or sequence numbers.

## 4. Audit trail

How it works: JSONL files under the data directory (`records-NNNN.jsonl`, `streams/{activity,orders}.jsonl`) with per-chain SHA-256 hashes and content-addressed read-only blobs (LEDGER:5-11, 143-162, 286-296); `verify()` runs at startup (LEDGER:934-1103). Live orders are refused if the `submitted` event cannot be written (OTM:639-646).

Gaps:
- Not recorded: the risk engine's automatic halt (RISK:215-221), P&L updates feeding it, position changes and reconcile overwrites, watchlist and feed pinning.
- Fills are inferred from cumulative quantity polled every 3 s: partials collapse; no broker trade ids or exchange timestamps (OTM:271-302).
- The activity stream is fail-open and not fsynced (`activity.rs:207-209`, LEDGER:854). `modified` has no pre-write (OTM:763-770).
- No signature, HMAC or external anchor; tail truncation is undetectable; a torn line makes `verify` fail permanently (LEDGER:1044-1052, 1124-1181); chains are not cross-linked.
- Actor is a free string; timestamps are wall-clock milliseconds and callers may supply them (LEDGER:227-229, 820-824).
- Every event is a synchronous fsync under a process-wide mutex on a tokio worker, sometimes under a DashMap shard lock; about four per live order (LEDGER:360, 456-470; OTM:304-319).
- The SQLite `orders` table is mutable (`INSERT OR REPLACE`).

## 5. Performance

- About ten heap allocations and an `info_span!` per tick (MDA:361-460, BUS:96-135).
- Unbounded tick buffer; failed batches dropped (MDA:483-504).
- A broker balance call before every risk check and a status call after every placement (OTM:407, 500).
- Order maps are never pruned (OTM:1158-1170).
- Each ML prediction spawns Python and reloads the model (`commands/ml.rs:1210-1226`).
- One JSON webview event per quote, plus a 3 s sequential poll of every watchlist symbol (STATE:979-993, `useDataSync.ts:60-77`).
- No benchmarks; metrics are never populated.

## 6. Backtesting and research

Bar replay, long-only, single symbol; fills at the signal bar's close (look-ahead, BT:234,283); equity marks only the current symbol (BT:371-383); Sharpe always uses √252 (BT:516); equal timestamps follow hash-map order (BT:156-162); last walk-forward window drops a bar (BT:788); walk-forward fits nothing and is unwired. No parameter search, tick or order-book simulation, portfolio or short backtests.

## 7. Adapters

| Adapter | Verdict | Main problems |
|---|---|---|
| Zerodha | Production-grade | Merged CNC+MIS position average is wrong (`zerodha_execution.rs:171-207`); 5-level depth discarded (`kite/packets.rs:117-122`); ticks stamped with local time (`zerodha_ticker.rs:282`); slow consumers lose ticks (`:293`) |
| Paper | Production-grade for simulation | Capital and currency hard-coded; `[execution.paper]` ignored |
| Yahoo | Real, data only | 3 s polling; fabricated ±0.01 spread; timeframes silently coarsened; poll task can stop permanently (`yahoo_finance.rs:300-333`) |
| Binance | Unsafe live ✓ | Modify cancels then errors (`execution/binance.rs:323-332`); filled orders never detected (`:334-342`); no `timeInForce`; balances sum different assets; kline parsing can panic (`market_data/binance.rs:243-254`); `quantity as u64` (`:121`) |
| Coinbase | Unsafe live | Same modify bug; request signing appears wrong; `done` mapped to Filled; NaN average price |
| Angel One | Unsafe live | Symbol name used as numeric token; cancel/modify report success on rejection; NSE/DELIVERY hard-coded; fractional quantity truncated |
| Groww | Stub-like | Endpoints do not match a published API (inferred) |
| Robinhood | Not functional | Empty account and search URL as instrument |
| Polymarket | Stub | By its own comments |

Cross-cutting: polling adapters start a new endless loop on every subscribe; socket adapters open a socket per subscribe with no reconnect or connect timeout; only Zerodha distinguishes unknown outcome from rejection; only Zerodha rate-limits, reconnects and detects stale feeds; no adapter detects sequence gaps; Angel One, Groww and Robinhood claim every symbol at priority 1 once authenticated.

## 8. Extensibility and data

- Adding an adapter: new modules, `broker_runtime.rs` (factory match and two concrete enums), `commands/adapters.rs`, `validation.rs`, `commands/settings.rs`, `commands/market.rs`, `commands/signal_policy.rs`, `commands/vault.rs`, `feeds.ts`, `Workspace.tsx`, `tauri.ts` mocks, `AdapterManager.tsx`, `OrderEntry.tsx`.
- Helps: object-safe ports, dynamic adapter maps with hot add/remove, schema-driven credential forms, a vault keyed by arbitrary id.
- Blocks: `&'static str` ids, no auth lifecycle or capability descriptor, no instrument model, Zerodha-shaped order parameters, static CSP.
- Data: history only from Yahoo; ticks written and never read, with no retention; no replay, file import, catalog, fundamentals or alternative data; `StoragePort` has no tick query. `NewsPort` has no implementation; RSS lives inside the core.

## 9. Configuration, packaging and observability

- ✓ `config/apex.toml` is tracked in git and is the live file a development build writes to; a local copy can contain a database password.
- No validation on load; most sections are decorative. Postgres uses no TLS. Compose file has default passwords.
- ✓ Python is found through `env!("CARGO_MANIFEST_DIR")` (`python_runtime.rs:146-151`) and not bundled.
- No signing, notarisation or updater; the bundle resource glob can pull in a local virtualenv; logs go to a cwd-relative folder; Windows tests do not compile; CI is Ubuntu only and does not run Playwright.
- ✓ CI's `fmt --check` failed on `main` from the merge of pull request 12 until this audit's follow-up formatted the workspace.
- Fifteen Prometheus metrics are defined and never emitted; no exporter; the Grafana dashboard is therefore empty. Health reports memory as 0 outside Linux.

## 10. Desktop UI

Stack: React 18, Zustand, Tailwind 3.4, lightweight-charts, Monaco, react-grid-layout; 117 Tauri commands. Mock backends are used only in a plain browser, but ship in production bundles.

Design: no shared tokens or component library; 1,027 arbitrary Tailwind values, 556 of them pixel font sizes; 136 uppercase usages; default theme is monospace with zero radius; fonts loaded from Google Fonts; about 20 files redefine button and input classes.

Trust and usability: paper and live look nearly identical; arming live is one click; no notifications; "Reset halt" hidden in Health; buying power never shown; 15 tabs whose meaning changes with layout mode; one instance per panel; focus mode silently discards unsaved work.

| # | Location | Defect |
|---|---|---|
| U1 ✓ | `copilot_mode.rs:31`, `copilotSessions.ts:37` | `require_approval` is bypassed because the UI defaults to Agent |
| U2 ✓ | `CommandBar.tsx:324-326` | Enter on an empty command bar sends a pending live order |
| U3 ✓ | `apex-tauri/Cargo.toml:9`, `tauri.conf.json:13` | Developer tools in release builds with a global Tauri object |
| U4 | `lib/tauri.ts:1417-1458` | Test hooks, including order placement, ship in production |
| U5 | `CandleChart.tsx:516-547` | First live tick flattens today's candle; first volume delta is the whole day |
| U6 | `lib/format.ts:3-41` | `en-IN` two-decimal formatting for every instrument; small quantities show as 0 |
| U7 | `useTauriEvents.ts:113` | Positions merge by symbol across brokers |
| U8 | `commands/copilot.rs:1367-1373` | One global turn state; concurrent chats clear each other's approvals |
| U9 | `CopilotPanel.tsx:46,193-249` | Stale approval cards stay clickable; failed approval is swallowed |
| U10 | `useTauriEvents.ts:150-153` | `adapter-health` payload shape does not match its consumer |
| U11 | `Workspace.tsx:1015,1032` | Clearing a risk limit writes 0 |
| U12 | `AutomationsPanel.tsx:148-150` | Invalid quantity and threshold silently replaced |
| U13 | `OrderBlotter.tsx:40-99` | Time without date; ignores order events |
| U14 | `NotebookEditor.tsx:107` | `window.prompt` probably does nothing in the webview (inferred) |

Performance: every quote copies the quote map and re-renders four large components; no virtualisation; the order-book canvas redraws at 30 fps; 1.1 MB main chunk and large source maps shipped.

Accessibility: no focus traps; dialogs without roles or Escape; click-only table cells; focus outlines removed; muted text near 3.1:1 at 9-11 px; no reduced-motion support.

## 11. Tests

Strong on the ledger and order-audit paths. Nothing covers restart recovery, bus lag, risk under concurrency or with existing positions, reconciliation breaks, torn-ledger recovery, latency, the real IPC contract (Playwright runs against a 1,900-line mock), or the packaged app.
