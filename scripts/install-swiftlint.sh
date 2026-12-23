#!/usr/bin/env bash

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSIONS_FILE="${BUILD_TOOL_VERSIONS_FILE:-$REPO_ROOT/scripts/build-tool-versions.env}"
CACHE_DIR="${SPEEDWAVE_TOOL_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/speedwave-build-tools}"
RELEASES_URL="https://github.com/realm/SwiftLint/releases/download"

fail() {
  echo "ERROR: $*" >&2
  exit 1
}

pinned() {
  awk -F= -v k="$1" '$1 == k { print $2; exit }' "$VERSIONS_FILE"
}

[ "$(uname -s)" = "Darwin" ] || fail "the SwiftLint portable binary is macOS only"
[ -f "$VERSIONS_FILE" ] || fail "versions file not found: $VERSIONS_FILE"
version="$(pinned SWIFTLINT_VERSION)"
expected="$(pinned SWIFTLINT_SHA256)"
[ -n "$version" ] || fail "SWIFTLINT_VERSION is not set in $VERSIONS_FILE"
[ -n "$expected" ] || fail "SWIFTLINT_SHA256 is not set in $VERSIONS_FILE"

dest="$CACHE_DIR/swiftlint-$version"
if [ -x "$dest/swiftlint" ]; then
  echo "$dest/swiftlint"
  exit 0
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

curl -fsSL --retry 3 -o "$work/portable_swiftlint.zip" "$RELEASES_URL/$version/portable_swiftlint.zip"
actual="$(bash "$REPO_ROOT/scripts/sha256.sh" "$work/portable_swiftlint.zip")"
[ "$actual" = "$expected" ] || fail "sha256 mismatch for SwiftLint $version: pinned '$expected', downloaded file is '$actual'"

unzip -q -o "$work/portable_swiftlint.zip" swiftlint -d "$work/unpacked"
installed="$("$work/unpacked/swiftlint" version)"
[ "$installed" = "$version" ] || fail "downloaded swiftlint reports '$installed', expected '$version'"

mkdir -p "$dest"
mv "$work/unpacked/swiftlint" "$dest/swiftlint"
echo "$dest/swiftlint"
