#!/usr/bin/env bats

SCRIPT="$BATS_TEST_DIRNAME/../../scripts/install-zizmor.sh"

SHA256="$BATS_TEST_DIRNAME/../../scripts/sha256.sh"

RELEASES_URL="https://github.com/zizmorcore/zizmor/releases/download"

publish_release() {
    local version="$1" target="$2" reported="$3" mode="${4:-755}" pkg
    pkg="$BATS_TEST_TMPDIR/pkg"
    mkdir -p "$pkg" "$SERVED/v$version"
    printf '#!/bin/sh\necho "zizmor %s"\n' "$reported" >"$pkg/zizmor"
    chmod "$mode" "$pkg/zizmor"
    tar -czf "$SERVED/v$version/zizmor-$target.tar.gz" -C "$pkg" zizmor
    "$SHA256" "$SERVED/v$version/zizmor-$target.tar.gz"
}

write_versions() {
    printf 'ZIZMOR_VERSION=%s\nZIZMOR_SHA256_X86_64_UNKNOWN_LINUX_GNU=%s\n' "$1" "$2" >"$VERSIONS"
}

write_uname() {
    cat >"$STUBS/uname" <<EOT
#!/usr/bin/env bash
case "\$1" in
    -s) echo $1 ;;
    -m) echo $2 ;;
esac
EOT
    chmod +x "$STUBS/uname"
}

setup() {
    SERVED="$BATS_TEST_TMPDIR/served"
    STUBS="$BATS_TEST_TMPDIR/stubs"
    VERSIONS="$BATS_TEST_TMPDIR/build-tool-versions.env"
    CURL_LOG="$BATS_TEST_TMPDIR/curl.log"
    CACHE="$BATS_TEST_TMPDIR/cache"
    mkdir -p "$SERVED" "$STUBS"
    : >"$CURL_LOG"
    cat >"$STUBS/curl" <<'EOT'
#!/usr/bin/env bash
out="" url=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) out="$2"; shift 2 ;;
        --retry) shift 2 ;;
        -*) shift ;;
        *) url="$1"; shift ;;
    esac
done
echo "$url" >>"$CURL_LOG"
src="$SERVED/${url#https://github.com/zizmorcore/zizmor/releases/download/}"
[ -f "$src" ] || exit 22
cp "$src" "$out"
EOT
    chmod +x "$STUBS/curl"
    write_uname Linux x86_64
    export SERVED CURL_LOG
    export BUILD_TOOL_VERSIONS_FILE="$VERSIONS"
    export SPEEDWAVE_TOOL_CACHE="$CACHE"
}

install_zizmor() {
    PATH="$STUBS:$PATH" run "$SCRIPT"
}

@test "downloads, verifies and caches the pinned binary, then prints its path" {
    sum="$(publish_release 1.34.0 x86_64-unknown-linux-gnu 1.34.0)"
    write_versions 1.34.0 "$sum"

    install_zizmor
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/zizmor-1.34.0/zizmor" ]
    [ "$("$output" --version)" = "zizmor 1.34.0" ]
    [ "$(cat "$CURL_LOG")" = "$RELEASES_URL/v1.34.0/zizmor-x86_64-unknown-linux-gnu.tar.gz" ]
}

@test "picks the Apple silicon archive on an arm64 Mac" {
    write_uname Darwin arm64
    sum="$(publish_release 1.34.0 aarch64-apple-darwin 1.34.0)"
    printf 'ZIZMOR_VERSION=1.34.0\nZIZMOR_SHA256_AARCH64_APPLE_DARWIN=%s\n' "$sum" >"$VERSIONS"

    install_zizmor
    [ "$status" -eq 0 ]
    [ "$(cat "$CURL_LOG")" = "$RELEASES_URL/v1.34.0/zizmor-aarch64-apple-darwin.tar.gz" ]
}

@test "a cache hit prints the cached path without downloading again" {
    sum="$(publish_release 1.34.0 x86_64-unknown-linux-gnu 1.34.0)"
    write_versions 1.34.0 "$sum"
    install_zizmor
    [ "$status" -eq 0 ]
    : >"$CURL_LOG"

    install_zizmor
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/zizmor-1.34.0/zizmor" ]
    [ ! -s "$CURL_LOG" ]
}

@test "fails on a checksum mismatch and leaves nothing in the cache" {
    publish_release 1.34.0 x86_64-unknown-linux-gnu 1.34.0 >/dev/null
    write_versions 1.34.0 0000000000000000000000000000000000000000000000000000000000000000

    install_zizmor
    [ "$status" -ne 0 ]
    [[ "$output" == *"sha256 mismatch for zizmor 1.34.0 (x86_64-unknown-linux-gnu)"* ]]
    [ ! -e "$CACHE/zizmor-1.34.0" ]
    [ -z "$(ls -A "$CACHE")" ]
}

@test "fails when the downloaded binary reports another version than the pinned one" {
    sum="$(publish_release 1.34.0 x86_64-unknown-linux-gnu 0.0.1)"
    write_versions 1.34.0 "$sum"

    install_zizmor
    [ "$status" -ne 0 ]
    [[ "$output" == *"downloaded zizmor reports '0.0.1', expected '1.34.0'"* ]]
    [ ! -e "$CACHE/zizmor-1.34.0" ]
}

@test "fails with a clear message when the downloaded binary cannot be executed" {
    sum="$(publish_release 1.34.0 x86_64-unknown-linux-gnu 1.34.0 644)"
    write_versions 1.34.0 "$sum"

    install_zizmor
    [ "$status" -ne 0 ]
    [[ "$output" == *"cannot run the downloaded zizmor"* ]]
    [ ! -e "$CACHE/zizmor-1.34.0" ]
}

@test "fails on a platform without a pinned binary" {
    write_uname FreeBSD amd64
    write_versions 1.34.0 abc

    install_zizmor
    [ "$status" -ne 0 ]
    [[ "$output" == *"no pinned zizmor binary for FreeBSD amd64"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the versions file has no checksum for the platform" {
    printf 'ZIZMOR_VERSION=1.34.0\nZIZMOR_SHA256_X86_64_APPLE_DARWIN=abc\n' >"$VERSIONS"

    install_zizmor
    [ "$status" -ne 0 ]
    [[ "$output" == *"ZIZMOR_SHA256_X86_64_UNKNOWN_LINUX_GNU is not set"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the download fails" {
    write_versions 1.34.0 abc

    install_zizmor
    [ "$status" -ne 0 ]
    [ -z "$(ls -A "$CACHE")" ]
}
