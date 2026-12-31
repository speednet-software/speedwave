#!/bin/bash

CODEX_VERSION="${CODEX_VERSION:?CODEX_VERSION env var is required}"

installed_version="$(codex --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1 || true)"
if [ -z "$installed_version" ]; then
    echo "ERROR: Codex is not in the image — run 'speedwave update' to rebuild it" >&2
    _diag ERROR FAIL "codex is missing, pinned ${CODEX_VERSION}"
elif [ "$installed_version" != "$CODEX_VERSION" ]; then
    echo "WARNING: image has Codex ${installed_version} but the pinned version is ${CODEX_VERSION} — run 'speedwave update' to rebuild the image" >&2
    _diag WARN SKEW "image ${installed_version}, pinned ${CODEX_VERSION}"
else
    _diag INFO CODEX "version ${installed_version} (pinned ${CODEX_VERSION})"
fi
