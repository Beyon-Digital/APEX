# Phase 6, first increment: plugin contract, sandboxed host, signed packages

> Parent: [APEX Studio upgrade](2026-12-04-apex-studio-upgrade-design.md), Phase 6. The owner asked for the phases to be completed autonomously, so this design was written and implemented without a separate approval step.

## Goal and limits

A public plugin can add a market data source without being trusted. **Nothing in the app uses the new crates yet**: `apex-core`, `apex-adapters`, `apex-tauri` and `apex-ui` are unchanged.

| Crate | Holds |
|---|---|
| `apex-plugin-api` | Manifest, host API version, permission and limit model, and the WIT contract |
| `apex-plugin` | Package format, Ed25519 signing and verification, signed catalog index, the `apex-plugin` CLI |
| `apex-plugin-host` | The WebAssembly tier on wasmtime, the only way a plugin reaches the network or a credential, and the conformance suite |
| `plugins/example-market-data` | A market data plugin for an invented demo exchange, built from source by the tests |
| `plugins/hostile-test-plugin` | A test fixture that misbehaves on request |

**No plugin can place an order.** This is enforced in four places, each sufficient for its own route: the contract has no order interface; its HTTP method type has only `get` and `head`, so a write request cannot be expressed; manifests that ask for any other method do not parse; and the host refuses to load a plugin whose kinds are anything but `market_data`. Only paper trading and Zerodha place orders, and neither goes through a plugin.

## Tiers

| Tier | Manifest | This increment |
|---|---|---|
| WebAssembly component | `tier = "wasm"` | Implemented. The only tier a catalog entry can install |
| Child process (Python, vendor SDKs) | `tier = "process"` | Parses; the host refuses to load it |
| Native, compiled in | `tier = "native"` | Parses; the host refuses to load it |

## Manifest

`plugin.toml`, at most 64 KiB. Unknown keys are errors, so a misspelt permission cannot be silently ignored.

```toml
manifest_version = 1
id = "apex-examples.demo-md"       # "<publisher>.<name>"
name = "Demo market data"
version = "0.1.0"                  # semantic version of the plugin
publisher = "apex-examples"
description = "Quotes and bars from an invented exchange"
license = "MIT"
api = "0.1.0"                      # host API version it was built against
tier = "wasm"
kinds = ["market_data"]

[market_data]                      # required when kinds has "market_data"
snapshot = true
poll = true
decode = true                      # decodes frames from a host-owned stream
timeframes = ["1m", "1d"]          # history; empty means none

[[permissions.network]]
host = "demo-exchange.example"     # one exact host name, no wildcard
# port = 443                       # default: 443 for https, 80 for http
# scheme = "https"                 # "http" only for a loopback host
methods = ["GET"]                  # GET and HEAD only
paths = ["/v1/quote", "/v1/history", "/v1/instruments/*"]

[[permissions.credentials]]
name = "demo"                      # the handle the plugin uses
description = "API key of the demo exchange"
fields = ["api_key", "api_secret"]
hosts = ["demo-exchange.example"]  # the only hosts it may ever be sent to
optional = true

[limits]                           # all optional; the host caps each one
memory_bytes = 33554432
fuel_per_call = 200000000
call_timeout_ms = 5000
http_requests_per_call = 8
http_requests_per_minute = 120
response_bytes = 4194304
events_per_call = 10000
```

Plugin kinds named by the format: `market_data`, `execution`, `reference_data`, `news`, `storage_sink`, `indicator`, `strategy`, `ui`. Only `market_data` has a contract.

A path permission is an exact path, or a prefix ending in `/*` that matches anything strictly below it. Host names are DNS names of at least two labels, or `localhost`, `127.0.0.1` or `[::1]`. Other IP literals are refused.

## Versioning

Three versions, each with one job:

