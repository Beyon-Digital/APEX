> Status: approved by the owner on 4 December 2026. Findings with full file references: [docs/audits/2026-12-04/AUDIT.md](../../audits/2026-12-04/AUDIT.md).

# APEX: audit and upgrade plan

## Context

APEX is a Tauri desktop trading terminal (Rust core and adapters, React UI, Python strategy/ML subprocesses, ~96k lines). The goal is to turn it into a quant trading studio: a fast engine that can later take a colocated gateway, a public plugin ecosystem for brokers and data sources, a complete audit trail, and a UI that is easy to find your way around.

Decisions already made by the owner (4 Dec 2026):

| Topic | Decision |
|---|---|
| Speed class | Fast engine on public broker/exchange APIs, shaped so a DMA/colo gateway can be added later without a rewrite |
| Plugins | Public ecosystem from the start: sandboxing, permissions, signing, versioned API, catalog |
| Markets | Indian equities, Indian F&O, crypto, US equities |
| First priority | UI and UX overhaul |
| Design | Shared spec (`~/.agents/DESIGN.md`) everywhere, with one written exception: market-data grids may use 28px rows with tabular numerals, and the workspace canvas is full-width |
| UI pain | Too many tabs; fragmented idea → backtest → paper → live workflow; inconsistent look; hard to trust state (paper vs live, data freshness, what automations are doing, why an order was rejected) |

## Audit findings

### Engine and audit trail (apex-core, apex-python, ledger)

Verdict: a capable paper/live terminal, not yet a low-latency engine. Real latency today is about 1 s plus one bar from tick to signal, then tens to hundreds of ms to an order. Nothing is measured; there are no benchmarks and the Prometheus registry is never fed.

Documented claims that are false in code (I verified the first three directly):
- "Lock-free with crossbeam": `crossbeam` is a dependency and is never imported. The bus is `tokio::sync::broadcast`; the tick path takes a `tokio::Mutex` per tick.
- "Circuit breaker on every adapter": `CircuitBreaker` is never instantiated outside its own file.
- "Sub-millisecond tick-to-signal": strategies never see ticks. A session samples the quote cache once a second, builds 1m/5m/15m bars, and talks JSON lines over stdio to a Python subprocess (`apex-tauri/src/commands/strategy_worker.rs`).
- "SQLite journal replayed on restart": orders are upserted after the fact by a bus subscriber; positions are never written; nothing is replayed.
- Dead code: `strategy_orchestrator`, `circuit_breaker`, `metrics` counters, `OTM::handle_fill`/`FillEvent`, Python `sidecar.py`/`sandbox.py`/`strategy_runner.py`.

Domain model limits (`apex-core/src/domain/models.rs`): all prices and quantities are `f64`; `Symbol` is a bare `String`; `volume: u64` truncates fractional crypto size; no instrument master (tick size, lot size, expiry, strike, multiplier, currency), no order book or trade-print type, no client order id, no time-in-force, no venue/receive timestamps or sequence numbers.

Safety defects to fix before anything else (file:line, verified where marked ✓):
1. ✓ Daily-loss halt and session P&L are in-memory atomics; restarting clears a halt (`risk_engine.rs:98-113`). No day-boundary reset either.
2. ✓ Position limit checks this order's notional only, not existing position plus order (`risk_engine.rs:175-185`); no exposure reservation for concurrent orders; side, cash and margin never checked.
3. ✓ A `None` price skips both value checks (`risk_engine.rs:165-167`).
4. ✓ A `place_order` error/timeout is audited as `rejected` and the daily budget refunded, though the order may be live (`order_trade_manager.rs:480-486`, `state.rs:690-693`).
5. ✓ Cancelling an untracked order publishes a dummy `Order` (empty symbol, qty 0) that the journal subscriber `INSERT OR REPLACE`s over the real row (`order_trade_manager.rs:702-726`, `state.rs:372`); the kill switch triggers this.
6. `open_orders` keyed by order id only; ids can collide across brokers (`order_trade_manager.rs:521,535,1093`).
7. Fill-derived cost basis starts empty each session, so closing a prior-day position reports realized P&L of 0 to risk (`order_trade_manager.rs:1032-1051`).
8. Bus lag silently drops messages: paper matcher can miss a stop/limit price (`state.rs:988`); order updates dropped from the journal (`state.rs:377`).
9. Reconciliation overwrites local positions with the broker's; there is no independent book, so no break detection. Open live orders are not rehydrated after restart.
10. Kill switch cancels orders but does not flatten positions. Config keys `max_open_positions`, `max_position_size`, `halt_cooldown`, `[risk.circuit_breaker]` are silently ignored.
11. Python worker dies on a NaN signal (`apex-python/runtime/event_bridge.py:100`).
12. Lock `.unwrap()`s in `automation.rs` and `live_guard.rs`: one poisoned lock panics every later caller.

