#!/bin/bash

if ! command -v opencode &> /dev/null; then
    echo "WARNING: OpenCode is not installed in this image: rebuild the image with 'speedwave update'" >&2
    _diag ERROR FAIL "opencode binary missing"
else
    installed_version="$(opencode --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1 || true)"
    if [ -n "${OPENCODE_VERSION:-}" ] && [ -n "$installed_version" ] && [ "$installed_version" != "$OPENCODE_VERSION" ]; then
        echo "WARNING: image has OpenCode ${installed_version} but the pinned version is ${OPENCODE_VERSION}; run 'speedwave update' to rebuild the image" >&2
        _diag WARN SKEW "image ${installed_version}, pinned ${OPENCODE_VERSION}"
    fi
    _diag INFO OPENCODE "version ${installed_version} (pinned ${OPENCODE_VERSION:-unset})"
fi

if [ -x /usr/local/bin/opencode ]; then
    mkdir -p "${HOME}/.local/bin"
    ln -sf /usr/local/bin/opencode "${HOME}/.local/bin/opencode"
fi
