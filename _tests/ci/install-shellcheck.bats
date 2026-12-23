#!/usr/bin/env bats

SCRIPT="$BATS_TEST_DIRNAME/../../scripts/install-shellcheck.sh"

SHA256="$BATS_TEST_DIRNAME/../../scripts/sha256.sh"

RELEASES_URL="https://github.com/koalaman/shellcheck/releases/download"

publish_release() {
    local version="$1" platform="$2" reported="$3" mode="${4:-755}" name pkg
    name="shellcheck-v$version"
    pkg="$BATS_TEST_TMPDIR/pkg/$name"
    mkdir -p "$pkg" "$SERVED/v$version"
    printf '#!/bin/sh\nprintf "ShellCheck - shell script analysis tool\\nversion: %s\\n"\n' "$reported" >"$pkg/shellcheck"
    chmod "$mode" "$pkg/shellcheck"
    tar -czf "$SERVED/v$version/$name.$platform.tar.gz" -C "$BATS_TEST_TMPDIR/pkg" "$name"
    "$SHA256" "$SERVED/v$version/$name.$platform.tar.gz"
}

write_versions() {
    printf 'SHELLCHECK_VERSION=%s\nSHELLCHECK_SHA256_LINUX_X86_64=%s\n' "$1" "$2" >"$VERSIONS"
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
src="$SERVED/${url#https://github.com/koalaman/shellcheck/releases/download/}"
[ -f "$src" ] || exit 22
cp "$src" "$out"
EOT
    chmod +x "$STUBS/curl"
    write_uname Linux x86_64
    export SERVED CURL_LOG
    export BUILD_TOOL_VERSIONS_FILE="$VERSIONS"
    export SPEEDWAVE_TOOL_CACHE="$CACHE"
}

install_shellcheck() {
    PATH="$STUBS:$PATH" run "$SCRIPT"
}

@test "downloads, verifies and caches the pinned binary, then prints its path" {
    sum="$(publish_release 0.11.0 linux.x86_64 0.11.0)"
    write_versions 0.11.0 "$sum"

    install_shellcheck
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/shellcheck-0.11.0/shellcheck" ]
    [ "$("$output" --version | awk '$1 == "version:" { print $2 }')" = "0.11.0" ]
    [ "$(cat "$CURL_LOG")" = "$RELEASES_URL/v0.11.0/shellcheck-v0.11.0.linux.x86_64.tar.gz" ]
}

@test "picks the Apple silicon archive on an arm64 Mac" {
    write_uname Darwin arm64
    sum="$(publish_release 0.11.0 darwin.aarch64 0.11.0)"
    printf 'SHELLCHECK_VERSION=0.11.0\nSHELLCHECK_SHA256_DARWIN_AARCH64=%s\n' "$sum" >"$VERSIONS"

    install_shellcheck
    [ "$status" -eq 0 ]
    [ "$(cat "$CURL_LOG")" = "$RELEASES_URL/v0.11.0/shellcheck-v0.11.0.darwin.aarch64.tar.gz" ]
}

@test "a cache hit prints the cached path without downloading again" {
    sum="$(publish_release 0.11.0 linux.x86_64 0.11.0)"
    write_versions 0.11.0 "$sum"
    install_shellcheck
    [ "$status" -eq 0 ]
    : >"$CURL_LOG"

    install_shellcheck
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/shellcheck-0.11.0/shellcheck" ]
    [ ! -s "$CURL_LOG" ]
}

@test "a cached binary of another version does not satisfy the pinned version" {
    old="$(publish_release 0.10.0 linux.x86_64 0.10.0)"
    write_versions 0.10.0 "$old"
    install_shellcheck
    [ "$status" -eq 0 ]
    sum="$(publish_release 0.11.0 linux.x86_64 0.11.0)"
    write_versions 0.11.0 "$sum"

    install_shellcheck
    [ "$status" -eq 0 ]
    [ "$output" = "$CACHE/shellcheck-0.11.0/shellcheck" ]
    [ -x "$CACHE/shellcheck-0.10.0/shellcheck" ]
}

