#!/bin/bash
set -euo pipefail

trap 'exit 0' TERM INT

_DIAG_LOG="${HOME}/.speedwave-entrypoint.log"
_DIAG_FAILURES=0
if [ -L "${_DIAG_LOG}" ] || { [ -e "${_DIAG_LOG}" ] && [ ! -f "${_DIAG_LOG}" ]; }; then
    _DIAG_LOG=""
elif ! : > "${_DIAG_LOG}" 2>/dev/null; then
    _DIAG_LOG=""
else
    chmod 600 "${_DIAG_LOG}" 2>/dev/null || true
    echo "=== speedwave entrypoint $(date -Iseconds 2>/dev/null || date) ===" >> "${_DIAG_LOG}" 2>/dev/null || _DIAG_LOG=""
fi

_diag_redact() {
    printf '%s' "$*" | tr '\n' ' ' \
        | sed -E \
            -e 's/(sk-ant-[A-Za-z0-9_-]{8,}|sk-[A-Za-z0-9_-]{8,}|xoxe[.-][A-Za-z0-9.-]{8,}|xox[a-z]-[A-Za-z0-9-]{8,}|github_pat_[A-Za-z0-9]{8,}|gh[pousr]_[A-Za-z0-9]{8,}|Bearer +[A-Za-z0-9._-]{8,})/[REDACTED]/g' \
            -e 's/(x-speedwave-proxy-auth:[[:space:]]+)[^[:space:]]+/\1[REDACTED]/g' \
        | cut -c1-500
}

_diag() {
    local level="$1" tag="$2"; shift 2
    local msg; msg="$(_diag_redact "$*")"
    [ "${tag}" = "FAIL" ] && _DIAG_FAILURES=$((_DIAG_FAILURES + 1))
    if [ -n "${_DIAG_LOG}" ]; then
        echo "$(date -Iseconds 2>/dev/null || date) ${level} ${tag} ${msg}" >> "${_DIAG_LOG}" 2>/dev/null || _DIAG_LOG=""
    fi
    return 0
}

_diag_footer() {
    [ -n "${_DIAG_LOG}" ] || return 0
    echo "=== entrypoint done (${_DIAG_FAILURES} failure(s)) ===" >> "${_DIAG_LOG}" 2>/dev/null || true
    return 0
}

export TERM="${TERM:-xterm-256color}"

export PATH="/usr/local/bin:${HOME}/.local/bin:${PATH}"

SPEEDWAVE_RESOURCES="${SPEEDWAVE_RESOURCES:-/speedwave/resources}"

SPEEDWAVE_HARNESS_PREPARE="${SPEEDWAVE_HARNESS_PREPARE:?SPEEDWAVE_HARNESS_PREPARE env var is required}"
SPEEDWAVE_HARNESS_SETUP="${SPEEDWAVE_HARNESS_SETUP:?SPEEDWAVE_HARNESS_SETUP env var is required}"

# shellcheck source=/dev/null
. "${SPEEDWAVE_HARNESS_PREPARE}"

if ! grep -q '\.local/bin' "${HOME}/.bashrc" 2>/dev/null; then
    echo 'export PATH="$HOME/.local/bin:$PATH"' >> "${HOME}/.bashrc"
fi

. /usr/local/bin/speedwave-secret-env.sh && speedwave_export_secrets || echo "WARNING: speedwave-secret-env failed" >&2

/usr/local/bin/git-transport.sh || echo "WARNING: git-transport.sh failed" >&2

MCP_HUB_PORT="${MCP_HUB_PORT:-4000}"

# shellcheck source=/dev/null
. "${SPEEDWAVE_HARNESS_SETUP}"

if [ -z "${SPEEDWAVE_SKIP_HUB_WAIT:-}" ]; then
    wait_for_hub() {
        local host="mcp-hub" port="${MCP_HUB_PORT}" attempts=30
        while [ "${attempts}" -gt 0 ]; do
            if (echo > "/dev/tcp/${host}/${port}") 2>/dev/null; then
                return 0
            fi
            attempts=$((attempts - 1))
            sleep 1
        done
        echo "WARNING: MCP hub at ${host}:${port} did not respond within 30s — the harness will start without tools." >&2
        _diag WARN HUB "hub did not respond within 30s"
        return 1
    }
    wait_for_hub || true
fi

touch "${CLAUDE_READY_MARKER:-/tmp/claude-ready}"

if [ $# -gt 0 ]; then
    _diag_footer
    exec "$@"
else
    _diag_footer
    trap 'kill "$!" 2>/dev/null; exit 0' TERM INT
    while :; do sleep 86400 & wait $!; done
fi
