#!/usr/bin/env bash

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSIONS_FILE="${BUILD_TOOL_VERSIONS_FILE:-$REPO_ROOT/scripts/build-tool-versions.env}"

fail() {
  echo "ERROR: $*" >&2
  exit 1
}

[ -f "$VERSIONS_FILE" ] || fail "versions file not found: $VERSIONS_FILE"
version="$(awk -F= '$1 == "CARGO_SHEAR_VERSION" { print $2; exit }' "$VERSIONS_FILE")"
[ -n "$version" ] || fail "CARGO_SHEAR_VERSION is not set in $VERSIONS_FILE"
command -v cargo >/dev/null 2>&1 || fail "cargo not found on PATH"

if cargo install --list | grep -qx "cargo-shear v$version:"; then
  echo "cargo-shear $version already installed"
  exit 0
fi

cargo install cargo-shear --version "$version" --locked --force
echo "cargo-shear $version installed"
