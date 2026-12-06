# Changelog

All notable changes to this project will be documented in this file.

The format is based on "Keep a Changelog" and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.2] - 2026-12-07

The `v0.1.1` installers do not contain the Connections screen or data plugins.

### Added (data plugins)
- Signed data plugins can be installed from a `.apexplug` file on the Connections screen, under Live data. Before anything is installed the app shows the publisher, the fingerprint of its key, the hash of the file, every host, method and path, which credential may be sent to which host, and the limits; the key has to be trusted explicitly. There is no unsigned path. An update goes through the same screen, marks what it asks for beyond the last grant, and must be signed by the same key.
- Plugins can be enabled, disabled, reset after faults, given settings and credentials, and removed. Credential values are kept in the vault and released only to the hosts they were entered for. Trust, installs, grants, changes, faults and refused requests are recorded in the audit ledger.
- Each enabled plugin is a market data feed that serves a ticker only when you choose it for that ticker, from the watchlist's source badge, the choice of source for each symbol on Connections, or the plugin's details. It runs on a thread of its own. The chart of such a ticker draws the plugin's history. Removing the ticker from the watchlist returns it to automatic.
- A second example plugin reading Coinbase's public market data, and `docs/plugins-quickstart.md` with the commands to build, sign and install it.
- Design, what consumes plugin prices, and what is not covered: `docs/superpowers/specs/2026-12-06-phase6-app-wiring-design.md`.

### Security (data plugins)
- A plugin cannot place an order: it has no execution adapter, its id is not a registered broker, and the existing checks refuse it.
- For a ticker priced by a plugin, a live market order is refused because the plugin's price may not value it, and automations, strategies and the Copilot open no live position. Closing a live position stays possible. Paper trading and alerts do use the plugin's prices.
- A plugin's quotes are withdrawn when its ticker is unpinned or the plugin is disabled or removed, and are never written to tick or bar storage. The Copilot cannot switch a ticker to a plugin feed.

### Added (Connections)
- A Connections screen, with its own sidebar entry, for where live data comes from and where orders go. Live data lists every source with the quality the app reports, its state and error, and lets you set it up, turn it on or off, test it or remove it, and choose the source of one watched symbol or of several at once. Orders has the account for new orders, Zerodha's setup and daily login, and why every other broker cannot take orders.
- It opens from the command palette, the Paper or Live chip, the account name in the command bar, the first-run checklist's broker step, the order ticket's session warning, the watchlist's source menu, Health, and Settings.
- Data plugins are part of the sources on Live data. Each is marked as a plugin wherever it is offered, says only which tickers you chose it for, and is never offered as an account for orders. A ticker whose chosen plugin is disabled or stopped says so under its choice. Settings > Market data and the command palette link to them.
- Design and the backend gaps: `docs/superpowers/specs/2026-12-06-connections-screen-design.md`.

### Changed (Connections)
- Settings > Accounts now holds the vault and the AI provider keys; brokers, data sources and logins moved to Connections. Settings > Market data keeps the saved adapter setting, and says what it does: it turns a public feed on at the next start and sets no default source.
- Only Paper and Zerodha can be chosen as the account for new orders, and choosing Zerodha asks first. Nothing is armed or sent by it.
- Removing an adapter's saved credentials asks first.
- The two Zerodha logins are one.

## [0.1.1] - 2026-12-06

The `v0.1.0` installers published on GitHub on 5 December 2026 already contain everything below except the first two entries, which concern Windows.

### Removed (DuckDB)

- The DuckDB adapter in `apex-adapters`, which the app never used. The library it bundled did not compile with the current Microsoft compiler, so the Windows installer could not be built.

### Added (Windows build check)

- CI builds the app on Windows, so a change that breaks the Windows build is caught before a release.

### Added (first run)
- A first-run checklist above the workspace: create the vault, stay on paper or connect a broker, add symbols, open Trade. Each step shows what the app reports, or "Not known" with the reason. It appears when no vault exists yet, never covers anything, starts as one line in a short window, and can be folded, dismissed, and reopened from Settings, General, or the command palette. Nothing in it arms live trading or sends an order.

### Changed (Monitor)
- Activity, order timelines, the integrity check and Health use the shared components, with a loading skeleton, an empty state and an error with Try again for each, and a keyboard path through entries and orders.
- Health shows the risk engine's state and limits first, with the live order safeguards. It shows only what has been read: memory the app does not measure reads "Not reported", and running strategy sessions are counted from the sessions.
- "Reset halt" in Health now asks first, as the status strip does. Both questions say that automations paused by the kill switch resume, and whether live trading is still armed.
- An order whose outcome is unknown reads "Outcome unknown" instead of "Submitted", and is one timeline with the broker's order once found. Cancel and change failures show their reasons.
- The order audit drawer and the vault dialog hold focus and close on Escape.
- Design and the backend gaps: `docs/superpowers/specs/2026-12-06-phase2-monitor-design.md`.

### Fixed (Monitor)
- A failed halt reset in Health was silent.
- Escape in a version opened from the order audit drawer closed the drawer too; it now closes only the version.
- An integrity status that could not be read no longer shows empty head hashes, and a check that cannot run no longer leaves the previous result on screen.
### Added (backtests)
- Backtests run on the simulator (`apex-sim`). The result says it is a simulation and states what was assumed: how orders fill, fees, slippage, position size, short selling and annualisation. It lists warnings (refused orders, a signal on the last bar, a position still open, repaired bars, few returns) and a run fingerprint.
- Short selling in a backtest, when "Positions" is set to long, short or flat (`allow_short` for the Copilot, shown on its approval card). Paper and live sessions still trade long or flat only.
- The Copilot's backtest takes commission and slippage, and is given the assumptions and warnings with the figures.

