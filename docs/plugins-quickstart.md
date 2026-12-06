# Data plugins: build, sign and install one

A data plugin adds a price source to APEX. It runs in a sandbox, can only make the `GET` and `HEAD` requests you grant it, never sees your keys, and cannot place orders. Only paper trading and Zerodha place orders.

This builds the example that reads **Coinbase's public market data**: crypto quotes and bars, no account and no key.

## Once

From the root of the repository:

```sh
rustup target add wasm32-unknown-unknown
```

Make your publisher key **outside the repository**. The command prints the public key. Keep the file private: whoever holds it can sign packages you have chosen to trust. It is never overwritten.

```sh
mkdir -p ~/.apex-keys ~/apex-plugins
cargo run --locked -p apex-plugin --bin apex-plugin -- keygen ~/.apex-keys/publisher.key
```

On Windows (PowerShell) use `$HOME\.apex-keys\publisher.key` and `$HOME\apex-plugins\` in these commands.

## Build, pack and sign

```sh
cargo build --locked --profile plugin --target wasm32-unknown-unknown -p apex-plugin-example-coinbase

cargo run --locked -p apex-plugin --bin apex-plugin -- pack \
  --manifest plugins/example-coinbase-market-data/plugin.toml \
  --wasm target/wasm32-unknown-unknown/plugin/apex_plugin_example_coinbase.wasm \
  --out ~/apex-plugins/coinbase-md.unsigned

cargo run --locked -p apex-plugin --bin apex-plugin -- sign ~/apex-plugins/coinbase-md.unsigned \
  --key ~/.apex-keys/publisher.key \
  --out ~/apex-plugins/coinbase-md.apexplug

cargo run --locked -p apex-plugin --bin apex-plugin -- inspect ~/apex-plugins/coinbase-md.apexplug
```

If you set `CARGO_TARGET_DIR`, the `.wasm` file is under that folder instead of `target`.

`inspect` prints what the package asks for, its SHA-256 and the public key that signed it. It does not say whether to trust it.

## Install

1. In APEX open **Connections** (in the sidebar, above Settings) and stay on **Live data**. **Settings**, **Market data**, **Open data plugins** leads to the same place.
2. Under **Data plugins** choose **Install from file** and pick `coinbase-md.apexplug`.
3. Read what is shown: the publisher, the fingerprint of its key, the hash of the file, every host and path, and the limits. For this example it is `GET` on `https://api.exchange.coinbase.com:443/products/*` and no credential.
4. Tick that you trust the key, and choose **Install**.

The fingerprint is the SHA-256 of the public key. To check it against the key `keygen` printed:

```sh
printf '%s' <public key in hex> | xxd -r -p | shasum -a 256
```

## See data

A plugin prices no ticker until you choose it for one.

- In the plugin's **Details**, type `BTC-USD` under **Tickers it prices** and choose **Price with this plugin**. The ticker is added to your watchlist.
- Or add `BTC-USD` to the watchlist yourself, then pick **Coinbase public prices (example) (plugin)** for it, either under **Source for each symbol** on the same screen or by clicking its source badge in the watchlist.

The badge reads `PL`. Tickers look like `BTC-USD`, `ETH-USD` or `SOL-EUR`. The chart of a chosen ticker draws 1m, 5m, 15m, 1h and 1d bars from the plugin.

This was written against Coinbase's public REST API. Their terms and rate limits apply to what you fetch.

## What a plugin's prices do

On the tickers you chose it for: the watchlist and chart, paper fills and paper P&L, alerts and running paper strategies. They never value a live order, and no automation, strategy or Copilot order opens a live position in such a ticker. Reducing or closing a live position stays possible.

## Update and remove

Change the plugin, raise `version` in `plugin.toml`, then build, pack and sign with the **same key** and install the new file. You are shown everything again, and what it asks for beyond your last grant is marked. A package signed with another key is refused until you remove the installed one.

**Disable** stops it and withdraws its prices; your choice of it for a ticker is kept. **Remove** deletes the package, its permissions and stored credentials, and returns its tickers to automatic.

## The other example

`plugins/example-market-data` (package `apex-plugin-example-md`) shows credentials, request signing and a binary stream decoder. Its exchange is invented (`demo-exchange.example`), so installing it shows the consent screen and credential forms but never receives data. The app does not allow a plugin to reach your own machine, so a local stand-in exchange works only in tests.

## When it does not work

| What you see | Why |
|---|---|
| Retrying: the exchange answered 403 or could not connect | The network blocks the host, or the exchange refuses your region |
| The plugin does not serve it | The product does not exist; use `BASE-QUOTE` |
| A price that does not move, marked old | The exchange's last trade is old, or your clock is wrong: a quote stamped more than 5 seconds ahead is ignored |
| Stopped after faults | It crashed or ran over a limit three times. **Details** shows what it logged; **Reset** tries again |
| Refused requests | It asked for a host, path or method you did not grant. Each distinct one is in the activity log |