| Version | Meaning |
|---|---|
| `manifest_version` | Shape of `plugin.toml`. An unknown number is refused |
| `api` | The host API the plugin was built against; equals the WIT package version `apex:plugin@x.y.z` |
| `version` | The plugin's own semantic version, used by the catalog |

The host implements one API version (`apex_plugin_api::HOST_API`, now `0.1.0`). It runs a plugin when the major numbers are equal, the host is not older than the plugin, and, while the major number is 0, the minor numbers are equal too. Pre-release versions are refused. Before 1.0 a minor release may break the contract; supporting two minors side by side is deferred until there is a second one.

## Contract (WIT)

`apex-plugin-api/wit/plugin.wit`. The world `market-data-plugin` imports only four host interfaces and exports `market-data`. There is no WASI: no files, sockets, environment, arguments, random source or threads. A component that imports anything else does not instantiate.

| Import | Gives |
|---|---|
| `http.send` | One `GET` or `HEAD` request through the host |
| `credentials.available` | Names of the credential handles that are granted and filled in. Never values |
| `log.write` | A line in a bounded buffer |
| `clock.now-ms` | Wall clock |

| Export | Use |
|---|---|
| `configure` | Non-secret settings, for example a base URL |
| `subscribe`, `unsubscribe` | The host chooses a `u32` instrument id for each symbol; events carry that id |
| `snapshot` | Current state of subscribed instruments |
| `poll` | Pull sources: what changed since the last call |
| `decode` | Push sources: turn one frame from a stream the host owns into events |
| `history` | Bars for one symbol and timeframe |

Prices and quantities cross as `{ mantissa: s64, scale: u8 }`, value = mantissa / 10^scale, scale at most 12. They convert exactly to `Px` and `Qty`. Events mirror `apex_md::MdEvent`; **the host stamps the receive time**, so a plugin cannot forge it.

The host rejects the whole result of a call (`Contract` error) if any event names an instrument that is not subscribed, has a scale above 12, or a negative quantity, if a bar is inconsistent (high below low, open or close outside them) or out of order, or if there are more items than `events_per_call`.

## Network

All plugin traffic is one host function. In order:

