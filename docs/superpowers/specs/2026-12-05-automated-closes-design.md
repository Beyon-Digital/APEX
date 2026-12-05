# Automated exits that can only reduce

Written 5 December 2026. Closes the third limit of `2026-12-05-safe-close-design.md`: automations,
strategy sessions and the Copilot still closed with ordinary orders in the broker's default product,
sized from the net figure. On a live Zerodha account that can leave the real position open and open
a new one in another product. The owner asked for the work to proceed without a design approval step.

## Rules

1. An exit sent without a person looking at it is the reduce-only close, against one position row
   (broker, symbol, exchange, product, side), with all of its checks at send time.
2. An automation rule or a strategy session closes only what it opened. When APEX cannot show that,
   or cannot tell whose the rest of a row is, it sends nothing and says why.
3. No caller gets more authority. Config opt-in, arming, the quantity and daily caps, the rule's own
   daily cap, the risk engine, the live shorting switch and the audit trail apply as before. A close
   needs no confirmation only where the ordinary order it replaces needed none (`Unattended`).
4. An unknown outcome is tracked, keeps its place in the daily budgets and is not sent again.

## What a caller opened

A **holding** is the record of one position a rule or session opened: the row an opening order lands
in (the adapter says which), its side, the opening order and every closing order sent against it.
What is still the caller's is the opening fill less the closing fills. A closing order whose fill is
not known counts as filled in full, so doubt only ever makes the caller close less. Fills are read
from the broker by order id.

Rules keep their holding in `automations.json` (not part of the versioned definition), and write a
closing order down before it is sent: if APEX stops before the answer, the quantity is not asked for
again. Sessions keep their holding in memory.

Live orders last the day, so one of an earlier trading day that was never seen to finish has ended:
an opening order with what was read of it, a closing order taken to have filled in full.

A holding is void, and forgotten, when:

- it is a paper holding from an earlier run of APEX (the paper account starts empty);
- it is a live holding in any product but NRML from an earlier trading day (IST): MIS is squared off,
  and delivery (CNC, MTF) moves to holdings, so a row seen later is a different trade;
- the rule was restored to another broker or symbol.

Before an exit the broker's rows are read again:

| Found | Result |
|---|---|
| The row is open on that side and holds at least what is on record | Close `min(asked, the holding)` |
| The row is gone or on the other side, with the caller's orders all finished | Closed outside the caller: forget the holding, send nothing |
| The row holds less than is on record, or less than all the holdings of rules and sessions on it | Something else traded it: send nothing, say so |
| The caller's own order has not finished, or the broker cannot be read | Send nothing, try later |

A session that is stopping has no later bar to try on, so it looks twice, 600 ms apart, before it
gives up.

A position in the same symbol that is not on record (opened by hand, in another product, before this
change, or by an order whose outcome was never known) is never closed by a rule or session. A rule
that would have to close it to reach its target reports that and sends nothing. Opening is unchanged:
a rule or session never opens on top of a position it can see on the side it wants.

## Callers

| Call site | Before | Now |
|---|---|---|
| Automation rule, `SELL` or `COVER` | Ordinary order, default product (MIS for a cover), sized from the net figure | Reduce-only close of the rule's holding |
| Automation rule, `BUY` or `SHORT` | Ordinary order | Unchanged order; the holding is recorded |
| Strategy session, exit signal | Ordinary sell of the session quantity | Reduce-only close of the session's holding |
| Strategy session, stop (user, Copilot, time limit, kill switch, vault lock) | Ordinary sell of the session quantity | Cancels its working order, then a reduce-only close of what its orders filled |
| Strategy session, entry signal | Ordinary buy | Unchanged order; the holding is recorded |
| Copilot `close_position` (new) | - | Reduce-only close of the row it names, with the approval rules of `place_order` |
| Copilot `place_order`, live | Any order | Refused when the broker holds a row of the symbol on the other side: it could be meant as an exit. Positions that cannot be read refuse it too |
| Copilot `place_order`, paper | Any order | Unchanged: paper has no products |
| UI `close_position` | Reduce-only | Unchanged |
| UI order ticket and command bar (`place_order`) | A person's confirmed order | Unchanged |
| Kill switch, risk halt, cancel and cancel all | Cancel only, never a closing order | Unchanged |
| `apex-oms` flatten plan, backtest liquidation | Shadow journal and simulation only; nothing reaches a broker | Unchanged |

A refusal at send time is written to the order audit trail with the stage `live_guard`,
`reduce_only` or `ownership`. A rule or session that decides before that not to send reports it in
its last result or session log.

## Limits

- The broker adds a person's trades and APEX's into one row per product. APEX tells them apart by
  quantity only. If someone closes a rule's position outside APEX and opens the same size in the same
  product again before the rule next runs, the rule takes it for its own.
- Positions that rules opened before this change have no record, so rules will not close them. Close
  them in Positions or in Kite.
- Records are compared with a row only for rules that are enabled and sessions that are running.
- A strategy session's record does not outlive APEX: after a restart its position is the person's.
- A Copilot resting exit (a limit or stop on the other side of a live position) is no longer
  possible; the order ticket still places one.
- A working order on the closing side (a stop-loss, say) still blocks that much of the close.
- `modify_order` changes an existing order and is not covered.
- As before, the order itself carries no reduce-only flag, a halt or the daily cap refuses an exit
  too, and a delivery position is not exited by a rule after the day it was bought.