### Changed (backtests)
- A signal fills at the open of the next bar, not at the close of the bar that gave it, so results differ from earlier ones. A signal on the last bar does nothing.
- A position still open at the end is valued at the last close instead of being sold, so it counts as no trade and pays no exit cost.
- An order the account cannot cover at the signal bar's close is refused and reported instead of dropped silently.
- The Sharpe ratio is made from daily returns (weekly for weekly bars) and annualised by the market's days: 250 for NSE and BSE symbols, 365 for crypto, 252 otherwise. Sharpe ratio and annualised return read "Not defined" rather than 0 when they are not.
- Equity points are stamped when a bar closes.
- Rows with the same time are reduced to one, an open or close outside the high and low widens them, and a price that is not positive refuses the run.
- Only the entered commission is charged. Taxes and exchange charges are not modelled, and the unverified Indian fee schedules in `apex-sim` are not used.
- The full list with reasons: `docs/superpowers/specs/2026-12-06-phase8-wiring-design.md`.

### Fixed (backtests)
- Look-ahead: orders traded at the very price the decision was made from.
- The Sharpe ratio was annualised with the square root of 252 whatever the timeframe of the bars.

### Security (Copilot and Python)
- The Copilot runs no Python that you or it can edit without your approval of exactly that code, in every mode: notebook cells, strategy backtests and sessions, custom estimator training, scoring a custom-estimator model, and switching on or restoring anything that would make an automation run such a model. Ask mode refuses. Before, Agent mode ran notebook cells, backtests and paper sessions without asking.
- The approval card shows the code in full. An approval is good once, expires after ten minutes and is bound to the code and the arguments: if either changes, nothing runs. Invisible characters are spelled out, and code that cannot be shown faithfully is not offered.
- A custom estimator or a strategy approved once is no longer trusted for later runs.
- Approved runs, and all model scoring, cannot import files from the app's work folder.
- The Copilot no longer writes a strategy or notebook through a symbolic link.
- A restore of a live automation asks for approval in Agent mode however the object kind is spaced.
- Design, every path to Python, and what this does not cover (external ACP agents, your own runs of files the Copilot changed): `docs/superpowers/specs/2026-12-05-copilot-python-approval-design.md`.

### Changed (Copilot approvals)
- Replaying a message after an approval no longer repeats the writes Agent mode had already made for it.

### Security (live automations)
- A live automation (any broker other than paper) is switched on only with a confirmation the app issues for exactly the rule shown: single use, valid for 60 seconds, and recorded in the order audit trail before the rule is on. Before, the only question was in the interface.
- Switching on is enforced in the rule engine, so creating a rule, restoring a version, the Copilot and any later caller are covered. Switching a rule off is never refused.

### Changed (live automations)
- A new live automation is saved switched off, and restoring a version never switches one on. Both say so.
- Allowing short selling on a live automation that is on switches it off. Forbidding it leaves it on, so that it can still cover its own short.
- The Copilot can no longer switch a live automation on, with or without approval; it asks you to do it in Running or Automations.
- At startup a live automation that is on stays on only if the audit ledger holds it as it stands; one edited outside APEX, or whose switching off did not reach the file, comes up switched off and says why. Automations already on at upgrade stay on.
- A live run whose rule is switched off or changed while it is being scored sends no order.
- Design and what this does not cover: `docs/superpowers/specs/2026-12-05-live-automation-confirm-design.md`.
### Added (strategies)
- One page per strategy shows how far it has got (draft, backtested, paper, live), from the saved versions, the activity log and the running sessions only, with the tabs Code, Backtests, Runs and Versions.
- Strategies can be renamed and deleted from the page. A rename keeps the version history, backtests and runs; a deleted strategy can be restored from its history. Both are recorded in the activity log.
- Any version, including one saved under an earlier name, can be viewed and brought back as a new version.
- Design and the backend gaps: `docs/superpowers/specs/2026-12-05-phase2-build-design.md`.

### Changed (strategies)
- The two backtests are one, on the strategy's Backtests tab, with every input and result of both; it can also run the saved file without saving your edits. The Backtest sidebar section is gone (`:BACKTEST` opens the tab, and the Backtest tile remains in tiled view).
- Deleting or renaming a strategy is refused while it has a running session, and creating, renaming or deleting through a symbolic link in the strategy folder is refused.
- The starter strategy is created only on a first run, so deleting every strategy leaves the folder empty.
- The sidebar entry and tile are called "Strategies", and the code editor follows the light or dark theme.
- The note on how a session trades moved to the Runs tab. The Build tile preset gives the strategy page more height.

### Fixed (strategies)
- Unsaved strategy edits were lost on changing area or layout mode, applying a layout preset or closing the tile.
- Text typed while a save was under way could be replaced by the text that was saved.
- A double click on "Run LIVE" in a strategy counted as its confirmation.

### Added (alerts)
- A history of fired alerts, with the time each was received. It is kept on this computer (the newest 500) from what fired while APEX was open, and clearing it asks first.
- A create form for every alert kind: price above or below, percent move over a chosen window, price at VWAP, session P&L and news keyword. It says what is missing and what will happen.

