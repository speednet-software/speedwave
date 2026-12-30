#!/usr/bin/env bats

SCRIPT="$BATS_TEST_DIRNAME/../../containers/url-to-clipboard.sh"
OSC52="$BATS_TEST_DIRNAME/../../containers/osc52-copy.sh"

setup() {
    TMP_HOME=$(mktemp -d)
    BRIDGE="$TMP_HOME/.clipboard-bridge"
}

teardown() {
    rm -rf "$TMP_HOME"
}

@test "URL argument lands in the bridge file without a trailing newline" {
    run bash -c "HOME='$TMP_HOME' bash '$SCRIPT' 'https://example.com/a?b=1'"
    [ "$status" -eq 0 ]
    [ "$(cat "$BRIDGE")" = "https://example.com/a?b=1" ]
    [ "$(wc -c < "$BRIDGE" | tr -d ' ')" -eq 25 ]
}

@test "no argument exits 0 and creates no bridge file" {
    run bash -c "HOME='$TMP_HOME' bash '$SCRIPT'"
    [ "$status" -eq 0 ]
    [ ! -e "$BRIDGE" ]
}

@test "round-trips OAuth-shaped URL (~300 bytes) byte-faithfully" {
    local url="https://claude.ai/oauth/authorize?client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e&response_type=code&redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback&scope=user%3Ainference&code_challenge=DEADBEEF_abcdefghij_1234567890&code_challenge_method=S256&state=xyz"
    run bash -c "HOME='$TMP_HOME' bash '$SCRIPT' '$url'"
    [ "$status" -eq 0 ]
    [ "$(cat "$BRIDGE")" = "$url" ]
}

@test "invoked through an xdg-open symlink in the directory of both scripts" {
    local bindir="$TMP_HOME/bin"
    mkdir -p "$bindir"
    cp "$SCRIPT" "$bindir/url-to-clipboard.sh"
    cp "$OSC52" "$bindir/osc52-copy.sh"
    ln -s url-to-clipboard.sh "$bindir/xdg-open"
    run bash -c "HOME='$TMP_HOME' bash '$bindir/xdg-open' 'https://example.com/via-symlink'"
    [ "$status" -eq 0 ]
    [ "$(cat "$BRIDGE")" = "https://example.com/via-symlink" ]
}

@test "invoked through a symlink in another directory resolves the real script directory" {
    local realdir="$TMP_HOME/real" linkdir="$TMP_HOME/link"
    mkdir -p "$realdir" "$linkdir"
    cp "$SCRIPT" "$realdir/url-to-clipboard.sh"
    cp "$OSC52" "$realdir/osc52-copy.sh"
    ln -s "$realdir/url-to-clipboard.sh" "$linkdir/xdg-open"
    run bash -c "HOME='$TMP_HOME' bash '$linkdir/xdg-open' 'https://example.com/far'"
    [ "$status" -eq 0 ]
    [ "$(cat "$BRIDGE")" = "https://example.com/far" ]
}