Audit trail (`apex-tauri/src/ledger.rs`, `order_audit.rs`, `activity.rs`): JSONL files with per-stream SHA-256 hash chains, content-addressed blobs, verify-at-startup, live orders fail closed if `submitted` cannot be written. Gaps:
- Not recorded: automatic risk halt (only a `warn!`), P&L updates feeding it, position changes and reconcile overwrites, watchlist/feed pinning.
- Fills are inferred from polled cumulative quantity: several partials collapse into one event; no broker trade ids or exchange timestamps.
- Activity stream is fail-open and not fsynced (halt reset and kill-switch entries can be lost). `modified` has no pre-write.
- Tamper evidence is weak: no signature/HMAC/external anchor, tail truncation undetectable, a torn line breaks `verify` permanently with no repair, chains not cross-linked.
- Identity and clock: actor is a free string; wall-clock ms timestamps; callers can supply `ts`; no monotonic check.
- Performance: every event is a synchronous fsync under a process-wide mutex on a tokio worker, sometimes under a DashMap shard lock; about four fsyncs per live order (several ms each on macOS).

Hot-path costs: ~10 allocations per tick, `info_span!` per tick, JSON everywhere, unbounded tick buffer, slow consumers lag and skip, balance REST call before every risk check, status REST call after every placement, never-pruned order maps, ML prediction spawns a Python process per call.

Backtesting and research: bar replay only, long-only, single symbol, fills at the signal bar's close (look-ahead), √252 annualisation regardless of timeframe, equity marks only the current symbol. Walk-forward exists but fits nothing and is unwired. No parameter search, no tick/order-book simulation, no portfolio backtest, no shorts. Strategy API docs promise `on_tick`, shorts, EMA/MACD/BBands and msgpack; the runtime delivers bars, long/flat, SMA/RSI and JSON (other indicators silently return NaN). The ML package (`apex-python/ml/`) is the most careful code in the repo.

Tests: ~162 core unit tests, ~690 in tauri/adapters (strong on ledger), 146 pytest, 15 adapter integration tests. Nothing on restart/recovery, bus lag, concurrent risk, reconciliation breaks, or latency.

### Adapters, data, packaging

Verdict: the port traits are a usable seam, but there is no SDK, registry or plugin mechanism, and only Zerodha and Paper are production-grade.

- Adding one adapter touches about 15 files: a 160-line `match broker_id` and two concrete-type handle enums in `apex-tauri/src/broker_runtime.rs:30-440`, five separate id allow-lists (`validation.rs:26`, `commands/settings.rs:35`, `commands/adapters.rs:33`, `commands/market.rs:207`, `commands/signal_policy.rs:74`) that already disagree, and UI label maps (`apex-ui/src/lib/feeds.ts`, `Workspace.tsx:78`).
- What already helps: `OrderTradeManager` and the aggregator hold `Arc<dyn Port>` maps with working hot add/remove (`state.rs:928-967`); credential forms are schema-driven (`list_adapter_schemas`); the vault is keyed by arbitrary adapter id.
- What blocks plugins: ids are `&'static str`; no auth/session lifecycle or capability descriptor on the ports; no instrument master or symbol normalisation (Binance market data and execution normalise symbols differently); `BrokerOrderParams` is Zerodha-shaped; static CSP.
- Adapters unsafe for live use today (✓ = verified):
  - Binance: ✓ modify cancels the order then returns "not implemented" (`execution/binance.rs:323`); fills never detected (status looks at open orders only); limit orders lack `timeInForce`; balance sums different assets. Coinbase: same modify bug, wrong request signing, "done" mapped to Filled.
  - Angel One: symbol name used as numeric token; cancel/modify report success on rejection; fractional quantity truncated. Groww: endpoints look invented. Robinhood: orders cannot succeed. Polymarket: stub.
  - Polling adapters spawn a new endless loop per `subscribe` and never stop; WebSocket adapters open a socket per `subscribe` with no reconnect.
  - Angel One, Groww and Robinhood claim every symbol at priority 1 once authenticated, hijacking US and crypto tickers from Yahoo.
  - Zerodha: merged position average price is wrong when CNC and MIS rows combine (`zerodha_execution.rs:171-207`); 5-level depth is received and discarded; ticks stamped with local time.
