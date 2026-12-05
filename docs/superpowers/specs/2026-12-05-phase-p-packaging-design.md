# Phase P (packaging), first increment

Parent: `2026-12-04-apex-studio-upgrade-design.md`, "Packaging" findings and the "Phase P" row.

## The defect

`commands/python_runtime.rs` found Python through `env!("CARGO_MANIFEST_DIR")`, and no interpreter
was bundled. It was worse than the audit said: `tauri.conf.json` listed `../apex-python/**/*`, which
Tauri places under `<resources>/_up_/apex-python`, a folder the app never looked in. An installed
build therefore always fell back to the build machine's checkout, and on any other machine it could
not start at all.

## Built now

**One rule decides the mode.** A debug build whose source checkout exists is *development*. Anything
else is *installed*. A release build does not compile the checkout path into the lookup.

| | Development | Installed |
|---|---|---|
| Python sources | `<checkout>/apex-python` | `<resources>/pyruntime/apex-python` |
| Data, models, strategies | the checkout | OS app-data folder |
| `apex.toml` | `<checkout>/config` | OS app-config folder |
| Interpreter, in order | configured path, checkout virtualenv, bundled, `python` on `PATH` | configured path, bundled, configured `python`/`python3` on `PATH`, else an error |

- A configured interpreter is one of the existing `APEX_*_PYTHON*` variables. A full or relative
  *path* wins in both modes. This is the one departure from "bundled first": the bundle carries no ML
  packages yet, so pointing at another interpreter is the only way to train or score a model in an
  installed build. The bare names `python` and `python3` are placeholders and do not displace the
  bundle.
- In development the checkout comes before the bundle, because `cargo build` copies resources next
  to the binary and that copy goes stale as soon as a source file changes.
- A missing interpreter or missing sources no longer stops the app from starting. Manual trading
  works; the Python feature that was asked for fails with a message naming the expected file, the
  variable to set and the version needed.
- With the bundled interpreter the user's `PYTHONHOME`, `PYTHONPATH` and user site-packages are kept
  out (Linux AppImage launchers set `PYTHONHOME`). In installed builds byte-code goes to the work
  folder, so Python never writes into the signed application bundle.

**Bundled interpreter.** `scripts/fetch-python.sh` downloads CPython 3.12.16 from
python-build-standalone release `20261201` (`install_only_stripped`), refuses any target without a
pinned SHA-256, verifies the archive before unpacking it, replaces symbolic links with copies
(Tauri's resource copy drops linked folders) and lays it out as
`apex-tauri/resources/python/<arch>/`. `<arch>` is Rust's name (`aarch64`, `x86_64`), so the
universal macOS app carries both and each half picks its own. The checksums in
`scripts/python-runtime.pins` are the asset digests GitHub's API publishes for that release; no
archive was downloaded while writing this, so the release workflow is the first real run.

**Logs.** The JSON trace (`APEX_JSON_TRACE=1`) is written to Tauri's per-OS log folder
(`~/Library/Logs/io.apex.terminal`, `%LOCALAPPDATA%\io.apex.terminal\logs`,
`~/.local/share/io.apex.terminal/logs`). It stays opt-in.

**Windows tests** that used Unix-only APIs or `sh` outside a `cfg(unix)` guard are guarded.

**Release workflow** fetches the interpreter, checks that it can import the bundled sources, then
builds.

## Behaviour change to know about

A release build made on a developer's machine used that checkout's files. It now uses the OS app
folders, like any installed build, and starts empty. To keep the old state, quit the app and copy
`config/apex.toml`, `data/`, `models/`, `strategies/`, `notebooks/`, `estimators/` and
`algorithms/` across. `data/` matters most: it holds the credential vault, the audit ledger and the
risk halt state.

## Deferred, and why

| Item | Why not now |
|---|---|
| ML packages (scikit-learn, XGBoost, polars) as an on-demand pack through a bundled `uv` | Needs its own design: lock file with hashes, download UI, disk and failure handling. Until then ML needs `APEX_ML_PYTHON_PATH`. |
| Setting the interpreter path in Settings | Needs `apex-ui` work, which another session owns. |
| macOS signing and notarisation, Windows signing | Need the owner's certificates (below). |
| `tauri-plugin-updater` | Needs the owner's update key and hosting, and must refuse to install while armed or with working orders. |
| macOS and Windows CI, Playwright in CI | `ci.yml` is being changed elsewhere. |
| Windows test *runs* | Only compilation is addressed; some tests assume `/` in paths. |
| Log rotation, logging to file by default | Rotation first; an unbounded file should not be on by default. |

## What the owner must provide

Nothing below is in the repository, and the workflow does not reference it yet.

- **macOS:** Apple Developer Program membership; a "Developer ID Application" certificate exported
  as `.p12` (base64) and its password; the signing identity name; for notarisation either an App
  Store Connect API key (issuer id, key id, `.p8` file) or an Apple ID, app-specific password and
  team id. The bundled interpreter and its libraries must be signed with the hardened runtime too,
  which is untested.
- **Windows:** a code-signing certificate (OV or EV) or a cloud signing service such as Azure
  Trusted Signing, with its credentials.
- **Updater:** a Tauri updater key pair (`tauri signer generate`, run by the owner), the private key
  and password as repository secrets, the public key for `tauri.conf.json`, and where the update
  manifest is hosted.

## Not verified

No installer was built or run, and no interpreter was downloaded. In particular the AppImage step
(`linuxdeploy` inspects bundled libraries) and notarising the bundled Python are open risks that
only a real release run can settle.
