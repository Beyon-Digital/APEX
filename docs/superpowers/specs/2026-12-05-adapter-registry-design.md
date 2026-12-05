# Adapter registry and instrument references

Phase 1 contracts from `2026-12-04-apex-studio-upgrade-design.md` ("Contracts the UI needs from the
backend"), built as shims over today's code. Written and implemented on 5 December 2026.

## Problem

Five places each kept their own list of adapter ids (`validation.rs`, `commands/settings.rs`,
`commands/adapters.rs`, `commands/market.rs`, `commands/signal_policy.rs`), `broker_runtime.rs`
kept two more plus a 160-line `match broker_id` and two concrete-type enums, and the lists did not
agree. The UI has nothing to ask, so it hard-codes ids.

## Design

| Piece | Where | Role |
|---|---|---|
| `AdapterCapabilities`, `InstrumentRef`, `AssetClass` | `apex-core/src/domain/` | Serialisable contract types. They are the DTOs: the commands return them as they are. |
| `AdapterRegistry` | `apex-tauri/src/adapter_registry.rs` | One static, in-process table: one descriptor per adapter, including its credential form and constructor. |
| `BrokerRuntimeEntry` | `apex-tauri/src/broker_runtime.rs` | Runtime state of one broker. Works through the `SessionControl` trait, with no match on ids. |
| `list_adapter_capabilities`, `search_instruments` | `commands/adapters.rs`, `commands/market.rs` | New IPC commands. |

Adding an adapter means one descriptor (and, for a broker, one constructor) in
`adapter_registry.rs`, besides the adapter itself in `apex-adapters`.

### Order safety

The registry answers "may orders go through this id?" positively. Only the `paper` descriptor
(simulated) and the `zerodha` descriptor (live) answer yes. Every other descriptor carries a stated
reason, and an id the registry does not know is refused too. `live_block_reason` delegates to it,
so the guards in `state.rs` and `commands/orders.rs` are unchanged. Arming, confirmation, caps and
risk checks are untouched. Cancelling stays open for every broker with an execution adapter, so the
kill switch still reaches them.

### Differences between the old lists, and their resolution

| Difference | Resolution |
|---|---|
| `polymarket` was configurable and market data, but not a "valid broker" | It is registered with no execution support. Order commands still refuse it, now with its stated reason instead of "Unknown broker". |
| `paper` was a broker and an execution choice, but not configurable | Registered with simulated execution and no credential form. |
| `yahoo_finance` existed only in the market data settings list | Registered as a market data adapter with no execution and no credential form. |
| Feed ids differ from adapter ids (`zerodha_kite`/`zerodha`, `yahoo`/`yahoo_finance`) | Each descriptor records its `feed_id`; lookups accept either. |
| The feed picker says "Coinbase", the broker list says "Coinbase Pro" | Both names are kept, in one record (`feed_name`, `display_name`). |
| `live_block_reason` allowed any id it did not list | Deny by default (see above). |

Broker id validation still means "has execution support", and the settings lists are derived from
execution and market data support, in the same order as before.

### Symbol ownership

Experimental feeds must only claim symbols in their own namespace. One gap remained: Binance read
any unseparated symbol ending in `BTC`, `ETH` or `BNB` as a pair, so `ABNB` and `GBTC` were claimed.
An unseparated coin-quoted pair now needs a base of at least two characters. `A/BNB` written with a
separator is still a pair.

### Instruments

`search_instruments` asks the connected adapters that have a catalogue (today only the Kite
instruments master, cash equities and indices) and then Yahoo Finance search. Results are
de-duplicated by key, broker results first. A field the source does not give is left out: no default
tick or lot size. `price_precision` is the number of decimals needed to write the tick size, so it
is present only when the tick is. Keys that APEX cannot subscribe or order (for example the Kite
index `NIFTY 50.NS`, which has a space) are dropped. `search_symbols` keeps its shape and results
and is now built from the same parsing.

## JSON shapes

### `list_adapter_capabilities()` returns `AdapterCapabilities[]`

No arguments. Registry order: `yahoo_finance`, `paper`, `zerodha`, `angel_one`, `groww`,
`robinhood`, `binance`, `coinbase`, `polymarket`. Every key is always present; "none" is `null` or
`[]`. These are static facts plus one config switch; connection state stays in
`list_broker_connections` (join on `id` = `broker_id`).

```json
{
  "id": "zerodha",
  "display_name": "Zerodha Kite",
  "short_name": "ZK",
  "maturity": "stable",
  "asset_classes": ["equity", "etf", "index", "future", "option"],
  "configurable": true,
  "market_data": {
    "feed_id": "zerodha_kite",
    "feed_name": "Zerodha Kite",
    "quality": "live",
    "depth": false
  },
  "execution": {
    "simulated": false,
    "order_types": ["market", "limit", "stop", "stop_limit"],
    "time_in_force": ["day"],
    "order_fields": [
      {
        "key": "product",
        "label": "Product",
        "options": [
          { "value": "CNC", "label": "CNC (delivery)" },
          { "value": "MIS", "label": "MIS (intraday)" },
          { "value": "NRML", "label": "NRML (F&O carry)" }
        ]
      }
    ]
  },
  "shorting": { "supported": true, "enabled": false },
  "live_order_entry": { "allowed": true, "blocked_reason": null }
}
```

| Field | Values and meaning |
|---|---|
| `maturity` | `"stable"` or `"experimental"` |
| `asset_classes` | `equity`, `etf`, `fund`, `index`, `future`, `option`, `currency`, `commodity`, `crypto`, `prediction` |
| `configurable` | Has a credential form (`list_adapter_schemas`) |
| `market_data` | `null` when the adapter has no feed. `quality`: `delayed`, `live`, `exchange`. `depth`: a real order book reaches `get_order_book`. |
| `execution` | `null` when it takes no orders. `simulated` is true for paper only. `order_types` use the strings `place_order` accepts. `time_in_force` lists what APEX actually sends (`day`); `[]` means none is sent or modelled. |
| `execution.order_fields` | Extra order inputs. `key` is the `place_order` request field. |
| `shorting` | `supported`: the adapter can sell what is not held. `enabled`: an automation may do so now (paper always; Zerodha only with `[automations] allow_live_shorting`). Same value as `can_short`. |
| `live_order_entry` | `allowed` is true for `zerodha` only. Otherwise `blocked_reason` says why, including for paper (its orders are simulated). |

`allowed` says the adapter may take live orders. It does not say an order will pass: arming,
confirmation, caps, risk and the session token are separate.

### `search_instruments({ query, limit? })` returns `InstrumentRef[]`

`limit` defaults to 12 and is clamped to 1..50. A blank query returns `[]`. A query over 256
characters is an error. `key` and `source` are always present; every other field is omitted when
unknown.

```json
{
  "key": "RELIANCE.NS",
  "name": "RELIANCE INDUSTRIES",
  "venue": "NSE",
  "asset_class": "equity",
  "tick_size": 0.05,
  "lot_size": 1.0,
  "price_precision": 2,
  "source": "zerodha"
}
```

```json
{ "key": "AAPL", "name": "Apple Inc.", "venue": "NASDAQ", "asset_class": "equity", "source": "yahoo_finance" }
```

`source` is a registry adapter id. `key` is the APEX symbol to pass to `subscribe_symbols` and
`place_order`.

## Not in this step

The `apex-engine-api` crate and generated TypeScript, the event channel, `EngineApi`, a login-flow
capability (the Kite login button still keys off `zerodha`), derivative search with expiry and
strike, and instrument data from adapters that expose none today. The UI is wired separately.
