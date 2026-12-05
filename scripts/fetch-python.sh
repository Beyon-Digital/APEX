#!/usr/bin/env bash
# Download the relocatable CPython the app ships (python-build-standalone), check it against the
# pinned SHA-256 and lay it out as apex-tauri/resources/python/<arch>/ for tauri.conf.json to
# bundle. Run it before `tauri build`.
#
# Usage: scripts/fetch-python.sh [--target <triple>] [--dest <dir>] [--pins <file>] [--base-url <url>]
#
#   --target    aarch64-apple-darwin, x86_64-apple-darwin, universal-apple-darwin,
#               x86_64-unknown-linux-gnu or x86_64-pc-windows-msvc (default: this machine)
#   --dest      where to put the interpreter (default: apex-tauri/resources/python)
#   --pins      version and checksums (default: scripts/python-runtime.pins)
#   --base-url  where releases are downloaded from, https:// or file://
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PINS="${SCRIPT_DIR}/python-runtime.pins"
DEST="${SCRIPT_DIR}/../apex-tauri/resources/python"
BASE_URL="https://github.com/astral-sh/python-build-standalone/releases/download"
TARGET=""

die() { echo "fetch-python: $*" >&2; exit 1; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target|--dest|--pins|--base-url)
            [[ $# -ge 2 ]] || die "$1 needs a value"
            case "$1" in
                --target)   TARGET="$2" ;;
                --dest)     DEST="$2" ;;
                --pins)     PINS="$2" ;;
                --base-url) BASE_URL="$2" ;;
            esac
            shift 2 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) die "Unknown option: $1" ;;
    esac
done

host_target() {
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64)               echo aarch64-apple-darwin ;;
        Darwin-x86_64)              echo x86_64-apple-darwin ;;
        Linux-x86_64)               echo x86_64-unknown-linux-gnu ;;
        MINGW*-x86_64|MSYS*-x86_64) echo x86_64-pc-windows-msvc ;;
        *) die "Unsupported machine $(uname -s) $(uname -m); pass --target" ;;
    esac
}

[[ -n "${TARGET}" ]] || TARGET="$(host_target)"
case "${TARGET}" in
    universal-apple-darwin) TRIPLES=(aarch64-apple-darwin x86_64-apple-darwin) ;;
    aarch64-apple-darwin|x86_64-apple-darwin|x86_64-unknown-linux-gnu|x86_64-pc-windows-msvc)
        TRIPLES=("${TARGET}") ;;
    *) die "Unsupported target: ${TARGET}" ;;
esac

[[ -f "${PINS}" ]] || die "No pins file at ${PINS}"
# The value of `key=value` in the pins file; the file is read, never executed.
pin() {
    awk -F= -v key="$1" '$1 == key { print $2; exit }' "${PINS}" | tr -d '[:space:]'
}

VERSION="$(pin PYTHON_VERSION)"
RELEASE="$(pin PBS_RELEASE)"
[[ "${VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "PYTHON_VERSION is not set in ${PINS}"
[[ "${RELEASE}" =~ ^[0-9]{8}$ ]] || die "PBS_RELEASE is not set in ${PINS}"

# Every checksum is required before anything is downloaded.
for triple in "${TRIPLES[@]}"; do
    [[ "$(pin "${triple}")" =~ ^[0-9a-f]{64}$ ]] ||
        die "No SHA-256 checksum is pinned for ${triple} in ${PINS}. Fill in the digest published for CPython ${VERSION}, release ${RELEASE}."
done

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum < "$1" | awk '{ print $1 }'
    else
        shasum -a 256 < "$1" | awk '{ print $1 }'
    fi
}

WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT
mkdir "${WORK}/ready"

for triple in "${TRIPLES[@]}"; do
    name="cpython-${VERSION}+${RELEASE}-${triple}-install_only_stripped.tar.gz"
    archive="${WORK}/${triple}.tar.gz"
    echo "Fetching ${name}"
    curl --fail --silent --show-error --location \
        --proto '=https,file' --proto-redir '=https' \
        --output "${archive}" "${BASE_URL}/${RELEASE}/${name//+/%2B}" ||
        die "Could not download ${name}"

    expected="$(pin "${triple}")"
    actual="$(sha256 "${archive}")"
    [[ "${actual}" == "${expected}" ]] ||
        die "Checksum mismatch for ${name}: expected ${expected}, got ${actual}"

    unpacked="${WORK}/unpacked-${triple}"
    mkdir "${unpacked}"
    tar -xzf "${archive}" -C "${unpacked}"

    case "${triple}" in
        *windows*) interpreter="python.exe" ;;
        *)         interpreter="bin/python3" ;;
    esac
    [[ -f "${unpacked}/python/${interpreter}" ]] ||
        die "${name} has no interpreter at python/${interpreter}"

    # The terminal database is only for curses, and is mostly links.
    rm -rf "${unpacked}/python/share/terminfo"
    # Copy what links point to: Tauri's resource copy leaves out linked folders.
    cp -RL "${unpacked}/python" "${WORK}/ready/${triple%%-*}"
done

# Everything is verified. Replace whatever an earlier run left, including other architectures.
mkdir -p "${DEST}"
rm -rf "${DEST}/aarch64" "${DEST}/x86_64"
for triple in "${TRIPLES[@]}"; do
    mv "${WORK}/ready/${triple%%-*}" "${DEST}/${triple%%-*}"
done

echo "CPython ${VERSION} for ${TARGET} is in ${DEST}"
