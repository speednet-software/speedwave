#!/usr/bin/env bash

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSIONS_FILE="${BUILD_TOOL_VERSIONS_FILE:-$REPO_ROOT/scripts/build-tool-versions.env}"
CACHE_DIR="${SPEEDWAVE_TOOL_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/speedwave-build-tools}"
RELEASES_URL="https://github.com/koalaman/shellcheck/releases/download"

fail() {
  echo "ERROR: $*" >&2
  exit 1
}

pinned() {
  awk -F= -v k="$1" '$1 == k { print $2; exit }' "$VERSIONS_FILE"
}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) platform=linux.x86_64 ;;
  Linux-aarch64 | Linux-arm64) platform=linux.aarch64 ;;
  Darwin-x86_64) platform=darwin.x86_64 ;;
  Darwin-arm64 | Darwin-aarch64) platform=darwin.aarch64 ;;
  *) fail "no pinned ShellCheck binary for $(uname -s) $(uname -m)" ;;
esac

[ -f "$VERSIONS_FILE" ] || fail "versions file not found: $VERSIONS_FILE"
version="$(pinned SHELLCHECK_VERSION)"
checksum_key="SHELLCHECK_SHA256_$(echo "$platform" | tr '[:lower:].' '[:upper:]_')"
expected="$(pinned "$checksum_key")"
[ -n "$version" ] || fail "SHELLCHECK_VERSION is not set in $VERSIONS_FILE"
[ -n "$expected" ] || fail "$checksum_key is not set in $VERSIONS_FILE"

dest="$CACHE_DIR/shellcheck-$version"
if [ -x "$dest/shellcheck" ]; then
  echo "$dest/shellcheck"
  exit 0
fi

mkdir -p "$CACHE_DIR"
work="$(mktemp -d "$CACHE_DIR/.install.XXXXXX")"
trap 'rm -rf "$work"' EXIT

archive="shellcheck-v$version.$platform.tar.gz"
curl -fsSL --retry 3 -o "$work/$archive" "$RELEASES_URL/v$version/$archive"
actual="$(bash "$REPO_ROOT/scripts/sha256.sh" "$work/$archive")"
[ "$actual" = "$expected" ] || fail "sha256 mismatch for ShellCheck $version ($platform): pinned '$expected', downloaded file is '$actual'"

mkdir -p "$work/unpacked"
tar -xzf "$work/$archive" -C "$work/unpacked" "shellcheck-v$version/shellcheck"
installed="$("$work/unpacked/shellcheck-v$version/shellcheck" --version | awk '$1 == "version:" { print $2 }')" ||
  fail "cannot run the downloaded shellcheck from $CACHE_DIR (is it on a noexec mount?)"
[ "$installed" = "$version" ] || fail "downloaded shellcheck reports '$installed', expected '$version'"

mkdir -p "$dest"
mv "$work/unpacked/shellcheck-v$version/shellcheck" "$dest/shellcheck"
echo "$dest/shellcheck"
