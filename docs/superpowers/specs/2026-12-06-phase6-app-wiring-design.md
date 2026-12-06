# Phase 6, second increment: installing data plugins in the app

> Follows [the plugin contract, host and packages](2026-12-05-phase6-plugins-design.md) and its "Deferred: app wiring" list. The owner asked to be able to add data adapters from the app and use them as a live source; orders stay with Zerodha and paper. Written and implemented without a separate approval step, as the owner asked for the phases.

## Scope

In: installing a local `.apexplug` file, consent, a persisted grant, credentials in the vault, enable, disable, update, remove and reset, each enabled plugin as a market data feed, history for the chart, ledger entries, the screens, and a second example plugin that reads a real public API.

Out: downloading packages or a catalog, streams, login sessions, every plugin kind but `market_data`, and any path from a plugin to an order.

## Installing and consent

There is no unsigned path. A file is read twice: once to show what it is, once to install it.

1. **Inspect.** The signature must be intact. The app shows the publisher id, the signing key and its fingerprint (SHA-256 of the key), the SHA-256 of the file, every network permission (scheme, host, port, methods, paths), every credential handle with its fields and the hosts it may be sent to, the limits as the host will apply them, and, for an update, what it asks for beyond what was granted.
2. **Install.** The request names the file hash and the key that were shown, says whether to trust the key, and carries the grant the user gave. The app refuses it unless the file is the one shown, the key is already trusted for that publisher or `trust_publisher` is set, the grant asks for nothing the manifest does not, and the grant covers everything the manifest requires. The package is then verified (`apex_plugin::package::verify`) and started once; only then is anything written.

The grant and the limits are stored as given. Network permissions are all required (the host loads nothing less); an optional credential is granted only if the user ticks it. Every update goes through the same two steps. One that asks for more is marked, and the stored grant never widens by itself: a package whose manifest asks for more than the stored grant or limits does not load.

An update must be signed by the key of the installed copy. A publisher that changes its key has to be removed and installed again.

## Where things are kept

| What | Where |
|---|---|
| Trusted keys, grants, limits, settings, enabled flag | `<app data>/plugins/registry.json`, written atomically |
| Packages | `<app data>/plugins/packages/<sha256>.apexplug` |
| Credential values | the vault, under `plugin:<id>@<publisher key>`, field `<handle>.<field>` |

A registry that cannot be read is reported and left alone: nothing loads and nothing is changed.

Removing a plugin deletes its package, grant and stored credentials, forgets the publisher key if no other plugin uses it, and drops every ticker pinned to it.

## Credentials

`VaultCredentials` implements `CredentialStore`. Each value is stored encrypted together with the hosts the user saw when typing it, and is released only while every host in the current grant is among them. So an update that adds a host, and a hand edited registry, both leave the value unused until it is typed again. The namespace includes the publisher key, so a package signed by another key under the same id finds nothing.

The host asks for a value at each request, so locking the vault takes effect at once. With the vault locked the screens say so, and storing, clearing, or removing a plugin that has stored values is refused.

## As a live data source

Each enabled plugin is a feed with the id `plugin:<plugin id>`. A built-in id never contains a colon.

**A plugin feed serves a ticker only when the user chose it for that ticker.** The "or no built-in feed covers it" alternative was not taken: Yahoo Finance claims every symbol, so the app cannot show that a symbol is uncovered. `MarketDataPort::pinned_only` makes the rule part of the aggregator:

- such a feed is subscribed only for tickers pinned to it;
- each of its ticks is checked against the pin as it arrives, so a late tick after unpinning is dropped;
- unpinning, disabling or removing withdraws its quotes from the display, live and reference caches and from paper trading (`BusMessage::QuoteWithdrawn`, in order behind the quotes);
- nothing of the previous source (day open, high, low, change) is carried across a change to or from it;
- its ticks are not written to tick storage.

If a pinned plugin goes quiet for 60 seconds another feed may fill in, as for any pin. The watchlist shows which feed is serving.

The copilot cannot pin a ticker to a plugin feed.

### Polling

Each plugin runs on a thread of its own. The port's `subscribe` returns at once; the thread calls the plugin. A plugin with `snapshot` is asked for the current state every few seconds (default 5, user setting 2 to 3600), in groups of at most half its requests-per-call limit, and the interval stretches to stay inside its requests per minute. A plugin with only `poll` reports changes. Failures back off to 60 seconds; faults disable the plugin after three in a row until it is reset. A full tick queue drops ticks rather than waiting.

A tick carries the venue's time when the plugin states one, otherwise the time it arrived. The usual quality checks apply: an old price is shown as a dated reference and fills nothing.

### History

For a ticker pinned to a plugin that has the timeframe, the chart, the data browser and the chart's indicators use the plugin's bars. They are not stored, and an error is shown rather than replaced by other data. Otherwise they use built-in history. Backtests, strategies' warm-up bars, automations, ML datasets and models, quant statistics, the scanner and the copilot's analysis always use built-in history and storage.

