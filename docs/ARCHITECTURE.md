# APEX architecture

This describes the code as it is. Where it is heading is set out in
[the upgrade design](superpowers/specs/2026-12-04-apex-studio-upgrade-design.md); known gaps are in
[the audit](audits/2026-12-04/AUDIT.md).

## Parts

| Part | What it is |
|---|---|
| `apex-core` | Domain types, port traits, the message bus, market-data aggregation, order and risk management, backtesting, alerts, scanner, news, quant statistics |
| `apex-adapters` | Broker, market-data and storage adapters. Zerodha and paper trading are fit for use; the other brokers are experimental and cannot place live orders |
| `apex-tauri` | The desktop shell and IPC commands. It also holds much of the application logic: vault, audit ledger, strategy sessions, automations, ML orchestration and the Copilot |
| `apex-ui` | React interface |
| `apex-python` | Strategy worker and ML tooling, run as subprocesses |

## Data flow

1. Each market-data adapter streams ticks over a Tokio channel to the aggregator.
2. The aggregator validates them, updates an in-memory quote cache (`DashMap`) and publishes to the
   message bus (`tokio::sync::broadcast`).
3. Paper order matching and the order journal read the bus losslessly. UI forwarders may fall behind;
   they report it and carry on.
4. Orders go through `OrderTradeManager`: audit record, risk check (counting held, working and
   in-flight quantity), broker, then state tracking from pushes and a three-second poll.
5. Strategies run in a Python subprocess fed one-, five- or fifteen-minute bars built by sampling the
   quote cache each second, exchanging JSON lines over stdin and stdout.

## Persistence

- SQLite holds orders, cached bars, alerts and layouts. TimescaleDB is optional. Ticks are stored only
  when `storage.persist_ticks` is set (the default on TimescaleDB).
- The audit ledger is a set of hash-chained JSON-lines files in the data directory. A live order is
  not sent if its first record cannot be written.
- The risk halt and the day's realised P&L are kept in `risk_state.json`.
- Credentials are in an encrypted vault (`vault.db`).

## Not built

Lock-free queues on the tick path, per-adapter circuit breakers, replay of a write-ahead journal on
restart, Redis hot state, DuckDB in the data path, a plugin system, and any latency measurement.
