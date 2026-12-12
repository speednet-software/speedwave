#!/usr/bin/env bats

SCRIPT="$BATS_TEST_DIRNAME/../../scripts/verify-bundled-assets.sh"
SHA256_SCRIPT="$BATS_TEST_DIRNAME/../../scripts/sha256.sh"

setup() {
    ROOT="$(mktemp -d "${BATS_TEST_TMPDIR}/bundled-assets.XXXXXX")"
}

teardown() {
    rm -rf "$ROOT"
}

write_file() {
    mkdir -p "$(dirname "$1")"
    printf '%s' "${2:-content}" > "$1"
}

write_exec() {
    mkdir -p "$(dirname "$1")"
    printf '#!/bin/sh\nexit 0\n' > "$1"
    chmod +x "$1"
}

populate_common() {
    mkdir -p "$ROOT/build-context/containers"
    mkdir -p "$ROOT/build-context/mcp-servers/shared"
    mkdir -p "$ROOT/mcp-os/os/dist"
    mkdir -p "$ROOT/mcp-os/shared/dist"
    mkdir -p "$ROOT/mcp-os/shared/node_modules/express"
    write_file "$ROOT/build-context/containers/Containerfile.claude"
    write_file "$ROOT/build-context/mcp-servers/shared/package.json"
    write_file "$ROOT/mcp-os/os/dist/index.js"
    write_file "$ROOT/mcp-os/shared/dist/index.js"
    write_file "$ROOT/mcp-os/shared/package.json"
    write_file "$ROOT/mcp-os/shared/package-lock.json"
    write_file "$ROOT/mcp-os/shared/node_modules/express/index.js"
    mkdir -p "$ROOT/mcp-os/os/node_modules/@speedwave/mcp-shared/dist"
    write_file "$ROOT/mcp-os/os/node_modules/@speedwave/mcp-shared/dist/index.js" "export {};"
    write_file "$ROOT/mcp-os/os/node_modules/@speedwave/mcp-shared/package.json" "{}"
    write_file "$ROOT/THIRD-PARTY-LICENSES/whisper-cpp-LICENSE"
    write_file "$ROOT/pii-ner/manifest.json" "{}"
    write_file "$ROOT/pii-ner/redact-bert.safetensors"
    write_file "$ROOT/pii-ner/tokenizer.json" "{}"
    write_file "$ROOT/pii-ner/THIRD_PARTY_NOTICES.md"
}

populate_macos() {
    mkdir -p "$ROOT/lima/share"
    mkdir -p "$ROOT/nodejs/bin"
    mkdir -p "$ROOT/cli"
    write_exec "$ROOT/lima/bin/limactl"
    write_file "$ROOT/lima/share/lima.yaml"
    write_exec "$ROOT/nodejs/bin/node"
    write_exec "$ROOT/cli/speedwave"
    write_exec "$ROOT/reminders-cli"
    write_exec "$ROOT/calendar-cli"
    write_exec "$ROOT/mail-cli"
    write_exec "$ROOT/notes-cli"
    write_exec "$ROOT/audio-capture-cli"
    write_exec "$ROOT/browser-host/speedwave-browser-host"
}

@test "verify-bundled-assets accepts complete macos tree" {
    populate_common
    populate_macos

    run "$SCRIPT" macos "$ROOT"

    [ "$status" -eq 0 ]
}

@test "verify-bundled-assets rejects missing notes-cli" {
    populate_common
    populate_macos
    rm "$ROOT/notes-cli"

    run "$SCRIPT" macos "$ROOT"

    [ "$status" -ne 0 ]
    [[ "$output" == *"notes-cli"* ]]
}

@test "verify-bundled-assets rejects missing mcp-shared symlink" {
    populate_common
    populate_macos
    rm -rf "$ROOT/mcp-os/os/node_modules"

    run "$SCRIPT" macos "$ROOT"

    [ "$status" -ne 0 ]
    [[ "$output" == *"mcp-shared"* ]]
}

@test "verify-bundled-assets rejects a Mach-O gzip under lima/share" {
    if [[ "$(uname)" != "Darwin" ]]; then
        skip "needs a Mach-O source binary (Darwin host)"
    fi
    populate_common
    populate_macos
    mkdir -p "$ROOT/lima/share/lima"
    gzip -c /bin/ls > "$ROOT/lima/share/lima/lima-guestagent.Darwin-aarch64.gz"

    run "$SCRIPT" macos "$ROOT"

    [ "$status" -ne 0 ]
    [[ "$output" == *"Mach-O"* ]]
    [[ "$output" == *"lima/share"* ]]
}

