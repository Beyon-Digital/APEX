# Studio upgrade: progress ledger

Plan: `docs/superpowers/specs/2026-12-04-apex-studio-upgrade-design.md`. On 5 Dec 2026 the owner asked for every phase to be completed autonomously, in parallel where possible. Later phases therefore get a written design note and proceed without a separate review.

Rules that hold throughout:
- Work lands through pull requests into `main`. Nothing is merged without the owner's go-ahead; branches stack until then.
- Only Zerodha and paper trading may place orders.
- Signing certificates, updater keys and live broker accounts come from the owner.

## Status

| Piece | State | Branch / pull request |
|---|---|---|
| Phase 0: safety fixes | merged | #14 |
| Phase 1: tokens, sidebar, status strip, layouts, palette, settings page, window | merged | #15 to #18 |
| Phase 1: accessibility and design checks, browser tests in CI | draft, CI green | #21 |
| Phase 1: more than one of a panel, new tile headers | draft, CI green | #23 (on #21) |
| Phase 1: adapter capabilities, registry, instrument search | draft, CI green | #22 |
| Phase 1: routing, remaining primitives, unified event stream, engine API | not started | |
| Phase 2: Trade blotter, positions, order ticket | draft | #27 |
| Safe position closing, by hand and from automations, strategies and the Copilot | drafts | #29, #32 |
| Phase 2: Run area, watchlist, alerts | draft | #33 |
| Backend confirmation before a live automation switches on | draft; rules already on at upgrade stay on | #34 |
| Phase 2: Build area, one page per strategy | in progress | `feat/phase2-build` |
| Phase 2: ML job API, Research, Monitor, onboarding, Copilot streaming | not started | |
| Phase P: bundled Python, resource layout, OS log folder | draft, CI green | #19 |
| Phase P: ML pack, signing, notarisation, updater, macOS and Windows CI | not started; signing and updater need the owner | |
| Phase 3: `apex-model`, `apex-journal`, `apex-oms` | drafts, CI green | #20, #24 |
| Phase 3: journal and order manager in the app, shadow mode | draft | #26 |
| Phase 3: order manager made authoritative, ledger import | not started; needs a shadow period on real use first | |
| Phase 4: headless engine | not started | |
| Phase 5: instrument master, market data core, benchmarks | draft; default idle strategy misses the latency target | #25 |
| Phase 5: adapters moved onto the new core | not started | |
| Phase 6: plugin SDK, sandboxed host, signing and catalog | draft | #28 |
| Phase 6: streams, login sessions, app wiring and install screens, Zerodha port | not started | |
| Phase 7: capture, replay, catalog, import, retention | draft | #31 |
| Phase 7: live capture wiring, DuckDB, removing old storage | not started | |
| Phase 8: simulator core | draft; Indian fee figures unverified | #30 |
| Phase 8: wiring into the app and Python, replacing the old backtester | not started | |
| Phase 9: ecosystem services, colocated gateway | later, needs the owner | |

`integration/studio` combines #19 to #34. Its code is that of #34's branch, which passed format, lint, 1,618 Rust tests (6 ignored), the build, lint, bundle and design checks, and all 714 browser tests against the in-browser mock.

#25 to #34, apart from the green ones above, target `integration/base-N` snapshots so that each diff shows only its own work; CI does not run on them until they are pointed at `main`.

Suggested merge order: #19, #20, #22, #21, #23, #24, then #25, #26, #27, #28, #29, #30, #31, #32, #33, #34, pointing each at `main` first and resolving the changelog.

## Needs the owner

- Apple and Windows signing certificates, and an updater key pair.
- Deciding whether Python that the Copilot writes and runs in Agent mode needs a sandbox or an approval: today it can write the app's data folder.
- Trying the desktop app by hand, and anything involving live broker orders.