### Changed (alerts and order book)
- Automation run reports, which arrive as alerts, are notified as "Automation" and lead to Running. A notification for a fired alert opens its history.
- An order book that is not real depth says "Estimated depth, not a real order book" above the picture and on it, and says when even the prices may be placeholders.
- The order book keeps the last picture, marked out of date, when a read fails, and never shows one symbol's depth under another's name.

### Fixed (alerts)
- Symbol suggestions can be used inside dialogs and are announced as a list of options.

### Added (watchlist)
- More than one named watchlist: create, rename, switch and delete. A saved single watchlist becomes the list "Watchlist".
- Removing a symbol or a list can be undone, with the Undo button or Ctrl/Cmd+Z; a pinned data feed comes back too.
- Columns can be chosen: last, change, bid, ask, spread, volume, open, high, low, VWAP, update time and data source.

### Changed (watchlist)
- The watchlist is on the shared grid: arrows move between rows, Enter chooses, Delete removes. It shows quotes as loading until the first read, and says when quotes cannot be read.
- Symbols on any list stay subscribed, so switching lists stops no feed.

### Added (run area)
- A Running section lists every strategy session and automation in one grid: paper or live, broker, state, the position and P&L the account holds in its symbol, the last action, and its logs.
- Sessions can be stopped and automations switched on and off from the grid. Stopping a live session, or one holding a position, asks first and says what order it will send and when it will be refused.
- Switching on a live automation asks first, from the grid and from Automations, and is not offered for a broker that may not take live orders.
- Design and the backend gaps: `docs/superpowers/specs/2026-12-05-phase2-run-design.md`.

### Changed (run area)
- The running count in the status strip opens Running. In the focus view Running takes the whole canvas.

### Added (data platform, first increment, not yet used by the app)
- `apex-data` crate: market data events captured to append-only, checksummed segments and replayed exactly, including into `apex-sim`. After a crash the torn end of a segment is set aside and kept; damage anywhere else is reported and nothing is cut.
- A catalog of what is held for each source and instrument: time ranges, gaps (silence, missing bars, lost book updates, capture restarts) and quality counts. No trading calendar is applied.
- CSV import of bars, trades and quotes with a stated time zone (including daylight saving), column mapping and bar timing, and a report of every rejected row. Nothing is detected or assumed.
- Parquet export for research, and import of APEX's own Parquet files. Values are exact decimals.
- Splits, bonus issues and cash dividends are applied when data is read; stored data is never rewritten, and adjusted exports cannot be imported back.
- Retention by age or size for named sources only, with a dry run.
- `apex-data` command: `import`, `export`, `catalog`, `replay` and `retain`.
- Design: `docs/superpowers/specs/2026-12-05-phase7-data-design.md`.
- Deferred: a DuckDB query service, Parquet files with other layouts, and removing the old storage adapters and `migrations/`.
### Fixed (automated exits can only reduce)
- Automations, strategy sessions (exit signals and stop) and the Copilot closed with ordinary orders in the broker's default product, sized from the net figure. On Zerodha that could leave the real position open and open a new one in another product. Every such exit is now the reduce-only close of one position row, in that row's product and exchange, with arming, the quantity and daily caps, an automation's own daily cap, the live shorting switch, the risk checks and the audit trail as before. An exit of unknown outcome keeps its place in the daily budgets and is not sent again.
- A strategy session no longer sells its full quantity when less of it filled, when the position was already closed in Kite, or after an exit of unknown outcome.
- A partly filled strategy entry that is then cancelled is now exited by the session.

### Changed (automated exits can only reduce)
- An automation rule or strategy session closes only what its own orders filled. A position opened by hand, in another product, before this change, or by an order whose outcome was never known is left alone, and the rule or session says why. So is a row that holds less than rules and sessions have on record in it.
- Positions that rules opened before this version have no record: close them in Positions or in Kite.
- A paper rule's record ends when APEX restarts. A live record in any product but NRML ends with the trading day (IST).
- A working order on the closing side now blocks that much of an automated exit.
- The Copilot's `place_order` refuses a live order when the broker holds a position in the symbol on the other side, or its positions cannot be read. This includes resting limit and stop exits, which can be placed from the order ticket.
- Design: `docs/superpowers/specs/2026-12-05-automated-closes-design.md`.

### Added (automated exits can only reduce)
- Copilot tool `close_position`: closes all or part of one named position row with the reduce-only close, with the same approval rules as `place_order`.

### Fixed (closing positions safely)
- Zerodha positions held in different products (CNC, MIS, NRML) are no longer added into one position. Each is listed with its own product, exchange, quantity, average price and P&L; the merged row showed the first product's average price, and a long and a short that cancelled out showed nothing at all.
- A position is closed with the new `close_position` command, which can only reduce it: it reads the broker's orders and positions again as it sends, never sends more than is held less what working orders could already close, never turns a position round or opens one, and uses the position's own product and exchange. A live close keeps arming, a single-use confirmation bound to that exact close, the quantity and daily caps, the risk checks and the audit trail.
- The close dialog no longer asks for a product, and Positions shows the product of each row.
- Risk limits, automations and strategy sessions add up a symbol across its products, and see it under any of Zerodha's spellings (`RELIANCE`, `NSE:RELIANCE`, `RELIANCE.NS`). A long and a short that cancel out count towards the open positions limit.
- A Zerodha reply that does not list positions is reported as a failed read instead of a flat account.

