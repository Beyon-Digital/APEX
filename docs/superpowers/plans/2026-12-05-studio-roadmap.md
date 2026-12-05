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
| Phase 1: accessibility and design checks, browser tests in CI | draft, awaiting merge | #21 |
| Phase 1: more than one of a panel, new tile headers | in progress, on top of #21 | `feat/ui-panels` |
| Phase 1: routing, remaining primitives (DataGrid, Field, states) | not started | |
| Phase 1: backend contracts (adapter capabilities and registry, instrument search) | draft, awaiting merge | #22 |
| Phase 1: backend contracts (unified event stream, engine API) | not started | |
| Phase 2: Trade, Build, Run, Research, Monitor, Settings and onboarding, Copilot streaming | not started | |
| Phase P: bundled Python, resource layout, OS log folder | draft, awaiting merge | #19 |
| Phase P: ML pack, signing, notarisation, updater, macOS and Windows CI | not started; signing and updater need the owner | |
| Phase 3: `apex-model` and `apex-journal` crates | draft, awaiting merge | #20 |
| Phase 3: `apex-oms` (risk gate, position book, reconciliation, restart recovery) | in progress (separate worktree), on top of #20 | `feat/phase3-oms` |
| Phase 3: wiring into the app, JSONL ledger import, device key storage | not started | |
| Phase 4: headless engine | not started | |
| Phase 5: market data v2 and hot path | not started | |
| Phase 6: plugin SDK, host and catalog | not started | |
| Phase 7: data platform | not started | |
| Phase 8: simulation and backtest v2 | not started | |
| Phase 9: ecosystem services, colocated gateway | later, needs the owner | |

## Needs the owner

- Apple and Windows signing certificates, and an updater key pair.
- Trying the desktop app by hand, and anything involving live broker orders.
