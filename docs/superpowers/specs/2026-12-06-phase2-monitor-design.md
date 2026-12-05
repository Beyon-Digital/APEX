# Phase 2: the Monitor area and the first-run checklist

The next part of Phase 2 in `2026-12-04-apex-studio-upgrade-design.md`. Written 6 December 2026;
the owner asked for the phases to be completed without a design approval step. It follows
`~/.agents/DESIGN.md` and `apex-ui/docs/design-exceptions.md`. Interface only: no change to Rust or
Python.

## Scope

1. Monitor: activity, order audit timelines, the audit integrity check, risk limits and the trading
   halt, system and adapter health, moved onto the shared components.
2. A first-run checklist: create the vault, stay on paper or connect a broker, add symbols, open
   Trade.

Not in this part: the Settings sections that say when a change applies, the vault passphrase change,
Research, and Copilot streaming.

## Rules

- Only what the app reports is shown. A figure that has not been read, or that the backend does not
  measure, says so; a starting value held by the interface is never shown as a reading.
- Nothing here places an order, switches anything on or arms live trading. The checklist only shows
  panels, opens the vault dialog and settings, and can switch the active broker to paper.
- No confirmation is weakened. Resetting a halt now asks wherever it is done.

## Shared pieces

| Piece | Used for |
|---|---|
| `components/app/states.tsx` | Skeleton, empty (one sentence, one action), inline error with Try again |
| `components/app/StatusLabel.tsx` | A state as icon and words; `RunBadges` uses it too |
| `components/app/useRovingList.ts` | The `DataGrid` keyboard rules for entries that are not rows of figures |
| `hooks/usePolled.ts` | One reported thing: read, re-read, keep the last answer, say why a read failed |
| `components/monitor/ResetHaltDialog.tsx` | The one question before a halt is cleared |

`Modal` gains a named close button, an option to ignore outside clicks, and lets a panel opened
inside it (version history) take the first Escape. `VersionHistory` opens inside a modal when it is
called from one, so that it can still be clicked and focused there.

Activity entries and order timelines are lists, not `DataGrid`s: their entries are several lines of
words, and the 28px row of design exception 1 is for market data.

## States

| View | Loading | Empty | Error |
|---|---|---|---|
| Activity | Skeleton | "No activity yet." Check again; filtered: Clear filters | Reason, Try again; entries already read stay, marked as possibly out of date |
| Orders | Skeleton | "No orders recorded yet." Open Trade; filtered: Clear filters | Reason, Try again; timelines stay |
| One order (from the Blotter) | Skeleton | "No audit events were recorded for this order." Check again | Reason, Try again |
| Integrity | Skeleton | "Not verified since APEX started." Verify now | Status unreadable: reason, Try again, and no verdict or hashes. A check that cannot run says why |
| Risk and halt | Skeleton | not applicable | Reason, Try again; no "allowed" and no reset button until the status has been read |
| Live safeguards | Skeleton | not applicable | Reason, Try again |
| System | Skeleton | not applicable | Reason, Try again; figures stay, marked |
| Adapters | Skeleton | "No adapter reports its health." Open accounts | "Adapter health is not known." |

## Keyboard

- The three activity views are tabs: arrows move between them.
- In the activity log and the order timelines one entry is in the tab order. Up, Down, Home, End,
  Page Up and Page Down move it. Enter opens an activity entry's details, or an order's source
  version. Tab reaches that entry's buttons.
- The order audit drawer and the vault dialog hold focus, close on Escape and give focus back.
- Confirmations open with focus on Cancel.
- Ctrl+K reaches every section and "Show setup checklist".

## What the Monitor area says

- Orders whose outcome is unknown read "Outcome unknown", not "Submitted". When one is found at the
  broker, both ids are shown as one timeline. Cancel failures, change failures and risk halts carry
  their reasons.
- Memory of 0 reads "Not reported": the backend measures it on Linux only.
- Running strategy sessions are counted from `list_strategy_session_details`, because
  `get_system_health` always reports 0.
- Max daily loss is the engine's own figure; when the saved setting differs, both are shown. Max
  order value is only available as the saved setting and is labelled so.
- Reading only the newest 1,000 entries or events is said when that limit is reached.
- The integrity view has one Verify button; the header badge keeps its own on the other views.

## Reset halt

The question states what `reset_halt` does: today's realised P&L goes back to zero, orders are
allowed again, and automations paused by the kill switch resume. It reads the live safeguards as it
opens and says whether live orders can go out at once (armed) or not. It cannot be confirmed once
nothing is halted. A failure stays on the question with the reason.

## First-run checklist

A strip above the workspace and settings. It takes space instead of covering anything, folds to one
line that names and offers the next step, and is dismissed with one press. In a window shorter than
800px it starts folded, until you choose otherwise, so that the order ticket keeps its height;
opened there, it folds again when one of its steps takes you to Trade. While it is open in the
smallest window the ticket is only a few lines tall and scrolls.

- It appears by itself only when `vault_status` answers `uninitialized`. Once shown it stays until
  dismissed. Someone with a vault never sees it unasked. It is reopened from Settings, General, or
  the command palette.
- Dismissed, folded, "stay on paper" and "Trade opened" are kept in the browser store.

| Step | Done when | Actions |
|---|---|---|
| Create a vault | `vault_status` is `locked` or `unlocked` | Create or unlock (the vault dialog) |
| Paper or a broker | A live connection is authenticated, or you chose paper and paper is active | Stay on paper (or Switch to paper); Connect a broker (Settings, Accounts) |
| Add symbols | Some watchlist holds a symbol. The starter set counts, and is called a sample | Add a symbol (Trade, with the watchlist's add field open) |
| Open Trade | A Trade section has been chosen since the checklist's store began | Open Trade |

A step whose source cannot be read says "Not known" with the reason, even if an earlier read worked.

The vault dialog moved onto `Modal`, so that it holds focus and Escape does what "Continue with
paper trading only" does. A click outside does nothing, as before.

## Gaps in the backend

- `get_system_health`: `active_strategies` is always 0; `memory_usage_mb` is 0 outside Linux;
  `last_check` is the time of the call, not of a check; "Connected" is the only message of a healthy
  adapter; market data adapters that are not ready to subscribe are left out rather than reported;
  `active_subscriptions` is the number of cached quotes.
- `get_risk_status` does not report the max order value in force, the position limits
  (`max_position_size`, `max_open_positions`), when a halt began, or earlier halts. Saved risk
  settings apply only after a restart and nothing reports that they are pending.
- `list_activity` and `list_order_events` have only a limit: no paging, date range or total.
- `list_order_events` for one order does not join an unknown outcome to its resolution:
  `outcome_resolved` is recorded under the broker's id with `data.unknown_order_id`, so the drawer
  for either id shows only part.
- `ledger_verify` reports no progress and cannot be cancelled. `ledger_status` forgets the last
  check at restart and does not return the problems it found.
- `get_journal_status` (the shadow journal and its position breaks) has no screen yet.
- Nothing records a first run, the choice to stay on paper or that a section was opened.

## Known and not changed

- The status strip shows "Risk OK" before the first risk read has answered.
- The vault dialog treats a failed `vault_status` as unlocked (its web preview fallback). The
  checklist reads the vault itself and does not repeat that claim.

## Mock backend

`window.__mockVaultStart` starts the mock vault in another state, `window.__mockHealthPatch` changes
what health answers, and the ledger hooks can add order events. All three stay out of production
builds, which `check:bundle` verifies.