### Changed (closing positions safely)
- A close is refused while working orders on the same position cover the quantity asked for, until they are cancelled or the close is made smaller.
- Cover and bracket order (CO, BO) positions have to be exited in Kite.
- Design: `docs/superpowers/specs/2026-12-05-safe-close-design.md`.
### Added (simulation and backtest v2, first increment, not yet used by the app)
- `apex-sim` crate: an event-driven simulator in which a strategy sees only what has been delivered to it, over the same order manager, risk gate, order state and position book as live trading (`apex-oms`), against a simulated venue. It reaches no broker or market.
- Fill models: next bar (an order decided on a close fills no earlier than the next open), trades and quotes, and a level 2 queue position model over `apex-md` books. Configurable data, order and report latency with seeded jitter.
- Shorts, futures and perpetuals with contract multipliers, margin, funding and forced liquidation; portfolios of several instruments in one currency, each marked at its own price.
- Versioned, dated fee schedules as data, with Indian NSE equity and F&O charges that are **marked unverified**: they were written from recollection and have not been checked against any source. A run that uses them warns.
- Returns annualised from the stated interval and trading calendar; parameter sweeps; walk-forward that fits on one window and tests on the next.
- The same inputs, seed and strategy give the same journal hash.
- The app's existing backtester is unchanged.
- Design: `docs/superpowers/specs/2026-12-05-phase8-simulation-design.md`.

### Added (plugin SDK, host and catalog, first increment, not yet used by the app)
- `apex-plugin-api` crate: the plugin manifest (`plugin.toml`) with kinds, capabilities, network and credential permissions and limits; a semantically versioned host API; user grants, so an update cannot widen its own access; and the WebAssembly Interface Types contract for a market data plugin.
- `apex-plugin-host` crate: a sandbox on wasmtime for plugin components, with no WASI. All network traffic goes through the host, which enforces the per-host, per-path permission list, follows no redirect, refuses addresses on the local network, and puts credentials into requests by handle (inject and sign directives) so a plugin never sees them. Memory, CPU, wall time, request rate and output are limited; a trapping or runaway plugin loses its instance and is disabled after repeated faults. A conformance suite gives each market data plugin a badge.
- `apex-plugin` crate and CLI (`keygen`, `pack`, `sign`, `verify`, `inspect`): Ed25519-signed plugin packages and a signed static catalog index with expiry, rollback protection and revocation.
- An example market data plugin for an invented demo exchange (`plugins/example-market-data`).
- Only market data plugins load, and the contract cannot express a request that writes: no plugin can place an order.
- `rust-toolchain.toml` names the `wasm32-unknown-unknown` target, which the plugin tests build for.
- Design, including the threat model and the measured cost of crossing the sandbox: `docs/superpowers/specs/2026-12-05-phase6-plugins-design.md`.

### Added (market data v2, first increment, not yet used by the app)
- `apex-refdata` crate: an instrument master with venue-independent keys (`OPT:XNSE:NIFTY:2026-12-31:24000:CE`) for equities, futures, options, perpetuals and spot pairs; tick size, lot size, multiplier and currency only where a source states them; mapping to and from today's string symbols and Zerodha trading symbols, and loading of Zerodha's instrument list.
- `apex-md` crate: a 64-byte market data event with exchange and receive times and sequence numbers; bounded single-producer single-consumer rings; L2 books that detect sequence gaps and resynchronise from a snapshot; a conflated feed for the interface; a single-writer core loop whose results depend only on the order of events; and a bridge to and from today's `Tick`.
- `apex-bench` crate: criterion benchmarks and a replay measurement of event-to-handler and book update latency (`cargo run --release -p apex-bench --bin replay-latency`).
- Design: `docs/superpowers/specs/2026-12-05-phase5-market-data-design.md`.
### Added (journal and order manager in shadow mode)
- The app now writes every order intent, venue answer, status update, fill, risk halt and reset, live arm and disarm and kill switch use to the new audit journal in `journal/` under its data folder, next to the existing audit ledger. The existing order path, risk engine and ledger stay in charge: no order is refused, delayed or changed by this.
- The journal's device key is created once in `keys/journal-device.key` (mode 0600). The vault is not used because it is locked when the app starts. If the journal cannot be opened or does not verify, the app starts and trades as before and says so in the log and the activity record.
- A shadow order manager builds its own paper and Zerodha positions from those events and reports where they differ from the app's positions in the log and the activity record. It changes nothing and reaches no broker.
- Recording never waits on the order path: events go through a bounded queue, and what does not fit is recorded as a gap.
- `get_journal_status`: whether the journal is open and verified, its last record and last signed checkpoint, lost events and the current differences.
- `apex-oms` can list positions, find an order by the venue's id and compare with a broker snapshot without recording.
- Design: `docs/superpowers/specs/2026-12-05-phase3-wiring-design.md`.
### Added (trade: orders)
- The blotter is a shared market-data grid: sortable, drawing only the rows in view, worked from the keyboard, with loading, empty and error states.
- Filters by symbol, status, side, broker and date. Every time names its zone.
- Orders update as the app's order events arrive.
- A working order's quantity or limit price can be changed; a live change needs live trading armed and is reviewed first.
- "Cancel all" cancels the working orders shown, one at a time, after listing them, and reports each that could not be cancelled. It does not halt trading.

### Added (trade: positions)
- Positions are on the same grid, with the last price (marked when old), value in the instrument's currency, side in words and the broker.
- A position can be closed with a market order that is previewed and confirmed first. A live close needs the broker's extra fields chosen by hand, live trading armed and a confirmation that still holds; a change in the position voids the preview.

