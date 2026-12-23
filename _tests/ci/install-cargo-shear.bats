#!/usr/bin/env bats

SCRIPT="$BATS_TEST_DIRNAME/../../scripts/install-cargo-shear.sh"

write_stub_cargo() {
    cat >"$STUBS/cargo" <<'EOT'
#!/usr/bin/env bash
echo "cargo $*" >>"$CALLS"
case "$1 $2" in
    "install --list") cat "$INSTALLED" ;;
    "install cargo-shear")
        [ "${CARGO_INSTALL_FAILS:-}" = 1 ] && exit 101
        printf 'cargo-shear v%s:\n    cargo-shear\n' "$4" >"$INSTALLED"
        ;;
esac
EOT
    chmod +x "$STUBS/cargo"
}

setup() {
    STUBS="$BATS_TEST_TMPDIR/stubs"
    CALLS="$BATS_TEST_TMPDIR/calls.log"
    INSTALLED="$BATS_TEST_TMPDIR/installed.txt"
    VERSIONS="$BATS_TEST_TMPDIR/build-tool-versions.env"
    mkdir -p "$STUBS"
    : >"$CALLS"
    : >"$INSTALLED"
    printf 'CARGO_SHEAR_VERSION=1.13.2\n' >"$VERSIONS"
    write_stub_cargo
    export CALLS INSTALLED
    export BUILD_TOOL_VERSIONS_FILE="$VERSIONS"
}

install_cargo_shear() {
    PATH="$STUBS:$PATH" run "$SCRIPT"
}

@test "installs the pinned version, locked, when cargo-shear is missing" {
    install_cargo_shear
    [ "$status" -eq 0 ]
    [ "$output" = "cargo-shear 1.13.2 installed" ]
    grep -qx 'cargo install cargo-shear --version 1.13.2 --locked --force' "$CALLS"
}

@test "skips the install when the pinned version is already installed" {
    printf 'cargo-shear v1.13.2:\n    cargo-shear\n' >"$INSTALLED"

    install_cargo_shear
    [ "$status" -eq 0 ]
    [ "$output" = "cargo-shear 1.13.2 already installed" ]
    [ "$(cat "$CALLS")" = "cargo install --list" ]
}

@test "replaces an installed cargo-shear of another version with the pinned one" {
    printf 'cargo-shear v1.0.0:\n    cargo-shear\n' >"$INSTALLED"

    install_cargo_shear
    [ "$status" -eq 0 ]
    [ "$output" = "cargo-shear 1.13.2 installed" ]
    grep -qx 'cargo install cargo-shear --version 1.13.2 --locked --force' "$CALLS"
}

@test "does not take another crate of a similar name for the pinned cargo-shear" {
    printf 'cargo-shear-extra v1.13.2:\n    cargo-shear-extra\n' >"$INSTALLED"

    install_cargo_shear
    [ "$status" -eq 0 ]
    [ "$output" = "cargo-shear 1.13.2 installed" ]
}

@test "fails when cargo install fails" {
    export CARGO_INSTALL_FAILS=1

    install_cargo_shear
    [ "$status" -ne 0 ]
    [[ "$output" != *"installed"* ]]
}

@test "fails when cargo is not on PATH" {
    mkdir -p "$BATS_TEST_TMPDIR/tools"
    for tool in bash env awk grep dirname; do
        ln -s "$(command -v "$tool")" "$BATS_TEST_TMPDIR/tools/$tool"
    done

    PATH="$BATS_TEST_TMPDIR/tools" run "$SCRIPT"
    [ "$status" -ne 0 ]
    [[ "$output" == *"cargo not found on PATH"* ]]
}

@test "fails when the versions file does not exist" {
    export BUILD_TOOL_VERSIONS_FILE="$BATS_TEST_TMPDIR/missing.env"

    install_cargo_shear
    [ "$status" -ne 0 ]
    [[ "$output" == *"versions file not found"* ]]
    [ ! -s "$CALLS" ]
}

@test "fails when the versions file has no CARGO_SHEAR_VERSION" {
    printf 'OTHER=1\n' >"$VERSIONS"

    install_cargo_shear
    [ "$status" -ne 0 ]
    [[ "$output" == *"CARGO_SHEAR_VERSION is not set"* ]]
    [ ! -s "$CALLS" ]
}

@test "installs the version pinned in the repository versions file by default" {
    pinned="$(awk -F= '$1 == "CARGO_SHEAR_VERSION" { print $2 }' "$BATS_TEST_DIRNAME/../../scripts/build-tool-versions.env")"
    [[ "$pinned" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]

    PATH="$STUBS:$PATH" run env -u BUILD_TOOL_VERSIONS_FILE "$SCRIPT"
    [ "$status" -eq 0 ]
    grep -qx "cargo install cargo-shear --version $pinned --locked --force" "$CALLS"
}
