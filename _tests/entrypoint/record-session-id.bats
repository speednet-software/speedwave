#!/usr/bin/env bats

HOOK="$BATS_TEST_DIRNAME/../../containers/claude-resources/hooks/record-session-id.sh"
INSTANCE="0b9e3c1a-7f64-4d2e-9a51-3c8d2f6e1b70"
FIRST="550e8400-e29b-41d4-a716-446655440000"
SECOND="abcdef01-2345-6789-abcd-ef0123456789"

setup() {
    export HOME="$(mktemp -d)"
    SESSION_DIR="$HOME/.speedwave-session-ids"
    unset SPW_SESSION_INSTANCE_ID
}

teardown() {
    rm -rf "$HOME"
}

@test "the session id of the hook input lands in the file of the instance" {
    SPW_SESSION_INSTANCE_ID="$INSTANCE" run sh "$HOOK" <<<"{\"session_id\":\"$FIRST\",\"source\":\"startup\"}"
    [ "$status" -eq 0 ]
    [ "$(cat "$SESSION_DIR/$INSTANCE")" = "$FIRST" ]
}

@test "a later session of the same instance replaces the recorded id and leaves no temporary file" {
    SPW_SESSION_INSTANCE_ID="$INSTANCE" sh "$HOOK" <<<"{\"session_id\":\"$FIRST\"}"
    SPW_SESSION_INSTANCE_ID="$INSTANCE" run sh "$HOOK" <<<"{\"session_id\":\"$SECOND\",\"source\":\"clear\"}"
    [ "$status" -eq 0 ]
    [ "$(cat "$SESSION_DIR/$INSTANCE")" = "$SECOND" ]
    [ "$(ls -A "$SESSION_DIR" | wc -l | tr -d ' ')" = "1" ]
}

@test "two instances keep separate ids" {
    SPW_SESSION_INSTANCE_ID="one" sh "$HOOK" <<<"{\"session_id\":\"$FIRST\"}"
    SPW_SESSION_INSTANCE_ID="two" sh "$HOOK" <<<"{\"session_id\":\"$SECOND\"}"
    [ "$(cat "$SESSION_DIR/one")" = "$FIRST" ]
    [ "$(cat "$SESSION_DIR/two")" = "$SECOND" ]
}

@test "without an instance id nothing is written" {
    run sh "$HOOK" <<<"{\"session_id\":\"$FIRST\"}"
    [ "$status" -eq 0 ]
    [ ! -e "$SESSION_DIR" ]
}

@test "an instance id that is not a safe file name writes nothing" {
    local bad
    for bad in "../escape" "a/b" "a b" ".hidden" "$(printf 'x%.0s' $(seq 1 65))"; do
        SPW_SESSION_INSTANCE_ID="$bad" run sh "$HOOK" <<<"{\"session_id\":\"$FIRST\"}"
        [ "$status" -eq 0 ]
    done
    [ ! -e "$SESSION_DIR" ]
    [ ! -e "$HOME/escape" ]
}

@test "input without a string session id writes nothing and still exits 0" {
    local input
    for input in '' 'not json' '{}' '{"session_id":null}' '{"session_id":{"a":1}}' '{"session_id":""}'; do
        SPW_SESSION_INSTANCE_ID="$INSTANCE" run sh "$HOOK" <<<"$input"
        [ "$status" -eq 0 ]
    done
    [ ! -e "$SESSION_DIR/$INSTANCE" ]
}

@test "an unwritable directory still exits 0" {
    printf 'file' > "$HOME/blocker"
    HOME="$HOME/blocker" SPW_SESSION_INSTANCE_ID="$INSTANCE" run sh "$HOOK" <<<"{\"session_id\":\"$FIRST\"}"
    [ "$status" -eq 0 ]
}