### Changed (trade: order ticket)
- The ticket takes its order types, time in force and extra fields from what each adapter declares, instead of a list of broker ids, and sends nothing for an adapter that is unknown or not allowed live orders, saying why.
- Every order, paper or live, is previewed and confirmed before it is sent. A live preview shows how long its confirmation lasts and is void once it expires or live trading is disarmed.
- A live ticket and its confirmation carry a danger frame, the word "Live" and the broker's name.
- Confirmation dialogs return focus where it came from, and ignore the second click of a double click.

### Changed (trade: layout)
- In windows narrower than 1280px the order ticket and positions beside the chart are wider.

### Fixed (trade: positions)
- A held symbol that is not on the watchlist is subscribed, so it has a price.
- A failed read of positions is reported with a way to try again instead of leaving the panel empty.
- Order events from different brokers with the same order id no longer overwrite each other.

### Added (packaging)
- Release installers ship their own CPython 3.12 for running strategies and backtests, fetched at a pinned python-build-standalone release and checked against pinned SHA-256 sums by `scripts/fetch-python.sh`. ML training and scoring still need an interpreter with the `apex-python` dependencies, named in `APEX_ML_PYTHON_PATH`.

### Changed (packaging)
- A release build, including one made on a developer's machine, keeps its settings, data, models and strategies in the operating system's app folders, no longer in the source checkout it was built from. To keep earlier state, quit the app and copy `config/apex.toml`, `data/`, `models/`, `strategies/`, `notebooks/`, `estimators/` and `algorithms/` across; `data/` holds the credential vault, the audit ledger and the risk halt state.
- The optional JSON trace (`APEX_JSON_TRACE=1`) is written to the operating system's log folder instead of `logs/` under the current directory.
- The `.deb` package no longer depends on the system `python3`.

### Fixed (packaging)
- Installed builds could not start on a machine without the source checkout: the Python sources were bundled where the app never looked. A missing interpreter is now reported when Python is used, and does not stop the app from opening.
- The Rust tests no longer use Unix-only APIs outside Unix-only code, which stopped them compiling on Windows.
### Added (order manager, not yet used by the app)
- `apex-oms` crate: an order manager whose state is rebuilt only from the audit journal. An order is on stable storage before it is sent, and is not sent if that fails. Only paper trading and Zerodha may be sent orders.
- A risk gate that counts the position, every order that may be working and the new order, refuses an order with no known price, and keeps room reserved for orders whose outcome is unknown. Its daily loss halt survives a restart and ends with the trading day.
- An independent position, cash and realized P&L book built from fills identified by venue trade ids, so a repeated fill counts once and cost basis survives a restart.
- Reconciliation against a broker snapshot that reports differences and overwrites nothing; restart recovery that lists orders to look up by client order id and resends nothing; and a kill switch with three levels (halt, cancel all, flatten) issued as commands for the host to carry out.
- Design: `docs/superpowers/specs/2026-12-05-phase3-oms-design.md`.

### Added (audit journal v2 and order core, not yet used by the app)
- `apex-model` crate: exact fixed-point price, quantity and amount types (12 decimal places, checked arithmetic, no floating point), client order ids that fit the strictest venue tag, and an order state machine with an `Unknown` state for submissions whose outcome is not known.
- `apex-journal` crate: one totally ordered, hash-chained audit journal. A single writer thread lets waiting events share one fsync; checkpoints are signed with a device key; an interrupted write is repaired on open with the removed bytes kept; edits, deletions, reordering and truncation below a checkpoint are refused.
- `apex-audit verify` command to check a journal, optionally against a pinned public key and checkpoints kept elsewhere.
- Design for Phase 3, including the threat model and the migration from the current ledger: `docs/superpowers/specs/2026-12-05-phase3-journal-oms-design.md`.
### Added (adapter registry and instruments)
- `list_adapter_capabilities`: for each adapter, its maturity, asset classes, feed, order types, time-in-force, extra order fields, shorting, depth, and whether live orders are allowed (with the reason when not).
- `search_instruments`: instruments from the connected Zerodha catalogue and Yahoo Finance, with tick size, lot size and price precision only where the source states them.

### Changed (adapter registry and instruments)
- One in-process adapter registry replaces the separate lists of broker ids and the per-broker match in the desktop app.
- Live orders are refused for any adapter id that is not registered, not only for the known experimental ones. Only paper and Zerodha take orders.
- An order command naming Polymarket now gives the reason it takes no orders instead of "Unknown broker".

### Fixed (adapter registry and instruments)
- The Binance feed no longer claims stock tickers that end in a coin code, such as ABNB and GBTC.
- A tick or lot size missing from the Kite instruments list is no longer replaced with 0.05 or 1.
### Added (more than one of a panel)
- The tiled workspace can hold more than one chart or order book, from the "Panel" menu or the command palette. Each tile can be kept on a symbol or follow the selected one.

### Changed (tile headers)
- Tile headers use sentence case and drawn icons, and the "Panel" menu works from the keyboard.

### Added (accessibility and design checks)
- Automated accessibility checks (axe, WCAG 2.1 A and AA) over every section, settings and the main overlays, in light and dark.
- `bun run check:design` stops off-spec styling from growing, and CI now runs the browser tests.

### Fixed (accessibility)
- Selected chips and tinted buttons are readable: accent text no longer sits on a tinted accent fill.
- Dropdowns, text areas and symbol fields have accessible names and roles, and the scrolling lists in Health, Stored data and Alerts can be reached from the keyboard.

### Added (window and settings)
- The desktop window reopens at the size and position it was left in, including maximized and full screen.