1. Per-call and per-minute request limits.
2. The URL is parsed once; what is checked is what is sent. Refused: user info, a scheme other than `https` (`http` only to loopback), encoded `/`, `\`, `.` or `%` in the path, a `_method` query parameter, over 8 KiB.
3. Host, port, method and path must match a permission that is **both in the manifest and in the user's grant**.
4. Request headers: the plugin may not set `host`, `content-length`, `transfer-encoding`, `connection`, `keep-alive`, `upgrade`, `te`, `trailer`, `expect`, `proxy-*`, `accept-encoding`, `range`, `if-range` or any method-override header. `accept-encoding` and `range` are refused because a compressed or partial echo would get a secret past redaction.
5. Credential directives are applied (below).
6. The name is resolved by the host and every address that is not public unicast is dropped, so a permitted name cannot be pointed at the local network (DNS rebinding included). Loopback is reachable only for a loopback permission **and** `HostPolicy::allow_loopback`, which is off by default.
7. Redirects are never followed. The 3xx goes back to the plugin, and following it is a new request that passes every check again.
8. No proxy (an environment proxy would resolve names itself and defeat step 6), no cookie jar, TLS verification as reqwest ships it.
9. The response is read up to `response_bytes`, then every secret used in the request is redacted from headers and body.

Errors given to the plugin never contain the request URL or the transport library's message, both of which can carry an injected secret.

## Credential handles

A plugin names a handle declared in its manifest and says where the host should put the secret. The values live in the host (`CredentialStore`) and never enter plugin memory. A directive works only when the handle is granted and the request's host is in both the manifest's and the grant's `hosts` for that handle.

| Directive | Parts | Covers |
|---|---|---|
| `inject` | a value built from literals and fields, into one header or query parameter | API key headers; Kite `Authorization: token <api_key>:<access_token>`; Kite stream query parameters |
| `sign` | `sha256` or `hmac-sha256` over literals, fields, the method, the path and the query as it stands; key raw or base64; output hex or base64; into one header or query parameter | Binance `signature` over the query; Kite login checksum `sha256(api_key + request_token + api_secret)`; timestamp-method-path HMAC schemes |

Directives apply in order, so a signature covers parameters added before it. Fields shorter than 6 characters are refused: redacting them would corrupt unrelated text, and nothing that short is a real key.

The spike question "do credential handles cover Kite login and Binance signing": Binance signed `GET` requests are covered end to end. The Kite login checksum is covered by `sign`, but the exchange of the request token is a `POST`, which no plugin can send in this increment. Logins stay with the first-party adapter until session lifecycle is designed. Binance Ed25519 and RSA keys are not covered.

## Limits and faults

Each limit is the smaller of what the manifest asks and what `HostPolicy` allows.

| Limit | Mechanism |
|---|---|
| Memory, tables, instances | wasmtime `ResourceLimiter` over the total of all memories |
| CPU | Fuel, refilled per call: deterministic |
| Wall time | Epoch interruption, ticked by one host thread; HTTP timeouts are cut to the time left |
| Data copied out of the guest per host call | wasmtime hostcall fuel |
| Stack | wasmtime's maximum wasm stack |
| HTTP requests, response size, headers | The network function |
| Log lines and length, events and bars per call | The host |
| Package component size | 16 MiB, before compilation |

A trap, a limit or a timeout is a `Fault`. A faulted component instance is thrown away; the next call builds a new one and replays `configure` and the live subscriptions. After 3 faults in a row the plugin is disabled until the user resets it. None of this affects other plugins or the host.

## Package format

One file, `*.apexplug`:

```
"APEXPKG1" | u32le manifest length | u32le component length | manifest | component
[ "APEXSIG1" | 32-byte Ed25519 public key | 64-byte signature ]
```

Nothing may follow. The signature covers `"apex-plugin/package/v1\0"` followed by every byte before `APEXSIG1`. A custom format instead of zip or tar: two members, no paths, nothing to traverse, no second parser to disagree with.

Verification order: structure; signature; the key is trusted and not revoked; the package hash is not revoked; the manifest parses and validates; the key belongs to the manifest's publisher. The host accepts only a `VerifiedPackage`, which has no other constructor. There is no "run unsigned" switch.

An id must start with its publisher (`apex-examples.demo-md`), so one trusted publisher cannot replace another's plugin.

## Catalog

A static file, so it can be served by any web host or kept in a repository:

```json
{ "format": "apex-catalog/1", "key": "<hex>", "signature": "<hex>", "index": "<the index as a JSON string>" }
```

The signature covers `"apex-plugin/catalog/v1\0"` and the exact bytes of `index`, so no canonical JSON is needed. The app pins the catalog root key.

```json
{
  "serial": 7,
  "issued_at": 1796428800,
  "expires_at": 1799020800,
  "publishers": [{ "id": "apex-examples", "keys": ["<hex>"] }],
  "plugins": [{
    "id": "apex-examples.demo-md", "publisher": "apex-examples", "name": "Demo market data",
    "versions": [{ "version": "0.1.0", "api": "0.1.0", "url": "packages/demo-md-0.1.0.apexplug",
                   "sha256": "<hex>", "size": 123456, "signer": "<hex>",
                   "badge": "conformant", "yanked": false }]
  }],
  "revoked_keys": [],
  "revoked_packages": []
}
```

A reader refuses an index that is wrongly signed, expired, or has a lower serial than one it has seen (rollback and freeze). Resolution takes the highest version that is not yanked and fits the host API. A downloaded package must match the entry's size, hash, signer, id, version, publisher and API, and then pass package verification with the index's publisher keys and revocations.

CLI: `apex-plugin keygen | pack | sign | verify | inspect`. `sign` and `verify` take either a package or a catalog. `pack` turns a `wasm32-unknown-unknown` core module into a component with the `wit-component` library; no extra target or tool is needed.

## Permission model

Declared (manifest) ∩ granted (user) ∩ allowed (operator policy). A `Grant` records the network permissions and credential hosts the user approved. Loading a plugin whose manifest asks for more than its grant fails and lists what is new, so an update cannot widen its own access. Credential values are stored per plugin id and handle; another plugin cannot name them.

## Conformance

`apex_plugin_host::conformance::run` drives a loaded plugin against a scenario (settings, symbols, a history query, sample frames) supplied by whoever tests it, and reports each check: configuration, subscription, snapshot, polling, history, stream decoding, an unknown symbol, malformed frames answered without a fault, silence after unsubscribe, and no denied request or fault along the way. All passing gives the badge `conformant`; anything else leaves the plugin `experimental`. The badge says the plugin keeps the contract, not that its data is right or its author honest.

## Threat model

Assets: broker credentials, the machine and its network, the integrity of market data, the app's availability.

| Threat | Defence | What remains |
|---|---|---|
| Plugin reads files, environment or memory of the host | No WASI, no imports beyond four; wasm memory isolation | A wasmtime or Cranelift bug. Keep wasmtime current |
| Plugin reads a secret | Handles only; redaction of echoes; sanitised errors | Redaction is best effort: a server on a permitted credential host that returns a transformed secret (reversed, split) can leak it. That host already holds the secret |
| Plugin sends a secret elsewhere | Handles are bound to hosts the user approved | A user who approves a hostile host for a real key. The install screen must show the binding |
| Plugin reads account data with the user's key and sends it to another permitted host | Path permissions and the prompt | Not prevented: a plugin with two permitted hosts can move data between them, in URLs and headers |
| Plugin places or cancels orders | See "No plugin can place an order" | A venue that changes state on `GET`. Path permissions and review are the only defence; no supported venue does this |
| Plugin reaches the local network or cloud metadata | Exact hosts, address filtering after resolution, no redirects, no proxy | |
| Plugin hangs, exhausts memory or CPU, floods the host | Limits and faults above | Compilation is not interruptible; it is bounded by component size. A call that is waiting on a request ends at its deadline, not sooner |
| Plugin lies about prices | Events limited to subscribed instruments; host receive time | **Not prevented.** Data from a plugin is only as good as its publisher. The engine must show the source and must not let an experimental feed outrank a first-party one |
| Tampered or substituted package | Signature, publisher binding, catalog hash | A stolen publisher key, until revoked in the catalog |
| Stale or rolled back catalog | Serial and expiry | The caller has to keep the last serial |
| Stolen catalog root key | None in this increment | Root rotation and a transparency log are Phase 9 |
| Timing side channels (Spectre) | wasmtime defaults; no shared memory or threads | Not a goal against a determined local attacker |

## Boundary cost

Measured by `cargo run --release -p apex-plugin-host --example boundary-cost` on frames with the KiteTicker packet layout (synthetic, not recorded traffic). Results are in the changelog entry's pull request notes and below.

<!-- measurements -->

## Deferred

- Host-owned WebSocket and TCP streams that feed `decode`; reconnect and subscription messages.
- `POST` and request bodies, session and login lifecycle, OAuth.
- Execution plugins and every other kind; any path from a plugin to an order.
- Child-process and native tiers; porting Zerodha, Binance and the US adapter; the shadow run.
- App wiring: registry entries, `MarketDataPort` adapter, install and permission screens, vault-backed `CredentialStore`, persisting grants and catalog serial, ledger events for installs, grants and denials.
- Downloading catalog and packages; catalog root rotation, transparency log (Phase 9).
- Compiled-component cache, ahead-of-time compilation, and the check inside a signed, notarised Tauri app (wasmtime's JIT needs `com.apple.security.cs.allow-jit` under the hardened runtime).
- Instrument search and reference data from plugins; plugin storage between runs.
- WASI 0.3 and async exports.