## What consumes plugin quotes

Only for tickers the user pinned to the plugin:

| Consumer | Uses plugin quotes |
|---|---|
| Watchlist, ticker, chart's live bar, order ticket display | yes, with the source shown |
| Paper trading: market fills, resting orders, marks, P&L, and the risk check on paper orders | yes |
| Daily loss limit | through paper P&L |
| Price alerts, scanner universe, order book panel's synthetic book | yes |
| Running **paper** strategy sessions | yes |
| Copilot | yes, marked as from a plugin |
| Valuing a **live** order against the risk limits | **no** |
| Live preview and confirmation of an opening order | **no** |
| Unattended live opening orders (automations, strategies, copilot) | **refused** |
| Closing a live position (reduce only) | the price may value the close, so that a pin never traps a position |
| Tick storage, stored OHLCV | no |

A live market order on a pinned ticker is therefore refused with the reason; a live limit order, valued at its own price and confirmed by the user, is not. Changing a live order that is already working is not restricted: it is valued at the order's own price, and the Copilot still needs approval for it.

Removing a plugin-priced ticker from the watchlist returns it to automatic, so that no choice goes on pricing it unseen.

## Orders

Nothing here gives a plugin a way to order. The four layers of the first increment are unchanged: no order interface in the contract, only `GET` and `HEAD`, manifests asking for more do not parse, and the host loads only market data. In the app a plugin has no execution port, its capability says live orders are disabled, and its id is not in the adapter registry, so the deny-by-default gate refuses it even with live trading armed.

## Where it is in the interface

One section, `components/plugins/PluginsSection`, mounted once: on the Connections screen, view Live data, under Sources ([Connections screen](2026-12-06-connections-screen-design.md)). Settings, Market data and the command palette link to it. A plugin is listed there once and not among the built-in sources. The choice of source for each symbol offers each enabled plugin once, and marks a chosen one under the choice, with "disabled", "not sending" or "not available" when it is supplying nothing. A plugin's row names the tickers chosen for it and never how many it could serve.

## Ledger

Entries in the hash chained activity stream: `plugin.trust`, `plugin.install`, `plugin.grant`, `plugin.enable`, `plugin.disable`, `plugin.settings`, `plugin.credential` (names only), `plugin.reset`, `plugin.remove`, `plugin.fault` and `plugin.denied`. Refused installs are recorded with the reason. A denied request is recorded once per distinct method, address (without the query) and reason in a run of the app, at most 20 per plugin.

## Threat note: what wiring adds

| Threat | Defence | What remains |
|---|---|---|
| A user is talked into installing a hostile file | Explicit trust of the key, fingerprint, hash and every permission on screen; nothing unsigned | There is no catalog yet: a key says nothing about who holds it. The user has to compare the fingerprint with one from a source they trust |
| A plugin named to look first party | Every place that names a plugin feed says "plugin"; the publisher and key are shown; manifest text cannot reorder or break lines | A misleading name is still a name |
| A local process edits the registry or swaps a package | Packages are verified against trusted keys at each start; the manifest must fit the stored grant and limits; credential values are bound to key and hosts inside the vault's authenticated encryption | Someone who can write the data folder can trust a key of their own and install a plugin. It gets no stored credential of another plugin or broker |
| A plugin lies about prices | Only pinned tickers; never values or triggers a live opening order | Paper results, alerts, paper strategies and what the user reads are as good as the plugin. A running live strategy may **close** what it opened on a lying price, and a close is valued with it |
| Slow, hanging or crashing plugin | Own thread, bounded calls, non-blocking subscribe, dropped ticks, fault limit | History for a pinned ticker waits behind the plugin's current call, up to the call timeout |
| A plugin's words reach the language model | The copilot's feed list, quotes and order refusals name a plugin by its id, never its name, description or logs. Feed health messages are fixed sentences; a plugin's error text is shown only on its row in the interface | |
| A large or malformed file from the screen | Size bounded before decoding; the package reader bounds every part; no path from the interface is used | Compilation cannot be interrupted; it is bounded by component size |
| Secrets in the interface | Values go to the vault and are never returned; settings are labelled as not secret | A user who types a key into a setting hands it to the plugin |

## Deferred

- Downloading packages and a signed catalog; revocation; publisher key rotation.
- Streams, login sessions, `POST`, other plugin kinds, child process and native tiers.
- Compiled component cache: each enabled plugin is compiled at start, on its own thread.
- wasmtime's JIT under the macOS hardened runtime in a signed, notarised build is still untested (`com.apple.security.cs.allow-jit`).
- Instrument search from plugins, so a pinned ticker has to be typed.
- The reasons the app gives for a stopped plugin still say "Settings > Market data", which now only links to the section.