### Changed (window and settings)
- The window can be made as small as 1024×700 (previously 1440×900) and first opens at 1280×800.
- Settings is a page that takes the place of the workspace, with the sidebar still usable. Unsaved edits are kept while you look elsewhere, and "Discard changes" puts the saved values back.
- In windows narrower than 1600 pixels, the default Trade layout gives the watchlist a third column.

### Fixed (window and settings)
- At small sizes the chart timeframes, watchlist header, scanner criteria and notebook toolbar are no longer cut off, and the order button and the answer to the last order attempt stay in view.

### Added (algo trading, copilot, ChatGPT sign-in, UX)
- **Sign in with ChatGPT**: the Copilot can run on a ChatGPT Plus/Pro/Go plan allowance using OpenAI's documented open-source flow (OAuth + PKCE with dynamic client registration, loopback callback, verified ID token, rotating refresh tokens kept encrypted in the vault). Plan-backed requests use the Responses endpoint with the documented constraints and map OpenAI's usage-limit errors to plain messages.
- **Strategies can trade live**: sessions take a broker, size and duration; live runs need the config opt-in, a connected account and armed live trading, and every order passes the live guard. Indicators are warmed up on history, logs stream as they happen, and session state (position, bars, orders, errors) is visible. Positions are tracked per broker.
- **Safer automations**: fresh daily data with a staleness check, long/flat position awareness (no pyramiding, no shorting), quote subscription for paper orders, connected-broker precheck, startup grace, and the kill switch pauses them.
- **Copilot**: new tools (status, brokers, balances, holdings, symbol search, watchlist, strategy sessions start/stop, modify order, kill switch), a richer system prompt, approval cards that show side/quantity/price/broker, single-use per-turn approvals, and no silent file overwrite.
- **Per-ticker data feed**: a SRC badge in the Watchlist shows which feed serves each ticker and lets you pin another; unavailable feeds say why.
- **Settings** is now five short tabs (Accounts, Market data, AI Copilot, Trading, General) with collapsible adapter rows; dead controls removed. Ticker fields in the order ticket, alerts, backtests and automations suggest symbols as you type.

### Added
- **Encrypted credential vault**: broker and AI API keys are entered in the app (Settings > Adapters & API keys) and stored in `vault.db`, encrypted with a passphrase-derived key (Argon2id + XChaCha20-Poly1305). Adapters are built from the vault and hot-added, replaced or removed at runtime with no restart; locking the vault drops every in-memory credential. A one-time "Import .env" command migrates old env files. Env-var credentials are no longer read.
- **Live Zerodha Kite**: form-encoded orders with correct SL/SL-M mapping, product/exchange/variety, order history and status mapping, positions, holdings, margins and P&L; instruments master; KiteTicker WebSocket (binary packets, order postbacks) with batched REST fallback; token-based historical candles; rate limiting, retries and `TokenException` handling; daily login flow with token persisted until 06:00 IST.
- **Live-trading safeguards**: explicit arm toggle (disarms on restart), single-use order confirmation bound to the exact order, per-day order and per-order quantity caps (`[live]` config), kill switch (Ctrl+Shift+K) that halts trading and cancels working live orders. Automations and the AI copilot go through the same guard.
- **Live order sync**: broker-pushed and polled order updates drive fills, positions and live realized P&L into the risk engine; live market orders are valued from the quote cache and rejected without a quote.
- **Terminal UI**: amber-on-black terminal theme (new default, dense), tiled draggable multi-panel workspace with Trading/Research/Monitor presets, symbol search with autocomplete (broker instruments + Yahoo), command-bar `ADD`/`RM`, history, suggestions and Ctrl+K.

### Changed
- Watchlist symbols added after launch are now subscribed (and removed ones released); index, FX and futures-style symbols (`^GSPC`, `EURUSD=X`, `GC=F`) pass validation.
- When several feeds stream the same symbol, the higher-priority (broker) feed wins over delayed Yahoo data.

