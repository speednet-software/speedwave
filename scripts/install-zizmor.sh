#!/usr/bin/env bash

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSIONS_FILE="${BUILD_TOOL_VERSIONS_FILE:-$REPO_ROOT/scripts/build-tool-versions.env}"
CACHE_DIR="${SPEEDWAVE_TOOL_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/speedwave-build-tools}"
RELEASES_URL="https://github.com/zizmorcore/zizmor/releases/download"

fail() {
  echo "ERROR: $*" >&2
  exit 1
}

pinned() {
  awk -F= -v k="$1" '$1 == k { print $2; exit }' "$VERSIONS_FILE"
}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) platform=x86_64-unknown-linux-gnu ;;
  Linux-aarch64 | Linux-arm64) platform=aarch64-unknown-linux-gnu ;;
  Darwin-x86_64) platform=x86_64-apple-darwin ;;
  Darwin-arm64 | Darwin-aarch64) platform=aarch64-apple-darwin ;;
  *) fail "no pinned zizmor binary for $(uname -s) $(uname -m)" ;;
esac

[ -f "$VERSIONS_FILE" ] || fail "versions file not found: $VERSIONS_FILE"
version="$(pinned ZIZMOR_VERSION)"
checksum_key="ZIZMOR_SHA256_$(echo "$platform" | tr '[:lower:]-' '[:upper:]_')"
expected="$(pinned "$checksum_key")"
[ -n "$version" ] || fail "ZIZMOR_VERSION is not set in $VERSIONS_FILE"
[ -n "$expected" ] || fail "$checksum_key is not set in $VERSIONS_FILE"

dest="$CACHE_DIR/zizmor-$version"
if [ -x "$dest/zizmor" ]; then
  echo "$dest/zizmor"
  exit 0
fi

mkdir -p "$CACHE_DIR"
work="$(mktemp -d "$CACHE_DIR/.install.XXXXXX")"
trap 'rm -rf "$work"' EXIT

archive="zizmor-$platform.tar.gz"
curl -fsSL --retry 3 -o "$work/$archive" "$RELEASES_URL/v$version/$archive"
actual="$(bash "$REPO_ROOT/scripts/sha256.sh" "$work/$archive")"
[ "$actual" = "$expected" ] || fail "sha256 mismatch for zizmor $version ($platform): pinned '$expected', downloaded file is '$actual'"

mkdir -p "$work/unpacked"
tar -xzf "$work/$archive" -C "$work/unpacked" zizmor
installed="$("$work/unpacked/zizmor" --version | awk '{ print $2 }')" ||
  fail "cannot run the downloaded zizmor from $CACHE_DIR (is it on a noexec mount?)"
[ "$installed" = "$version" ] || fail "downloaded zizmor reports '$installed', expected '$version'"

mkdir -p "$dest"
mv "$work/unpacked/zizmor" "$dest/zizmor"
echo "$dest/zizmor"
