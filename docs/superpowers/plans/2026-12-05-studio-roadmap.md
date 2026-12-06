# Studio upgrade: progress ledger

Plan: `docs/superpowers/specs/2026-12-04-apex-studio-upgrade-design.md`. On 5 Dec 2026 the owner asked for every phase to be completed autonomously, in parallel where possible. Later phases therefore get a written design note and proceed without a separate review.

Rules that hold throughout:
- Work lands through pull requests into `main`. Nothing is merged without the owner's go-ahead.
- On 5 Dec 2026 the owner approved merging the pull requests then open (#19 to #35) and the Agent mode Python approval once done. That approval does not cover later pull requests.
- Only Zerodha and paper trading may place orders.
- Signing certificates, updater keys and live broker accounts come from the owner.

## Status

| Piece | State | Pull request |
|---|---|---|
| Phase 0: safety fixes | merged | #14 |
| Phase 1: tokens, sidebar, status strip, layouts, palette, settings page, window | merged | #15 to #18 |
| Phase 1: accessibility and design checks, browser tests in CI, more than one of a panel | merged | #21, #23 |
| Phase 1: adapter capabilities, registry, instrument search | merged | #22 |
| Phase 1: routing, remaining primitives, unified event stream, engine API | not started | |
| Phase 2: Trade blotter, positions, order ticket | merged | #27 |
| Phase 2: Run area, watchlist, alerts | merged | #33 |
| Phase 2: Build area, one page per strategy | merged | #35 |
| Phase 2: Monitor area and first-run checklist | merged; interface only | #38 |
| Phase 2: ML job API, Research, Copilot streaming, the rest of Settings | not started | |
| Safe position closing, by hand and from automations, strategies and the Copilot | merged | #29, #32 |
| Backend confirmation before a live automation switches on | merged; rules already on at upgrade stay on | #34 |
| Copilot asks before running Python | merged; an external ACP agent is not gated | #36 |
| Phase P: bundled Python, resource layout, OS log folder | merged | #19 |
| Phase P: ML pack, signing, notarisation, updater, macOS and Windows CI | not started; signing and updater need the owner | |
| Phase 3: `apex-model`, `apex-journal`, `apex-oms` | merged | #20, #24 |
| Phase 3: journal and order manager in the app, shadow mode | merged | #26 |
| Phase 3: order manager made authoritative, ledger import | not started; needs a shadow period on real use first | |
| Phase 4: headless engine | not started | |
| Phase 5: instrument master, market data core, benchmarks | merged; default idle strategy misses the latency target | #25 |
| Phase 5: adapters moved onto the new core | not started | |
| Phase 6: plugin SDK, sandboxed host, signing and catalog | merged | #28 |
| Phase 6: app wiring and install screens; data plugins as live sources the user chooses per ticker; a public-data example | built on `feat/plugins-in-connections`; not yet tried in the desktop app by hand | |
| Connections screen: live data sources and order accounts, with data plugins among the sources | built on `feat/plugins-in-connections`; tested in the browser build only | |
| Phase 6: streams, login sessions, catalog downloads and revocation, instrument search from plugins, Zerodha port | not started | |
| Phase 7: capture, replay, catalog, import, retention | merged | #31 |
| Phase 7: live capture wiring, DuckDB query service, removing old storage | not started; the unused DuckDB adapter is removed | |
| Phase 8: simulator core | merged; Indian fee figures unverified | #30 |
| Phase 8: app backtests on the simulator, replacing the old backtester (Python `on_bar`; long, flat and, by choice, short) | merged; numbers differ from the old ones | #37 |
| Phase 8: paper trading on the simulated venue, Python tick access, sweeps and walk-forward in the app, choosing fee schedules | not started | |
| Phase 9: ecosystem services, colocated gateway | later, needs the owner | |

## Known gaps worth fixing next

- An external agent configured under `[acp]` runs with the user's rights in every Copilot mode, Ask included.
- The user's own Run, Backtest, notebook and Train execute files the Copilot changed, with nothing in those actions saying so.
- Approved Python has full file access: approval is not a sandbox.
- Live order approvals in the Copilot have no backend expiry.
- `modify_order` can still enlarge a resting exit; there is no cancel-all command.
- In Agent mode, restoring a model version is not treated as live even if a switched-on live rule names it.

## Needs the owner

- Apple and Windows signing certificates, and an updater key pair.
- Trying the desktop app by hand, and anything involving live broker orders. Every browser test runs against a simulated backend.
- Checking the Indian fee figures in `apex-sim/fees/india.json` against the exchanges' published rates.