- Docs name IBKR, Alpaca, Alpha Vantage, FIX, an `AdapterRegistry` and Redis/DuckDB in the data path. None exist or run. `docs/adapter-guide.md` sample code does not compile.
- Data: history is hard-wired to Yahoo (3 s polling, fabricated ±0.01 spread, which paper fills use). Ticks are written to SQLite and never read; no retention; no replay, Parquet/CSV import, catalog, fundamentals or alt data. `migrations/` never run and differ from the inline schema. DuckDB and Redis adapters are dead code but still compiled.
- Config: no validation on load; most sections are decorative. ✓ `config/apex.toml` is tracked in git and is the file the app writes to; the working copy holds an uncommitted Postgres URL with a password.
- Packaging: ✓ Python is located through a compile-time path (`commands/python_runtime.rs:146`) and not bundled, so installed builds cannot run strategies, backtests or ML on a clean machine. No signing, notarisation or updater. CI is Ubuntu-only and does not run Playwright; tests do not compile on Windows. Logs go to a cwd-relative folder. Metrics have no exporter, so the Grafana dashboard is empty. ✓ Minimum window 1440×900.

### UI and Tauri shell

Verdict: the data plumbing is real (no mock data on desktop) and 439 Playwright tests exist, but the visual layer needs a rebuild, not a reskin.

- Stack: React 18, Zustand, Tailwind 3.4, lightweight-charts, Monaco, react-grid-layout. No router, no component library (273 raw buttons, 116 inputs, 46 selects), no Radix, no Lucide. `Workspace.tsx` is 1,600 lines including 700 lines of inline Settings.
- Against the design spec: no spec token exists; 1,027 arbitrary Tailwind values (556 pixel font sizes, mostly 10-11px); 136 `uppercase`; three themes (terminal default with zero radius, uppercase and monospace everywhere); cool blue-black neutrals; IBM Plex from Google Fonts at runtime; Unicode glyphs as icons; button and input class strings redefined in about 20 files.
- Navigation: 15 tabs whose meaning changes between "tiles" and "focus" modes; one instance per panel type (no second chart); no pop-out or multi-window; no undo on presets; focus mode silently discards unsaved notebook, scanner and backtest state.
- Trust: live vs paper is small muted text; Buy is green in both; arming live is one click on a 10px button; no toast or notification centre (inline text vanishes after 3 s); "Reset halt" exists only in Health; cash, margin and buying power are polled and never shown; fired alerts appear only inside News.
- Workflow: backtest is duplicated in two places; strategies cannot be renamed or deleted; ML training is one blocking call with no progress or cancel; Copilot has no streaming or stop.
- Defects (✓ = verified):
  - ✓ Five of six event forwarders end permanently on one broadcast lag (`state.rs:1001-1069`), so order, position, alert and news updates can stop until restart.
  - ✓ `[copilot] require_approval` is bypassed: the UI always sends mode `agent` (`copilotSessions.ts:37`, `copilot_mode.rs:31`).
  - ✓ Enter on an empty command bar sends a pending live order (`CommandBar.tsx:324`).
  - ✓ `devtools` compiled into release builds with `withGlobalTauri`; `window.__apexMock` test hooks ship in production.
  - Today's candle is flattened by the first live tick and intraday volume spikes (`CandleChart.tsx:516-547`).
  - Prices are `en-IN` with 2 decimals for every instrument; small crypto quantities display as 0; no currency or time zone shown; chart in UTC, rest local.
  - Positions merge by symbol across brokers; Copilot turn state is one global slot; stale approval cards stay clickable after restart.
  - Clearing a risk-limit field writes 0; automation inputs are silently coerced.
