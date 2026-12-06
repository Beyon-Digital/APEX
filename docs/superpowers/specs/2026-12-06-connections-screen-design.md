# Connections screen

Written and implemented on 6 December 2026. UI only: no Rust or Python changes. Data plugins were
added to Live data the same day, when [the plugin wiring](2026-12-06-phase6-app-wiring-design.md) and
this screen were brought together.

## Problem

There was no obvious place to change where live data comes from or where orders go. Adapter setup sat
in collapsed rows under Settings > Accounts, feed status under Settings > Market data, the source of
one ticker behind a two-letter badge in the watchlist, the account on a dropdown in the order ticket,
and the Zerodha login existed twice.

## The screen

A page of its own, like Settings, opened from a sidebar entry above Settings. Two views, and the tab
that names each one also answers its question:

| Tab | Its second line says |
|---|---|
| Live data | which sources serve the watchlist now, and for how many symbols (wraps, never cut off) |
| Orders | the account new orders use, and whether it is simulated or live |

Above the tabs, one vault bar: unlocked (Lock, Import .env), locked, or not created, with the one
action that fixes it. Credential fields stay focusable and read-only without a vault; an opened form
says why next to its fields.

### Live data

- **Sources**: every built-in adapter with `market_data` in `list_adapter_capabilities`: name, quality exactly
  as reported, asset classes, how many watchlist symbols it can serve and serves, a state in words,
  and the backend's message when it is degraded or broken (`get_system_health`). Set up, enable or
  disable, save, test, remove (asks first), and a session token for the brokers that paste one.
  Zerodha is set up under Orders; its row links there.
- **Data plugins**, the last part of Sources: install a signed package, and each installed one with its
  state and the tickers chosen for it, once, named "... (plugin)". Plugins are left out of the list
  above, so none is ever described by how many symbols it could serve: a plugin serves a ticker only
  when chosen for it. With no plugin, one sentence and "Install from file".
- **Source for each symbol**: every watchlist symbol with the source serving it and a choice
  (`get_symbol_feeds`, `set_symbol_provider`). Tick several and apply one source; symbols it cannot
  serve are skipped and named. Choices are remembered with the watchlist, as the badge already did.
  Automatic never takes a plugin. A chosen plugin is marked "Plugin" under the choice, because the
  closed list can cut its name short; a disabled or stopped one keeps the choice and says so. Removing
  a plugin returns its symbols to automatic.

### Orders

- **Account for new orders**: the account the order ticket and command bar use. Only adapters whose
  capabilities allow it are listed: Paper and Zerodha. Choosing Zerodha asks first and says whether
  live trading is armed. It arms nothing, sends nothing, and every order is still previewed and
  confirmed. Going back to Paper is immediate. If the account stops being available (vault locked,
  including after a restart), the app already returns to Paper; the screen says so.
- **Zerodha Kite**: credentials, daily login, and pasting an access token (advanced).
- **Cannot take orders**: every other adapter with an execution capability, with the backend's reason
  and no control that could select it. Data plugins have no execution capability, so they are in no
  list here; one sentence says they cannot take orders either.

## One implementation

`AdapterManager` and `DataFeedsOverview` are gone; their content is `components/connections`. The
second Zerodha login in Settings is gone too. The data plugins section is `components/plugins`,
mounted only here.

- Settings > Accounts: the vault bar (shared), a link here, and the AI provider keys (same row).
- Settings > Market data: the saved `[market_data] adapter` setting, with copy that says what it
  really does, a link here, and a link straight to the data plugins.

Entry points: sidebar, command palette, the Paper/Live chip in the status strip, the account name in
the command bar, the first-run checklist's broker step, the order ticket's session warning, the
watchlist source menu, Health when no adapter reports, and both Settings sections. The data plugins
have their own palette entry and the Settings > Market data link; both scroll to the section and focus
its heading once the sources above have been read.

`data-testid` hooks are kept. Tests change only where they navigate, and where a new confirmation was
added. The plugin tests reach the section here instead of through Settings; the sentence that said
custom adapters could not be added is replaced and its test with it.

## Backend gaps

1. No default data source per market. Automatic selection uses an adapter priority that no command
   exposes, and `[market_data] adapter` only turns on a public feed at the next start.
2. Pinned sources are forgotten on restart; the UI re-applies them. There is no command to pin many
   symbols at once.
3. Health is a snapshot: no last error, since when, or last tick per adapter, and nothing for an
   adapter that is not ready. `last_check` is the time of the request.
4. `test_adapter_connection` checks the account only; it cannot test a data feed, and public feeds
   and Yahoo Finance have no test.
5. Capabilities do not say how an adapter signs in. The UI offers a pasted session token where the
   connection's token label is not "API Key", and the Kite login to the id `zerodha`.
6. No default execution account in the backend; `[execution] adapter` is saved but unused by the UI.
   The choice lives in the window and falls back to Paper whenever the broker is not configured,
   which includes every start until the vault is unlocked.
7. Backend messages still point at "Settings > Adapters" or "Settings > Accounts", and the
   waiting-for-a-token message says a broker is "configured for live orders" even where live orders
   are blocked for it.
8. Turning an adapter off does not stop a public feed that `[market_data] adapter` turned on.
9. Custom adapters are limited to signed market data plugins. The app's reasons for a stopped or
   unusable plugin feed still say "Settings > Market data".
