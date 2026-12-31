#!/bin/bash

CODEX_HOME="${CODEX_HOME:-${HOME}/.codex}"
export CODEX_HOME

mkdir -p "${CODEX_HOME}"
chmod 700 "${CODEX_HOME}" 2>/dev/null || true

if [ -f "${SPEEDWAVE_RESOURCES}/CLAUDE.md" ]; then
    ln -sf "${SPEEDWAVE_RESOURCES}/CLAUDE.md" "${CODEX_HOME}/AGENTS.md"
else
    _diag WARN CONFIG "no Speedwave instructions in ${SPEEDWAVE_RESOURCES}"
fi

if ! /usr/local/bin/speedwave-codex-adapter --write-config; then
    echo "WARNING: could not write the Codex configuration" >&2
    _diag WARN CONFIG "config.toml was not written"
fi

if [ -n "${SPEEDWAVE_PLUGINS:-}" ]; then
    for plugin in ${SPEEDWAVE_PLUGINS//,/ }; do
        if ! echo "${plugin}" | grep -qE '^[a-z][a-z0-9-]{0,63}$'; then
            echo "WARNING: Skipping invalid plugin slug: ${plugin}" >&2
            continue
        fi
        plugin_path="/speedwave/plugins/${plugin}"
        [ -d "${plugin_path}" ] || continue
        for resource_type in skills commands agents hooks; do
            [ -d "${plugin_path}/${resource_type}" ] || continue
            _diag WARN PLUGIN "${plugin}: ${resource_type} are Claude Code resources and are not linked for Codex; its MCP tools work"
        done
    done
fi
