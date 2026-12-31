#!/usr/bin/env bats

load setup


@test "speedwave without runtime shows informative error" {
    run "$SPEEDWAVE_BIN" 2>&1 || true
    [[ "$output" == *"runtime"* ]] || [[ "$output" == *"setup"* ]] || [[ "$output" == *"Speedwave"* ]]
}

@test "speedwave --help prints usage without touching runtime" {
    run "$SPEEDWAVE_BIN" --help
    [ "$status" -eq 0 ]
    [[ "$output" == *"Usage:"* ]]
    [[ "$output" == *"check"* ]]
    [[ "$output" == *"plugin"* ]]
    [[ "$output" != *"runtime is not running"* ]]
}

@test "speedwave -h is equivalent to --help" {
    run "$SPEEDWAVE_BIN" -h
    [ "$status" -eq 0 ]
    [[ "$output" == *"Usage:"* ]]
    [[ "$output" != *"runtime is not running"* ]]
}

@test "speedwave help (subcommand form) prints usage" {
    run "$SPEEDWAVE_BIN" help
    [ "$status" -eq 0 ]
    [[ "$output" == *"Usage:"* ]]
    [[ "$output" != *"runtime is not running"* ]]
}

@test "speedwave check produces a structured verdict" {
    cd "$TEST_TEMP_DIR"
    run "$SPEEDWAVE_BIN" check 2>&1 || true
    [[ "$output" == *"speedwave check OK"* ]] \
        || [[ "$output" == *"speedwave check FAILED"* ]] \
        || [[ "$output" == *"runtime is not running"* ]] \
        || [[ "$output" == *"No project configured"* ]]
    [[ "$output" != *"panicked"* ]]
    [[ "$output" != *"PANIC"* ]]
}

@test "speedwave plugin install with nonexistent file shows error" {
    run "$SPEEDWAVE_BIN" plugin install /nonexistent/path/plugin.zip 2>&1
    [ "$status" -ne 0 ]
    [[ "$output" == *"error"* ]] || [[ "$output" == *"Error"* ]] || [[ "$output" == *"No such file"* ]] || [[ "$output" == *"not found"* ]]
}

@test "speedwave plugin without subcommand shows usage" {
    run "$SPEEDWAVE_BIN" plugin 2>&1
    [ "$status" -ne 0 ]
    [[ "$output" == *"usage"* ]] || [[ "$output" == *"Usage"* ]] || [[ "$output" == *"plugin install"* ]]
}

@test "speedwave plugin install without path shows usage" {
    run "$SPEEDWAVE_BIN" plugin install 2>&1
    [ "$status" -ne 0 ]
    [[ "$output" == *"usage"* ]] || [[ "$output" == *"Usage"* ]] || [[ "$output" == *"zip-path"* ]]
}

@test "speedwave --help describes the pair flags and the default command" {
    run "$SPEEDWAVE_BIN" --help
    [ "$status" -eq 0 ]
    [[ "$output" == *"--harness <HARNESS>"* ]]
    [[ "$output" == *"--model <MODEL>"* ]]
    [[ "$output" == *"default"* ]]
}

@test "speedwave default --help lists set and list" {
    run "$SPEEDWAVE_BIN" default --help
    [ "$status" -eq 0 ]
    [[ "$output" == *"set"* ]]
    [[ "$output" == *"list"* ]]
    [[ "$output" != *"runtime is not running"* ]]
}

@test "speedwave default set without a harness and a model is a usage error" {
    run "$SPEEDWAVE_BIN" default set 2>&1
    [ "$status" -eq 2 ]
    [[ "$output" == *"<HARNESS>"* ]]
    run "$SPEEDWAVE_BIN" default set claude-code 2>&1
    [ "$status" -eq 2 ]
    [[ "$output" == *"<MODEL>"* ]]
}

@test "speedwave --harness without a value is a usage error" {
    run "$SPEEDWAVE_BIN" --harness 2>&1
    [ "$status" -eq 2 ]
    run "$SPEEDWAVE_BIN" login --model opus 2>&1
    [ "$status" -eq 2 ]
}