- Performance: every quote copies the whole quote `Map` and re-renders Watchlist, ticker, market and status bar; one JSON event per quote plus duplicate 3 s polling of every symbol; no table virtualisation; order-book canvas redraws at 30 fps forever; 1.1 MB main chunk and 18 MB of source maps shipped.
- Accessibility: no focus traps, dialogs without roles or Esc, click-only table rows, `focus:outline-none` 35 times, muted text at about 3.1:1 and 9-11px, no reduced-motion handling.
- Tests run against a 1,900-line mock of the backend, so real IPC contracts are unverified; nothing drives the real binary.
- About 29k of the 39.7k lines in `apex-tauri` are business logic (ML 10k, Copilot 9k, ledger 5.6k, strategy runner, automations, live guard, vault) that the headless engine will need.

## Approach

This is several projects, not one. They run in the order below; each later project gets its own short design and plan when it starts, because its details depend on what the earlier ones settle. This document is detailed for the first tranche (steps 0 to 2) and directional for the rest.

Approaches considered for the UI, which comes first:
- **Rebuild in place, area by area (chosen).** New tokens, a `components/ui` primitive set and a new shell land first; old token names stay as aliases so untouched panels keep working; panels are then migrated one area at a time behind the existing `data-testid` hooks, so the 439 Playwright tests keep guarding behaviour. The app works after every commit.
- Reskin only (swap token values). Rejected: there is no component library to restyle, and it fixes none of the navigation, workflow or trust problems.
- Rewrite the UI in a new package. Rejected: months without a shippable app, and it throws away working data plumbing and tests.

## Step 0: land PR #13 and set the baseline

PR #13 (`Beyon-Digital/APEX#13`) is the current branch `feat/algo-copilot-chatgpt-ux` at `4d2e5f2`: a draft, 18 commits, stacked on #12, which is already in `main`. Its base branch has the same tree as `origin/main`, so it merges cleanly. CI has never run on it because CI only triggers for `main`.

1. Retarget #13 to `main` and mark it ready (`gh pr edit 13 --base main`, `gh pr ready 13`). This starts CI for the first time.
2. If CI fails, fix on the PR branch and push. Do not merge red.
3. Merge with a merge commit, matching #11 and #12 (`gh pr merge 13 --merge`). Fast-forward local `main`.
4. Branch `feat/studio-upgrade` from `main`. All work below lands through PRs into `main`, one per phase or sub-phase.
5. Untouched by the merge: the local `config/apex.toml` edit (contains a database password) and `docs/audits/`. See 0.9 below for untracking the config file.

## Phase 0: safety fixes (small; before any UI work ships)

Each item gets a failing test first, then the fix.

