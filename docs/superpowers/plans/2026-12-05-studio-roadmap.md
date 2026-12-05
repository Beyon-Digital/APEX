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
| Phase 1: more than one of a panel, new tile headers | draft | #23 (on #21) |
| Phase 1: adapter capabilities, registry, instrument search | draft, CI green | #22 |
| Phase 1: routing, remaining primitives, unified event stream, engine API | not started | |
| Phase 2: Trade (grid, blotter, positions, order ticket) | draft | #27 |
| Backend for safe position closing (product and exchange on positions, reduce-only close) | in progress, safety gap found in #27 | `fix/safe-position-close` |
| Phase 2: rest of Trade, Build, Run, Research, Monitor, onboarding, Copilot streaming | not started | |
| Phase P: bundled Python, resource layout, OS log folder | draft, CI green | #19 |
| Phase P: ML pack, signing, notarisation, updater, macOS and Windows CI | not started; signing and updater need the owner | |
| Phase 3: `apex-model` and `apex-journal` | draft, CI green | #20 |
| Phase 3: `apex-oms` | draft | #24 (on #20) |
| Phase 3: journal and order manager wired in, shadow mode | draft | #26 |
| Phase 3: order manager made authoritative, ledger import | not started; needs a shadow period on real use first | |
| Phase 4: headless engine | not started | |
| Phase 5: instrument master, market data core, benchmarks | draft; default idle strategy misses the latency target | #25 |
| Phase 6: plugin SDK, sandboxed host, signing and catalog | draft | #28 |
| Phase 6: streams, login sessions, app wiring and install screens, Zerodha port | not started | |
| Phase 7: data platform | not started | |
| Phase 8: simulator core | in progress | `feat/phase8-sim` |
| Phase 9: ecosystem services, colocated gateway | later, needs the owner | |

`integration/studio` is a local branch combining #19 to #28; only the changelog conflicted. From a clean build it passes format, lint and 1,359 Rust tests (6 ignored). Work that depends on several open pull requests starts from it. #25 to #27 target `integration/base-1` (a snapshot of #19 to #24) and #28 targets `integration/base-2` (that plus #25), so CI does not run on them.

Suggested merge order: #19, #20, #22, #21, #23, #24, then point #25 to #27 at `main` and merge them, resolving the changelog each time.

## Needs the owner

- Apple and Windows signing certificates, and an updater key pair.
- Trying the desktop app by hand, and anything involving live broker orders.
