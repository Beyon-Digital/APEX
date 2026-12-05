# Phase 2: the Run area, the watchlist and alerts

The next part of Phase 2 in `2026-12-04-apex-studio-upgrade-design.md`. Written 5 December 2026;
the owner asked for the phases to be completed without a design approval step. It follows
`~/.agents/DESIGN.md` and `apex-ui/docs/design-exceptions.md`. Interface only: no backend change.

## Scope, in order

1. Run: every strategy session and automation in one grid, with logs, stop and on/off.
2. Watchlist: undo on remove, chosen columns, more than one named list.
3. Alerts: a history of fired alerts and a proper create form; the order book says when its depth
   is estimated.

Not in this part: promoting paper to live, chart changes, bid/ask and buying power on the ticket.

## Safety rules

No guard is removed or loosened. The backend stays the only authority; the interface adds to it.

- A row is shown as live unless both the broker connection and its adapter say it is simulated
  (`brokerAccess`, as in Trade).
- Switching **on** a live automation asks first, with focus on Cancel. It is not offered while the
  adapter is unknown, not allowed live orders or blocked on the connection. If the rule or the
  broker changes while the question is open, the question is void. The same question guards the
  Resume button in Automations.
- Switching **off** and stopping only reduce activity; they are never blocked.
- Stopping asks first when the session is live or holds a position, because the backend then sends
  a market order to close what the session opened. The question says so, and says when that order
  will be refused (disarmed or halted), leaving the position open.
- Nothing here places an order directly, starts a strategy session or arms live trading.
- Enter on a grid row only opens its logs.

## Run area

A new first section, **Running** (`running`), takes the whole canvas in the focus view and is the
Run area's first tile. **Automations** stays as the place where rules are created, changed,
deleted and restored. The status strip's running count now goes to Running.

### Sources

| What | Command |
|---|---|
| Strategy sessions | `list_strategy_session_details`, `stop_strategy_file` |
| Automations | `list_automations`, `set_automation_enabled` |
| Position and P&L | `get_positions` (already read by the app) |
| Logs | a session's `recent_logs`; `list_activity` for either |
| Mode and guards | `list_broker_connections`, `list_adapter_capabilities`, `get_live_status`, `get_risk_status` |

Both lists are read every 3 seconds and again when the activity log moves.

### Grid

| Column | Content |
|---|---|
| Run | "Live" in a danger frame, or "Paper"; then the name. Pinned, so the mode never scrolls away |
| State | An icon and words (below) |
| Position | Long, Short or Flat with the quantity; "Unknown" where positions for that broker are not read. "Shared" when another running row trades the same symbol at the same broker |
| P&L | The P&L of the position in that symbol at that broker, with its currency |
| Trades | "Strategy" or "Automation" and the symbol |
| Broker | Name |

Rows are listed live first, then by name, so a row does not move away when it is switched or
stopped, and keyboard focus stays with it.

A line under each row holds the last action and when it happened (a session's newest log line,
which carries no time; an automation's last run and result). A footnote says that position and P&L
are the account's, not attributed to one run.

State words, first match wins:

- Session: Stopping, Starting, Running, Running with live disarmed, Running with trading halted,
  Stopped, Failed; "position left open" is added when a finished session still says it holds one.
- Automation: Off; On with orders blocked, broker not connected, trading halted, live disarmed,
  last run blocked, last order rejected or signal error; On but overdue (no run for three intervals,
  and at least a minute past one: the scheduler may be off); On.

Filters: all, live or paper; everything or active only (running sessions and rules that are on).

Row buttons: Logs; Stop (running session) or Switch off / Switch on (automation); Open (the
Strategy IDE or the rule in Automations). Switching off a rule that holds a position says the
position stays open.

States: skeleton while loading; both lists failing shows the error with Try again; one failing keeps
the other's rows under "may be out of date"; empty offers "Create an automation"; filtered to
nothing offers "Clear filters". A failed stop or switch is reported above the grid with Try again.

Logs open in a side sheet (Radix dialog): facts about the run, a session's output (the newest 60
lines) and the activity entries for it, with loading, empty and error states. Esc closes it and
focus returns to the row.

## Watchlist

- Named lists: create, rename, delete (the last one cannot be deleted), switch. Lists, the active
  list and chosen columns are kept in the browser store. An old single watchlist becomes the list
  "Watchlist".
- Quotes are subscribed for every symbol on any list, so switching lists never unsubscribes a
  symbol. Other panels that offer "your watchlist" see all of them.
- Adding (panel, command bar, Copilot) goes to the active list.
- Removing a symbol or a list can be undone, from a bar that stays until dismissed (focus goes to
  Undo) or with Ctrl/Cmd+Z in the panel. Undo puts it back in place, pinned feed included.
- Columns: Symbol always; Last, Change % and Source by default; Bid, Ask, Spread, Volume, Open,
  High, Low, VWAP and Updated can be added.
- The shared `DataGrid`: sorting by header, arrows to move, Enter or click to select, Delete to
  remove. Skeleton cells until the first read, an error line with Try again, "No quote" for a
  symbol that has none, and "This list is empty" with "Add a symbol".

## Shared pieces added

`DataGrid` gains a controlled sort, row click and key handlers, a selected row, and columns sized
by their content for narrow tiles (still never cut part way). `components/app/Modal` is the dialog
and side sheet for forms and detail; symbol suggestions render inside it. `components/ui` gains
`tabs` and checkbox and radio menu items.

## Alerts

- The panel has two views, Rules and History.
- History records each `alert-fired` event the window receives: message, time with zone, and
  whether the rule still exists. Automation run reports arrive on the same event and are left out.
  The newest 500 are kept in the browser store; clearing asks first.
- The create form is a dialog: condition (price above, price below, percent move, at VWAP, session
  P&L below, news keyword), the fields that condition needs, labels above, errors below the field,
  and a sentence saying what will happen. Alerts notify; they never place orders.
- A notification for a fired alert opens the history.

## Order book

Only `source: "binance"` is real depth. Anything else is shown as **Estimated depth**: a line with
an icon above the picture saying the levels are made up around the last quote, the word on the
picture itself, and, when APEX holds no quote for the symbol, that even the prices may be
placeholders. A failed read keeps the last book for the same symbol marked as old, with Try again.

## Mock backend

Strategy sessions live in `lib/mockRun.ts`; `lib/tauri.ts` gains `subscribeAlertFired` and test
hooks. `check:bundle` also looks for the new hooks.

## Gaps in the backend

- Sessions and automations have no P&L of their own; a session reports only whether it holds a
  position.
- Session log lines carry no time; only 60 are kept, only 20 finished sessions, none across a
  restart.
- No command restarts a session with the parameters it had (duration and end time are not
  reported), and none stops one without closing its position.
- `stop_strategy_file` succeeds for a session that is not running and reports no "stopping" state.
- Nothing reports whether the automation scheduler is paused (kill switch) or off in config, or the
  `[automations]` limits; no next-run time; no per-run history of a rule.
- Closed since: switching a live rule on needs a confirmation from the backend, and neither
  creating nor restoring one switches it on. See `2026-12-05-live-automation-confirm-design.md`.
- No promote-to-live command.
- Watchlists are not stored or audited by the backend, and the Copilot cannot name a list.
- Fired alerts are not stored; there is no read of them, no event time, no enable or disable of a
  rule, and automation reports share the alert event.
- The order book says only its source; it does not say whether the quote behind an estimate exists.