| # | Fix | Where |
|---|---|---|
| 0.1 | Persist halt state and the day's realized P&L; restore on start; reset at the trading-day boundary; record automatic halts in the audit ledger | `apex-core/src/application/risk_engine.rs`, `apex-tauri/src/state.rs`, `order_audit.rs` |
| 0.2 | Position-aware limits: existing position plus open orders plus this order; reserve exposure while an order is in flight; reject when price is unknown instead of skipping checks; wire `max_open_positions` and `max_position_size` | `risk_engine.rs`, `order_trade_manager.rs:391-577`, `apex-tauri/src/config.rs:85-92` |
| 0.3 | Unknown order outcome: a transport error or timeout on `place_order` becomes `outcome_unknown` (not `rejected`), keeps the budget slot, and triggers a lookup by client tag before any retry | `order_trade_manager.rs:480-486`, `state.rs:690-693`, `ports/audit.rs` |
| 0.4 | Stop publishing a dummy order when cancelling an untracked order; journal subscriber must never overwrite a real row with an empty one | `order_trade_manager.rs:702-726`, `state.rs:364-381` |
| 0.5 | Key `open_orders`, `fill_seen` and the SQLite `orders` primary key by (broker, order id) | `order_trade_manager.rs`, `apex-adapters/src/storage/sqlite_storage.rs:272` |
| 0.6 | Bus lag: all event forwarders survive `Lagged` and resync from a snapshot; paper matcher gets its own never-drop consumer, off the UI forwarder; order journal logs and recovers | `state.rs:971-1075`, `bus/message_bus.rs` |
| 0.7 | Copilot: honour `require_approval` regardless of the mode the UI sends; default new chats to Review; per-session turn state; expire approval cards | `commands/copilot_mode.rs:31`, `commands/copilot.rs:1367`, `apex-ui/src/stores/copilotSessions.ts:37`, `CopilotPanel.tsx` |
| 0.8 | Command bar: Enter on empty input never sends an order; every command-bar order opens a preview first | `apex-ui/src/components/workspace/CommandBar.tsx:324` |
| 0.9 | Release hardening: `devtools` only in debug builds; strip `window.__apexMock` and mock modules from production bundles; untrack `config/apex.toml` (keep `apex.example.toml`), add it to `.gitignore`; move `storage.postgres_url` into the vault | `apex-tauri/Cargo.toml:9`, `apex-ui/src/lib/tauri.ts`, `vite.config.ts`, `.gitignore`, `commands/settings.rs` |
| 0.10 | Mark Binance, Coinbase, Angel One, Groww, Robinhood and Polymarket as experimental: paper and market data only where they work, live order entry disabled with a stated reason, and they stop claiming symbols they do not own | `apex-tauri/src/broker_runtime.rs`, each adapter's `supports_symbol` |
| 0.11 | Python worker survives NaN signals; lock poisoning no longer cascades | `apex-python/runtime/event_bridge.py:100`, `automation.rs`, `live_guard.rs` |
| 0.12 | Chart: first live tick merges into today's bar instead of replacing it; no volume spike | `apex-ui/src/components/charts/CandleChart.tsx:516-547` |
| 0.13 | Retention (or default-off) for the never-read, unbounded SQLite `ticks` table | `sqlite_storage.rs`, `market_data_aggregator.rs:483-504` |

Also in this phase: write the full audit to `docs/audits/2026-12-04/AUDIT.md` (the findings above with every file reference), and correct `README.md`, `docs/ARCHITECTURE.md`, `docs/adapter-guide.md` and `docs/strategy-api.md` so they describe what exists.

## Phase 1: UI foundation (design system, shell, trust layer)

Follows `~/.agents/DESIGN.md`. Written exceptions go in `apex-ui/docs/design-exceptions.md`:
1. Market-data grids (watchlist, order book, blotter, positions, option chain) use 28px rows, 12px text, tabular numerals.
2. The workspace canvas is full-width.
3. Chart series inside a chart canvas may use a small fixed categorical palette (my call, needed for indicator overlays; checked for contrast in both themes). Up/down uses `--success`/`--danger` and always carries a sign or arrow.
4. No warning colour is added: degraded or stale states use a neutral badge with an icon and words; `--danger` is for broken (my call).