populate_windows() {
    write_file "$ROOT/wsl/nerdctl-full.tar.gz"
    write_file "$ROOT/wsl/ubuntu-rootfs.tar.gz"
    write_file "$ROOT/nodejs/node.exe"
    write_file "$ROOT/cli/speedwave.exe"
    write_file "$ROOT/browser-host/speedwave-browser-host.exe"
    write_file "$ROOT/windows/sweep.ps1"
    write_file "$ROOT/windows/firewall.ps1"
    write_file "$ROOT/vulkan-1.dll" "not-the-pinned-loader"
    write_file "$ROOT/THIRD-PARTY-LICENSES/VulkanRT-License.txt"
}

@test "verify-bundled-assets rejects a windows tree missing the VulkanRT notice" {
    populate_common
    populate_windows
    rm "$ROOT/THIRD-PARTY-LICENSES/VulkanRT-License.txt"
    scripts_dir="$ROOT/scripts-shim"
    mkdir -p "$scripts_dir"
    cp "$SCRIPT" "$scripts_dir/verify-bundled-assets.sh"
    cp "$SHA256_SCRIPT" "$scripts_dir/sha256.sh"
    pin="$("$SHA256_SCRIPT" "$ROOT/vulkan-1.dll")"
    printf "\$RuntimeDllSha256 = '%s'\n" "$pin" > "$scripts_dir/install-vulkan-sdk.ps1"

    run bash "$scripts_dir/verify-bundled-assets.sh" windows "$ROOT"

    [ "$status" -ne 0 ]
    [[ "$output" == *"VulkanRT-License.txt"* ]]
}

@test "verify-bundled-assets rejects a missing vulkan-1.dll on windows" {
    populate_common
    populate_windows
    rm "$ROOT/vulkan-1.dll"

    run "$SCRIPT" windows "$ROOT"

    [ "$status" -ne 0 ]
    [[ "$output" == *"vulkan-1.dll"* ]]
}

@test "verify-bundled-assets rejects a vulkan-1.dll that does not match the pinned SHA256" {
    populate_common
    populate_windows

    run "$SCRIPT" windows "$ROOT"

    [ "$status" -ne 0 ]
    [[ "$output" == *"SHA256 mismatch"* ]]
}

@test "verify-bundled-assets accepts an uppercase pin pasted from Get-FileHash" {
    populate_common
    populate_windows
    scripts_dir="$(mktemp -d "${BATS_TEST_TMPDIR}/scripts.XXXXXX")"
    cp "$SCRIPT" "$scripts_dir/verify-bundled-assets.sh"
    cp "$SHA256_SCRIPT" "$scripts_dir/sha256.sh"
    pin="$("$SHA256_SCRIPT" "$ROOT/vulkan-1.dll" | tr '[:lower:]' '[:upper:]')"
    printf "\$RuntimeDllSha256 = '%s'\n" "$pin" > "$scripts_dir/install-vulkan-sdk.ps1"

    run bash "$scripts_dir/verify-bundled-assets.sh" windows "$ROOT"

    [ "$status" -eq 0 ]
}

@test "verify-bundled-assets accepts a vulkan-1.dll matching the pin read from install-vulkan-sdk.ps1" {
    populate_common
    populate_windows
    scripts_dir="$(mktemp -d "${BATS_TEST_TMPDIR}/scripts.XXXXXX")"
    cp "$SCRIPT" "$scripts_dir/verify-bundled-assets.sh"
    cp "$SHA256_SCRIPT" "$scripts_dir/sha256.sh"
    pin="$("$SHA256_SCRIPT" "$ROOT/vulkan-1.dll")"
    printf "\$RuntimeDllSha256 = '%s'\n" "$pin" > "$scripts_dir/install-vulkan-sdk.ps1"

    run bash "$scripts_dir/verify-bundled-assets.sh" windows "$ROOT"

    [ "$status" -eq 0 ]
}

@test "verify-bundled-assets accepts a non-Mach-O gzip under lima/share" {
    populate_common
    populate_macos
    mkdir -p "$ROOT/lima/share/lima"
    printf '\x7fELF fake linux guestagent' | gzip -c \
        > "$ROOT/lima/share/lima/lima-guestagent.Linux-aarch64.gz"

    run "$SCRIPT" macos "$ROOT"

    [ "$status" -eq 0 ]
}
