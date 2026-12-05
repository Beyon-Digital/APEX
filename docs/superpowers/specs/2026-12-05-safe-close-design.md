# Closing a position safely

Written 5 December 2026. Closes two gaps listed in `2026-12-05-phase2-trade-design.md`: a position
carries no product or exchange, and there is no reduce-only close. The owner asked for the work to
proceed without a design approval step.

## The hazard

Kite keeps a separate net position for each product (CNC, MIS, NRML). The adapter added them into
one row and kept the first row's average price. A close was then an ordinary order with a product
chosen by hand: the wrong one opens a new position instead of closing, and nothing checked the
broker's figure at the moment of sending.

## Positions

- `Position` gains `product` and `exchange`, both optional: paper and brokers without products leave
  them empty. A position is identified by broker, symbol, exchange and product.
- The Zerodha adapter returns Kite's rows as they are, each with its own average price and P&L.
  P&L percent divides by `average × quantity × multiplier`. Two rows for the same instrument and
  product are an error rather than one silently replacing the other.
- The order manager stores one entry per identity.

Everything that used to read "the position in a symbol":

| Reader | Now |
|---|---|
| Risk limits, position size and value | The signed sum of every row of the symbol: the same net figure as before |
| Risk limits, open positions | Distinct symbols with any open row. A long and a short that cancel out still count (stricter than before) |
| Automations | The signed sum, as before |
| Strategy sessions | Any open row stops a new session; at stop the signed sum decides what was held |
| Shadow journal | Already adds rows of one instrument; covered by tests |
| Interface | Rows keyed by broker, symbol and product; the automation badge adds them up |

Zerodha accepts `RELIANCE`, `NSE:RELIANCE` and `RELIANCE.NS` for one instrument. The adapter now
says which spellings are the same, so a limit or a close cannot miss a position because of one.

## Reduce-only close

Commands `preview_close_position` and `close_position`. The request names the position (broker,
symbol, exchange, product, side) and a quantity. It is always a market order on the other side, with
the position's own product and exchange.

At preview and again at send, holding a per-broker lock that lasts until the order is tracked:

1. Read the broker's orders, then its positions. The order of the two reads matters: a close that
   fills in between is then counted twice (refusing too much), never missed.
2. Refuse unless that exact row is still open on the stated side.
3. Subtract what could already be closing it: the broker's working orders on the closing side with
   the same product (or none stated), plus APEX orders in flight, not yet listed, or of unknown
   outcome.
4. Refuse if the quantity is more than is left. It is never reduced silently, because the
   confirmation covers an exact quantity.

Each broker adapter says how its positions are closed. The default is to refuse. Paper needs no
extra fields. Zerodha requires an exchange that matches the symbol and one of CNC, MIS, NRML or MTF.
Cover and bracket order positions (CO, BO) have to be exited in Kite.

### Guards

A close keeps every guard of an order: blocked adapters, live arming (checked again after the
broker was read, and a disarm in between voids it even if live trading was armed again), a
single-use confirmation bound to broker, symbol, exchange, product, side and quantity, the quantity
cap, the daily order budget, the risk engine, and the audit trail. A confirmation for an order cannot
send a close, nor the reverse. An unknown outcome is tracked, keeps its place in the day's budget and
is not sent again; while it is unresolved it counts as already closing that quantity.

Refusals at send time are written to the audit trail with the stage `reduce_only` or `live_guard`.

## Interface

The close dialog takes only the quantity. Product and exchange come from the position and are shown.
Positions show their product beside the symbol. The browser mock applies the same refusals.

## Limits

- Reduce-only is enforced by APEX from the broker's figures at send time; the order itself carries
  no reduce-only flag. An order placed by another path or app in the same instant, a GTT that fires
  later, or a Kite position figure that lags a fill can still cross zero.
- Working orders that would close the position (a stop-loss, say) have to be cancelled, or the close
  made smaller.
- The risk engine still judges net exposure. Closing one leg of a long and short in two products
  raises the net position and is checked like any order that does.
- A trading halt still refuses a close, as it refuses any order.
- An APEX order that the broker does not list (an unknown outcome that is never found, or a day
  order from an earlier day still tracked as working) keeps blocking that quantity until APEX
  restarts. The position can be closed in Kite.
- Automations, strategy sessions and the Copilot still close with ordinary orders in the broker's
  default product (MIS for a rule's short). They are not reduce-only, and they size from the net
  figure, as before.
- The position tables in the SQLite, Timescale and Redis stores are not used by the app and still
  keep one row per broker and symbol.