Work:
- **Tokens and Tailwind** (`apex-ui/src/theme/tokens.css`, `tailwind.config.js`): spec tokens for light and `.dark`, default from `prefers-color-scheme`. Stay on Tailwind 3.4 and set `theme.colors`, `spacing`, `fontSize`, `fontWeight`, `borderRadius` (not `extend`) to the spec scales. Old names (`surface-0..3`, `text-primary`, `bull`, `bear`, `primary-500`) remain as temporary aliases onto the new tokens. Remove the terminal theme and density switch. Inter and JetBrains Mono bundled locally via `@fontsource`; drop Google Fonts and the unused Yahoo/OpenRouter/Binance hosts from the CSP (`apex-tauri/tauri.conf.json:29`).
- **Primitives** (`apex-ui/src/components/ui/`): shadcn/ui on Radix with Lucide icons: button, input, select, checkbox, switch, tabs, dialog, alert-dialog, dropdown-menu, popover, tooltip, command, toast (sonner), skeleton, badge, scroll-area, separator, resizable. App composites in `components/app/`: `DataGrid` (TanStack Table + TanStack Virtual), `Panel` (tile chrome), `Field`, `EmptyState`, `ErrorState`, `ConfirmDialog`, `Price`/`Quantity`/`Money`/`Timestamp`.
- **Shell** (replaces most of `components/workspace/Workspace.tsx`): `AppShell` with a 260px collapsible sidebar (Trade, Research, Build, Run, Monitor; Plugins and Settings at the bottom), a status strip, and the Copilot as a resizable right panel. Add `react-router` (memory history) so every area and object has an address the command palette and, later, pop-out windows can open. Each area owns a tile layout (`stores/workspaceStore.ts`, `panels.ts`): panel instances get ids so two charts are possible; preset changes and tile closes are undoable; panels with unsaved state stay mounted.
- **Status strip, always visible**: trading mode (Paper, or Live with broker name, a `--danger` outline and the word "Live"); armed state; data freshness per feed; running sessions and automations; risk state with halt reason and reset; kill switch; notifications; command palette; Copilot toggle.
- **Notifications**: toasts plus a notification centre fed by order rejections (with the reason and a link to the order's audit timeline), fills, fired alerts, automation and session actions, kill switch and feed loss. History reads from the activity ledger.
- **Command palette** (cmdk, Ctrl/Cmd+K): one registry of actions, panels, symbols and settings. Unknown text is no longer treated as a symbol.
- **Data layer**: per-symbol quote subscriptions (`stores/marketStore.ts` to an external store with `useQuote(symbol)`); backend batches quotes to the webview at up to 20 Hz, conflated per symbol, as one `quotes-batch` event (`apex-tauri/src/state.rs:971-994`); remove the duplicate 3 s polling in `lib/useDataSync.ts`; pause hidden tiles; order-book canvas draws on data only.
- **Formatting** (`lib/format.ts`): currency, decimals and grouping by instrument; time zone always labelled; one timeframe id convention.
- **Window**: minimum 1024×700; remember window state; settings become a page, not a modal.
- **Guardrails**: ESLint rule and CI check that migrated folders contain no hex or arbitrary Tailwind values (the spec's `rg` check), no raw `<button>`/`<input>`/`<select>` outside `components/ui`; Playwright and axe checks added to CI; screenshots at 1280 and 375 in light and dark for each area.

## Phase 2: UI surfaces, one area at a time

Each area is one PR: migrate its panels to the primitives, design every state (loading skeleton, empty, error with a recovery action), keyboard path, then delete the old code.

- **Trade**: watchlist (multiple lists, chosen columns, undo on remove); chart (multiple instances, indicator parameters saved, orders and positions drawn on the chart); order ticket (bid/ask, buying power, time-in-force, preview then confirm, unmistakable Live treatment); positions (last, value, broker, close); orders (modify, cancel all, filters, dates, live updates from events); book (clear "estimated" label when synthetic); alerts with history.
- **Build**: one page per strategy with the thread Draft → Backtested → Paper → Live across tabs Code, Backtests, Runs, Versions, so a backtest, a paper run and a live run are things a strategy has, not separate tabs. Rename and delete. Models (the ML workbench) get the same treatment toward automations; training runs as a background job with progress and cancel (needs a job API in `apex-tauri/src/commands/ml.rs`).
- **Run**: every running strategy session and automation in one grid: what it is, mode, broker, position, P&L, last action, state; logs; stop; promote paper to live.
- **Research**: market, scanner (saved scans), news, analytics, correlation graph, notebooks, data.
- **Monitor**: activity, order audit timelines, integrity check, risk limits and halt, system and adapter health.
- **Settings and onboarding**: sections that say when a change applies (now, on save, on restart); vault passphrase change; first-run checklist (create vault → stay on paper or connect a broker → add symbols → open Trade).
- **Copilot**: prose replies, collapsed tool steps, pinned composer per the spec; streamed replies with a stop button (backend change in `commands/copilot.rs`).
- Finish: remove the aliases, old themes, `mockMl.ts`/`mockLedger.ts` from production builds, and split `lib/tauri.ts` into typed per-area clients generated from the Rust DTOs so the mock and the real backend cannot drift.

### Contracts the UI needs from the backend (built with Phase 1 as shims over today's code)

Defined once in a new `apex-engine-api` crate, with TypeScript generated from Rust (`specta` or `ts-rs`) to replace the hand-kept `apex-tauri/src/dto.rs` and `apex-ui/src/lib/types.ts` pair:
- `AdapterCapabilities` (maturity, asset classes, order types, time-in-force, shorting, depth, order-field schema) served by an in-process `AdapterRegistry` that replaces the `match` in `broker_runtime.rs` and the five allow-lists. The UI stops hard-coding broker ids (`feeds.ts`, `Workspace.tsx:78`, the `'zerodha'` checks in `OrderEntry.tsx`). Adding an adapter then touches one file.
- `InstrumentRef` (key, name, venue, asset class, tick, lot, precision) and `search_instruments`.
- One event stream over a Tauri `Channel` (Tauri's docs say events are not meant for high throughput): envelope `{topic, seq, kind, payload}`, batched conflated quotes, lossless order and position events, and `resync`.
- Order identity `(broker_id, id)`, the `Unknown` status, and risk/halt status with scope and reason.
- An `EngineApi` facade over `AppState` that existing commands delegate to one at a time; this is the seam the headless engine later slots behind.

## Later phases (direction; each gets its own design and plan when it starts)

Design choices below were checked against current documentation (wasmtime 51, WASI 0.3, Tauri 2) on 4 Dec 2026.

| Phase | Outcome | Main new crates / files | Size |
|---|---|---|---|
| P. Packaging (parallel, after Phase 0) | Installed builds work on a clean machine, signed and updatable | Bundle a relocatable CPython (python-build-standalone) with `apex_sdk`; ML stack as an on-demand pack via bundled `uv`; fix `python_runtime.rs`; signing and notarisation; `tauri-plugin-updater` that refuses to install while armed or with working orders; macOS/Windows/Linux CI; logs in the OS log folder | M |
| 3. Audit journal v2 and order core | One totally ordered, event-sourced journal; durable, recoverable orders | `apex-model` (fixed-point `Px`/`Qty`, client order ids, order states incl. `Unknown`), `apex-journal` (single writer thread with group commit: one awaited commit per live order instead of about four fsyncs, still fail-closed; device-key signed checkpoints; RFC 3161 external anchors; truncation and torn-write recovery; structured actor identity; fills with venue trade ids; `apex-audit verify` CLI), `apex-oms` (risk gate with reservations, independent position book, reconciler with break detection, restart recovery, kill switch levels: halt / cancel all / flatten) | L |
| 4. Headless engine | `apex-engined` daemon; desktop embeds the engine or connects to a remote one | `apex-engine`, `apex-engined`, `apex-vault`, `apex-research` (the 10k lines of ML), `apex-copilot`; `apex-tauri` shrinks to a shell; WebSocket+TLS transport with device pairing and roles; Prometheus exporter | L |
| 5. Market data v2 and hot path | Deterministic single-writer core thread, measured latency | `apex-refdata` (instrument master: equity, future, option, perp, spot; venue-independent keys such as `OPT:XNSE:NIFTY:2026-12-31:24000:CE`), `apex-md` (64-byte `MdEvent` with exchange and receive timestamps and sequence; bounded SPSC rings; L2 books with gap detection; conflated UI feed), `apex-bench` (criterion plus a replay latency test gating CI). Legacy `Tick` consumers keep working through a bridge until moved. Target tick-to-wire with a native strategy: p50 ≤ 20 µs, p99 ≤ 100 µs, excluding the durable commit and the venue round trip | XL |
| 6. Plugin SDK, host and catalog | Sandboxed public plugins | Three tiers on one contract: **WASM components on wasmtime** (default, the only tier anyone can install from the catalog), **child process** (Python and vendor SDKs, labelled elevated trust), **native compiled-in** (first-party only; where a colo/FIX gateway goes later). All plugin network I/O goes through the host, which is what makes per-host permissions enforceable on all three OSes and keeps secrets out of plugin memory (credential handles with inject/sign directives). Manifest with kinds, capabilities, permissions, limits; Ed25519 signing; a signed static catalog index; conformance suite that sets each plugin's maturity badge. Plugin kinds: market data, execution, reference data, alt data/news, storage sink, indicator, strategy, declarative UI contribution. Zerodha is ported first and shadow-run against the native version; Binance (spot and perps with real L2) and a US-equities adapter (Alpaca and/or IBKR) follow; the other adapters are rewritten on the SDK or dropped | XL |
| 7. Data platform | Tick and L2 capture, catalog, import, retention | `apex-data`: append-only segments for capture and exact replay, Parquet for research, DuckDB query service, CSV/Parquet import, corporate actions applied at read time. Delete `redis_state.rs`, `duckdb_analytics.rs` and `migrations/`; Timescale becomes a sink plugin | L |
| 8. Simulation and backtest v2 | Backtests share the live strategy, risk and order code | `apex-sim`: next-bar, tick and L2-queue fill models; latency and versioned fee models; shorts, futures, perps, multi-asset portfolios; parameter sweeps and real walk-forward; determinism proven by journal hash. Paper trading moves onto the same simulated venue. Python strategies get tick access | L-XL |
| 9. Ecosystem | Registry service, transparency-log signing, native colo gateway | later | L+ |

Why this plugin design and not the alternatives: pure out-of-process plugins cannot enforce per-host network permissions on any of the three OSes and need per-OS binaries; in-process dynamic libraries have no sandbox and Rust has no stable ABI; pure WASM cannot run the Python research stack today.

Spikes that retire the biggest risks before each phase commits (each 0.5 to 3 days): WASM boundary cost on real Kite frames; wasmtime inside a signed, notarised Tauri app; whether credential handles cover Kite login and Binance signing; group-commit fsync latency per OS (macOS especially); core-thread CPU on laptops; f64 to fixed-point rounding on recorded data; notarising bundled Python; compiling `state.rs` without Tauri.

## What happens on approval (first tranche)

1. Step 0: retarget, CI, merge #13, branch from `main`.
2. Save this design as `docs/superpowers/specs/2026-12-04-apex-studio-upgrade-design.md` and the audit as `docs/audits/2026-12-04/AUDIT.md`.
3. Phase 0 safety fixes, test-first, one PR.
4. Phase 1 UI foundation plus the UI contracts, as a short series of PRs; then Phase 2 area by area, starting with Trade.
5. Phases P and 3 onward each begin with their own design review.

## Verification

- Step 0: `gh pr checks 13` green before merge; `git log origin/main` shows the merge commit.
- Every phase: `cargo test --workspace --locked`, `cargo clippy`, `cd apex-python && pytest`, `cd apex-ui && bun run lint && bun run build && bun run test` (Playwright).
- Phase 0: a new test per row, including a restart test (halt survives), a lag test using a bus of capacity 4 (no forwarder dies, paper stop still fills), a concurrent-orders risk test, and an unknown-outcome test against the Zerodha wiremock. Then, in the real app on paper: place, cancel and kill-switch an order and read its audit timeline.
- Phases 1-2: the spec checklist per area: token check returns nothing for migrated folders; keyboard-only pass; axe has no serious violations; contrast in both themes; screenshots of the running Tauri app at 1280 and 375, light and dark, reviewed against `DESIGN.md`. The repo has no design references of its own yet, so captures of the rebuilt app become `apex-ui/docs/design-refs/`. Quote-storm check: 1,000 quotes/s leaves the UI responsive with only visible rows re-rendering.
- Not verifiable without you: live broker orders, the ChatGPT sign-in against the real service, and code signing (needs your Apple and Windows certificates).
