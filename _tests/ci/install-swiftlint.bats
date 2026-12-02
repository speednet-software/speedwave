#!/usr/bin/env bats

SCRIPT="$BATS_TEST_DIRNAME/../../scripts/install-swiftlint.sh"

SHA256="$BATS_TEST_DIRNAME/../../scripts/sha256.sh"

RELEASES_URL="https://github.com/realm/SwiftLint/releases/download"

publish_release() {
    local version="$1"
    mkdir -p "$SERVED/$version"
    printf 'archive of swiftlint %s\n' "$version" >"$SERVED/$version/portable_swiftlint.zip"
    "$SHA256" "$SERVED/$version/portable_swiftlint.zip"
}

write_versions() {
    printf 'SWIFTLINT_VERSION=%s\nSWIFTLINT_SHA256=%s\n' "$1" "$2" >"$VERSIONS"
}

write_uname() {
    printf '#!/usr/bin/env bash\necho %s\n' "$1" >"$STUBS/uname"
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
src="$SERVED/${url#https://github.com/realm/SwiftLint/releases/download/}"
[ -f "$src" ] || exit 22
cp "$src" "$out"
EOT
    cat >"$STUBS/unzip" <<'EOT'
#!/usr/bin/env bash
dir=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -d) dir="$2"; shift 2 ;;
        *) shift ;;
    esac
done
mkdir -p "$dir"
printf '#!/bin/sh\necho "%s"\n' "$SWIFTLINT_REPORTS" >"$dir/swiftlint"
chmod +x "$dir/swiftlint"
EOT
    chmod +x "$STUBS/curl" "$STUBS/unzip"
    write_uname Darwin
    export SERVED CURL_LOG
    export SWIFTLINT_REPORTS=0.65.1
    export BUILD_TOOL_VERSIONS_FILE="$VERSIONS"
    export SPEEDWAVE_TOOL_CACHE="$CACHE"
}

install_swiftlint() {
    PATH="$STUBS:$PATH" run "$SCRIPT"
}

@test "refuses to run anywhere but macOS" {
    write_uname Linux
    write_versions 0.65.1 abc

    install_swiftlint
    [ "$status" -ne 0 ]
    [[ "$output" == *"SwiftLint portable binary is macOS only"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "downloads, verifies and caches the pinned binary, then prints its path" {
    sum="$(publish_release 0.65.1)"
    write_versions 0.65.1 "$sum"

    install_swiftlint
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/swiftlint-0.65.1/swiftlint" ]
    [ "$("$output" version)" = "0.65.1" ]
    [ "$(cat "$CURL_LOG")" = "$RELEASES_URL/0.65.1/portable_swiftlint.zip" ]
}

@test "a cache hit prints the cached path without downloading again" {
    sum="$(publish_release 0.65.1)"
    write_versions 0.65.1 "$sum"
    install_swiftlint
    [ "$status" -eq 0 ]
    : >"$CURL_LOG"

    install_swiftlint
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/swiftlint-0.65.1/swiftlint" ]
    [ ! -s "$CURL_LOG" ]
}

@test "fails on a checksum mismatch and leaves nothing in the cache" {
    publish_release 0.65.1 >/dev/null
    write_versions 0.65.1 0000000000000000000000000000000000000000000000000000000000000000

    install_swiftlint
    [ "$status" -ne 0 ]
    [[ "$output" == *"sha256 mismatch for SwiftLint 0.65.1"* ]]
    [ ! -e "$CACHE/swiftlint-0.65.1" ]
}

@test "fails when the downloaded binary reports another version than the pinned one" {
    sum="$(publish_release 0.65.1)"
    write_versions 0.65.1 "$sum"
    export SWIFTLINT_REPORTS=0.0.1

    install_swiftlint
    [ "$status" -ne 0 ]
    [[ "$output" == *"downloaded swiftlint reports '0.0.1', expected '0.65.1'"* ]]
    [ ! -e "$CACHE/swiftlint-0.65.1" ]
}

@test "fails when the versions file does not exist" {
    export BUILD_TOOL_VERSIONS_FILE="$BATS_TEST_TMPDIR/missing.env"

    install_swiftlint
    [ "$status" -ne 0 ]
    [[ "$output" == *"versions file not found"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the versions file has no SWIFTLINT_VERSION" {
    printf 'SWIFTLINT_SHA256=abc\n' >"$VERSIONS"

    install_swiftlint
    [ "$status" -ne 0 ]
    [[ "$output" == *"SWIFTLINT_VERSION is not set"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the versions file has no SWIFTLINT_SHA256" {
    printf 'SWIFTLINT_VERSION=0.65.1\n' >"$VERSIONS"

    install_swiftlint
    [ "$status" -ne 0 ]
    [[ "$output" == *"SWIFTLINT_SHA256 is not set"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the download fails" {
    write_versions 0.65.1 abc

    install_swiftlint
    [ "$status" -ne 0 ]
    [ ! -e "$CACHE/swiftlint-0.65.1" ]
}
