#!/usr/bin/env bash
# Build the local Mac audit app with its frontend embedded in the binary.
# The app deliberately uses this checkout's config, data, strategies and
# Python environment; it is not a portable or signed distribution bundle.
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "This local audit app can only be built on macOS." >&2
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
APP_PATH="${DIST_DIR}/APEX Audit.app"
APP_ID="io.apex.terminal.audit"

command -v bun >/dev/null || { echo "bun is required." >&2; exit 1; }
command -v cargo >/dev/null || { echo "cargo is required." >&2; exit 1; }

if [[ -e "${APP_PATH}" ]]; then
    [[ -d "${APP_PATH}" && -f "${APP_PATH}/Contents/Info.plist" ]] || {
        echo "The existing audit app is not a valid bundle: ${APP_PATH}" >&2
        exit 1
    }
    existing_id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "${APP_PATH}/Contents/Info.plist")
    if [[ "${existing_id}" != "${APP_ID}" ]]; then
        echo "Refusing to replace an app with a different bundle identifier: ${existing_id}" >&2
        exit 1
    fi
    # A bundled Python resource switches RuntimePaths to app-local data.
    # Do not silently change the workspace the user sees.
    if [[ -d "${APP_PATH}/Contents/Resources/apex-python" || -d "${APP_PATH}/Contents/Resources/resources/apex-python" ]]; then
        echo "The existing app contains bundled Python resources; refusing to change its data location." >&2
        exit 1
    fi
fi

echo "Building the frontend from ${ROOT_DIR}/apex-ui ..."
(cd "${ROOT_DIR}/apex-ui" && bun run build)
echo "Building the native executable with the frontend embedded ..."
(cd "${ROOT_DIR}" && cargo build -p apex-tauri --features tauri/custom-protocol)

mkdir -p "${DIST_DIR}"
if [[ ! -e "${APP_PATH}" ]]; then
    # Stage a complete new bundle before making its path visible.
    stage_dir=$(mktemp -d "${DIST_DIR}/.apex-audit.XXXXXX")
    trap 'rm -rf "${stage_dir}"' EXIT
    staged_app="${stage_dir}/APEX Audit.app"
    mkdir -p "${staged_app}/Contents/MacOS" "${staged_app}/Contents/Resources"
    cat > "${staged_app}/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>io.apex.terminal.audit</string>
  <key>CFBundleDisplayName</key><string>APEX Audit</string>
  <key>CFBundleName</key><string>APEX Audit</string>
  <key>CFBundleExecutable</key><string>apex-tauri</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
    cp "${ROOT_DIR}/apex-tauri/icons/icon.icns" "${staged_app}/Contents/Resources/icon.icns"
    cp "${ROOT_DIR}/target/debug/apex-tauri" "${staged_app}/Contents/MacOS/apex-tauri"
    mv "${staged_app}" "${APP_PATH}"
    rm -rf "${stage_dir}"
    trap - EXIT
else
    mkdir -p "${APP_PATH}/Contents/MacOS"
    # Rename on the same filesystem so a running app never sees a partial binary.
    staged_binary=$(mktemp "${APP_PATH}/Contents/MacOS/.apex-tauri.XXXXXX")
    trap 'rm -f "${staged_binary}"' EXIT
    cp "${ROOT_DIR}/target/debug/apex-tauri" "${staged_binary}"
    chmod 755 "${staged_binary}"
    mv -f "${staged_binary}" "${APP_PATH}/Contents/MacOS/apex-tauri"
    trap - EXIT
fi

echo "Built ${APP_PATH}"
echo "The frontend is embedded; this local app uses data and Python from ${ROOT_DIR}."
echo "Quit and reopen the app to use the new build."
