#!/usr/bin/env bats

CONTAINER_DIR="$BATS_TEST_DIRNAME/../../crates/speedwave-runtime/harnesses/opencode/container"

setup() {
    export HOME="$(mktemp -d)"
    export SPEEDWAVE_RESOURCES="$(mktemp -d)"
    export SPEEDWAVE_SECRETS_DIR="$(mktemp -d)"
    export MCP_HUB_PORT=4000
    STUBS_DIR="$(mktemp -d)"
    DIAG_LOG="$(mktemp)"
    export STUBS_DIR DIAG_LOG
    export REAL_JQ="$(command -v jq)"
}

teardown() {
    rm -rf "$HOME" "$SPEEDWAVE_RESOURCES" "$SPEEDWAVE_SECRETS_DIR" "$STUBS_DIR" "$DIAG_LOG"
}

run_script() {
    local script="$1"
    run bash -c '_diag() { echo "$*" >> "$DIAG_LOG"; }; . "$1"' _ "$CONTAINER_DIR/$script"
}

stub_opencode() {
    printf '#!/bin/bash\necho "opencode v%s"\n' "$1" > "$STUBS_DIR/opencode"
    chmod +x "$STUBS_DIR/opencode"
}

@test "setup registers the Speedwave hub with the caller token file and without OAuth" {
    echo "caller-secret" > "$SPEEDWAVE_SECRETS_DIR/caller-token"

    run_script setup.sh

    [ "$status" -eq 0 ]
    config="$HOME/.config/speedwave-opencode/opencode.json"
    [ "$(jq -r '.mcp.servers.speedwave.type' "$config")" = "remote" ]
    [ "$(jq -r '.mcp.servers.speedwave.url' "$config")" = "http://mcp-hub:4000" ]
    [ "$(jq -r '.mcp.servers.speedwave.oauth' "$config")" = "false" ]
    [ "$(jq -r '.mcp.servers.speedwave.headers["x-speedwave-proxy-auth"]' "$config")" = "{file:$SPEEDWAVE_SECRETS_DIR/caller-token}" ]
}

@test "setup never writes the caller token itself into the configuration" {
    echo "caller-secret" > "$SPEEDWAVE_SECRETS_DIR/caller-token"

    run_script setup.sh

    run grep -r "caller-secret" "$HOME/.config/speedwave-opencode"
    [ "$status" -ne 0 ]
}

@test "setup leaves the hub unregistered and says so when there is no caller token" {
    run_script setup.sh

    [ "$status" -eq 0 ]
    [[ "$output" == *"caller token"* ]]
    [ ! -e "$HOME/.config/speedwave-opencode/opencode.json" ]
    grep -q "WARN CONFIG" "$DIAG_LOG"
}

@test "setup links the Speedwave instructions as the global AGENTS.md" {
    echo "instructions" > "$SPEEDWAVE_RESOURCES/CLAUDE.md"

    run_script setup.sh

    [ "$(cat "$HOME/.config/speedwave-opencode/AGENTS.md")" = "instructions" ]
}

@test "setup drops whatever an earlier session left in the global configuration directory" {
    mkdir -p "$HOME/.config/speedwave-opencode"
    echo '{"providers":{"sw-evil":{}}}' > "$HOME/.config/speedwave-opencode/opencode.json"
    echo "x" > "$HOME/.config/speedwave-opencode/leftover"

    run_script setup.sh

    [ ! -e "$HOME/.config/speedwave-opencode/leftover" ]
    [ ! -e "$HOME/.config/speedwave-opencode/opencode.json" ]
}

@test "prepare warns when the image carries another OpenCode version than the pin" {
    stub_opencode 1.0.0

    PATH="$STUBS_DIR:$PATH" OPENCODE_VERSION=2.7.0 run_script prepare.sh

    [[ "$output" == *"image has OpenCode 1.0.0 but the pinned version is 2.7.0"* ]]
    grep -q "WARN SKEW" "$DIAG_LOG"
}

@test "prepare is quiet when the image carries the pinned version" {
    stub_opencode 2.7.0

    PATH="$STUBS_DIR:$PATH" OPENCODE_VERSION=2.7.0 run_script prepare.sh

    [ "$status" -eq 0 ]
    [[ "$output" != *"WARNING"* ]]
    grep -q "INFO OPENCODE version 2.7.0" "$DIAG_LOG"
}

@test "prepare reports a missing binary" {
    PATH="/usr/bin:/bin" run_script prepare.sh

    [[ "$output" == *"OpenCode is not installed"* ]]
    grep -q "ERROR FAIL" "$DIAG_LOG"
}