- **AI Copilot**: OpenRouter-backed assistant panel with live terminal context (positions, watchlist quotes, session P&L injected into the system prompt). `copilot_chat` IPC command, `OPEN_ROUTER` / `OPENROUTER_API_KEY` env var, `[copilot]` config section, default model `openrouter/free`
- **News Panel**: Center-tab news feed backed by the previously dormant NewsEngine — RSS polling wired into `AppState`, `news-item` Tauri event stream, `get_news` / `search_news` / `list_news_feeds` commands, symbol filter + keyword search UI
- **Order Blotter**: `get_orders` command merging persisted order history with in-memory open orders; blotter tab with cancel support for working orders
- **Order Book Panel**: `get_order_book` command — real Binance L2 depth for crypto pairs, deterministic synthetic book estimated from cached quotes for equities; OrderBookHeatmap wired live
- **Correlation Graph Panel**: `compute_correlations` command — daily-return Pearson correlations across the watchlist upserted into the GraphEngine; VectorGraph force layout rendered live with coefficient edge labels; `get_graph` snapshot command
- **Market Scanner Panel**: `run_scan` command over watchlist or ad-hoc universes — price/volume/%change/RSI/SMA criteria builder UI with results table and chart navigation
- **Alert Engine Live Evaluation**: `AlertEngine::start` subscribes to the quote wildcard topic and evaluates rules continuously; PositionUpdate-driven `evaluate_pnl` task for DailyPnl rules; `alert-fired` events surface in the news panel
- **Message Bus Wildcard Fan-out**: Parameterized topics (`Quote("AAPL")`) now also deliver to `Topic::*("*")` wildcard subscribers — fixes real-time quote/order/signal push events never reaching the frontend
- **Config Sections**: `[news]` (feeds, poll interval) and `[copilot]` (model, base URL, max tokens) in `config/apex.toml`
- **Market Overview Tab**: Index cards (S&P, NASDAQ, DOW, NIFTY, BTC, ETH, gold, WTI, EURUSD, USDINR), watchlist breadth meter, top gainers/losers, and latest headlines — a Bloomberg MOST-page equivalent
- **Ticker Tape**: Scrolling marquee of major index quotes under the command bar (pauses on hover)
- **Keyboard HUD**: `?` key overlay listing shortcuts and command-bar syntax
- **Watchlist Upgrades**: Price flash on tick changes (green/red), sortable Symbol/Last/Chg% columns
- **Status Bar**: Feed liveness indicator (LIVE/STALE by last quote arrival) and subscribed-symbol count
- **Chart Timeframes**: 5m/15m/1H/1D selector on the candle chart with live ticks bucketed into the active timeframe
- **Quant Analytics Tab**: OpenBB-style analytics — `compute_indicator` (10 indicators, chart overlays + synced oscillator pane), `get_quant_stats` (returns/skew/kurtosis/Jarque-Bera/Sharpe/Sortino/Omega/max-DD/ACF + rolling vol & Sharpe), `get_regression` (date-aligned cross-market OLS with scatter/fit/residuals); `apex-core::application::quant` pure-Rust stats module
- **Light/Dark Theme + Compact Density**: `[appearance]` config section, full light palette + compact spacing/density overrides in `tokens.css`, live-applied via `html[data-theme]`/`data-density]`, persisted through settings
- **Backtest Tab**: dedicated UX — strategy file picker, params (symbol/timeframe/date range/quantity/capital), equity-curve + drawdown charts, metrics grid, full trade log; `:BACKTEST` command
- **Agentic Copilot**: tool-call loop (≤10 rounds) over live terminal state — quotes, OHLCV, quant stats, regression, scans, news, strategy read/write, backtests, CSV export, ML model list/train — so the model can build→test→optimise iteratively; tool trace rendered inline in the chat
- **LLM Provider Registry**: `[[llm.providers]]` config + Settings CRUD — OpenAI-compatible endpoints with `api_kind` chat (`/chat/completions`), responses (`/responses`), or acp; keys referenced by env-var name only; active-provider picker with key-configured badges
- **ACP Connector**: newline JSON-RPC stdio bridge to external agents/IDEs (initialize → session/new → session/prompt, streamed `agent_message_chunk` collection); `[acp]` command config, `api_kind: acp` routes copilot to it
- **Zerodha Kite Login**: `zerodha_login` command exchanges the Kite `request_token` for a daily `access_token` (sha256 `api_key+request_token+api_secret` checksum) and installs it on both Zerodha adapters; Settings broker card gets a Kite login row

