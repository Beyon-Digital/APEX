# Phase 2, Trade area (first part): orders, positions and the order ticket

The first part of Phase 2 in `2026-12-04-apex-studio-upgrade-design.md`. Written 5 December 2026;
the owner asked for the phases to be completed without a design approval step. It follows
`~/.agents/DESIGN.md` and `apex-ui/docs/design-exceptions.md`.

## Scope

1. A shared `DataGrid` and the Blotter on it: filters, dates with a time zone, live updates from
   order events, cancel, cancel all, modify.
2. Positions on the same grid: last price, value, broker, close with a preview and confirmation.
3. An order ticket driven by `list_adapter_capabilities`: order types and extra fields per broker,
   the blocked reason, a preview before sending, an unmistakable Live treatment.

Not in this part: watchlist, chart, order book, alerts, bid/ask and buying power on the ticket.

## Safety rules

No guard is removed or loosened. The backend stays the only authority; the UI adds to it.

- Only a broker whose capabilities say `execution.simulated` or `live_order_entry.allowed` gets an
  enabled order button. A `live_blocked_reason` on the connection blocks too. If capabilities have
  not loaded, or do not list the broker, nothing can be sent.
- A broker is treated as live unless both the connection and its capabilities say it is simulated.
- Every new order, a close included, goes `preview_order` then `place_order` with the identical
  request, and a live one carries the single-use confirmation id. A confirmation that has expired,
  or that was issued before live trading was disarmed, cannot be sent from the UI: preview again.
- Confirmation dialogs open with focus on Cancel, so a second press of Enter never sends.
- Live modify needs live trading armed and takes a review step before the final button.
- Cancelling stays available whether or not live trading is armed: it only reduces risk.

## DataGrid (`components/app/DataGrid.tsx`)

TanStack Table for columns and sorting, TanStack Virtual for rows. 28px rows, 12px text, tabular
numerals (design exception 1). Semantic table with `role="grid"`; sticky header; first column and
the actions column stay in view when the grid scrolls sideways inside a narrow tile. A column that
does not fit starts out of sight rather than half under the buttons, and numeric columns are as wide
as their longest value: a number cut part way reads as a different number.

| State | What shows |
|---|---|
| Loading | Skeleton rows in `surface-2` |
| Error, nothing to show | The message and Try again |
| Error, older rows on screen | The rows, with a line saying they may be out of date and Try again |
| Empty | One sentence and one action |
| Ready | Rows; a row may carry a full-width detail line (a rejection reason) |

Keyboard: one row is in the tab order. Up, Down, Home, End, Page Up and Page Down move it; Enter
does the row's main action (it never sends or cancels anything by itself); Tab reaches that row's
buttons.

New primitives in `components/ui`: `input`, `select` (a styled native select: semantic HTML first,
and existing keyboard behaviour and tests keep working) and `popover` (Radix). `ConfirmDialog`
gains a body slot, a disabled confirm button and test ids.

## Orders (Blotter)

- Rows: `get_orders(limit 1000)` merged with `get_open_orders`, so a working order is never cut off.
- Live: `order-update` events are merged in as they arrive; the newest `updated_at` wins, so a slow
  read cannot undo an event. A read every 10 seconds is the safety net.
- Filters: status and symbol in the toolbar; side, broker, from and to dates in a Filters popover.
  Dates are local days and the zone is named on the labels and on every timestamp. Filters survive
  switching tabs. They apply to the rows loaded (the latest 1,000, and the grid says when it is cut).
- Cancel: one press per order, with the error and Try again if it fails.
- Cancel all: composed from `cancel_order`, one at a time, over the working orders the filters show.
  It asks first, lists them, and reports each failure. It is not the kill switch: it does not halt,
  and it does not reach orders APEX does not know about. The dialog says so.
- Modify: quantity, and the limit price for limit and stop-limit orders (`modify_order` takes no
  stop trigger). Paper saves in one step. Live is edit, review, then "Modify live order".

## Positions

Columns: symbol and Long or Short in words, quantity, P&L, last price (marked when old), average,
value in the instrument's currency, P&L %, broker. Values in different currencies are never added
up. Positions are keyed by broker and symbol. Symbols held but not watched are subscribed so they
have a last price.

Close builds a market order on the opposite side at the position's broker, previews it and asks.
The quantity starts at the whole position and can be lowered (a live per-order cap may require it),
never raised. The broker's extra order fields must be chosen by hand when closing, because a
position does not say which product it was opened with (and the Zerodha adapter merges products into
one position); the dialog says so. If the position changes while the dialog is open, the preview is
void. Working orders on the symbol are pointed out; they are not cancelled. A live broker without a
session token cannot be sent a close.

Beside the chart, windows narrower than 1280px give the ticket and positions four of the twelve
columns instead of three, and the positions panel keeps at least 160px.

## Order ticket

`list_adapter_capabilities` (loaded once into `stores/capabilityStore.ts`, retried on request)
supplies order types, time in force and `order_fields`; the field's `key` is the request field. The
ticket knows how to label and fill market, limit, stop and stop-limit; a type it cannot express
(trailing stop has no input in `place_order`) is not offered. No broker id is compared in the ticket.

Both paper and live orders are previewed before sending (the second click of a double click is
ignored by every confirmation). Live: the whole ticket carries a 2px danger frame and a "Live"
heading with the broker, the button reads "… live", and the final button is filled danger. Paper: a
neutral "Paper, simulated" line and an accent button. Why the button is off (a blocked adapter, a
missing session token) stays beside it, in view however short the ticket is.

## Mock backend

`list_adapter_capabilities` in `lib/tauri.ts` returns the nine registry entries in registry order, in
the shape of `2026-12-05-adapter-registry-design.md`. Zerodha:

```json
{
  "id": "zerodha",
  "display_name": "Zerodha Kite",
  "short_name": "ZK",
  "maturity": "stable",
  "asset_classes": ["equity", "etf", "index", "future", "option"],
  "configurable": true,
  "market_data": { "feed_id": "zerodha_kite", "feed_name": "Zerodha Kite", "quality": "live", "depth": false },
  "execution": {
    "simulated": false,
    "order_types": ["market", "limit", "stop", "stop_limit"],
    "time_in_force": ["day"],
    "order_fields": [
      { "key": "product", "label": "Product", "options": [
        { "value": "CNC", "label": "CNC (delivery)" },
        { "value": "MIS", "label": "MIS (intraday)" },
        { "value": "NRML", "label": "NRML (F&O carry)" }
      ] }
    ]
  },
  "shorting": { "supported": true, "enabled": false },
  "live_order_entry": { "allowed": true, "blocked_reason": null }
}
```

The mock also gains `modify_order`, order update events, and the backend's guards where it was
looser than the desktop app: confirmations bound to the exact order and dropped on disarm, the
quantity cap, blocked adapters, and refusing to cancel an order that is no longer working. Test-only
switches (`window.__mockFaults`, `window.__apexMock`) stay out of production builds, which
`check:bundle` verifies.

## Gaps in the backend

- No cancel-all command.
- `modify_order` has no stop trigger, no preview and no single-use confirmation for live orders.
- A position carries no product or exchange, and no last price or value.
- `get_orders` filters only by symbol and returns at most 1,000 rows.
- No close-position command: a close is an ordinary order, so nothing stops it opening a position
  the other way if the broker's position has already changed.
