#!/bin/bash

_opencode_config_dir="${HOME}/.config/speedwave-opencode"
_opencode_secrets_dir="${SPEEDWAVE_SECRETS_DIR:-/run/speedwave/secrets}"

rm -rf "${_opencode_config_dir}"
mkdir -p "${_opencode_config_dir}"

if [ -f "${SPEEDWAVE_RESOURCES}/CLAUDE.md" ]; then
    ln -s "${SPEEDWAVE_RESOURCES}/CLAUDE.md" "${_opencode_config_dir}/AGENTS.md"
fi

if [ -s "${_opencode_secrets_dir}/caller-token" ]; then
    jq -n \
        --arg url "http://mcp-hub:${MCP_HUB_PORT}" \
        --arg token_ref "{file:${_opencode_secrets_dir}/caller-token}" \
        '{
            "$schema": "https://opencode.ai/config.json",
            mcp: {
                servers: {
                    speedwave: {
                        type: "remote",
                        url: $url,
                        oauth: false,
                        codemode: false,
                        headers: { "x-speedwave-proxy-auth": $token_ref }
                    }
                }
            }
        }' > "${_opencode_config_dir}/opencode.json"
else
    echo "WARNING: no caller token: the Speedwave MCP hub is not registered in OpenCode" >&2
    _diag WARN CONFIG "caller token missing, hub not registered"
fi

unset _opencode_config_dir _opencode_secrets_dir