### Fixed
- The command palette no longer comes back holding the last search for an instant. Typing in that instant was lost, and Enter then ran the first entry in the list instead of the one searched for.
- In windows narrower than 1200 px the default Trade layout gives the watchlist a fourth grid column, so that its columns fit where text is drawn wider, as on Linux.
- **Blank Candle Chart**: `CandleChart` never fetched OHLCV data and `get_historical_data` only read sqlite — the backend now falls back to the market data adapter on a storage miss and persists fetched bars
- **Silent Mock Mode in Desktop App**: `tauri.conf.json` lacked `withGlobalTauri`, so `window.__TAURI__` was never injected and the desktop build silently ran browser-mode mock data (every symbol showed 150.20). CSP `connect-src` now also allows `ipc:` / `ipc.localhost` for Tauri IPC
- **Settings save panic**: `ensure_table` used immutable `doc[section]` indexing which panics on missing sections — probes with `doc.get()` first so `[appearance]`/`[llm]`/`[acp]` are created on first save
- `PolymarketAdapter::fetch_markets` and `PolymarketMarket` made public (test compile error on `main`)
- Live-network crypto adapter integration tests marked `#[ignore]` — they hit real exchange APIs and broke offline `cargo test`
- **VADER-Style NLP Sentiment Pipeline**: Financial-domain lexicon-based sentiment analysis with 80+ terms, negation handling, degree modifiers, capitalisation boost, and VADER-normalised compound scoring (−1.0 to +1.0)
- **IPC Input Validation**: Comprehensive security validation for all 20 Tauri IPC commands — symbol format, quantity bounds, price validation, broker ID whitelist, algorithm whitelist, path traversal prevention, JSON payload size limits
- **Structured JSON Trace Exporter**: Optional NDJSON trace output (`APEX_JSON_TRACE=1`) with dual-layer tracing (console + file), suitable for Jaeger/Grafana/Datadog ingestion
- **Application Icon**: Source SVG with lightning bolt + candlestick chart aesthetic, plus `scripts/generate_icons.sh` for automated multi-size PNG/ICO/ICNS generation
- **CommandBar Execution Wiring**: Full command execution — order placement (BUY/SELL), symbol navigation, panel switching (:ML, :HEALTH, :STRATEGY, :CHART) — with success/error feedback display
- **Tauri Event Bridge Hooks**: `useQuoteStream`, `useOrderStream`, `usePositionStream`, `useHealthStream` real-time event hooks with automatic Tauri/browser fallback
- **Hot Path Profiling**: `#[tracing::instrument]` spans on `MarketDataAggregator::start`, `OrderTradeManager::submit_order/cancel_order/handle_fill/reconcile_positions`, `RiskEngine::check` with selective field recording
- **Database Migrations**: 3 SQL migration files — `001_core_tables.sql` (orders, trades, ohlcv), `002_application_tables.sql` (alert_rules, strategy_runs, ml_models), `003_timescaledb_extensions.sql` (hypertable, compression, retention)
- **Production Bundle Config**: Tauri bundle updated with Python sidecar resources, migration files, and Python3 system dependency for Linux
- **Playwright E2E Tests**: 9 new command bar tests (65 total, all passing)
- **ML Workbench UI**: Full training dashboard with algorithm selection (Random Forest, Gradient Boosting, Logistic Regression, XGBoost), feature selection chips, CV split configuration, lag period settings, and model registry with metrics display
- **ML Zustand Store**: Centralized state management for ML models, training status, and error handling
- **Health Monitor UI**: System health dashboard with adapter status indicators, uptime/memory/subscription metrics, and real-time health polling (5s intervals)
- **Health Zustand Store**: Centralized state management for system health data
- **Walk-Forward Backtest Engine**: Rolling train/test window validation with configurable n_windows and train_pct, overfitting ratio calculation, and aggregate test metrics
- **WalkForwardConfig/WalkForwardResult**: Full configuration and result types for walk-forward analysis
- **BacktestMetrics Default**: Default implementation for zero-initialized backtest metrics
- **Tauri IPC Commands**: `list_ml_models`, `train_ml_model`, `delete_ml_model`, `get_system_health` (4 new commands, 20 total)
- **ML DTOs**: MLModelDto, MLTrainingRequestDto, MLTrainingResultDto for frontend–backend data transfer
- **Health DTOs**: AdapterHealthDto, SystemHealthDto for health monitoring data transfer
- **ModelRegistry State**: In-memory ML model registry managed by Tauri for IPC access
- **Workspace Tabs**: Added ML Workbench and Health Monitor as new center-column tabs alongside Chart and Strategy IDE
- **Playwright Tests**: 29 new E2E tests — 13 ML Workbench + 7 Health Monitor + 9 CommandBar (65 total)
- **Rust Tests**: 30 new tests — 9 sentiment + 11 validation + 6 walk-forward + 1 tracing + 3 DTO (184 total, all passing)
- **Tauri IPC Commands**: `get_ohlcv`, `get_account_balance`, `modify_order`, `get_alert_rules`, `get_historical_data`, `get_watchlist_symbols` (6 prior new commands)
- **Real-time Event Push**: Message bus → Tauri emitter for 7 event types (quotes, orders, positions, news, alerts, strategy signals, adapter health)
- **Paper Trading Registration**: Paper trading adapter auto-registered as default execution adapter on startup
- **Data Command Module**: New `apex-tauri/src/commands/data.rs` for historical data and watchlist queries
- **Strategy IDE Tab**: Added Chart/Strategy IDE tab switching to workspace layout
- **UI Test IDs**: Added `data-testid` attributes to OrderEntry, PositionsPanel, and StrategyIDE components for Playwright testing
- **StrategyIDE Enhancements**: File creation dialog with name input, save button with confirmation, pipeline status indicator
- **Angel One Adapters**: Full `ExecutionPort` + `MarketDataPort` implementations against SmartAPI (`apiconnect.angelone.in`) with JWT auth, symbol/order mappings, 3s polling subscription
- **Groww Adapters**: Full `ExecutionPort` + `MarketDataPort` implementations against Groww REST API with order lifecycle, position/balance queries, polling subscription
- **Robinhood Adapters**: Full `ExecutionPort` + `MarketDataPort` implementations against Robinhood API with OAuth bearer auth, order lifecycle (cancel-replace pattern for modifications), polling subscription
- **Backtest Engine**: Event-driven bar replay across multiple symbols with merged timeline, configurable slippage/commission (bps), full metrics suite (Sharpe ratio, max drawdown, profit factor, win rate, equity curve, consecutive win/loss tracking)
- **Technical Indicator Library**: Pure Rust implementations of SMA, EMA, RSI, MACD, Bollinger Bands, ATR, VWAP, Stochastic Oscillator, Standard Deviation, Rate of Change — all with comprehensive unit tests
- **Market Scanner**: Real-time symbol screening engine with price/volume/indicator-based criteria (RSI, SMA crossover), AND logic across filters
- **Historical Data Downloader**: Bulk OHLCV data download from Yahoo Finance with CSV storage and reload capability, rate limiting, progress tracking
- **Crash Recovery**: `reconcile_on_startup()` called during Tauri app bootstrap
- **Position Reconciliation Loop**: 30s periodic position reconciliation across all registered brokers

### Changed
- **Workspace Layout**: Center column now supports tab switching between Chart+OrderEntry and StrategyIDE views
- **Playwright Tests**: Rewrote order-placement, ml-pipeline, and account-switching test suites to match actual UI (36 tests total, all passing)
- **Playwright Config**: Set `reuseExistingServer: true` for faster local test runs

### Fixed
- **apex-core Cargo.toml**: Added missing `reqwest` workspace dependency
- **apex-adapters/redis_state.rs**: Fixed `flush_all()` never-type fallback error with explicit `query_async::<()>()` type annotation
- **apex-adapters/timescale.rs**: Fixed `query_orders()` future Send safety by adding `Send` bound to `ToSql` trait objects
- **apex-tauri/commands/data.rs**: Added missing `Symbol` import
- **apex-tauri/commands/orders.rs**: Fixed unused variable warnings with underscore prefixes

## [0.1.0] - 2026-03-17

### Added
- Initial release.