@test "fails on a checksum mismatch and leaves nothing in the cache" {
    publish_release 0.11.0 linux.x86_64 0.11.0 >/dev/null
    write_versions 0.11.0 0000000000000000000000000000000000000000000000000000000000000000

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"sha256 mismatch for ShellCheck 0.11.0 (linux.x86_64)"* ]]
    [ ! -e "$CACHE/shellcheck-0.11.0" ]
    [ -z "$(ls -A "$CACHE")" ]
}

@test "fails when the downloaded binary reports another version than the pinned one" {
    sum="$(publish_release 0.11.0 linux.x86_64 0.0.1)"
    write_versions 0.11.0 "$sum"

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"downloaded shellcheck reports '0.0.1', expected '0.11.0'"* ]]
    [ ! -e "$CACHE/shellcheck-0.11.0" ]
}

@test "fails with a clear message when the downloaded binary cannot be executed" {
    sum="$(publish_release 0.11.0 linux.x86_64 0.11.0 644)"
    write_versions 0.11.0 "$sum"

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"cannot run the downloaded shellcheck"* ]]
    [ ! -e "$CACHE/shellcheck-0.11.0" ]
}

@test "unpacks under the cache directory, not under TMPDIR which can be mounted noexec" {
    sum="$(publish_release 0.11.0 linux.x86_64 0.11.0)"
    write_versions 0.11.0 "$sum"
    printf '#!/usr/bin/env bash\necho "$*" >>"$MKTEMP_LOG"\nexec "$(command -p -v mktemp)" "$@"\n' >"$STUBS/mktemp"
    chmod +x "$STUBS/mktemp"
    export MKTEMP_LOG="$BATS_TEST_TMPDIR/mktemp.log"
    : >"$MKTEMP_LOG"

    install_shellcheck
    [ "$status" -eq 0 ]
    [ -s "$MKTEMP_LOG" ]
    ! grep -qv -e "^-d $CACHE/" "$MKTEMP_LOG"
}

@test "fails on a platform without a pinned binary" {
    write_uname FreeBSD amd64
    write_versions 0.11.0 abc

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"no pinned ShellCheck binary for FreeBSD amd64"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the versions file does not exist" {
    export BUILD_TOOL_VERSIONS_FILE="$BATS_TEST_TMPDIR/missing.env"

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"versions file not found"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the versions file has no SHELLCHECK_VERSION" {
    printf 'SHELLCHECK_SHA256_LINUX_X86_64=abc\n' >"$VERSIONS"

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"SHELLCHECK_VERSION is not set"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the versions file has no checksum for the platform" {
    printf 'SHELLCHECK_VERSION=0.11.0\nSHELLCHECK_SHA256_DARWIN_X86_64=abc\n' >"$VERSIONS"

    install_shellcheck
    [ "$status" -ne 0 ]
    [[ "$output" == *"SHELLCHECK_SHA256_LINUX_X86_64 is not set"* ]]
    [ ! -s "$CURL_LOG" ]
}

@test "fails when the download fails" {
    write_versions 0.11.0 abc

    install_shellcheck
    [ "$status" -ne 0 ]
    [ -z "$(ls -A "$CACHE")" ]
}

@test "downloads the version pinned in the repository versions file by default" {
    pinned="$(awk -F= '$1 == "SHELLCHECK_VERSION" { print $2 }' "$BATS_TEST_DIRNAME/../../scripts/build-tool-versions.env")"
    [[ "$pinned" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]

    PATH="$STUBS:$PATH" run env -u BUILD_TOOL_VERSIONS_FILE "$SCRIPT"
    [ "$status" -ne 0 ]
    [ "$(cat "$CURL_LOG")" = "$RELEASES_URL/v$pinned/shellcheck-v$pinned.linux.x86_64.tar.gz" ]
}
